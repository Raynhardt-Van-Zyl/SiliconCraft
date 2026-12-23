//! The design as documents: one JSON file per library and per view (ADR 0002).
//!
//! Every list is in id order and every file is pretty-printed JSON ending in a newline, so the same
//! design always gives the same bytes (DB-009) and a change to one cell touches only its own files.
//!
//! A [`Document`] refers to the records of a database and is written straight to its file, so a save needs
//! no copy of the design, neither as records nor as text.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::ptr;

use serde::{Deserialize, Serialize, Serializer, de::DeserializeOwned};
use siliconcraft_database::{
    AbstractInfo, Cell, CellId, CellView, Database, DatabaseParts, Instance, Library, LibraryId, Net, Port, Refusal, Result, Revision, Shape,
    SharedMap, ViewId, ViewKind,
};

/// The format tag of `design.json`. A new tag means a new schema version and a migration.
pub const DESIGN_FORMAT: &str = "siliconcraft-design/1";

const LOAD: &str = "storage::load";
pub(crate) const DESIGN_FILE: &str = "design.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DesignFile {
    format: String,
    next_id: u64,
    revision: Revision,
}

/// A library and its cells: borrowed to write them, owned when they have been read.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LibraryFile<L, C> {
    library: L,
    cells: Vec<C>,
}

/// A view with its lists, which are borrowed to write them.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ViewFile<S, I, N, P, A> {
    id: ViewId,
    cell: CellId,
    kind: ViewKind,
    shapes: S,
    instances: I,
    nets: N,
    ports: P,
    /// Left out of a view that has none, so a design without abstracts keeps the bytes it had before (ADR 0005).
    #[serde(rename = "abstract", skip_serializing_if = "Option::is_none")]
    abstract_info: Option<A>,
}

/// The values of a map as a list, in the order of their keys.
struct Values<'a, K, V>(&'a SharedMap<K, V>);

impl<K, V: Serialize> Serialize for Values<'_, K, V> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.values())
    }
}

/// One document of a design.
pub(crate) enum Document<'a> {
    Design { next_id: u64, revision: Revision },
    Library { library: &'a Library, cells: Vec<&'a Cell> },
    View(&'a CellView),
}

impl Document<'_> {
    /// Write the text of the document.
    pub(crate) fn write(&self, mut output: impl Write) -> io::Result<()> {
        match self {
            Self::Design { next_id, revision } => {
                let file = DesignFile { format: DESIGN_FORMAT.into(), next_id: *next_id, revision: *revision };
                serde_json::to_writer_pretty(&mut output, &file)?;
            }
            Self::Library { library, cells } => {
                let file = LibraryFile { library: *library, cells: cells.clone() };
                serde_json::to_writer_pretty(&mut output, &file)?;
            }
            Self::View(view) => {
                let file = ViewFile {
                    id: view.id,
                    cell: view.cell,
                    kind: view.kind,
                    shapes: Values(&view.shapes),
                    instances: Values(&view.instances),
                    nets: Values(&view.nets),
                    ports: Values(&view.ports),
                    abstract_info: view.abstract_info.as_ref(),
                };
                serde_json::to_writer_pretty(&mut output, &file)?;
            }
        }
        output.write_all(b"\n")
    }

    /// Whether both have the same text. Copies of a database share the records that no edit has touched,
    /// which are recognised by their address.
    pub(crate) fn same(&self, other: &Self) -> bool {
        fn same<T: PartialEq>(a: &T, b: &T) -> bool {
            ptr::eq(a, b) || a == b
        }
        match (self, other) {
            (Self::Design { next_id, revision }, Self::Design { next_id: other_id, revision: other_revision }) => {
                (next_id, revision) == (other_id, other_revision)
            }
            (Self::Library { library, cells }, Self::Library { library: other_library, cells: other_cells }) => {
                same(*library, *other_library) && cells.len() == other_cells.len() && cells.iter().zip(other_cells).all(|(a, b)| same(*a, *b))
            }
            (Self::View(view), Self::View(other)) => same(*view, *other),
            _ => false,
        }
    }
}

/// The folder a view kind is filed in: the DESIGN_SPEC.md §12.3 folders where one fits.
fn folder(kind: ViewKind) -> &'static str {
    match kind {
        ViewKind::Layout => "layouts",
        ViewKind::Schematic => "schematics",
        ViewKind::Symbol | ViewKind::Abstract | ViewKind::Behavioural | ViewKind::ExtractedNetlist => "views",
    }
}

