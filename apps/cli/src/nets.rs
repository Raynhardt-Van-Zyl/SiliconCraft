//! Listing the nets of a layout cell, with the shorts, opens and loose ends found in it.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Display;
use std::ops::Range;
use std::path::Path;

use serde_json::{Value, json};
use siliconcraft_engine::{
    Connectivity, DanglingCut, ExtractedNet, Instance, LayerId, NameCoverage, NetStatus, Open, PlacedLabel, PlacedShape, Result, Session, Short,
    UnattachedLabel, UnattachedReason, UncoveredPin, ViewId, is_ground, net_key,
};
use siliconcraft_geometry::Rect;

/// The most entries of one kind that the text report lists.
pub(crate) const LISTED: usize = 20;
/// How many entries the text report gives from each end of a longer chain of shapes or instance path.
const ENDS: usize = 5;
/// The most characters of a name that the text report shows.
const NAME_LENGTH: usize = 200;
/// The JSON report stops listing after this many bytes. The entry that reaches the limit is complete.
pub(crate) const JSON_LISTS: usize = 64 << 20;

const SCOPE: &str = "This is the connectivity of the drawn conductors and the cuts between them. It is not LVS. \
                     Diffusion stays connected under a gate, so a chain of shapes through a transistor counts as a short.";
const UNCOVERED_PINS: &str = "Pins off their conductor. A pin shape is not read as conductor, so if the process makes metal from it, draw it \
                              on the conductor's layer as well";
/// Added if a name of the cell is written in several ways.
const ONE_NAME: &str = "Names that differ only in the case of the letters A to Z are one name, and so are 0 and gnd, the ground.";
const HIGHER_CELLS: &str = "A cell that places this one could still connect the pieces of an open, or complete the via of a cut.";

/// A report of the nets of a cell, and whether the names could be checked and nothing was found.
pub(crate) fn list(dir: &Path, library: &str, cell: &str, pdk: &Path, json: bool) -> Result<(String, bool)> {
    let session = Session::open_with_pdk(dir, pdk)?;
    let view = session.find_layout(library, cell)?;
    let found = session.extract_nets(view)?;
    let technology = session.technology()?;
    let layers = technology.layers.iter().map(|layer| (layer.id, layer.name.as_str())).collect();
    let checks_pins = technology.layers.iter().any(|layer| layer.conductor.is_some());
    let opens = found.opens()?;
    let pieces = pieces(&found, &opens);
    let without_conductor = layers_without_conductor(&session, found.unattached_labels().iter())?;
    let names = Names { session: &session, view, layers, library, cell };
    let report = Report { found: &found, names, checks_pins, without_conductor, opens: &opens, pieces };
    let output = if json { report.json(JSON_LISTS)? } else { report.text()? };
    Ok((output, found.status() == NetStatus::NothingFound))
}

/// What the objects of one cell are called in a report.
pub(crate) struct Names<'a> {
    pub(crate) session: &'a Session,
    /// The layout that the paths start in.
    pub(crate) view: ViewId,
    pub(crate) layers: BTreeMap<LayerId, &'a str>,
    pub(crate) library: &'a str,
    pub(crate) cell: &'a str,
}

