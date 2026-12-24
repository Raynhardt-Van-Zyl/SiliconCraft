//! The tools that draw schematics. Each edit is a tool of its own and also a step of `schematic.commit_edits`,
//! which makes several as one undoable step.
//!
//! The session has the rules: an edit connects what was asked for and nothing else, or it is refused. An agent
//! cannot see the drawing, so every answer says where the pins are and what is connected afterwards.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use siliconcraft_database::{CellId, Database, InstanceId, LibraryId, PortDirection, Revision, ViewId, ViewKind};
use siliconcraft_engine::{
    Anchor, Nets, PinRef, PinTouch, Placement, Refusal, Result, SchematicDraft, SchematicNet, SchematicObject, Session, Transform,
};

use super::args::{Args, READER, choice, flag, id, orientation, point, shape_ids, text, with};
use super::commands::{DIRECTIONS, named, step, steps_schema};
use super::reply::{MAX_REPLY_BYTES, Reply, text as text_value};
use super::schematics::{Sheet, show_item, show_port, show_symbol_pin};
use super::{Project, Run, Tool};
use crate::protocol::{Effect, object};

/// The longest name in a schematic.
const MAX_NAME: usize = 128;
/// Most edits in one step. Each traces the nets of the whole schematic, as it does alone.
const MAX_EDITS: usize = 200;
/// Most parameters in one edit, and most objects of a kind to remove.
const MAX_PARAMETERS: usize = 50;
const MAX_REMOVED: usize = 500;
/// The most names that the refusal of an unknown one lists.
const NAMES_LISTED: usize = 20;

