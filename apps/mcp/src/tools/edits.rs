//! The editing tools that are more than one command: transactions, selections, layers, undo, redo and
//! saving. Commands go through [`Session::execute`] and everything else through the session's own edits,
//! always as the agent. The caller's base revision is checked before any of these run.

use serde_json::{Value, json};
use siliconcraft_commands::ChangeSet;
use siliconcraft_database::{Revision, ViewId};
use siliconcraft_engine::{AlignEdge, BooleanOp, LayerBooleanEdit, Refusal, Result, Session, ShapeId, Transaction};

use super::args::{Args, READER, choice, id, layer, shape_ids, text};
use super::commands::{TOOLS as COMMANDS, read_command, steps_schema};
use super::reply::{MAX_REPLY_BYTES, Reply};
use super::{Project, Run, Tool, describe_changes};
use crate::protocol::Effect;

/// Most commands in one transaction. Each creates at most one object, so the answer names them all.
const MAX_COMMANDS: usize = 500;

const EDGES: [(&str, AlignEdge); 6] = [
    ("left", AlignEdge::Left),
    ("right", AlignEdge::Right),
    ("top", AlignEdge::Top),
    ("bottom", AlignEdge::Bottom),
    ("centre_x", AlignEdge::CentreX),
    ("centre_y", AlignEdge::CentreY),
];

const OPERATIONS: [(&str, BooleanOp); 4] =
    [("union", BooleanOp::Union), ("intersection", BooleanOp::Intersection), ("difference", BooleanOp::Difference), ("xor", BooleanOp::Xor)];

pub(super) static TOOLS: [Tool; 8] = [
    Tool {
        name: "transaction.commit",
        description: "Run several commands together: all of them or none. Each command is an object with one key, the name of a tool that makes one \
                      command, such as layout.create_shape, and that tool's arguments without base_revision. A command cannot use an ID that the \
                      same transaction creates. `created` is in command order. One undo takes the whole transaction back.",
        effect: Effect::Changes,
        arguments: transaction_arguments,
        required: &["label", "commands"],
        run: Run::Edit(commit),
    },
    Tool {
        name: "transaction.preview",
        description: "What transaction.commit with the same arguments would change or why it would be refused. Changes nothing: `revision` is \
                      still the one to base an edit on, and `revision_after` is the one that the commit would make.",
        effect: Effect::ReadOnly,
        arguments: transaction_arguments,
        required: &["label", "commands"],
        run: Run::Edit(preview),
    },
    Tool {
        name: "layout.align_shapes",
        description: "Move shapes of a layout so that one edge or centre line of their bounds lines up with that of the whole selection. If one \
                      cannot move by whole nanometres, none moves.",
        effect: Effect::Changes,
        arguments: || json!({"view_id": id(""), "shape_ids": shape_ids(), "edge": choice(&EDGES.map(|(name, _)| name), "")}),
        required: &["view_id", "shape_ids", "edge"],
        run: Run::Edit(align),
    },
    Tool {
        name: "layout.snap_shapes",
        description: "Move the corners of shapes to the manufacturing grid. If one shape cannot be snapped, none changes. Needs a project that was \
                      opened with its PDK.",
        effect: Effect::Changes,
        arguments: || json!({"view_id": id(""), "shape_ids": shape_ids()}),
        required: &["view_id", "shape_ids"],
        run: Run::Edit(snap),
    },
    Tool {
        name: "layout.combine_layers",
        description: "Combine the shapes on two layers, with those of placed cells, and add the result to a layer of the same layout as rectangles. \
                      The input shapes stay. Difference takes the right layer away from the left. At most 500 created shapes are named: list the \
                      rest with layout.list_shapes.",
        effect: Effect::Adds,
        arguments: || {
            let operation = choice(&OPERATIONS.map(|(name, _)| name), "");
            json!({"view_id": id(""), "left_layer_id": layer(""), "right_layer_id": layer(""), "operation": operation, "output_layer_id": layer("")})
        },
        required: &["view_id", "left_layer_id", "right_layer_id", "operation", "output_layer_id"],
        run: Run::Edit(combine),
    },
    Tool {
        name: "history.undo",
        description: "Take back the last edit. Up to 200 edits since this server opened the project can be undone, and fewer when they changed \
                      very much. `undo_steps` is how many are left, and `changed` is false when there was none. When none is left, `note` \
                      says how many older ones were dropped, if any were. The revision goes up.",
        effect: Effect::Changes,
        arguments: || json!({}),
        required: &[],
        run: Run::Edit(|project, _, base| {
            let origin = project.origin();
            let changes = project.session.undo_as(origin)?;
            let mut reply = travelled(project, base, changes)?;
            let reach = project.session.undo_reach();
            if let Some(note) = reach.explanation().filter(|_| reach.undo_steps == 0) {
                reply.set("note", json!(note));
            }
            Ok(reply)
        }),
    },
    Tool {
        name: "history.redo",
        description: "Make the last undone edit again, if nothing was edited since. `redo_steps` is how many are left. The revision goes up.",
        effect: Effect::Changes,
        arguments: || json!({}),
        required: &[],
        run: Run::Edit(|project, _, base| {
            let origin = project.origin();
            let changes = project.session.redo_as(origin)?;
            travelled(project, base, changes)
        }),
    },
    Tool {
        name: "project.save",
        description: "Save the design to the project folder. Refused as a conflict if another program saved something else since this server opened or \
                      last saved the project. After a file error the message says whether the design is saved all the same, and so does \
                      project.inspect. Call it again to finish: later edits are saved too.",
        effect: Effect::Changes,
        arguments: || json!({}),
        required: &[],
        run: Run::Edit(save),
    },
];