impl Names<'_> {
    /// The instances on the way down, with the column and row of an array element, then the shape. The
    /// middle of a long path is counted, because small designs can nest cells thousands of levels deep.
    pub(crate) fn name(&self, placed: &PlacedShape) -> Result<String> {
        let instances = self.session.instances_on_path(self.view, &placed.path)?;
        let hidden = middle(instances.len());
        let mut name = String::new();
        for (index, (instance, step)) in instances.iter().zip(&placed.path).enumerate() {
            if hidden.contains(&index) {
                if index == hidden.start {
                    name += &format!("({} more)/", hidden.len());
                }
                continue;
            }
            name += &plain(&instance.name);
            if instance.array.is_some() {
                name += &format!("[{},{}]", step.column, step.row);
            }
            name.push('/');
        }
        name += &format!("shape {}", placed.shape.0);
        if let Some(instance) = instances.last() {
            let (library, cell) = self.master(instance)?;
            name += &format!(" of cell {}", quoted(cell));
            if library != self.library {
                name += &format!(" in library {}", quoted(library));
            }
        }
        Ok(format!("{name} on {}", self.layer(placed.layer)))
    }

    /// The names of the library and the cell that an instance places. Cell names are unique only in
    /// their own library.
    fn master(&self, instance: &Instance) -> Result<(&str, &str)> {
        let database = self.session.database()?;
        let cell = database.cell(instance.master)?;
        Ok((&database.library(cell.library)?.name, &cell.name))
    }

    pub(crate) fn layer(&self, layer: LayerId) -> String {
        self.layers.get(&layer).map_or_else(|| format!("layer {}", layer.0), |name| plain(name))
    }

    pub(crate) fn name_json(&self, placed: &PlacedShape) -> Result<Value> {
        let instances = self.session.instances_on_path(self.view, &placed.path)?;
        let (library, cell) = instances.last().map_or(Ok((self.library, self.cell)), |instance| self.master(instance))?;
        let steps = instances.iter().zip(&placed.path).map(|(instance, step)| match instance.array {
            Some(_) => json!({ "instance": instance.name, "column": step.column, "row": step.row }),
            None => json!({ "instance": instance.name }),
        });
        Ok(json!({
            "path": steps.collect::<Vec<_>>(),
            "library": library,
            "cell": cell,
            "id": placed.shape.0,
            "layer": placed.layer.0,
            "layer_name": self.layers.get(&placed.layer),
        }))
    }
}

struct Report<'a> {
    found: &'a Connectivity,
    names: Names<'a>,
    /// Whether the technology has a layer with pins that lie on another one.
    checks_pins: bool,
    /// The pin and label layers whose labels name nothing because the technology gives them no conductor.
    without_conductor: Vec<LayerId>,
    opens: &'a [Open],
    pieces: BTreeMap<String, BTreeMap<usize, Piece<'a>>>,
}

/// One net of an open.
#[derive(Default)]
struct Piece<'a> {
    /// The name as the labels of the net write it, each way once and sorted.
    names: Vec<&'a str>,
    /// Where the first of these labels is.
    at: Option<[i64; 2]>,
}

/// The nets of every open, by the [`net_key`] of its name. A net can be in very many opens, so its labels are read once
/// for all of them.
fn pieces<'a>(found: &'a Connectivity, opens: &[Open]) -> BTreeMap<String, BTreeMap<usize, Piece<'a>>> {
    let mut pieces: BTreeMap<_, BTreeMap<_, Piece<'_>>> = opens.iter().map(|open| (net_key(&open.name), BTreeMap::new())).collect();
    let nets: BTreeSet<usize> = opens.iter().flat_map(|open| open.nets.iter().copied()).collect();
    for (number, net) in nets.into_iter().filter_map(|number| Some((number, found.nets().get(number)?))) {
        for name in &net.names {
            if let Some(on) = pieces.get_mut(&net_key(name)) {
                on.entry(number).or_default().names.push(name);
            }
        }
        for label in net.naming_labels() {
            if let Some(piece) = pieces.get_mut(&net_key(&label.text)).and_then(|on| on.get_mut(&number)) {
                piece.at.get_or_insert([label.at.x, label.at.y]);
            }
        }
    }
    pieces
}

