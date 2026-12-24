//! The tools that read the design, the technology and the audit log.

use std::ops::Bound;

use serde_json::{Map, Value, json};
use siliconcraft_commands::{AuditAction, Permission};
use siliconcraft_database::{CellId, CellView, Database, Instance, InstanceId, LibraryId, NetId, PortId, ViewId, ViewKind};
use siliconcraft_engine::{Geometry, Origin, Refusal, Result, Shape, ShapeId};
use siliconcraft_geometry::Rect;
use siliconcraft_layout::measure_squared;
use siliconcraft_pdk::{self as pdk, DesignRule, LayerPurpose, Rule};

use super::args::{Args, MAX_POINTS, id, layer, name, paged_by_id, paged_by_position, point, rect as rect_schema};
use super::reply::{MAX_LISTED_POINTS, MAX_REPLY_BYTES, Reply, bounds_within, outline, point as point_value, put_text, rect, shape, whole};
use super::{Project, Run, Tool};
use crate::protocol::Effect;

pub(super) static TOOLS: [Tool; 14] = [
    Tool {
        name: "project.inspect",
        description: "The project's name, revision, unsaved changes, technology, and what this connection may do.",
        effect: Effect::ReadOnly,
        arguments: || json!({}),
        required: &[],
        run: Run::Query(inspect_project),
    },
    Tool {
        name: "library.list",
        description: "The libraries of the project.",
        effect: Effect::ReadOnly,
        arguments: || paged_by_id(json!({})),
        required: &[],
        run: Run::Query(list_libraries),
    },
    Tool {
        name: "library.list_cells",
        description: "The cells of a library with their views. Give a name to find one cell.",
        effect: Effect::ReadOnly,
        arguments: || paged_by_id(json!({"library_id": id(""), "name": name()})),
        required: &["library_id"],
        run: Run::Query(list_cells),
    },
    Tool {
        name: "cell.inspect",
        description: "A cell's library and views: how much each view holds, and the bounds of the layout with everything placed in it.",
        effect: Effect::ReadOnly,
        arguments: || json!({"cell_id": id("")}),
        required: &["cell_id"],
        run: Run::Query(inspect_cell),
    },
    Tool {
        name: "cell.list_instances",
        description: "The cells and arrays placed directly in a view.",
        effect: Effect::ReadOnly,
        arguments: || paged_by_id(json!({"view_id": id("")})),
        required: &["view_id"],
        run: Run::Query(list_instances),
    },
    Tool {
        name: "layout.list_shapes",
        description: "The shapes drawn directly in a view, in ID order. Shapes inside placed cells are not listed: list those cells' own views. \
                      With `area`, only shapes whose bounds touch it, and those whose bounds are unknown.",
        effect: Effect::ReadOnly,
        arguments: || paged_by_id(json!({"view_id": id(""), "layer_id": layer(""), "area": rect_schema()})),
        required: &["view_id"],
        run: Run::Query(list_shapes),
    },
    Tool {
        name: "layout.get_shape",
        description: "One shape. The points of a long outline, which lists leave out, come in pages here.",
        effect: Effect::ReadOnly,
        arguments: || paged_by_position(json!({"view_id": id(""), "shape_id": id("")})),
        required: &["view_id", "shape_id"],
        run: Run::Query(get_shape),
    },
    Tool {
        name: "layout.list_off_grid_shapes",
        description: "Shapes drawn directly in a view with a corner off the manufacturing grid. Labels and placed cells are not checked. Needs a \
                      project that was opened with its PDK.",
        effect: Effect::ReadOnly,
        arguments: || paged_by_id(json!({"view_id": id("")})),
        required: &["view_id"],
        run: Run::Query(list_off_grid),
    },
    Tool {
        name: "layout.measure_distance",
        description: "The exact distance between two points.",
        effect: Effect::ReadOnly,
        arguments: || json!({"from_nm": point("[x, y]"), "to_nm": point("[x, y]")}),
        required: &["from_nm", "to_nm"],
        run: Run::Query(measure),
    },
    Tool {
        name: "net.list",
        description: "The nets of a view.",
        effect: Effect::ReadOnly,
        arguments: || paged_by_id(json!({"view_id": id("")})),
        required: &["view_id"],
        run: Run::Query(list_nets),
    },
    Tool {
        name: "port.list",
        description: "The ports of a view.",
        effect: Effect::ReadOnly,
        arguments: || paged_by_id(json!({"view_id": id("")})),
        required: &["view_id"],
        run: Run::Query(list_ports),
    },
    Tool {
        name: "technology.list_layers",
        description: "The layers of the process with their GDSII numbers. A pin or label layer can have a conductor_layer_id: labels there name the \
                      nets of that layer, and shapes there mark pins on it. Needs a project that was opened with its PDK.",
        effect: Effect::ReadOnly,
        arguments: || paged_by_position(json!({})),
        required: &[],
        run: Run::Query(list_layers),
    },
    Tool {
        name: "technology.list_rules",
        description: "The design rules the process declares. Not every rule can be checked: verification.get_coverage says which were. Needs a \
                      project that was opened with its PDK.",
        effect: Effect::ReadOnly,
        arguments: || paged_by_position(json!({})),
        required: &[],
        run: Run::Query(list_rules),
    },
    Tool {
        name: "history.audit_log",
        description: "Every edit, undo and redo since this server opened the project, oldest first, and who made it.",
        effect: Effect::ReadOnly,
        arguments: || paged_by_position(json!({})),
        required: &[],
        run: Run::Query(audit_log),
    },
];

