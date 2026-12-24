//! The tools that are one design command each. Every name is the command's own.

use serde_json::{Value, json};
use siliconcraft_database::{ArraySpec, CellId, InstanceId, LibraryId, NetId, PortDirection, PortId, ViewId, ViewKind};
use siliconcraft_engine::{Command, Refusal, Result, ShapeId};

use super::args::{Args, READER, choice, count, geometry, id, layer, name, placement, point, text, with};
use super::{Run, Tool};
use crate::protocol::{Effect, object};

const VIEW_KINDS: [&str; 6] = ["schematic", "symbol", "layout", "abstract", "behavioural", "extracted_netlist"];
pub(super) const DIRECTIONS: [&str; 5] = ["input", "output", "in_out", "supply", "ground"];

pub(super) static TOOLS: [Tool; 16] = [
    Tool {
        name: "library.create",
        description: "Create an empty library. Library names are unique in the project.",
        effect: Effect::Adds,
        arguments: || json!({"name": name()}),
        required: &["name"],
        run: Run::Command(|args| Ok(Command::CreateLibrary { name: args.text("name")?.to_owned() })),
    },
    Tool {
        name: "library.create_cell",
        description: "Create a cell without views in a library. Add a layout with cell.add_view.",
        effect: Effect::Adds,
        arguments: || json!({"library_id": id(""), "name": name()}),
        required: &["library_id", "name"],
        run: Run::Command(|args| Ok(Command::CreateCell { library: LibraryId(args.id("library_id")?), name: args.text("name")?.to_owned() })),
    },
    Tool {
        name: "cell.add_view",
        description: "Add an empty view to a cell. A cell has at most one view of each kind.",
        effect: Effect::Adds,
        arguments: || json!({"cell_id": id(""), "kind": choice(&VIEW_KINDS, "")}),
        required: &["cell_id", "kind"],
        run: Run::Command(|args| Ok(Command::AddView { cell: CellId(args.id("cell_id")?), kind: named::<ViewKind>(args, "kind")? })),
    },
    Tool {
        name: "layout.create_shape",
        description: "Draw a rectangle, polygon, path or label on a layer of a view. The manufacturing grid is not enforced: see layout.snap_shapes.",
        effect: Effect::Adds,
        arguments: || json!({"view_id": id(""), "layer_id": layer("From technology.list_layers"), "geometry": geometry()}),
        required: &["view_id", "layer_id", "geometry"],
        run: Run::Command(|args| Ok(Command::AddShape { view: view(args)?, layer: args.layer("layer_id")?, geometry: args.geometry()? })),
    },
    Tool {
        name: "layout.set_shape_geometry",
        description: "Replace the geometry of a shape. It keeps its ID, layer and net.",
        effect: Effect::Changes,
        arguments: || json!({"view_id": id(""), "shape_id": id(""), "geometry": geometry()}),
        required: &["view_id", "shape_id", "geometry"],
        run: Run::Command(|args| Ok(Command::SetShapeGeometry { view: view(args)?, shape: shape(args)?, geometry: args.geometry()? })),
    },
    Tool {
        name: "layout.set_shape_layer",
        description: "Move a shape to another layer.",
        effect: Effect::Changes,
        arguments: || json!({"view_id": id(""), "shape_id": id(""), "layer_id": layer("")}),
        required: &["view_id", "shape_id", "layer_id"],
        run: Run::Command(|args| Ok(Command::SetShapeLayer { view: view(args)?, shape: shape(args)?, layer: args.layer("layer_id")? })),
    },
    Tool {
        name: "layout.remove_shape",
        description: "Remove a shape. Its net stays.",
        effect: Effect::Changes,
        arguments: || json!({"view_id": id(""), "shape_id": id("")}),
        required: &["view_id", "shape_id"],
        run: Run::Command(|args| Ok(Command::RemoveShape { view: view(args)?, shape: shape(args)? })),
    },
    Tool {
        name: "cell.place_instance",
        description: "Place a cell in a view. A cell cannot contain itself. Without rotation_deg and mirror_x it is placed as drawn.",
        effect: Effect::Adds,
        arguments: || with(json!({"view_id": id(""), "master_cell_id": id("The cell to place"), "name": name()}), placement()),
        required: &["view_id", "master_cell_id", "name", "offset_nm"],
        run: Run::Command(|args| {
            Ok(Command::PlaceInstance { view: view(args)?, master: master(args)?, name: args.text("name")?.to_owned(), transform: args.transform()? })
        }),
    },
    Tool {
        name: "cell.place_array",
        description: "Place a regular array of a cell as one instance. The pitches are steps in the coordinates of the view it is placed in.",
        effect: Effect::Adds,
        arguments: || {
            let array = json!({
                "columns": count(""), "rows": count(""),
                "column_pitch_nm": point("Step from one column to the next, [x, y]"), "row_pitch_nm": point("Step from one row to the next, [x, y]"),
            });
            with(with(json!({"view_id": id(""), "master_cell_id": id("The cell to place"), "name": name()}), placement()), array)
        },
        required: &["view_id", "master_cell_id", "name", "offset_nm", "columns", "rows", "column_pitch_nm", "row_pitch_nm"],
        run: Run::Command(|args| {
            let array = ArraySpec {
                columns: args.small("columns")?,
                rows: args.small("rows")?,
                column_pitch: args.point("column_pitch_nm")?,
                row_pitch: args.point("row_pitch_nm")?,
            };
            let (view, master, name, transform) = (view(args)?, master(args)?, args.text("name")?.to_owned(), args.transform()?);
            Ok(Command::PlaceArray { view, master, name, transform, array })
        }),
    },
    Tool {
        name: "cell.move_instance",
        description: "Give a placed cell or array a new position, rotation and mirroring. All three are set, so repeat those that stay.",
        effect: Effect::Changes,
        arguments: || with(json!({"view_id": id(""), "instance_id": id("")}), placement()),
        required: &["view_id", "instance_id", "offset_nm", "rotation_deg", "mirror_x"],
        run: Run::Command(|args| Ok(Command::MoveInstance { view: view(args)?, instance: instance(args)?, transform: args.transform()? })),
    },
    Tool {
        name: "cell.remove_instance",
        description: "Remove a placed cell or array from a view. The cell itself stays.",
        effect: Effect::Changes,
        arguments: || json!({"view_id": id(""), "instance_id": id("")}),
        required: &["view_id", "instance_id"],
        run: Run::Command(|args| Ok(Command::RemoveInstance { view: view(args)?, instance: instance(args)? })),
    },
    Tool {
        name: "cell.set_parameter",
        description: "Set a parameter of a placed cell. The value is kept as text and not interpreted.",
        effect: Effect::Changes,
        arguments: || json!({"view_id": id(""), "instance_id": id(""), "name": name(), "value": text(0, 512, "")}),
        required: &["view_id", "instance_id", "name", "value"],
        run: Run::Command(|args| {
            let (name, value) = (args.text("name")?.to_owned(), args.text("value")?.to_owned());
            Ok(Command::SetParameter { view: view(args)?, instance: instance(args)?, name, value })
        }),
    },
    Tool {
        name: "net.create",
        description: "Create a net in a view. It records intended connectivity. A layout with nets cannot be exported to GDSII yet.",
        effect: Effect::Adds,
        arguments: || json!({"view_id": id(""), "name": name()}),
        required: &["view_id", "name"],
        run: Run::Command(|args| Ok(Command::CreateNet { view: view(args)?, name: args.text("name")?.to_owned() })),
    },
    Tool {
        name: "net.assign_shape",
        description: "Tie a shape to a net of its view, or untie it with null.",
        effect: Effect::Changes,
        arguments: || json!({"view_id": id(""), "shape_id": id(""), "net_id": {"anyOf": [id(""), {"type": "null"}]}}),
        required: &["view_id", "shape_id", "net_id"],
        run: Run::Command(|args| {
            let net = if args.find("net_id").is_some_and(Value::is_null) { None } else { Some(NetId(args.id("net_id")?)) };
            Ok(Command::AssignNet { view: view(args)?, shape: shape(args)?, net })
        }),
    },
    Tool {
        name: "port.create",
        description: "Create a port on a net of the same view.",
        effect: Effect::Adds,
        arguments: || json!({"view_id": id(""), "name": name(), "net_id": id(""), "direction": choice(&DIRECTIONS, "")}),
        required: &["view_id", "name", "net_id", "direction"],
        run: Run::Command(|args| {
            let (name, net) = (args.text("name")?.to_owned(), NetId(args.id("net_id")?));
            Ok(Command::CreatePort { view: view(args)?, name, net, direction: named::<PortDirection>(args, "direction")? })
        }),
    },
    Tool {
        name: "port.remove",
        description: "Remove a port. Its net stays.",
        effect: Effect::Changes,
        arguments: || json!({"view_id": id(""), "port_id": id("")}),
        required: &["view_id", "port_id"],
        run: Run::Command(|args| Ok(Command::RemovePort { view: view(args)?, port: PortId(args.id("port_id")?) })),
    },
];