impl Report<'_> {
    fn text(&self) -> Result<String> {
        let (found, opens) = (self.found, self.opens);
        let shorts = found.shorts()?;
        let (labels, cuts, lines_without_area) = (found.unattached_labels(), found.dangling_cuts(), found.without_area());
        let pins = found.uncovered_pins();
        let loose = labels.len() + cuts.len() + lines_without_area.len() + pins.len();
        let named: Vec<_> = named_nets(found).collect();
        let provenance = found.provenance();
        let NameCoverage { names, repeated } = found.coverage();
        let mut lines = vec![
            format!("Nets of cell {:?} in library {:?} at revision {}", self.names.cell, self.names.library, provenance.revision.0),
            match found.status() {
                NetStatus::Found => format!("Found {} short(s), {} open(s) and {loose} loose end(s)", shorts.len(), opens.len()),
                NetStatus::NotChecked => {
                    "Not checked: the labels of this cell name a net in fewer than two places, so no short or open could have shown".to_owned()
                }
                // Only what the names could show counts as looked for.
                NetStatus::NothingFound => {
                    let absent = match (names, repeated) {
                        (0 | 1, _) => "open in",
                        (_, 0) => "short between",
                        _ => "short or open between",
                    };
                    format!("Found no {absent} the names of this cell, and no loose ends")
                }
            },
        ];
        lines.push(match names {
            0 | 1 => format!("Shorts not checked: they show between two names, and the labels of this cell give {names}"),
            _ => format!("Shorts checked between {names} names"),
        });
        lines.push(match repeated {
            0 => "Opens not checked: they show for a name with labels on conductors in two places, and this cell has none".to_owned(),
            _ => format!("Opens checked for {repeated} name(s) with labels in more than one place"),
        });
        lines.push(format!("{} net(s), {} with a name", found.nets().len(), named.len()));

        section(&mut lines, "Named nets", &named, |&(number, net)| {
            Ok(format!("net {number} {}: {} shape(s)", self.names_text(number, &net.names), net.shapes.len()))
        })?;
        section(&mut lines, "Shorts", &shorts, |short| self.short_text(short))?;
        section(&mut lines, "Opens", opens, |open| Ok(self.open_text(open)))?;
        section(&mut lines, "Labels on no net", labels, |label| self.label_text(label))?;
        section(&mut lines, "Cuts that leave a conductor apart or cover none", cuts, |cut| self.cut_text(cut))?;
        section(&mut lines, "Shapes without area, which connect nothing", lines_without_area, |shape| self.shape_text(shape))?;
        section(&mut lines, UNCOVERED_PINS, pins, |pin| self.pin_text(pin))?;

        if found.nets().iter().flat_map(|net| &net.names).collect::<BTreeSet<_>>().len() > names {
            lines.push(ONE_NAME.to_owned());
        }
        if !self.without_conductor.is_empty() {
            lines.push(no_conductor_text(self.without_conductor.iter().map(|&layer| self.names.layer(layer))));
        }
        if !opens.is_empty() || !cuts.is_empty() {
            lines.push(HIGHER_CELLS.to_owned());
        }
        let inside = labels_in_placed_cells(found);
        if inside > 0 {
            lines.push(format!("{inside} label(s) inside placed cells name no net here. Run nets on those cells to check them"));
        }
        if named.len() < found.nets().len() {
            lines.push(format!("{} net(s) without a name are not listed. Use --json to list them", found.nets().len() - named.len()));
        }
        lines.push(SCOPE.to_owned());
        lines.push(format!("Technology {} {} (SHA-256 {})", provenance.pdk.name, provenance.pdk.version, provenance.pdk.sha256));
        lines.push(format!("Tool {} {}", provenance.tool, provenance.tool_version));
        Ok(lines.join("\n"))
    }

    fn short_text(&self, short: &Short) -> Result<String> {
        let Short { net, names, between: [from, to], path } = short;
        let names = self.names_text(*net, names);
        let mut lines = vec![format!("net {net} has the names {names}. {} shape(s) from {} to {}:", path.len(), quoted(from), quoted(to))];
        let hidden = middle(path.len());
        for (index, shape) in path.iter().enumerate() {
            if !hidden.contains(&index) {
                lines.push(format!("    {}", self.shape_text(shape)?));
            } else if index == hidden.start {
                lines.push(format!("    and {} more in between. Use --json to list them", hidden.len()));
            }
        }
        Ok(lines.join("\n"))
    }

    /// The names of a net. One that only labels on other layers than their conductor give has these layers beside it.
    fn names_text(&self, net: usize, names: &[String]) -> String {
        let linked = self.found.nets().get(net).map(ExtractedNet::linked_names).unwrap_or_default();
        listing(names.iter().map(|name| match linked.get(name.as_str()) {
            Some(layers) => format!("{} (from {})", quoted(name), listing(layers.iter().map(|&layer| self.names.layer(layer)))),
            None => quoted(name),
        }))
    }

    /// The nets with one name and where they have it. If the labels write it in several ways, each net has its own.
    fn open_text(&self, open: &Open) -> String {
        let written: BTreeSet<&str> = self.pieces_of(open).flat_map(|(_, piece)| &piece.names).copied().collect();
        let is_one = written.len() < 2;
        let quoted_all = |names: &mut dyn ExactSizeIterator<Item = &&str>| listing(names.map(|name| quoted(name)));
        let pieces = self.pieces_of(open).map(|(net, Piece { names, at })| {
            let at = at.map(|[x, y]| format!(" at ({x}, {y}) nm")).unwrap_or_default();
            let names = if is_one { String::new() } else { format!(" ({})", quoted_all(&mut names.iter())) };
            format!("net {net}{at}{names}")
        });
        let what = if is_one {
            quoted(&open.name)
        } else {
            let ground = if is_ground(&open.name) { " the ground," } else { "" };
            format!("{} are names of one net,{ground} which", quoted_all(&mut written.iter()))
        };
        format!("{what} is in {} pieces: {}", open.islands(), listing(pieces))
    }

    /// The nets of an open in ascending order.
    fn pieces_of(&self, open: &Open) -> impl ExactSizeIterator<Item = (&usize, &Piece<'_>)> {
        self.pieces.get(&net_key(&open.name)).map(BTreeMap::iter).unwrap_or_default()
    }

    fn label_text(&self, UnattachedLabel { label, reason }: &UnattachedLabel) -> Result<String> {
        let reason = match reason {
            UnattachedReason::LayerNotConducting => "its layer does not conduct".to_owned(),
            UnattachedReason::NoConductor if label.is_linked() => format!("no conductor of {} is there", self.names.layer(label.target)),
            UnattachedReason::NoConductor => "no conductor of its layer is there".to_owned(),
            UnattachedReason::BetweenNets([first, second]) => format!("nets {first} and {second} meet there without connecting"),
        };
        Ok(format!("{} at ({}, {}) nm, {}: {reason}", quoted(&label.text), label.at.x, label.at.y, self.names.name(&label.placed)?))
    }

    fn cut_text(&self, DanglingCut { cut, lands_on, joins }: &DanglingCut) -> Result<String> {
        let names = |layers: &[LayerId]| listing(layers.iter().map(|&layer| self.names.layer(layer)));
        let apart: Vec<_> = lands_on.iter().copied().filter(|layer| !joins.contains(layer)).collect();
        let what = match (&lands_on[..], &joins[..]) {
            ([], _) => "covers no conductor".to_owned(),
            (_, []) => format!("covers {} and joins nothing", names(lands_on)),
            _ => format!("joins {} and leaves {} apart", names(joins), names(&apart)),
        };
        Ok(format!("{}: {what}", self.shape_text(cut)?))
    }

    /// The bounds come with the pin, because it is not among the conductors.
    fn pin_text(&self, UncoveredPin { pin, conductor, bounds: Rect { min, max }, gap }: &UncoveredPin) -> Result<String> {
        let (name, conductor) = (self.names.name(pin)?, self.names.layer(*conductor));
        Ok(format!("{name}, ({}, {}) to ({}, {}) nm: {conductor} is missing, first at ({}, {}) nm", min.x, min.y, max.x, max.y, gap.x, gap.y))
    }

    /// The name of a placed shape with its bounds, unless it has no area.
    fn shape_text(&self, shape: &PlacedShape) -> Result<String> {
        let name = self.names.name(shape)?;
        Ok(match self.bounds(shape)? {
            Some([[left, bottom], [right, top]]) => format!("{name}, ({left}, {bottom}) to ({right}, {top}) nm"),
            None => name,
        })
    }

    /// The box around a conductor or cut, in the coordinates of the listed cell.
    fn bounds(&self, shape: &PlacedShape) -> Result<Option<[[i64; 2]; 2]>> {
        let Some((first, rest)) = self.found.rectangles_of(shape)?.split_first() else {
            return Ok(None);
        };
        let bounds = rest.iter().try_fold(*first, |bounds, piece| bounds.union(piece))?;
        Ok(Some([[bounds.min.x, bounds.min.y], [bounds.max.x, bounds.max.y]]))
    }

    /// The lists stop once they hold `limit` bytes together. They are filled in order of interest, so
    /// nets without a name are the first to be left out.
    fn json(&self, limit: usize) -> Result<String> {
        let (found, opens) = (self.found, self.opens);
        let shorts = found.shorts()?;
        let (labels, cuts, without_area) = (found.unattached_labels(), found.dangling_cuts(), found.without_area());
        let mut lists = Lists { room: limit, left_out: BTreeMap::new() };
        let net = |lists: &mut Lists, (number, net): (usize, &ExtractedNet)| self.net_json(lists, number, net);
        let named = named_nets(found);
        let unnamed = found.nets().iter().enumerate().filter(|(_, net)| net.names.is_empty());
        let mut arrays = vec![
            ("named_nets", lists.array("named_nets", named, net)?),
            ("opens", lists.array("opens", opens, |_, open| Ok(self.open_json(open)))?),
            ("shorts", lists.array("shorts", &shorts, |lists, short| self.short_json(lists, short))?),
            ("labels_on_no_net", lists.array("labels_on_no_net", labels, |_, label| self.label_json(label))?),
            ("dangling_cuts", lists.array("dangling_cuts", cuts, |_, cut| self.cut_json(cut))?),
            ("shapes_without_area", lists.array("shapes_without_area", without_area, |_, shape| Ok(self.shape_json(shape)?.to_string()))?),
        ];
        if self.checks_pins {
            arrays.push(("uncovered_pins", lists.array("uncovered_pins", found.uncovered_pins(), |_, pin| self.pin_json(pin))?));
        }
        arrays.push(("unnamed_nets", lists.array("unnamed_nets", unnamed, net)?));
        let (NameCoverage { names, repeated }, provenance) = (found.coverage(), found.provenance());
        let named = named_nets(found).count();
        let mut members = json!({
            "library": self.names.library,
            "cell": self.names.cell,
            "status": match found.status() {
                NetStatus::Found => "found",
                NetStatus::NotChecked => "not_checked",
                NetStatus::NothingFound => "nothing_found",
            },
            "coverage": { "names": names, "names_in_several_places": repeated },
            "counts": {
                "nets": found.nets().len(),
                "shorts": shorts.len(),
                "opens": opens.len(),
                "labels_on_no_net": labels.len(),
                "dangling_cuts": cuts.len(),
                "shapes_without_area": without_area.len(),
                "named_nets": named,
                "unnamed_nets": found.nets().len() - named,
                "labels_in_placed_cells": labels_in_placed_cells(found),
            },
            "left_out": lists.left_out,
            "scope": [SCOPE, HIGHER_CELLS],
            "revision": provenance.revision.0,
            "technology": provenance.pdk,
            "tool": { "name": provenance.tool, "version": provenance.tool_version },
        });
        if self.checks_pins {
            members["counts"]["uncovered_pins"] = json!(found.uncovered_pins().len());
        }
        if !self.without_conductor.is_empty() {
            members["layers_without_conductor"] = layers_json(&self.names.layers, self.without_conductor.iter());
        }
        Ok(object(&members, &arrays))
    }

    fn net_json(&self, lists: &mut Lists, number: usize, net: &ExtractedNet) -> Result<String> {
        let first = net.shapes.first().map(|shape| self.shape_json(shape)).transpose()?;
        let members = json!({ "net": number, "names": net.names, "shape_count": net.shapes.len(), "first_shape": first });
        let linked = linked_names_json(lists, &self.names.layers, net)?;
        Ok(object(&members, &linked.map(|names| ("names_from_other_layers", names)).into_iter().collect::<Vec<_>>()))
    }

    fn short_json(&self, lists: &mut Lists, short: &Short) -> Result<String> {
        let chain = lists.array("chain_shapes", &short.path, |_, shape| Ok(self.shape_json(shape)?.to_string()))?;
        let members = json!({ "net": short.net, "names": short.names, "between": short.between, "chain_length": short.path.len() });
        Ok(object(&members, &[("chain", chain)]))
    }

    fn open_json(&self, open: &Open) -> String {
        let pieces = self.pieces_of(open).map(|(net, Piece { names, at })| json!({ "net": net, "label_at_nm": at, "names": names }));
        json!({ "name": open.name, "pieces": pieces.collect::<Vec<_>>() }).to_string()
    }

    fn label_json(&self, UnattachedLabel { label, reason }: &UnattachedLabel) -> Result<String> {
        let mut entry = self.names.name_json(&label.placed)?;
        entry["text"] = json!(*label.text);
        entry["at_nm"] = json!([label.at.x, label.at.y]);
        entry["reason"] = json!(match reason {
            UnattachedReason::LayerNotConducting => "layer_not_conducting",
            UnattachedReason::NoConductor => "no_conductor",
            UnattachedReason::BetweenNets(_) => "between_nets",
        });
        if let UnattachedReason::BetweenNets(nets) = reason {
            entry["nets"] = json!(nets);
        }
        if label.is_linked() {
            self.add_conductor(&mut entry, label.target);
        }
        Ok(entry.to_string())
    }

    fn pin_json(&self, UncoveredPin { pin, conductor, bounds: Rect { min, max }, gap }: &UncoveredPin) -> Result<String> {
        let mut entry = self.names.name_json(pin)?;
        entry["bounds_nm"] = json!([[min.x, min.y], [max.x, max.y]]);
        self.add_conductor(&mut entry, *conductor);
        entry["first_gap_nm"] = json!([gap.x, gap.y]);
        Ok(entry.to_string())
    }

    /// The layer that the layer of a label or pin belongs to.
    fn add_conductor(&self, entry: &mut Value, conductor: LayerId) {
        entry["conductor"] = json!(conductor.0);
        entry["conductor_name"] = json!(self.names.layers.get(&conductor));
    }

    fn cut_json(&self, DanglingCut { cut, lands_on, joins }: &DanglingCut) -> Result<String> {
        let mut entry = self.shape_json(cut)?;
        let ids = |layers: &[LayerId]| layers.iter().map(|layer| layer.0).collect::<Vec<_>>();
        entry["covers_layers"] = json!(ids(lands_on));
        entry["joins_layers"] = json!(ids(joins));
        Ok(entry.to_string())
    }

    /// The members that `shapes` gives, for a shape that may be inside a placed cell. Bounds are null
    /// for a shape without area.
    fn shape_json(&self, shape: &PlacedShape) -> Result<Value> {
        let mut entry = self.names.name_json(shape)?;
        entry["bounds_nm"] = json!(self.bounds(shape)?);
        Ok(entry)
    }
}