/// Deeper hierarchies have no bounds here, because the database finds them by recursion.
const MAX_BOUNDED_DEPTH: usize = 100;
/// The most pairs of wire segments that finding bounds may compare, which takes a few seconds.
const MAX_BOUNDS_WORK: u64 = 1 << 30;

/// List entries that have IDs, in ID order, from after the ID that `args` continues from.
pub(super) fn list_by_id<T>(
    reply: &mut Reply,
    args: Args,
    key: &str,
    entries: impl Iterator<Item = T>,
    show: impl Fn(&T) -> (u64, Value),
) -> Result<()> {
    let page = reply.list(key, args.limit()?, MAX_REPLY_BYTES, entries.map(|entry| show(&entry)), |(_, shown)| shown.clone());
    if page.more {
        let (last, _) = page.last.ok_or_else(entry_too_long)?;
        reply.set("next_after_id", json!(last));
    }
    Ok(())
}

/// List entries by position, from the position that `args` starts at.
pub(super) fn list_by_position<T>(
    reply: &mut Reply,
    args: Args,
    key: &str,
    entries: impl Iterator<Item = T>,
    show: impl Fn(&T) -> Value,
) -> Result<()> {
    let first = args.first()?;
    let page = reply.list(key, args.limit()?, MAX_REPLY_BYTES, entries.enumerate().skip(first), |(_, entry)| show(entry));
    if page.more {
        let (last, _) = page.last.ok_or_else(entry_too_long)?;
        reply.set("next_first", json!(last + 1));
    }
    Ok(())
}

fn entry_too_long() -> Refusal {
    Refusal::unsupported("mcp::list", format!("one entry of the list is longer than an answer of {MAX_REPLY_BYTES} bytes"))
}

/// The IDs on a page, which starts after the one that `args` continues from.
pub(super) fn after<T>(args: Args, id: impl Fn(u64) -> T) -> Result<(Bound<T>, Bound<T>)> {
    Ok((args.after()?.map_or(Bound::Unbounded, |last| Bound::Excluded(id(last))), Bound::Unbounded))
}

impl Project {
    /// An answer about the current design, which starts with its revision.
    pub(super) fn answer(&self) -> Result<Reply> {
        let mut reply = Reply::new();
        reply.set("revision", json!(self.session.database()?.revision()?.0));
        Ok(reply)
    }
}