fn transaction_arguments() -> Value {
    json!({
        "label": text(1, 200, "What the transaction does, for the audit log"),
        "commands": {"type": "array", "items": steps_schema(&COMMANDS), "minItems": 1, "maxItems": MAX_COMMANDS},
    })
}

fn transaction(project: &Project, args: Args, base: Revision) -> Result<Transaction> {
    let commands = args.list("commands")?.iter().map(read_command).collect::<Result<_>>()?;
    Ok(Transaction { label: args.text("label")?.to_owned(), origin: project.origin(), base, commands })
}

fn commit(project: &mut Project, args: Args, base: Revision) -> Result<Reply> {
    let changes = project.session.execute(transaction(project, args, base)?)?;
    project.edited(base, &changes)
}

fn preview(project: &mut Project, args: Args, base: Revision) -> Result<Reply> {
    let preview = project.session.preview(&transaction(project, args, base)?)?;
    // Callers base their next edit on the `revision` of an answer, and the design has not moved.
    let mut reply = project.answer()?;
    reply.set("revision_after", json!(preview.changes.revision.0));
    reply.set("preview", json!(true));
    reply.set("warnings", json!(preview.warnings));
    describe_changes(&mut reply, &preview.changes);
    Ok(reply)
}

/// The value that a name in an argument stands for.
fn chosen<T: Copy>(args: Args, key: &str, options: &[(&str, T)]) -> Result<T> {
    let name = args.text(key)?;
    let option = options.iter().find(|(option, _)| *option == name).map(|&(_, value)| value);
    option.ok_or_else(|| Refusal::invalid(READER, format!("unknown {key}")))
}

fn align(project: &mut Project, args: Args, base: Revision) -> Result<Reply> {
    let edge = chosen(args, "edge", &EDGES)?;
    let origin = project.origin();
    move_shapes(project, args, base, |session, view, shapes| session.align_shapes(view, shapes, edge, base, origin))
}

fn snap(project: &mut Project, args: Args, base: Revision) -> Result<Reply> {
    let origin = project.origin();
    move_shapes(project, args, base, |session, view, shapes| session.snap_shapes(view, shapes, base, origin))
}

/// Edit the selected shapes of a view and say which of them are different afterwards.
fn move_shapes(
    project: &mut Project,
    args: Args,
    base: Revision,
    edit: impl FnOnce(&mut Session, ViewId, &[ShapeId]) -> Result<ChangeSet>,
) -> Result<Reply> {
    let (view, selected) = (ViewId(args.id("view_id")?), args.shape_ids()?);
    let geometry = |project: &Project| -> Result<Vec<_>> {
        let shapes = &project.session.database()?.view(view)?.shapes;
        Ok(selected.iter().map(|id| shapes.get(id).map(|shape| shape.geometry.clone())).collect())
    };
    let before = geometry(project)?;
    let changes = edit(&mut project.session, view, &selected)?;
    let after = geometry(project)?;
    let moved = selected.iter().zip(before.iter().zip(&after)).filter(|(_, (before, after))| before != after);
    let mut reply = project.edited(base, &changes)?;
    reply.list("moved_shape_ids", usize::MAX, MAX_REPLY_BYTES, moved, |(shape, _)| json!(shape.0));
    Ok(reply)
}

fn combine(project: &mut Project, args: Args, base: Revision) -> Result<Reply> {
    let edit = LayerBooleanEdit {
        view: ViewId(args.id("view_id")?),
        left: args.layer("left_layer_id")?,
        right: args.layer("right_layer_id")?,
        operation: chosen(args, "operation", &OPERATIONS)?,
        output: args.layer("output_layer_id")?,
    };
    let origin = project.origin();
    let changes = project.session.apply_layer_boolean(edit, base, origin)?;
    project.edited(base, &changes)
}

/// The answer to an undo or redo, with how many steps are left. Without a step to take, nothing changes.
fn travelled(project: &Project, base: Revision, changes: Option<ChangeSet>) -> Result<Reply> {
    let mut reply = project.edited(base, &changes.unwrap_or(ChangeSet { revision: base, ..ChangeSet::default() }))?;
    let reach = project.session.undo_reach();
    reply.set("undo_steps", json!(reach.undo_steps));
    reply.set("redo_steps", json!(reach.redo_steps));
    Ok(reply)
}

fn save(project: &mut Project, _: Args, _: Revision) -> Result<Reply> {
    let revision = project.session.save()?;
    let mut reply = project.answer()?;
    reply.set("saved_revision", json!(revision.0));
    reply.set("unsaved_changes", json!(project.has_unsaved_changes()?));
    Ok(reply)
}