fn named_nets(found: &Connectivity) -> impl Iterator<Item = (usize, &ExtractedNet)> {
    found.nets().iter().enumerate().filter(|(_, net)| !net.names.is_empty())
}

/// The labels under the cell that are not its own. Attached or not, they name no net of this cell.
pub(crate) fn labels_in_placed_cells(found: &Connectivity) -> usize {
    let attached = found.nets().iter().map(|net| net.labels.len() - net.naming_labels().count()).sum::<usize>();
    attached + found.unattached_labels().iter().filter(|label| !label.label.placed.path.is_empty()).count()
}

/// The pin and label layers of these labels, by ID, for the labels that name nothing because the technology doesn't
/// say which conductor their layer belongs to. A label on any other layer that does not conduct was not meant to
/// name a net.
pub(crate) fn layers_without_conductor<'a>(session: &Session, labels: impl Iterator<Item = &'a UnattachedLabel>) -> Result<Vec<LayerId>> {
    let unread = labels.filter(|label| label.reason == UnattachedReason::LayerNotConducting);
    let layers: BTreeSet<LayerId> = unread.map(|UnattachedLabel { label: PlacedLabel { placed, .. }, .. }| placed.layer).collect();
    let annotates = session.technology()?.layers.iter().filter(|layer| layer.purpose.annotates()).map(|layer| layer.id);
    let annotates: BTreeSet<LayerId> = annotates.collect();
    Ok(layers.intersection(&annotates).copied().collect())
}