fn inspect_project(project: &mut Project, _: Args) -> Result<Reply> {
    let summary = project.session.summary()?;
    let mut reply = project.answer()?;
    reply.set_text("name", &summary.name);
    reply.set("saved_revision", json!(project.session.saved_revision()?.0));
    reply.set("unsaved_changes", json!(project.has_unsaved_changes()?));
    reply.set("edits_allowed", json!(project.permission == Permission::Edit));
    reply.set("exports_allowed", json!(project.export_dir.is_some()));
    reply.set("library_count", json!(summary.libraries.len()));
    let technology = summary.technology.map(|lock| {
        let mut technology = Map::new();
        put_text(&mut technology, "name", &lock.name);
        put_text(&mut technology, "version", &lock.version);
        put_text(&mut technology, "sha256", &lock.sha256);
        let loaded = project.session.technology().ok();
        technology.insert("loaded".into(), json!(loaded.is_some()));
        if let Some(loaded) = loaded {
            put_text(&mut technology, "process", &loaded.process);
            technology.insert("grid_nm".into(), whole(loaded.grid.into()));
        }
        Value::Object(technology)
    });
    reply.set("technology", json!(technology));
    Ok(reply)
}

fn list_libraries(project: &mut Project, args: Args) -> Result<Reply> {
    let mut reply = project.answer()?;
    let last = args.after()?;
    let libraries = project.session.database()?.libraries().filter(|library| last.is_none_or(|last| library.id.0 > last));
    list_by_id(&mut reply, args, "libraries", libraries, |library| {
        let mut entry = Map::new();
        entry.insert("library_id".into(), json!(library.id.0));
        put_text(&mut entry, "name", &library.name);
        entry.insert("read_only".into(), json!(library.read_only));
        entry.insert("cell_count".into(), json!(library.cells.len()));
        (library.id.0, Value::Object(entry))
    })?;
    Ok(reply)
}

fn list_cells(project: &mut Project, args: Args) -> Result<Reply> {
    let mut reply = project.answer()?;
    let database = project.session.database()?;
    let library = database.library(LibraryId(args.id("library_id")?))?;
    let mut ids = match args.text_if_given("name")? {
        Some(name) => vec![database.find_cell(library.id, name)?],
        None => library.cells.clone(),
    };
    let last = args.after()?;
    ids.retain(|id| last.is_none_or(|last| id.0 > last));
    ids.sort_unstable();
    let cells = ids.into_iter().filter_map(|id| database.cell(id).ok());
    list_by_id(&mut reply, args, "cells", cells, |cell| {
        let views = cell.views.iter().filter_map(|&id| database.view(id).ok());
        let mut entry = Map::new();
        entry.insert("cell_id".into(), json!(cell.id.0));
        put_text(&mut entry, "name", &cell.name);
        entry.insert("views".into(), views.map(|view| json!({"view_id": view.id.0, "kind": view.kind})).collect());
        (cell.id.0, Value::Object(entry))
    })?;
    Ok(reply)
}

fn inspect_cell(project: &mut Project, args: Args) -> Result<Reply> {
    let mut reply = project.answer()?;
    let database = project.session.database()?;
    let cell = database.cell(CellId(args.id("cell_id")?))?;
    let library = database.library(cell.library)?;
    reply.set("cell_id", json!(cell.id.0));
    reply.set_text("name", &cell.name);
    reply.set("library_id", json!(library.id.0));
    reply.set_text("library_name", &library.name);
    reply.set("library_read_only", json!(library.read_only));
    let views = cell.views.iter().map(|&id| database.view(id)).collect::<Result<Vec<_>>>()?;
    let show = |view: &&CellView| {
        let mut entry = json!({
            "view_id": view.id.0, "kind": view.kind, "shape_count": view.shapes.len(), "instance_count": view.instances.len(),
            "net_count": view.nets.len(), "port_count": view.ports.len(),
        });
        if view.kind == ViewKind::Layout && !(view.shapes.is_empty() && view.instances.is_empty()) {
            match bounds(database, view.id) {
                Ok(bounds) => entry["bounds"] = rect(&bounds),
                Err(refusal) => entry["bounds_unknown"] = json!(super::cut_message(&refusal.to_string())),
            }
        }
        entry
    };
    reply.set("views", views.iter().map(show).collect());
    Ok(reply)
}