pub(super) static TOOLS: [Tool; 12] = [
    Tool {
        name: "schematic.create",
        description: "Create an empty schematic for a cell, and the cell if the library does not have it. The name must be one that a netlist can \
                      have: ASCII letters, digits and underscores, and not that of a PDK device. `view_id` in the answer is what the other schematic \
                      tools take.",
        effect: Effect::Adds,
        arguments: || json!({"library_id": id(""), "cell_name": text(1, MAX_NAME, "")}),
        required: &["library_id", "cell_name"],
        run: Run::Edit(create),
    },
    Tool {
        name: "schematic.commit_edits",
        description: "Make several edits of one schematic as one undo step: all of them or none. This is the best way to draw a circuit. Each edit \
                      is an object with one key, the name of a tool that edits a schematic, such as schematic.draw_wire, and that tool's arguments \
                      without view_id and base_revision. They are made in order, each on the result of those before it, so a wire can start at a pin \
                      of a part that the same call places. A refusal says which edit it was.",
        effect: Effect::Changes,
        arguments: || {
            let edits = json!({"type": "array", "items": steps_schema(&TOOLS), "minItems": 1, "maxItems": MAX_EDITS});
            json!({"view_id": id("A schematic view"), "label": text(1, 200, "What the edits do, for the audit log"), "edits": edits})
        },
        required: &["view_id", "label", "edits"],
        run: Run::Edit(commit_edits),
    },
    Tool {
        name: "schematic.place_device",
        description: "Place a device from technology.list_devices, with plain numbers such as 1u and 130n as parameters. The answer has the place \
                      and the net of each pin. Leave some hundred units between parts. Needs a project that was opened with its PDK.",
        effect: Effect::Adds,
        arguments: || with(with(json!({"device": text(1, 255, "")}), new_part()), json!({"parameters": parameters()})),
        required: &["device", "name", "offset"],
        run: Run::Schematic(place_device),
    },
    Tool {
        name: "schematic.place_cell",
        description: "Place a cell that has a symbol: see schematic.generate_symbol. The answer has the place and the net of each pin.",
        effect: Effect::Adds,
        arguments: || with(json!({"master_cell_id": id("The cell to place")}), new_part()),
        required: &["master_cell_id", "name", "offset"],
        run: Run::Schematic(place_cell),
    },
    Tool {
        name: "schematic.move_instance",
        description: "Move, turn or mirror a placed device or cell. What is left out stays as it is. Wires and labels stay where they are, so pins \
                      can come off their nets.",
        effect: Effect::Changes,
        arguments: || with(json!({"instance": instance_name()}), place_of_part()),
        required: &["instance"],
        run: Run::Schematic(move_instance),
    },
    Tool {
        name: "schematic.set_parameters",
        description: "Set parameters of a placed device. The others keep their values. Needs a project that was opened with its PDK.",
        effect: Effect::Changes,
        arguments: || json!({"instance": instance_name(), "parameters": parameters()}),
        required: &["instance", "parameters"],
        run: Run::Schematic(set_parameters),
    },
    Tool {
        name: "schematic.draw_wire",
        description: "Connect two places with a wire that has at most one bend. It joins the nets at its two ends and nothing else. If both ways to \
                      bend would touch another net, it is refused: draw two wires through a free point, or give both nets one label. Junctions are \
                      added where they are needed.",
        effect: Effect::Adds,
        arguments: || json!({"from": place(PLACE), "to": place("")}),
        required: &["from", "to"],
        run: Run::Schematic(draw_wire),
    },
    Tool {
        name: "schematic.add_label",
        description: "Name the net at a place. Nets of a schematic with one name are one net, so labels also connect what is far apart.",
        effect: Effect::Adds,
        arguments: || json!({"name": text(1, MAX_NAME, ""), "at": place(PLACE)}),
        required: &["name", "at"],
        run: Run::Schematic(|draft, args| {
            let at = anchor(draft, args, "at")?;
            draft.add_net_label(args.text("name")?, &at)
        }),
    },
    Tool {
        name: "schematic.add_junction",
        description: "Connect wires that cross, or a pin that is on a wire. Without a junction, wires that cross are not connected.",
        effect: Effect::Adds,
        arguments: || json!({"at": place(PLACE)}),
        required: &["at"],
        run: Run::Schematic(|draft, args| {
            let at = anchor(draft, args, "at")?;
            draft.add_junction(&at)
        }),
    },
    Tool {
        name: "schematic.add_port",
        description: "Make the net at a place a port of the cell, with a label if it needs one. The nodes of the cell in a netlist are its ports in \
                      the order they were added.",
        effect: Effect::Adds,
        arguments: || json!({"name": text(1, MAX_NAME, ""), "direction": choice(&DIRECTIONS, ""), "at": place(PLACE)}),
        required: &["name", "direction", "at"],
        run: Run::Schematic(|draft, args| {
            let at = anchor(draft, args, "at")?;
            draft.add_port(args.text("name")?, named::<PortDirection>(args, "direction")?, &at)
        }),
    },
    Tool {
        name: "schematic.remove_objects",
        description: "Remove instances and ports by name, and wires, labels and junctions by ID. A net may fall apart. Junctions that are left \
                      without use go too. A label that would be on nothing refuses the removal, unless it is removed as well.",
        effect: Effect::Changes,
        arguments: || {
            let names = || json!({"type": "array", "items": instance_name(), "minItems": 1, "maxItems": MAX_REMOVED});
            json!({"instances": names(), "ports": names(), "shape_ids": shape_ids()})
        },
        required: &[],
        run: Run::Schematic(remove_objects),
    },
    Tool {
        name: "schematic.generate_symbol",
        description: "Make the symbol of the cell from its ports, so that schematic.place_cell can place it. Another symbol that the cell has is \
                      only replaced with `replace`, and only if no schematic that places the cell would be connected differently.",
        effect: Effect::Changes,
        arguments: || json!({"replace": flag("Default false")}),
        required: &[],
        run: Run::Schematic(|draft, args| draft.generate_symbol(args.flag("replace")?.unwrap_or_default())),
    },
];

const PLACE: &str = "A point [x, y], or a pin as INSTANCE.PIN";

fn place(description: &str) -> Value {
    let schema = json!({"anyOf": [point(""), {"type": "string", "minLength": 3, "maxLength": 2 * MAX_NAME + 1}]});
    if description.is_empty() { schema } else { with(schema, json!({"description": description})) }
}

fn instance_name() -> Value {
    text(1, 255, "")
}

/// The name and the place of a part that is new.
fn new_part() -> Value {
    with(json!({"name": text(1, MAX_NAME, "Its name in the schematic, such as M1")}), place_of_part())
}

fn place_of_part() -> Value {
    let connect = flag("Connect pins to the wires and pins they touch. Default false: touching one refuses the edit");
    with(json!({"offset": point("Where its origin goes, [x, y]"), "connect_touching": connect}), orientation())
}