/// What a reader can do about labels on these layers.
pub(crate) fn no_conductor_text(layers: impl ExactSizeIterator<Item = String>) -> String {
    format!(
        "Labels on {} name nothing, because the PDK gives no conductor for these layers. If one belongs to a single conductor, set conductor for it \
         in layers.toml",
        listing(layers)
    )
}

/// The names that only labels on other layers than their conductor give the net, each with these layers. A plate under
/// a large text layer can have very many, so they are written one by one like every other list.
fn linked_names_json(lists: &mut Lists, layers: &BTreeMap<LayerId, &str>, net: &ExtractedNet) -> Result<Option<String>> {
    let linked = net.linked_names();
    if linked.is_empty() {
        return Ok(None);
    }
    let name =
        |_: &mut Lists, (name, on): (&str, BTreeSet<LayerId>)| Ok(json!({ "name": name, "layers": layers_json(layers, on.iter()) }).to_string());
    lists.array("names_from_other_layers", linked, name).map(Some)
}

pub(crate) fn layers_json<'a>(names: &BTreeMap<LayerId, &str>, layers: impl Iterator<Item = &'a LayerId>) -> Value {
    layers.map(|layer| json!({ "layer": layer.0, "layer_name": names.get(layer) })).collect()
}

/// Add a titled list of at most [`LISTED`] entries, and say how many more there are.
pub(crate) fn section<T>(lines: &mut Vec<String>, title: &str, items: &[T], entry: impl Fn(&T) -> Result<String>) -> Result<()> {
    if items.is_empty() {
        return Ok(());
    }
    lines.push(title.to_owned());
    for item in items.iter().take(LISTED) {
        lines.push(format!("  {}", entry(item)?));
    }
    if items.len() > LISTED {
        lines.push(format!("  and {} more. Use --json to list them", items.len() - LISTED));
    }
    Ok(())
}