/// The bounds of a layout with everything placed in it, unless finding them could exhaust the stack or
/// keep the server busy for long.
fn bounds(database: &Database, view: ViewId) -> Result<Rect> {
    const WHAT: &str = "mcp::bounds";
    let hierarchy = database.hierarchy(view)?;
    let depth = hierarchy.last().map_or(0, |&(_, depth)| depth);
    if depth > MAX_BOUNDED_DEPTH {
        return Err(Refusal::unsupported(WHAT, format!("cells are placed {depth} levels deep, more than the limit of {MAX_BOUNDED_DEPTH}")));
    }
    let mut work = 0_u64;
    for (cell, _) in hierarchy {
        if let Some(layout) = database.find_view(cell, ViewKind::Layout)? {
            for shape in database.view(layout)?.shapes.values() {
                if let Geometry::Path(path) = &shape.geometry {
                    work = work.saturating_add((path.points.len() as u64).saturating_pow(2) / 2);
                }
            }
        }
    }
    if work > MAX_BOUNDS_WORK {
        return Err(Refusal::unsupported(WHAT, "the wires have too many points to find their outlines here"));
    }
    database.bounding_box(view)
}

fn list_instances(project: &mut Project, args: Args) -> Result<Reply> {
    let mut reply = project.answer()?;
    let view = project.session.database()?.view(ViewId(args.id("view_id")?))?;
    let instances = view.instances.range(after(args, InstanceId)?).map(|(_, instance)| instance);
    list_by_id(&mut reply, args, "instances", instances, |instance| (instance.id.0, show_instance(instance)))?;
    Ok(reply)
}

fn show_instance(instance: &Instance) -> Value {
    /// Keeps an entry with many or long parameters well inside one answer.
    const PARAMETER_BYTES: usize = 8 * 1024;
    let mut entry = Map::new();
    entry.insert("instance_id".into(), json!(instance.id.0));
    put_text(&mut entry, "name", &instance.name);
    entry.insert("master_cell_id".into(), json!(instance.master.0));
    entry.insert("offset_nm".into(), point_value(instance.transform.offset));
    entry.insert("rotation_deg".into(), json!(90 * u16::from(instance.transform.rotation.quarter_turns())));
    entry.insert("mirror_x".into(), json!(instance.transform.mirror_x));
    if let Some(array) = instance.array {
        entry.insert("columns".into(), json!(array.columns));
        entry.insert("rows".into(), json!(array.rows));
        entry.insert("column_pitch_nm".into(), point_value(array.column_pitch));
        entry.insert("row_pitch_nm".into(), point_value(array.row_pitch));
    }
    if !instance.parameters.is_empty() {
        let mut parameters = Reply::new();
        let page = parameters.list("parameters", usize::MAX, PARAMETER_BYTES, &instance.parameters, |(name, value)| {
            let mut parameter = Map::new();
            put_text(&mut parameter, "name", name);
            put_text(&mut parameter, "value", value);
            Value::Object(parameter)
        });
        if page.more {
            parameters.set("parameter_count", json!(instance.parameters.len()));
        }
        entry.extend(parameters.into_members());
    }
    Value::Object(entry)
}

fn list_shapes(project: &mut Project, args: Args) -> Result<Reply> {
    let mut reply = project.answer()?;
    let view = project.session.database()?.view(ViewId(args.id("view_id")?))?;
    let layer = args.layer_if_given("layer_id")?;
    let area = args.find("area").map(|_| args.rect("area")).transpose()?;
    if area.is_some_and(|area| area.min.x > area.max.x || area.min.y > area.max.y) {
        return Err(Refusal::invalid("mcp::list_shapes", "the area is inverted: min_nm is its lower left and max_nm its upper right corner"));
    }
    let in_area = |shown: &Shape| match (area, bounds_within(&shown.geometry, MAX_LISTED_POINTS)) {
        (Some(area), Ok(bounds)) => bounds.intersects(&area).unwrap_or(true),
        _ => true,
    };
    let shapes = view.shapes.range(after(args, ShapeId)?).map(|(_, shape)| shape);
    let shapes = shapes.filter(|shape| layer.is_none_or(|layer| shape.layer == layer)).filter(|shape| in_area(shape));
    reply.set("placed_instance_count", json!(view.instances.len()));
    list_by_id(&mut reply, args, "shapes", shapes, |entry| (entry.id.0, shape(entry, MAX_LISTED_POINTS)))?;
    Ok(reply)
}