fn parameters() -> Value {
    let parameter = object(json!({"name": text(1, 255, ""), "value": text(1, 255, "")}), &["name", "value"]);
    json!({"type": "array", "items": parameter, "minItems": 1, "maxItems": MAX_PARAMETERS})
}

const WHAT: &str = "mcp::schematic";

/// Something in the schematic by its name, or a refusal that says which names there are.
fn find<'n, T>(what: &str, name: &str, all: impl Iterator<Item = (&'n str, T)> + Clone) -> Result<T> {
    let found = all.clone().find(|(found, _)| *found == name).map(|(_, id)| id);
    found.ok_or_else(|| {
        let names: Vec<&str> = all.clone().take(NAMES_LISTED).map(|(name, _)| name).collect();
        let more = all.count() - names.len();
        let more = if more > 0 { format!(" and {more} more") } else { String::new() };
        let there = if names.is_empty() { "it has none".to_owned() } else { format!("only {names:?}{more}") };
        Refusal::invalid(WHAT, format!("the schematic has no {what} {name:?}, {there}"))
    })
}

fn instance_named(draft: &SchematicDraft<'_>, name: &str) -> Result<InstanceId> {
    find("instance", name, draft.view()?.instances.values().map(|instance| (instance.name.as_str(), instance.id)))
}

/// A point, or the pin of an instance.
fn anchor(draft: &SchematicDraft<'_>, args: Args, key: &str) -> Result<Anchor> {
    if !args.find(key).is_some_and(Value::is_string) {
        return args.point(key).map(Anchor::At);
    }
    let name = args.text(key)?;
    let (instance, pin) = name
        .rsplit_once('.')
        .ok_or_else(|| Refusal::invalid(WHAT, format!("{name:?} is not a place: give a pin as INSTANCE.PIN or a point as [x, y]")))?;
    Ok(Anchor::Pin(PinRef { instance: instance_named(draft, instance)?, pin: pin.to_owned() }))
}

fn touch(args: Args) -> Result<PinTouch> {
    Ok(if args.flag("connect_touching")?.unwrap_or_default() { PinTouch::Connect } else { PinTouch::Refuse })
}

fn placement(args: Args) -> Result<Placement> {
    let transform = args.turned(Transform { offset: args.point("offset")?, ..Transform::default() })?;
    Ok(Placement { name: args.text("name")?.to_owned(), transform, touch: touch(args)? })
}

fn values(args: Args) -> Result<Vec<(String, String)>> {
    let pair = |value: &Value| {
        let pair = Args(value.as_object().ok_or_else(|| Refusal::invalid(READER, "a parameter is not an object"))?);
        Ok((pair.text("name")?.to_owned(), pair.text("value")?.to_owned()))
    };
    args.list("parameters")?.iter().map(pair).collect()
}

fn place_device(draft: &mut SchematicDraft<'_>, args: Args) -> Result<()> {
    let values = if args.find("parameters").is_some() { values(args)? } else { Vec::new() };
    draft.add_device(args.text("device")?, &values, &placement(args)?).map(drop)
}

fn place_cell(draft: &mut SchematicDraft<'_>, args: Args) -> Result<()> {
    draft.add_instance(CellId(args.id("master_cell_id")?), &placement(args)?).map(drop)
}

fn move_instance(draft: &mut SchematicDraft<'_>, args: Args) -> Result<()> {
    if !["offset", "rotation_deg", "mirror_x"].iter().any(|key| args.find(key).is_some()) {
        return Err(Refusal::invalid(WHAT, "a move needs offset, rotation_deg or mirror_x"));
    }
    let instance = instance_named(draft, args.text("instance")?)?;
    let mut transform = draft.view()?.instances.get(&instance).map(|placed| placed.transform).unwrap_or_default();
    transform.offset = args.point_if_given("offset")?.unwrap_or(transform.offset);
    draft.move_schematic_instance(instance, args.turned(transform)?, touch(args)?)
}

fn set_parameters(draft: &mut SchematicDraft<'_>, args: Args) -> Result<()> {
    let instance = instance_named(draft, args.text("instance")?)?;
    draft.set_device_parameters(instance, &values(args)?)
}

