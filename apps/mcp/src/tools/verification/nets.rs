//! The nets of a layout, and the shorts, opens and loose ends among them.

use serde_json::{Map, Value, json};
use siliconcraft_database::ViewId;
use siliconcraft_engine::{
    Connectivity, DanglingCut, ExtractedNet, NameCoverage, NetStatus, Open, PlacedShape, Refusal, Result, Session, Short, UnattachedLabel,
    UnattachedReason,
};
use siliconcraft_geometry::Rect;

use super::super::args::Args;
use super::super::queries::list_by_position;
use super::super::reply::{Reply, point, put_list, put_text, rect, text};
use super::{Check, Project};

/// What a page can list.
pub(super) const LISTS: [&str; 2] = ["problems", "nets"];

const SCOPE: &str = "These are the connections of the drawn conductors and the cuts between them, not a comparison with a schematic. Diffusion \
                     stays connected under a gate, so a chain of shapes through a transistor counts as a short. A cell that places this one could \
                     still connect the pieces of an open, or complete the via of a cut.";

/// The most bytes of a list of names or places in an entry.
const PART: usize = 2 * 1024;

/// The nets of a view, for the pages after the first.
pub(super) struct Found {
    found: Connectivity,
    shorts: Vec<Short>,
    opens: Vec<Open>,
}

enum Problem<'a> {
    Short(&'a Short),
    Open(&'a Open),
    Label(&'a UnattachedLabel),
    Cut(&'a DanglingCut),
    WithoutArea(&'a PlacedShape),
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
        let results = vec![("net_count", json!(found.nets().len())), ("short_count", json!(shorts.len())), ("open_count", json!(opens.len()))];
        project.checks.finished(view, Check::Nets, revision, status_name(found.status()), results);
        project.checks.nets = Some(Found { found, shorts, opens });
    }
    let Some(Found { found, shorts, opens }) = &project.checks.nets else {
        return Err(Refusal::invalid("mcp::extract_nets", "the extraction left no result"));
    };

    let session = &project.session;
    let (labels, cuts, without_area) = (found.unattached_labels(), found.dangling_cuts(), found.without_area());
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
    reply.set("labels_in_placed_cells", json!(labels_in_placed_cells(found)));
    reply.set("scope", json!(SCOPE));
    if args.text_if_given("show")? == Some("nets") {
        let nets = || found.nets().iter().enumerate();
        let nets = nets().filter(named).chain(nets().filter(|net| !named(net)));
        list_by_position(&mut reply, args, "nets", nets, |&(number, net)| {
            let mut entry = Map::new();
            entry.insert("net".into(), json!(number));
            put_list(&mut entry, "names", PART, net.names.iter(), |name| text(name));
            entry.insert("shape_count".into(), json!(net.shapes.len()));
            if let Some(shape) = net.shapes.first() {
                entry.insert("first_shape".into(), placed_shape(session, found, shape));
            }
            Value::Object(entry)
        })?;
    } else {
        let problems = shorts.iter().map(Problem::Short).chain(opens.iter().map(Problem::Open)).chain(labels.iter().map(Problem::Label));
        let problems = problems.chain(cuts.iter().map(Problem::Cut)).chain(without_area.iter().map(Problem::WithoutArea));
        list_by_position(&mut reply, args, "problems", problems, |problem| show_problem(session, found, problem))?;
    }
    Ok(reply)
}

fn show_problem(session: &Session, found: &Connectivity, problem: &Problem<'_>) -> Value {
    /// Room for the chain of shapes between two names.
    const CHAIN: usize = 10 * 1024;
    let mut entry = Map::new();
    let mut put_kind = |kind: &str| entry.insert("problem".into(), json!(kind));
    match problem {
        Problem::Short(short) => {
            put_kind("short");
            entry.insert("net".into(), json!(short.net));
            put_list(&mut entry, "names", PART, short.names.iter(), |name| text(name));
            entry.insert("between".into(), short.between.iter().map(|name| text(name)).collect());
            put_list(&mut entry, "chain", CHAIN, short.path.iter(), |shape| placed_shape(session, found, shape));
        }
        Problem::Open(open) => {
            put_kind("open");
            put_text(&mut entry, "name", &open.name);
            put_list(&mut entry, "pieces", 2 * PART, open.nets.iter(), |&&net| {
                let label = found.nets().get(net).and_then(|net| net.naming_labels().find(|label| *label.text == *open.name));
                json!({"net": net, "label_at_nm": label.map(|label| point(label.at))})
            });
        }
        Problem::Label(UnattachedLabel { label, reason }) => {
            put_kind("label_on_no_net");
            put_text(&mut entry, "text", &label.text);
            entry.insert("at_nm".into(), point(label.at));
            let reason = match reason {
                UnattachedReason::LayerNotConducting => "layer_not_conducting",
                UnattachedReason::NoConductor => "no_conductor",
                UnattachedReason::BetweenNets(nets) => {
                    put_list(&mut entry, "nets", PART, nets.iter(), |net| json!(net));
                    "between_nets"
                }
            };
            entry.insert("reason".into(), json!(reason));
            entry.insert("shape".into(), placed(session, found, &label.placed));
        }
        Problem::Cut(DanglingCut { cut, lands_on, joins }) => {
            put_kind("dangling_cut");
            put_list(&mut entry, "covers_layer_ids", PART, lands_on.iter(), |layer| json!(layer.0));
            put_list(&mut entry, "joins_layer_ids", PART, joins.iter(), |layer| json!(layer.0));
            entry.insert("shape".into(), placed_shape(session, found, cut));
        }
        Problem::WithoutArea(shape) => {
            put_kind("shape_without_area");
            entry.insert("shape".into(), placed(session, found, shape));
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