fn get_shape(project: &mut Project, args: Args) -> Result<Reply> {
    let mut reply = project.answer()?;
    let (view, id) = (ViewId(args.id("view_id")?), ShapeId(args.id("shape_id")?));
    let found = project.session.database()?.view(view)?.shapes.get(&id);
    let found = found.ok_or_else(|| Refusal::invalid("mcp::get_shape", format!("no shape {id:?} in {view:?}")))?;
    let shown = shape(found, MAX_POINTS);
    let long = shown.get("geometry_omitted").is_some();
    reply.set("shape", shown);
    if long {
        list_by_position(&mut reply, args, "points_nm", outline(&found.geometry).iter(), |&&point| point_value(point))?;
    }
    Ok(reply)
}

fn list_off_grid(project: &mut Project, args: Args) -> Result<Reply> {
    let mut reply = project.answer()?;
    let id = ViewId(args.id("view_id")?);
    let found = project.session.off_grid_shapes(id)?;
    reply.set("grid_nm", whole(project.session.technology()?.grid.into()));
    reply.set("off_grid_count", json!(found.len()));
    reply.set("placed_instance_count", json!(project.session.database()?.view(id)?.instances.len()));
    let last = args.after()?;
    let rest = found.into_iter().filter(|shape| last.is_none_or(|last| shape.0 > last));
    list_by_id(&mut reply, args, "shape_ids", rest, |shape| (shape.0, json!(shape.0)))?;
    Ok(reply)
}

fn measure(project: &mut Project, args: Args) -> Result<Reply> {
    let (from, to) = (args.point("from_nm")?, args.point("to_nm")?);
    let squared = measure_squared(from, to)?;
    let floor = squared.isqrt();
    let mut reply = project.answer()?;
    reply.set("dx_nm", whole(i128::from(to.x) - i128::from(from.x)));
    reply.set("dy_nm", whole(i128::from(to.y) - i128::from(from.y)));
    reply.set("distance_squared_nm2", whole(squared));
    reply.set("distance_rounded_down_nm", whole(floor));
    reply.set("distance_is_whole", json!(floor * floor == squared));
    Ok(reply)
}

fn list_nets(project: &mut Project, args: Args) -> Result<Reply> {
    let mut reply = project.answer()?;
    let view = project.session.database()?.view(ViewId(args.id("view_id")?))?;
    list_by_id(&mut reply, args, "nets", view.nets.range(after(args, NetId)?), |(id, net)| {
        let mut entry = Map::new();
        entry.insert("net_id".into(), json!(id.0));
        put_text(&mut entry, "name", &net.name);
        entry.insert("global".into(), json!(net.global));
        (id.0, Value::Object(entry))
    })?;
    Ok(reply)
}

fn list_ports(project: &mut Project, args: Args) -> Result<Reply> {
    let mut reply = project.answer()?;
    let view = project.session.database()?.view(ViewId(args.id("view_id")?))?;
    list_by_id(&mut reply, args, "ports", view.ports.range(after(args, PortId)?), |(id, port)| {
        let mut entry = Map::new();
        entry.insert("port_id".into(), json!(id.0));
        put_text(&mut entry, "name", &port.name);
        entry.insert("net_id".into(), json!(port.net.0));
        entry.insert("direction".into(), json!(port.direction));
        (id.0, Value::Object(entry))
    })?;
    Ok(reply)
}

fn list_layers(project: &mut Project, args: Args) -> Result<Reply> {
    let mut reply = project.answer()?;
    let layers = &project.session.technology()?.layers;
    reply.set("layer_count", json!(layers.len()));
    list_by_position(&mut reply, args, "layers", layers.iter(), |layer| {
        let purpose = match layer.purpose {
            LayerPurpose::Drawing => "drawing",
            LayerPurpose::Pin => "pin",
            LayerPurpose::Label => "label",
            LayerPurpose::Blockage => "blockage",
            LayerPurpose::Fill => "fill",
            LayerPurpose::Marker => "marker",
        };
        let mut entry = Map::new();
        entry.insert("layer_id".into(), json!(layer.id.0));
        put_text(&mut entry, "name", &layer.name);
        entry.insert("purpose".into(), json!(purpose));
        entry.insert("conducting".into(), json!(layer.conducting));
        entry.insert("gds_layer".into(), json!(layer.gds.layer));
        entry.insert("gds_datatype".into(), json!(layer.gds.datatype));
        if let Some(conductor) = layer.conductor {
            entry.insert("conductor_layer_id".into(), json!(conductor.0));
        }
        Value::Object(entry)
    })?;
    Ok(reply)
}