fn draw_wire(draft: &mut SchematicDraft<'_>, args: Args) -> Result<()> {
    let (from, to) = (anchor(draft, args, "from")?, anchor(draft, args, "to")?);
    draft.draw_wire(&from, &to)
}

fn remove_objects(draft: &mut SchematicDraft<'_>, args: Args) -> Result<()> {
    let mut objects = Vec::new();
    for name in args.texts("instances")? {
        objects.push(SchematicObject::Instance(instance_named(draft, name)?));
    }
    for name in args.texts("ports")? {
        let ports = &draft.view()?.ports;
        objects.push(SchematicObject::Port(find("port", name, ports.values().map(|port| (port.name.as_str(), port.id)))?));
    }
    if args.find("shape_ids").is_some() {
        objects.extend(args.shape_ids()?.into_iter().map(SchematicObject::Shape));
    }
    if objects.is_empty() {
        return Err(Refusal::invalid(WHAT, "nothing is named to be removed: give instances, ports or shape_ids"));
    }
    draft.remove_from_schematic(&objects)
}

fn create(project: &mut Project, args: Args, base: Revision) -> Result<Reply> {
    let library = project.session.database()?.library(LibraryId(args.id("library_id")?))?.name.clone();
    let name = args.text("cell_name")?;
    let changes = project.session.create_schematic(&library, name, base, project.origin())?;
    let view = project.session.find_schematic(&library, name)?;
    let mut reply = project.after_edit(base, &changes)?;
    reply.set("cell_id", json!(project.session.database()?.view(view)?.cell.0));
    reply.set("view_id", json!(view.0));
    Ok(reply)
}

fn commit_edits(project: &mut Project, args: Args, base: Revision) -> Result<Reply> {
    let edits = args.list("edits")?;
    let label = args.text("label")?.to_owned();
    draw(project, args, base, Some(label), |draft| {
        for (index, edit) in edits.iter().enumerate() {
            let (tool, args) = step(&TOOLS, edit)?;
            let Run::Schematic(run) = tool.run else {
                return Err(Refusal::invalid(READER, "an edit does not match its schema"));
            };
            run(draft, args).map_err(|refusal| about(refusal, &format!("edit {} of {} ({})", index + 1, edits.len(), tool.name)))?;
        }
        Ok(())
    })
}

/// Say which of several edits was refused. An overflow has no reason to add it to.
fn about(refusal: Refusal, edit: &str) -> Refusal {
    match refusal {
        Refusal::Invalid { what, reason } => Refusal::Invalid { what, reason: format!("{edit}: {reason}") },
        Refusal::Unsupported { what, reason } => Refusal::Unsupported { what, reason: format!("{edit}: {reason}") },
        other => other,
    }
}