/// At most [`LISTED`] items on one line, and how many more there are.
pub(crate) fn listing(items: impl ExactSizeIterator<Item = impl Display>) -> String {
    let more = items.len().saturating_sub(LISTED);
    let shown = items.take(LISTED).map(|item| item.to_string()).collect::<Vec<_>>().join(", ");
    if more > 0 { format!("{shown} and {more} more") } else { shown }
}

/// The entries between the [`ENDS`] of a sequence. Nothing is left out for the sake of one entry.
fn middle(length: usize) -> Range<usize> {
    if length > 2 * ENDS + 1 { ENDS..length - ENDS } else { 0..0 }
}

/// A name in quotes, with control characters escaped. A long one is cut, because a label can hold
/// any amount of text.
pub(crate) fn quoted(name: &str) -> String {
    match name.char_indices().nth(NAME_LENGTH) {
        Some((end, _)) => format!("{:?}...", &name[..end]),
        None => format!("{name:?}"),
    }
}

/// A name without quotes if it cannot be mistaken for anything else in the name of a placed shape.
pub(crate) fn plain(name: &str) -> String {
    let simple = |c: char| c.is_ascii_alphanumeric() || "_-.$".contains(c);
    if name.len() <= NAME_LENGTH && name.chars().all(simple) { name.to_owned() } else { quoted(name) }
}

