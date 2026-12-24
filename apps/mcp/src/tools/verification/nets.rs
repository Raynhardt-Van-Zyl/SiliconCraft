//! The nets of a layout, and the shorts, opens and loose ends among them.
//!
//! What was found is taken apart without `..`, so that a new part of it cannot be left out of an answer unseen.

use std::collections::BTreeSet;

use serde_json::{Map, Value, json};
use siliconcraft_database::ViewId;
use siliconcraft_engine::{
    Connectivity, DanglingCut, ExtractedNet, LayerId, LooseEnds, NameCoverage, NetStatus, Open, PlacedLabel, PlacedShape, Refusal, Result, Session,
    Short, UnattachedLabel, UnattachedReason, UncoveredPin,
};
use siliconcraft_geometry::Rect;
use siliconcraft_pdk::LayerDef;

use super::super::args::Args;
use super::super::queries::list_by_position;
use super::super::reply::{Reply, point, put_list, put_text, rect, text};
use super::{Check, Project};

/// What a page can list.
pub(super) const LISTS: [&str; 2] = ["problems", "nets"];

const SCOPE: &str = "These are the connections of the drawn conductors and the cuts between them, not a comparison with a schematic. Diffusion \
                     stays connected under a gate, so a chain of shapes through a transistor counts as a short. A cell that places this one could \
                     still connect the pieces of an open, or complete the via of a cut.";

/// Added if the technology says which conductor a pin or label layer belongs to.
const LINKED_SCOPE: &str = "Shapes on the pin or label layer of a conductor are marks and join nothing. If the process makes metal from them, draw \
                            them on the conductor's layer as well. Names from labels on such a layer are wrong if the PDK gives it the wrong \
                            conductor. Shapes on a pin or label layer that neither conducts nor has a conductor are not checked.";
/// What a reader can do about labels on layers without a conductor.
const NO_CONDUCTOR: &str = "Labels on these pin and label layers name nothing, because the PDK gives no conductor for the layers. If one belongs \
                            to a single conductor, the person who maintains the PDK can set conductor for it in layers.toml. No tool changes the PDK.";

/// The most bytes of a list of names or places in an entry.
const PART: usize = 2 * 1024;

/// The nets of a view, for the pages after the first.
pub(super) struct Found {
    found: Connectivity,
    shorts: Vec<Short>,
    opens: Vec<Open>,
    /// Whether the technology has a pin or label layer that belongs to a conductor.
    links_layers: bool,
}