/// The documents of a database by their path in the project folder.
pub(crate) fn documents(database: &Database) -> Result<BTreeMap<String, Document<'_>>> {
    let mut documents = BTreeMap::new();
    documents.insert(DESIGN_FILE.to_string(), Document::Design { next_id: database.next_id(), revision: database.revision()? });
    let mut cells_by_library: BTreeMap<LibraryId, Vec<&Cell>> = BTreeMap::new();
    for cell in database.cells() {
        cells_by_library.entry(cell.library).or_default().push(cell);
    }
    for library in database.libraries() {
        let cells = cells_by_library.remove(&library.id).unwrap_or_default();
        documents.insert(format!("libraries/L{}.json", library.id.0), Document::Library { library, cells });
    }
    for view in database.views() {
        documents.insert(format!("{}/V{}.json", folder(view.kind), view.id.0), Document::View(view));
    }
    Ok(documents)
}

/// What a document on disk holds.
pub(crate) enum Contents {
    Design(DesignFile),
    Library(LibraryFile<Library, Cell>),
    View(CellView),
}

fn parse<T: DeserializeOwned>(path: &str, bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).map_err(|e| Refusal::invalid(LOAD, format!("{path}: {e}")))
}

/// A list keyed by id, refusing an id that appears twice instead of keeping only one of them.
fn keyed<K: Ord + Copy + std::fmt::Debug, V: Clone>(path: &str, items: Vec<V>, id: impl Fn(&V) -> K) -> Result<SharedMap<K, V>> {
    let mut map = SharedMap::new();
    for item in items {
        let key = id(&item);
        if map.insert(key, item).is_some() {
            return Err(Refusal::invalid(LOAD, format!("{path} lists {key:?} twice")));
        }
    }
    Ok(map)
}

/// Read one document and check that it is filed under its own name.
pub(crate) fn decode(path: &str, bytes: &[u8]) -> Result<Contents> {
    let Some((dir, name)) = path.split_once('/') else {
        let design: DesignFile = parse(path, bytes)?;
        if design.format != DESIGN_FORMAT {
            return Err(Refusal::unsupported(LOAD, format!("design.json is in format {:?}; this build reads {DESIGN_FORMAT:?}", design.format)));
        }
        return Ok(Contents::Design(design));
    };
    let id = name.get(1..name.len().saturating_sub(5)).and_then(|digits| digits.parse::<u64>().ok());
    if dir == "libraries" {
        let file: LibraryFile<Library, Cell> = parse(path, bytes)?;
        if Some(file.library.id.0) != id {
            return Err(Refusal::invalid(LOAD, format!("{path} holds library {:?}", file.library.id)));
        }
        if let Some(cell) = file.cells.iter().find(|c| c.library != file.library.id) {
            return Err(Refusal::invalid(LOAD, format!("{path} holds cell {:?} of another library", cell.name)));
        }
        return Ok(Contents::Library(file));
    }
    let file: ViewFile<Vec<Shape>, Vec<Instance>, Vec<Net>, Vec<Port>, AbstractInfo> = parse(path, bytes)?;
    if Some(file.id.0) != id || folder(file.kind) != dir {
        return Err(Refusal::invalid(LOAD, format!("{path} holds {:?} view {:?}", file.kind, file.id)));
    }
    Ok(Contents::View(CellView {
        id: file.id,
        cell: file.cell,
        kind: file.kind,
        shapes: keyed(path, file.shapes, |s| s.id)?,
        instances: keyed(path, file.instances, |i| i.id)?,
        nets: keyed(path, file.nets, |n| n.id)?,
        ports: keyed(path, file.ports, |p| p.id)?,
        abstract_info: file.abstract_info,
    }))
}

/// The database that the documents in a project folder describe, checked as thoroughly as any database put
/// together from parts. The first document that could not be read, in the order of their paths, is reported.
pub(crate) fn assemble(mut documents: BTreeMap<String, Result<Contents>>) -> Result<Database> {
    let missing = || Refusal::invalid(LOAD, "design.json is missing");
    let Contents::Design(design) = documents.remove(DESIGN_FILE).ok_or_else(missing)?? else { return Err(missing()) };
    let mut parts = DatabaseParts { next_id: design.next_id, revision: design.revision, libraries: Vec::new(), cells: Vec::new(), views: Vec::new() };
    for contents in documents.into_values() {
        match contents? {
            Contents::Design(_) => {}
            Contents::Library(file) => {
                parts.libraries.push(file.library);
                parts.cells.extend(file.cells);
            }
            Contents::View(view) => parts.views.push(view),
        }
    }
    Database::from_parts(parts).map_err(|e| match e {
        Refusal::Invalid { reason, .. } => Refusal::invalid(LOAD, format!("the saved design is inconsistent: {reason}")),
        other => other,
    })
}