/// The arrays of a JSON report, as text. Each entry is dropped once it is written, so memory stays
/// near the limit.
pub(crate) struct Lists {
    /// The bytes that may still be listed.
    pub(crate) room: usize,
    /// How many entries of each kind came after the limit.
    pub(crate) left_out: BTreeMap<&'static str, usize>,
}

impl Lists {
    /// An array of rendered entries. An entry may hold an array of its own.
    pub(crate) fn array<T>(
        &mut self,
        kind: &'static str,
        items: impl IntoIterator<Item = T>,
        entry: impl Fn(&mut Self, T) -> Result<String>,
    ) -> Result<String> {
        let mut text = String::from("[");
        for item in items {
            if self.room == 0 {
                *self.left_out.entry(kind).or_default() += 1;
                continue;
            }
            let before = self.room;
            let rendered = entry(self, item)?;
            self.room = before.saturating_sub(rendered.len());
            if text.len() > 1 {
                text.push(',');
            }
            text += &rendered;
        }
        text.push(']');
        Ok(text)
    }
}

/// A JSON object with these members, followed by arrays that are JSON text already.
pub(crate) fn object(members: &Value, arrays: &[(&str, String)]) -> String {
    let mut text = members.to_string();
    // The arrays go in front of the closing brace.
    text.pop();
    for (name, array) in arrays {
        text += &format!(",{}:{array}", json!(name));
    }
    text.push('}');
    text
}