/// Edit one schematic on a copy of the design, commit the result as one step, and say what is different.
pub(super) fn draw(
    project: &mut Project,
    args: Args,
    base: Revision,
    label: Option<String>,
    edit: impl FnOnce(&mut SchematicDraft<'_>) -> Result<()>,
) -> Result<Reply> {
    let view = ViewId(args.id("view_id")?);
    let mut draft = project.session.draft_schematic(view, base)?;
    edit(&mut draft)?;
    let transaction = draft.into_transaction(label, project.origin())?;
    // The copy shares everything that the edit does not change.
    let before = Before { database: project.session.database()?.clone(), nets: project.session.schematic_nets(view).ok() };
    let changes = project.session.execute(transaction)?;
    let mut reply = project.after_edit(base, &changes)?;
    describe_edit(&mut reply, &project.session, &before, view)?;
    Ok(reply)
}

/// The design before an edit.
struct Before {
    database: Database,
    /// Absent if the schematic could not be read.
    nets: Option<Nets>,
}

/// The objects that are new or different, those that are gone, and the nets that the edit was about, as they are
/// now. Whatever does not fit is counted, and the reading tools have it. The edit is made by now, so what cannot be
/// shown is no reason for a refusal.
fn describe_edit(reply: &mut Reply, session: &Session, before: &Before, view: ViewId) -> Result<()> {
    const OBJECTS: usize = 14 * 1024;
    const PART: usize = 2 * 1024;
    let database = session.database()?;
    let sheet = Sheet::new(session, view)?;
    let (old, now) = (before.database.view(view)?, database.view(view)?);

    let instances: Vec<_> = now.instances.values().filter(|&instance| old.instances.get(&instance.id) != Some(instance)).collect();
    let ports: Vec<_> = now.ports.values().filter(|port| !old.ports.contains_key(&port.id)).collect();
    let shapes: Vec<_> = now.shapes.values().filter(|shape| !old.shapes.contains_key(&shape.id)).collect();
    let parts: BTreeSet<InstanceId> = instances.iter().map(|instance| instance.id).collect();
    let created: BTreeSet<u64> = ports.iter().map(|port| port.id.0).chain(shapes.iter().map(|shape| shape.id.0)).collect();
    let shown = instances.iter().map(|instance| sheet.instance(instance));
    let shown = shown.chain(ports.iter().map(|port| show_port(port))).chain(shapes.iter().map(|shape| show_item(shape)));
    reply.list_cut("objects", OBJECTS, shown.collect::<Vec<_>>().into_iter(), Value::clone);

    let removed = old
        .instances
        .values()
        .filter(|instance| !now.instances.contains_key(&instance.id))
        .map(|instance| json!({"kind": "instance", "instance_id": instance.id.0, "name": text_value(&instance.name)}));
    let removed = removed.chain(old.ports.values().filter(|port| !now.ports.contains_key(&port.id)).map(show_port));
    let removed = removed.chain(old.shapes.values().filter(|shape| !now.shapes.contains_key(&shape.id)).map(show_item));
    let removed: Vec<Value> = removed.collect();
    if !removed.is_empty() {
        reply.list_cut("removed_objects", PART, removed.into_iter(), Value::clone);
    }
    if !now.ports.keys().eq(old.ports.keys()) {
        reply.list_cut("ports_in_order", PART, now.ports.values(), |port| text_value(&port.name));
    }
    let symbol =
        |database: &Database| database.find_view(now.cell, ViewKind::Symbol).ok().flatten().and_then(|view| database.view(view).ok().cloned());
    if symbol(&before.database) != symbol(database)
        && let Ok(symbol) = session.symbol(now.cell)
    {
        reply.list_cut("symbol_pins", 2 * PART, symbol.pins.iter(), |pin| show_symbol_pin(pin));
    }
    sheet.say_what_is_unknown(reply);
    if let Ok(nets) = sheet.nets() {
        let edited = edited_nets(before.nets.as_ref(), nets, &created, &parts);
        reply.list_cut("nets", MAX_REPLY_BYTES, edited.into_iter(), |net| sheet.net(net));
    }
    Ok(())
}

/// The nets that an edit was about: those with a new object or a pin of one of the parts, and all that a net which
/// fell apart or lost something is now.
fn edited_nets<'n>(before: Option<&Nets>, now: &'n Nets, created: &BTreeSet<u64>, parts: &BTreeSet<InstanceId>) -> Vec<&'n SchematicNet> {
    // One counter numbers the objects of all kinds.
    fn others(net: &SchematicNet) -> impl Iterator<Item = u64> {
        net.ports.iter().map(|port| port.0).chain(net.shapes.iter().map(|shape| shape.0))
    }
    let (mut pins, mut objects, mut edited) = (BTreeMap::new(), BTreeMap::new(), BTreeSet::new());
    for (index, net) in now.nets.iter().enumerate() {
        if net.pins.iter().any(|pin| parts.contains(&pin.pin.instance)) || others(net).any(|id| created.contains(&id)) {
            edited.insert(index);
        }
        pins.extend(net.pins.iter().map(|pin| (&pin.pin, index)));
        objects.extend(others(net).map(|id| (id, index)));
    }
    for net in before.into_iter().flat_map(|before| &before.nets) {
        let pins = net.pins.iter().map(|pin| pins.get(&pin.pin).copied());
        let places: BTreeSet<Option<usize>> = pins.chain(others(net).map(|id| objects.get(&id).copied())).collect();
        if places.len() > 1 {
            edited.extend(places.into_iter().flatten());
        }
    }
    edited.into_iter().filter_map(|index| now.nets.get(index)).collect()
}
