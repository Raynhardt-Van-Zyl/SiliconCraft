//! The design as documents: one JSON file per library and per view (ADR 0002).
//!
//! Every list is in id order and every file is pretty-printed JSON ending in a newline, so the same
//! design always gives the same bytes (DB-009) and a change to one cell touches only its own files.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use siliconcraft_database::{
    AbstractInfo, Cell, CellId, CellView, Database, DatabaseParts, Instance, Library, Net, Port, Refusal, Result, Revision, Shape, ViewId, ViewKind,
};

use crate::folder::Documents;

/// The format tag of `design.json`. A new tag means a new schema version and a migration.
pub const DESIGN_FORMAT: &str = "siliconcraft-design/1";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DesignFile {
    format: String,
    next_id: u64,
    revision: Revision,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LibraryFile {
    library: Library,
    cells: Vec<Cell>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ViewFile {
    id: ViewId,
    cell: CellId,
    kind: ViewKind,
    shapes: Vec<Shape>,
    instances: Vec<Instance>,
    nets: Vec<Net>,
    ports: Vec<Port>,
    /// Left out of a view that has none, so a design without abstracts keeps the bytes it had before (ADR 0005).
    #[serde(default, rename = "abstract", skip_serializing_if = "Option::is_none")]
    abstract_info: Option<AbstractInfo>,
}

/// The folder a view kind is filed in: the DESIGN_SPEC.md §12.3 folders where one fits.
fn folder(kind: ViewKind) -> &'static str {
    match kind {
        ViewKind::Layout => "layouts",
        ViewKind::Schematic => "schematics",
        ViewKind::Symbol | ViewKind::Abstract | ViewKind::Behavioural | ViewKind::ExtractedNetlist => "views",
    }
}

fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(|e| Refusal::invalid("storage::save", e.to_string()))?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn decode<T: DeserializeOwned>(path: &str, bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).map_err(|e| Refusal::invalid("storage::load", format!("{path}: {e}")))
}

/// A list keyed by id, refusing an id that appears twice instead of keeping only one of them.
fn keyed<K: Ord + Copy + std::fmt::Debug, V>(path: &str, items: Vec<V>, id: impl Fn(&V) -> K) -> Result<BTreeMap<K, V>> {
    let mut map = BTreeMap::new();
    for item in items {
        let key = id(&item);
        if map.insert(key, item).is_some() {
            return Err(Refusal::invalid("storage::load", format!("{path} lists {key:?} twice")));
        }
    }
    Ok(map)
}

/// The database as documents.
pub(crate) fn to_documents(database: &Database) -> Result<Documents> {
    let parts = database.to_parts();
    let mut documents = Documents::new();
    documents.insert("design.json".into(), encode(&DesignFile { format: DESIGN_FORMAT.into(), next_id: parts.next_id, revision: parts.revision })?);
    let mut cells_by_library: BTreeMap<_, Vec<Cell>> = BTreeMap::new();
    for cell in parts.cells {
        cells_by_library.entry(cell.library).or_default().push(cell);
    }
    for library in parts.libraries {
        let cells = cells_by_library.remove(&library.id).unwrap_or_default();
        documents.insert(format!("libraries/L{}.json", library.id.0), encode(&LibraryFile { library, cells })?);
    }
    for view in parts.views {
        let path = format!("{}/V{}.json", folder(view.kind), view.id.0);
        let file = ViewFile {
            id: view.id,
            cell: view.cell,
            kind: view.kind,
            shapes: view.shapes.into_values().collect(),
            instances: view.instances.into_values().collect(),
            nets: view.nets.into_values().collect(),
            ports: view.ports.into_values().collect(),
            abstract_info: view.abstract_info,
        };
        documents.insert(path, encode(&file)?);
    }
    Ok(documents)
}

/// The database the documents describe, checked as thoroughly as any database put together from parts.
pub(crate) fn from_documents(documents: &Documents) -> Result<Database> {
    const WHAT: &str = "storage::load";
    let design = documents.get("design.json").ok_or_else(|| Refusal::invalid(WHAT, "design.json is missing"))?;
    let design: DesignFile = decode("design.json", design)?;
    if design.format != DESIGN_FORMAT {
        return Err(Refusal::unsupported(WHAT, format!("design.json is in format {:?}; this build reads {DESIGN_FORMAT:?}", design.format)));
    }
    let mut parts = DatabaseParts { next_id: design.next_id, revision: design.revision, libraries: Vec::new(), cells: Vec::new(), views: Vec::new() };
    for (path, bytes) in documents {
        let (dir, name) = path.split_once('/').unwrap_or(("", path));
        let id = name.get(1..name.len().saturating_sub(5)).and_then(|digits| digits.parse::<u64>().ok());
        match dir {
            "libraries" => {
                let file: LibraryFile = decode(path, bytes)?;
                if Some(file.library.id.0) != id {
                    return Err(Refusal::invalid(WHAT, format!("{path} holds library {:?}", file.library.id)));
                }
                if let Some(cell) = file.cells.iter().find(|c| c.library != file.library.id) {
                    return Err(Refusal::invalid(WHAT, format!("{path} holds cell {:?} of another library", cell.name)));
                }
                parts.libraries.push(file.library);
                parts.cells.extend(file.cells);
            }
            "layouts" | "schematics" | "views" => {
                let file: ViewFile = decode(path, bytes)?;
                if Some(file.id.0) != id || folder(file.kind) != dir {
                    return Err(Refusal::invalid(WHAT, format!("{path} holds {:?} view {:?}", file.kind, file.id)));
                }
                parts.views.push(CellView {
                    id: file.id,
                    cell: file.cell,
                    kind: file.kind,
                    shapes: keyed(path, file.shapes, |s| s.id)?,
                    instances: keyed(path, file.instances, |i| i.id)?,
                    nets: keyed(path, file.nets, |n| n.id)?,
                    ports: keyed(path, file.ports, |p| p.id)?,
                    abstract_info: file.abstract_info,
                });
            }
            _ => {}
        }
    }
    Database::from_parts(parts).map_err(|e| match e {
        Refusal::Invalid { reason, .. } => Refusal::invalid(WHAT, format!("the saved design is inconsistent: {reason}")),
        other => other,
    })
}