#[cfg(test)]
mod tests {
    use siliconcraft_engine::ShapeId;
    use siliconcraft_geometry::Point;

    use super::*;

    #[test]
    fn json_lists_stop_at_the_limit_and_count_what_is_missing() -> Result<()> {
        let mut lists = Lists { room: 20, left_out: BTreeMap::new() };
        let number = |_: &mut Lists, number: u32| Ok(number.to_string());
        // Two of the outer entries hold ten bytes and more each. The third finds no room.
        let outer = lists.array("outer", [3, 9, 1], |lists, length| Ok(format!("{{\"n\":{}}}", lists.array("inner", 0..length, number)?)))?;
        assert_eq!(outer, "[{\"n\":[0,1,2]},{\"n\":[0,1,2,3,4,5,6]}]");
        assert_eq!(lists.array("late", 0..4, number)?, "[]");
        assert_eq!(lists.left_out, BTreeMap::from([("inner", 2), ("outer", 1), ("late", 4)]));
        Ok(())
    }

    /// The names of one net are a list of their own, so a net with very many cannot go past the limit.
    #[test]
    fn names_from_another_layer_stop_at_the_limit_too() -> Result<()> {
        let [metal, text] = [LayerId(11), LayerId(15)];
        let label = |number: usize, layer| {
            let placed = PlacedShape { path: vec![], shape: ShapeId(number as u64), layer };
            PlacedLabel { placed, at: Point { x: 0, y: 0 }, text: format!("n{number}").into(), target: metal }
        };
        let net = |layer| {
            let labels: Vec<_> = (0..9).map(|number| label(number, layer)).collect();
            ExtractedNet { names: labels.iter().map(|label| label.text.to_string()).collect(), labels, shapes: vec![] }
        };
        let layers = BTreeMap::from([(text, "text")]);
        let entry = |number: usize| json!({ "name": format!("n{number}"), "layers": [{ "layer": 15, "layer_name": "text" }] });
        for (room, listed) in [(1000, 9), (2 * entry(0).to_string().len(), 2), (1, 1), (0, 0)] {
            let mut lists = Lists { room, left_out: BTreeMap::new() };
            let names = linked_names_json(&mut lists, &layers, &net(text))?.unwrap_or_default();
            assert_eq!(serde_json::from_str::<Value>(&names).ok(), Some((0..listed).map(entry).collect()), "{room}");
            assert_eq!(lists.left_out.get("names_from_other_layers").copied().unwrap_or(0), 9 - listed);
        }
        let mut lists = Lists { room: 0, left_out: BTreeMap::new() };
        assert_eq!((linked_names_json(&mut lists, &layers, &net(metal))?, lists.left_out), (None, BTreeMap::new()));
        Ok(())
    }

    #[test]
    fn an_object_is_valid_json_with_its_arrays() {
        let text = object(&json!({ "a": "}" }), &[("b", "[1,2]".to_owned()), ("c\"", "[]".to_owned())]);
        assert_eq!(serde_json::from_str::<Value>(&text).ok(), Some(json!({ "a": "}", "b": [1, 2], "c\"": [] })));
    }
}