fn view(args: Args) -> Result<ViewId> {
    args.id("view_id").map(ViewId)
}

fn shape(args: Args) -> Result<ShapeId> {
    args.id("shape_id").map(ShapeId)
}

fn instance(args: Args) -> Result<InstanceId> {
    args.id("instance_id").map(InstanceId)
}

fn master(args: Args) -> Result<CellId> {
    args.id("master_cell_id").map(CellId)
}

/// A value that the design files name with the same words.
pub(super) fn named<T: serde::de::DeserializeOwned>(args: Args, key: &str) -> Result<T> {
    serde_json::from_value(json!(args.text(key)?)).map_err(|error| Refusal::invalid(READER, error.to_string()))
}

/// The tools that can be one step of a call that takes several.
fn steps(tools: &[Tool]) -> impl Iterator<Item = &Tool> {
    tools.iter().filter(|tool| matches!(tool.run, Run::Command(_) | Run::Schematic(_)))
}

/// One step of a call that takes several: an object with the name of one of these tools as its only key, and
/// the tool's own arguments as the value.
pub(super) fn steps_schema(tools: &[Tool]) -> Value {
    let steps = steps(tools).map(|tool| (tool.name.to_owned(), object((tool.arguments)(), tool.required))).collect();
    let mut schema = object(Value::Object(steps), &[]);
    schema["minProperties"] = json!(1);
    schema["maxProperties"] = json!(1);
    without_descriptions(&mut schema);
    schema
}

/// The descriptions are those of the tools themselves.
fn without_descriptions(schema: &mut Value) {
    match schema {
        Value::Object(members) => {
            if members.get("description").is_some_and(Value::is_string) {
                members.remove("description");
            }
            members.values_mut().for_each(without_descriptions);
        }
        Value::Array(items) => items.iter_mut().for_each(without_descriptions),
        _ => {}
    }
}

/// The tool and the arguments of a step that matches [`steps_schema`].
pub(super) fn step<'a>(tools: &'static [Tool], value: &'a Value) -> Result<(&'static Tool, Args<'a>)> {
    let (name, args) = value.as_object().and_then(|step| step.iter().next()).ok_or_else(mismatch)?;
    let tool = steps(tools).find(|tool| tool.name == name).ok_or_else(mismatch)?;
    Ok((tool, Args(args.as_object().ok_or_else(mismatch)?)))
}

fn mismatch() -> Refusal {
    Refusal::invalid(READER, "a step does not match its schema")
}

pub(super) fn read_command(value: &Value) -> Result<Command> {
    let (tool, args) = step(&TOOLS, value)?;
    if let Run::Command(read) = tool.run { read(args) } else { Err(mismatch()) }
}