fn list_rules(project: &mut Project, args: Args) -> Result<Reply> {
    let mut reply = project.answer()?;
    let rules = &project.session.technology()?.rules;
    reply.set("rule_count", json!(rules.len()));
    list_by_position(&mut reply, args, "rules", rules.iter(), |rule| show_rule(rule))?;
    Ok(reply)
}

fn show_rule(rule: &Rule) -> Value {
    let mut entry = Map::new();
    put_text(&mut entry, "rule_id", &rule.id);
    let word = |permission: &pdk::Permission| match permission {
        pdk::Permission::Forbidden => "forbidden",
        pdk::Permission::Allowed => "allowed",
    };
    let (kind, limits) = match &rule.rule {
        DesignRule::MinWidth { layer, width } => ("min_width", json!({"layer_id": layer.0, "width_nm": whole((*width).into())})),
        // Without another layer, the rule is about shapes on the same one.
        DesignRule::MinSpacing { layer, other: None, spacing, .. } => {
            ("min_spacing", json!({"layer_id": layer.0, "spacing_nm": whole((*spacing).into())}))
        }
        DesignRule::MinSpacing { layer, other: Some(other), overlap, spacing } => {
            ("min_spacing", json!({"layer_id": layer.0, "other_layer_id": other.0, "overlap": word(overlap), "spacing_nm": whole((*spacing).into())}))
        }
        DesignRule::MinEnclosure { inner, outer, inner_beside_outer, enclosure } => (
            "min_enclosure",
            json!({
                "inner_layer_id": inner.0, "outer_layer_id": outer.0, "inner_beside_outer": word(inner_beside_outer),
                "enclosure_nm": whole((*enclosure).into()),
            }),
        ),
        DesignRule::MinExtension { layer, over, extension } => {
            ("min_extension", json!({"layer_id": layer.0, "over_layer_id": over.0, "extension_nm": whole((*extension).into())}))
        }
        DesignRule::MinArea { layer, area_nm2 } => ("min_area", json!({"layer_id": layer.0, "area_nm2": whole(*area_nm2)})),
        DesignRule::Density { layer, min_percent, max_percent, window } => {
            ("density", json!({"layer_id": layer.0, "min_percent": min_percent, "max_percent": max_percent, "window_nm": whole((*window).into())}))
        }
        DesignRule::Unsupported { description } => {
            put_text(&mut entry, "description", description);
            ("unsupported", json!({}))
        }
    };
    entry.insert("kind".into(), json!(kind));
    if let Value::Object(limits) = limits {
        entry.extend(limits);
    }
    Value::Object(entry)
}

fn audit_log(project: &mut Project, args: Args) -> Result<Reply> {
    let mut reply = project.answer()?;
    let log = project.session.audit_log()?;
    reply.set("entry_count", json!(log.len()));
    list_by_position(&mut reply, args, "entries", log.iter(), |entry| {
        let action = match entry.action {
            AuditAction::Commit => "commit",
            AuditAction::Undo => "undo",
            AuditAction::Redo => "redo",
        };
        let mut shown = Map::new();
        shown.insert("revision".into(), json!(entry.revision.0));
        shown.insert("action".into(), json!(action));
        put_text(&mut shown, "label", &entry.label);
        match &entry.origin {
            Origin::Person => shown.insert("origin".into(), json!("person")),
            Origin::Agent { client } => {
                put_text(&mut shown, "origin_name", client);
                shown.insert("origin".into(), json!("agent"))
            }
            Origin::Script { name } => {
                put_text(&mut shown, "origin_name", name);
                shown.insert("origin".into(), json!("script"))
            }
        };
        Value::Object(shown)
    })?;
    Ok(reply)
}