enum Problem<'a> {
    Short(&'a Short),
    Open(&'a Open),
    Label(&'a UnattachedLabel),
    Cut(&'a DanglingCut),
    WithoutArea(&'a PlacedShape),
    Pin(&'a UncoveredPin),
}

fn status_name(status: NetStatus) -> &'static str {
    match status {
        NetStatus::Found => "found",
        NetStatus::NotChecked => "not_checked",
        NetStatus::NothingFound => "nothing_found",
    }
}

pub(super) fn run(project: &mut Project, args: Args) -> Result<Reply> {
    let view = ViewId(args.id("view_id")?);
    let revision = project.session.database()?.revision()?;
    if !matches!(&project.checks.nets, Some(Found { found, .. }) if found.view() == view && found.provenance().revision == revision) {
        let found = project.session.extract_nets(view)?;
        let (shorts, opens) = (found.shorts()?, found.opens()?);
        let links_layers = project.session.technology()?.layers.iter().any(|layer| layer.conductor.is_some());
        let mut results = vec![("net_count", json!(found.nets().len())), ("short_count", json!(shorts.len())), ("open_count", json!(opens.len()))];
        if links_layers {
            results.push(("pin_off_conductor_count", json!(found.uncovered_pins().len())));
        }
        project.checks.finished(view, Check::Nets, revision, status_name(found.status()), results);
        project.checks.nets = Some(Found { found, shorts, opens, links_layers });
    }
    let Some(Found { found, shorts, opens, links_layers }) = &project.checks.nets else {
        return Err(Refusal::invalid("mcp::extract_nets", "the extraction left no result"));
    };

    let session = &project.session;
    let LooseEnds { unattached_labels: labels, dangling_cuts: cuts, without_area, uncovered_pins: pins } = found.loose_ends();
    let NameCoverage { names, repeated } = found.coverage();
    let named = |net: &(usize, &ExtractedNet)| !net.1.names.is_empty();
    let mut reply = project.answer()?;
    reply.set("view_id", json!(view.0));
    reply.set("status", json!(status_name(found.status())));
    reply.provenance(found.provenance());
    reply.set("names", json!(names));
    reply.set("names_in_several_places", json!(repeated));
    // Two names are needed to show a short, and one name in two places to show an open.
    reply.set("shorts_checked", json!(names > 1));
    reply.set("opens_checked", json!(repeated > 0));
    reply.set("net_count", json!(found.nets().len()));
    reply.set("named_net_count", json!(found.nets().iter().enumerate().filter(named).count()));
    reply.set("short_count", json!(shorts.len()));
    reply.set("open_count", json!(opens.len()));
    reply.set("label_on_no_net_count", json!(labels.len()));
    reply.set("dangling_cut_count", json!(cuts.len()));
    reply.set("shape_without_area_count", json!(without_area.len()));
    // Without a layer that says where its pins belong, none was checked.
    if *links_layers {
        reply.set("pin_off_conductor_count", json!(pins.len()));
    }
    reply.set("labels_in_placed_cells", json!(labels_in_placed_cells(found)));
    if let Some(layers) = layers_without_conductor(session, labels.iter())? {
        reply.set("layers_without_conductor", layers);
    }
    reply.set("scope", if *links_layers { json!(format!("{SCOPE} {LINKED_SCOPE}")) } else { json!(SCOPE) });
    if args.text_if_given("show")? == Some("nets") {
        let nets = || found.nets().iter().enumerate();
        let nets = nets().filter(named).chain(nets().filter(|net| !named(net)));
        list_by_position(&mut reply, args, "nets", nets, |&(number, net)| show_net(session, found, number, net))?;
    } else {
        let problems = shorts.iter().map(Problem::Short).chain(opens.iter().map(Problem::Open)).chain(labels.iter().map(Problem::Label));
        let problems = problems.chain(cuts.iter().map(Problem::Cut)).chain(without_area.iter().map(Problem::WithoutArea));
        let problems = problems.chain(pins.iter().map(Problem::Pin));
        list_by_position(&mut reply, args, "problems", problems, |problem| show_problem(session, found, problem))?;
    }
    Ok(reply)
}

/// The pin and label layers of these labels, for those that name nothing because the technology doesn't say which
/// conductor their layer belongs to, and what to declare. A label on any other layer that does not conduct was not
/// meant to name a net.
pub(super) fn layers_without_conductor<'a>(session: &Session, labels: impl Iterator<Item = &'a UnattachedLabel>) -> Result<Option<Value>> {
    let unread = labels.filter(|label| label.reason == UnattachedReason::LayerNotConducting);
    let unread: BTreeSet<LayerId> = unread.map(|label| label.label.placed.layer).collect();
    let layers = session.technology()?.layers.iter();
    let mut layers: Vec<&LayerDef> = layers.filter(|layer| layer.purpose.annotates() && unread.contains(&layer.id)).collect();
    if layers.is_empty() {
        return Ok(None);
    }
    layers.sort_by_key(|layer| layer.id);
    let mut entry = Map::new();
    put_list(&mut entry, "layers", PART / 2, layers.iter(), |layer| {
        let mut entry = Map::new();
        entry.insert("layer_id".into(), json!(layer.id.0));
        put_text(&mut entry, "name", &layer.name);
        Value::Object(entry)
    });
    entry.insert("meaning".into(), json!(NO_CONDUCTOR));
    Ok(Some(Value::Object(entry)))
}

fn show_net(session: &Session, found: &Connectivity, number: usize, net: &ExtractedNet) -> Value {
    // The labels are told by the names that they give, and the others are counted for the whole view.
    let ExtractedNet { names, labels: _, shapes } = net;
    let mut entry = Map::new();
    entry.insert("net".into(), json!(number));
    put_list(&mut entry, "names", PART, names.iter(), |name| text(name));
    put_linked_names(&mut entry, net);
    entry.insert("shape_count".into(), json!(shapes.len()));
    if let Some(shape) = shapes.first() {
        entry.insert("first_shape".into(), placed_shape(session, found, shape));
    }
    Value::Object(entry)
}

/// The names that only labels on other layers than the conductor's own give the net, each with these layers.
fn put_linked_names(entry: &mut Map<String, Value>, net: &ExtractedNet) {
    let linked = net.linked_names();
    if linked.is_empty() {
        return;
    }
    put_list(entry, "names_from_other_layers", PART, linked.iter(), |(name, layers)| {
        let mut entry = Map::new();
        put_text(&mut entry, "name", name);
        put_layers(&mut entry, "layer_ids", PART / 2, layers.iter());
        Value::Object(entry)
    });
}

fn put_layers<'a>(entry: &mut Map<String, Value>, key: &str, budget: usize, layers: impl ExactSizeIterator<Item = &'a LayerId>) {
    put_list(entry, key, budget, layers, |layer| json!(layer.0));
}

/// One of the nets with the name of an open: where its first label is, and the layers of its labels if none is on
/// the conductor's own. A net can be a piece of very many opens, so only its labels of this name are looked at.
fn show_piece(found: &Connectivity, name: &str, number: usize) -> Value {
    let labels = found.nets().get(number).map(|net| net.labels.as_slice()).unwrap_or_default();
    // The labels of placed cells give no name and come after the others. A small design can have a million of them.
    let naming = labels.partition_point(|label| label.placed.path.is_empty());
    let labels: Vec<&PlacedLabel> = labels.iter().take(naming).filter(|label| *label.text == *name).collect();
    let mut entry = Map::new();
    entry.insert("net".into(), json!(number));
    entry.insert("label_at_nm".into(), labels.first().map(|label| point(label.at)).unwrap_or_default());
    if labels.iter().all(|label| label.is_linked()) {
        let layers: BTreeSet<LayerId> = labels.iter().map(|label| label.placed.layer).collect();
        put_layers(&mut entry, "name_from_other_layer_ids", PART / 2, layers.iter());
    }
    Value::Object(entry)
}

fn show_problem(session: &Session, found: &Connectivity, problem: &Problem<'_>) -> Value {
    /// Room for the chain of shapes between two names.
    const CHAIN: usize = 10 * 1024;
    let mut entry = Map::new();
    let mut put_kind = |kind: &str| entry.insert("problem".into(), json!(kind));
    match problem {
        Problem::Short(Short { net, names, between, path }) => {
            put_kind("short");
            entry.insert("net".into(), json!(net));
            put_list(&mut entry, "names", PART, names.iter(), |name| text(name));
            if let Some(net) = found.nets().get(*net) {
                put_linked_names(&mut entry, net);
            }
            entry.insert("between".into(), between.iter().map(|name| text(name)).collect());
            put_list(&mut entry, "chain", CHAIN, path.iter(), |shape| placed_shape(session, found, shape));
        }
        Problem::Open(Open { name, nets }) => {
            put_kind("open");
            put_text(&mut entry, "name", name);
            put_list(&mut entry, "pieces", 2 * PART, nets.iter(), |&&net| show_piece(found, name, net));
        }
        Problem::Label(UnattachedLabel { label, reason }) => {
            let PlacedLabel { placed: shape, at, text, target } = label;
            put_kind("label_on_no_net");
            put_text(&mut entry, "text", text);
            entry.insert("at_nm".into(), point(*at));
            // The label is on the layer of a pin or label, and this is the layer that it names a conductor of.
            if label.is_linked() {
                entry.insert("conductor_layer_id".into(), json!(target.0));
            }
            let reason = match reason {
                UnattachedReason::LayerNotConducting => "layer_not_conducting",
                UnattachedReason::NoConductor => "no_conductor",
                UnattachedReason::BetweenNets(nets) => {
                    put_list(&mut entry, "nets", PART, nets.iter(), |net| json!(net));
                    "between_nets"
                }
            };
            entry.insert("reason".into(), json!(reason));
            entry.insert("shape".into(), placed(session, found, shape));
        }
        Problem::Cut(DanglingCut { cut, lands_on, joins }) => {
            put_kind("dangling_cut");
            put_layers(&mut entry, "covers_layer_ids", PART, lands_on.iter());
            put_layers(&mut entry, "joins_layer_ids", PART, joins.iter());
            entry.insert("shape".into(), placed_shape(session, found, cut));
        }
        Problem::WithoutArea(shape) => {
            put_kind("shape_without_area");
            entry.insert("shape".into(), placed(session, found, shape));
        }
        Problem::Pin(UncoveredPin { pin, conductor, bounds, gap }) => {
            put_kind("pin_off_conductor");
            entry.insert("conductor_layer_id".into(), json!(conductor.0));
            entry.insert("first_gap_nm".into(), point(*gap));
            // A pin is not among the conductors, so its box comes with it.
            let mut shape = placed(session, found, pin);
            shape["bounds"] = rect(bounds);
            entry.insert("shape".into(), shape);
        }
    }
    Value::Object(entry)
}

/// The labels under the view that are not its own. Attached or not, they name no net of it.
pub(super) fn labels_in_placed_cells(found: &Connectivity) -> usize {
    let attached = found.nets().iter().map(|net| net.labels.len() - net.naming_labels().count()).sum::<usize>();
    attached + found.unattached_labels().iter().filter(|label| !label.label.placed.path.is_empty()).count()
}

/// A shape with the box around it, in the coordinates of the view that was read.
pub(super) fn placed_shape(session: &Session, found: &Connectivity, shape: &PlacedShape) -> Value {
    let mut entry = placed(session, found, shape);
    if let Some(bounds) = bounds(found, shape) {
        entry["bounds"] = rect(&bounds);
    }
    entry
}

fn bounds(found: &Connectivity, shape: &PlacedShape) -> Option<Rect> {
    let (first, rest) = found.rectangles_of(shape).ok()?.split_first()?;
    rest.iter().try_fold(*first, |bounds, piece| bounds.union(piece)).ok()
}

/// A shape by its ID, and the instances on the way down to it if it is inside a placed cell.
fn placed(session: &Session, found: &Connectivity, shape: &PlacedShape) -> Value {
    let mut entry = Map::new();
    entry.insert("shape_id".into(), json!(shape.shape.0));
    entry.insert("layer_id".into(), json!(shape.layer.0));
    if !shape.path.is_empty() {
        // The design is at the revision that was read, so the path leads to the shape.
        let instances = session.instances_on_path(found.view(), &shape.path).unwrap_or_default();
        put_list(&mut entry, "inside", PART / 2, instances.iter().zip(&shape.path), |(instance, step)| {
            let mut entry = Map::new();
            entry.insert("instance_id".into(), json!(instance.id.0));
            put_text(&mut entry, "name", &instance.name);
            if instance.array.is_some() {
                entry.insert("column".into(), json!(step.column));
                entry.insert("row".into(), json!(step.row));
            }
            Value::Object(entry)
        });
    }
    Value::Object(entry)
}
