//! Changing the design: every editing tool with a success and a refusal, stale revisions, undo, saving
//! and the read-only level.

use siliconcraft_commands::{AuditAction, Created};
use siliconcraft_database::{InstanceId, NetId, PortDirection, PortId};
use siliconcraft_engine::{Command, Origin, Transaction};

use super::*;

/// The ID of the one object that an edit created.
fn created(answer: &Value, kind: &str) -> u64 {
    assert_eq!((&answer["changed"], &answer["created_count"], &answer["created"][0]["kind"]), (&json!(true), &json!(1), &json!(kind)), "{answer}");
    answer["created"][0]["id"].as_u64().unwrap()
}

/// A tool that is one command, arguments for it, the command they stand for, and arguments that match
/// the schema and that the design refuses.
type CommandCase = (&'static str, Value, Command, Value);

fn every_command(sample: &Sample, instance: InstanceId, net: NetId, port: PortId) -> Vec<CommandCase> {
    let Sample { library, top, view, leaf, .. } = *sample;
    let shape = sample.shapes[1];
    let path = json!({"path": {"points_nm": [[0, 0], [0, 9]], "width_nm": 4, "end": "half_width"}});
    let bow = json!({"rect": {"min_nm": [5, 0], "max_nm": [0, 5]}});
    let transform = Transform { mirror_x: true, rotation: Rotation::R270, offset: p(-7, 9) };
    let array = ArraySpec { columns: 4, rows: 1, column_pitch: p(100, 1), row_pitch: p(0, 200) };
    vec![
        ("library.create", json!({"name": "digital"}), Command::CreateLibrary { name: "digital".into() }, json!({"name": "analog"})),
        (
            "library.create_cell",
            json!({"library_id": library.0, "name": "NEW"}),
            Command::CreateCell { library, name: "NEW".into() },
            json!({"library_id": library.0, "name": "TOP"}),
        ),
        (
            "cell.add_view",
            json!({"cell_id": top.0, "kind": "extracted_netlist"}),
            Command::AddView { cell: top, kind: ViewKind::ExtractedNetlist },
            json!({"cell_id": top.0, "kind": "layout"}),
        ),
        (
            "layout.create_shape",
            json!({"view_id": view.0, "layer_id": 12, "geometry": path}),
            Command::AddShape { view, layer: LayerId(12), geometry: wire(vec![p(0, 0), p(0, 9)], 4, PathEnd::HalfWidth) },
            json!({"view_id": view.0, "layer_id": 12, "geometry": bow}),
        ),
        (
            "layout.set_shape_geometry",
            json!({"view_id": view.0, "shape_id": shape.0, "geometry": {"rect": {"min_nm": [-3, -4], "max_nm": [5, 6.0]}}}),
            Command::SetShapeGeometry { view, shape, geometry: rect(-3, -4, 5, 6) },
            json!({"view_id": view.0, "shape_id": 999, "geometry": {"rect": {"min_nm": [0, 0], "max_nm": [5, 5]}}}),
        ),
        (
            "layout.set_shape_layer",
            json!({"view_id": view.0, "shape_id": shape.0, "layer_id": 4_294_967_295_u32}),
            Command::SetShapeLayer { view, shape, layer: LayerId(u32::MAX) },
            json!({"view_id": 999, "shape_id": shape.0, "layer_id": 12}),
        ),
        (
            "layout.remove_shape",
            json!({"view_id": view.0, "shape_id": shape.0}),
            Command::RemoveShape { view, shape },
            json!({"view_id": view.0, "shape_id": leaf.0}),
        ),
        (
            "cell.place_instance",
            json!({"view_id": view.0, "master_cell_id": leaf.0, "name": "u1", "offset_nm": [3, 4]}),
            Command::PlaceInstance { view, master: leaf, name: "u1".into(), transform: Transform { offset: p(3, 4), ..Transform::default() } },
            json!({"view_id": view.0, "master_cell_id": top.0, "name": "u1", "offset_nm": [3, 4]}),
        ),
        (
            "cell.place_array",
            json!({
                "view_id": view.0, "master_cell_id": leaf.0, "name": "u2", "offset_nm": [-7, 9], "rotation_deg": 270, "mirror_x": true,
                "columns": 4, "rows": 1, "column_pitch_nm": [100, 1], "row_pitch_nm": [0, 200],
            }),
            Command::PlaceArray { view, master: leaf, name: "u2".into(), transform, array },
            json!({
                "view_id": view.0, "master_cell_id": leaf.0, "name": "pads", "offset_nm": [0, 0],
                "columns": 4, "rows": 1, "column_pitch_nm": [100, 1], "row_pitch_nm": [0, 200],
            }),
        ),
        (
            "cell.move_instance",
            json!({"view_id": view.0, "instance_id": instance.0, "offset_nm": [-7, 9], "rotation_deg": 270, "mirror_x": true}),
            Command::MoveInstance { view, instance, transform },
            json!({"view_id": view.0, "instance_id": 999, "offset_nm": [0, 0], "rotation_deg": 0, "mirror_x": false}),
        ),
        (
            "cell.remove_instance",
            json!({"view_id": view.0, "instance_id": instance.0}),
            Command::RemoveInstance { view, instance },
            json!({"view_id": view.0, "instance_id": shape.0}),
        ),
        (
            "cell.set_parameter",
            json!({"view_id": view.0, "instance_id": instance.0, "name": "w", "value": " 2u"}),
            Command::SetParameter { view, instance, name: "w".into(), value: " 2u".into() },
            json!({"view_id": view.0, "instance_id": 999, "name": "w", "value": ""}),
        ),
        (
            "net.create",
            json!({"view_id": view.0, "name": "vdd"}),
            Command::CreateNet { view, name: "vdd".into() },
            json!({"view_id": view.0, "name": "vss"}),
        ),
        (
            "net.assign_shape",
            json!({"view_id": view.0, "shape_id": shape.0, "net_id": net.0}),
            Command::AssignNet { view, shape, net: Some(net) },
            json!({"view_id": view.0, "shape_id": shape.0, "net_id": 999}),
        ),
        (
            "port.create",
            json!({"view_id": view.0, "name": "in", "net_id": net.0, "direction": "in_out"}),
            Command::CreatePort { view, name: "in".into(), net, direction: PortDirection::InOut },
            json!({"view_id": view.0, "name": "vss", "net_id": net.0, "direction": "ground"}),
        ),
        (
            "port.remove",
            json!({"view_id": view.0, "port_id": port.0}),
            Command::RemovePort { view, port },
            json!({"view_id": view.0, "port_id": net.0}),
        ),
    ]
}

/// A saved sample with a net and a port, and the arguments of [`every_command`] for it.
fn command_bench() -> (Scratch, Sample, Vec<CommandCase>) {
    let (scratch, mut sample) = (Scratch::new(), sample());
    let instance = *sample.database.view(sample.view).unwrap().instances.keys().next().unwrap();
    let net = sample.database.create_net(sample.view, "vss").unwrap();
    let port = sample.database.create_port(sample.view, "vss", net, PortDirection::Ground).unwrap();
    scratch.save(&sample.database);
    let commands = every_command(&sample, instance, net, port);
    (scratch, sample, commands)
}

/// Every command tool does what the command of its name does, in the agent's name, and undoes in one
/// step. The same call in a transaction previews and commits the same change.
#[test]
fn each_command_tool_runs_the_command_of_its_name() {
    let (scratch, sample, commands) = command_bench();
    let tools: Vec<_> = all().filter(|tool| matches!(tool.run, Run::Command(_))).map(|tool| tool.name).collect();
    assert_eq!(commands.iter().map(|(name, ..)| *name).collect::<Vec<_>>(), tools);
    for (name, arguments, command, refused) in commands {
        assert_eq!(command.name().unwrap(), name);
        let client = scratch.serve(Permission::Edit);
        let (before, base) = (client.content(), client.revision());

        let mut direct = Session::open(&scratch.0.join("project")).unwrap();
        let origin = Origin::Agent { client: "layout agent".into() };
        let changes = direct.execute(Transaction { label: name.into(), origin, base: Revision(base), commands: vec![command] }).unwrap();

        let transaction = json!({"label": "one edit", "commands": [{name: arguments}]});
        let preview = client.edit("transaction.preview", transaction.clone());
        assert_eq!((&preview["preview"], &preview["warnings"], client.revision()), (&json!(true), &json!([]), base));
        assert_eq!(client.content(), before);

        let answer = client.edit(name, arguments);
        assert_eq!(client.design(Clone::clone), *direct.database().unwrap(), "{name}");
        assert_eq!(client.0.borrow().tools().session.audit_log().unwrap(), direct.audit_log().unwrap());
        assert_eq!((&answer["revision"], &answer["changed"], &answer["unsaved_changes"]), (&json!(changes.revision.0), &json!(true), &json!(true)));
        assert_eq!(answer["changed_cell_ids"], json!(changes.cells));
        assert_eq!(answer["changed_view_ids"], json!(changes.views));
        assert_eq!((&answer["changed_cell_count"], &answer["changed_view_count"]), (&json!(changes.cells.len()), &json!(changes.views.len())));
        let object = |created: &Created| match *created {
            Created::Library(id) => ("library", id.0),
            Created::Cell(id) => ("cell", id.0),
            Created::View(id) => ("view", id.0),
            Created::Shape(id) => ("shape", id.0),
            Created::Instance(id) => ("instance", id.0),
            Created::Net(id) => ("net", id.0),
            Created::Port(id) => ("port", id.0),
        };
        let objects: Vec<_> = changes.created.iter().map(object).collect();
        let listed: Vec<_> =
            answer["created"].as_array().unwrap().iter().map(|entry| (entry["kind"].as_str().unwrap(), entry["id"].as_u64().unwrap())).collect();
        assert_eq!(listed, objects);
        assert_eq!((&preview["revision"], &preview["revision_after"]), (&json!(base), &answer["revision"]), "{name}");
        for member in ["created", "created_count", "changed_cell_ids", "changed_view_ids"] {
            assert_eq!(preview[member], answer[member], "{name}: {member}");
        }

        let after = client.content();
        assert_ne!(after, before);
        assert_eq!(client.edit("history.undo", json!({}))["changed"], true);
        assert_eq!(client.content(), before, "{name}");
        // The identifiers of the undone edit are not used again, so only the rest is comparable.
        let committed = client.edit("transaction.commit", transaction);
        assert_eq!(committed["created_count"], answer["created_count"]);

        let (revision, content) = (client.revision(), client.content());
        assert_eq!(client.refused_edit(name, refused).0, "invalid", "{name}");
        assert_eq!((client.revision(), client.content()), (revision, content));
    }
    assert_eq!(scratch.saved(), sample.database, "nothing is saved without project.save");
}

/// Every edit needs the current revision. A stale one is a conflict, also for undo, redo and saving,
/// and one that names a later revision too.
#[test]
fn an_edit_against_another_revision_is_a_conflict_and_changes_nothing() {
    let (scratch, sample, commands) = command_bench();
    let client = scratch.serve(Permission::Edit);
    let mut calls: Vec<_> = commands.into_iter().map(|(name, arguments, ..)| (name, arguments)).collect();
    let (view, shapes) = (sample.view.0, sample.shapes[..2].iter().map(|shape| shape.0).collect::<Vec<_>>());
    // No schematic is needed: the revision is checked before anything else.
    let edit = |more: Value| {
        let mut arguments = json!({"view_id": view});
        arguments.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        arguments
    };
    calls.extend([
        ("schematic.create", json!({"library_id": sample.library.0, "cell_name": "NEW"})),
        ("schematic.commit_edits", edit(json!({"label": "x", "edits": [{"schematic.add_junction": {"at": [0, 0]}}]}))),
        ("schematic.place_device", edit(json!({"device": "nmos", "name": "M1", "offset": [0, 0]}))),
        ("schematic.place_cell", edit(json!({"master_cell_id": sample.leaf.0, "name": "X1", "offset": [0, 0]}))),
        ("schematic.move_instance", edit(json!({"instance": "M1", "offset": [0, 0]}))),
        ("schematic.set_parameters", edit(json!({"instance": "M1", "parameters": [{"name": "w", "value": "1u"}]}))),
        ("schematic.draw_wire", edit(json!({"from": [0, 0], "to": [100, 0]}))),
        ("schematic.add_label", edit(json!({"name": "a", "at": [0, 0]}))),
        ("schematic.add_junction", edit(json!({"at": [0, 0]}))),
        ("schematic.add_port", edit(json!({"name": "a", "direction": "input", "at": "M1.d"}))),
        ("schematic.remove_objects", edit(json!({"shape_ids": [1]}))),
        ("schematic.generate_symbol", edit(json!({}))),
        ("transaction.commit", json!({"label": "x", "commands": [{"library.create": {"name": "other"}}]})),
        ("transaction.preview", json!({"label": "x", "commands": [{"library.create": {"name": "other"}}]})),
        ("layout.align_shapes", json!({"view_id": view, "shape_ids": shapes, "edge": "left"})),
        ("layout.snap_shapes", json!({"view_id": view, "shape_ids": shapes})),
        ("layout.combine_layers", json!({"view_id": view, "left_layer_id": 12, "right_layer_id": 12, "operation": "union", "output_layer_id": 9})),
        ("history.undo", json!({})),
        ("history.redo", json!({})),
        ("project.save", json!({})),
    ]);
    let editing: Vec<_> = all().filter(|tool| tool.run.is_edit()).map(|tool| tool.name).collect();
    assert_eq!(calls.iter().map(|(name, _)| *name).collect::<Vec<_>>(), editing);

    let stale = client.revision();
    // One step to undo and one to redo, which the stale calls must not take.
    client.edit("library.create", json!({"name": "first"}));
    client.edit("library.create", json!({"name": "second"}));
    client.edit("history.undo", json!({}));
    let (current, content, log) = (client.revision(), client.content(), client.call("history.audit_log", json!({})));
    for (name, mut arguments) in calls {
        for base in [stale, current - 1, current + 1] {
            arguments["base_revision"] = json!(base);
            let (text, _) = client.text(name, &arguments);
            let answer: Value = serde_json::from_str(&text).unwrap();
            assert_eq!((&answer["error"]["kind"], &answer["revision"]), (&json!("conflict"), &json!(current)), "{name}: {text}");
            let reason = format!("against revision {base}, and the design is at revision {current}");
            assert!(answer["error"]["message"].as_str().unwrap().contains(&reason), "{text}");
        }
        assert_eq!((client.revision(), client.content()), (current, content.clone()), "{name}");
    }
    assert_eq!(client.call("history.audit_log", json!({})), log);
    assert_eq!(scratch.saved(), sample.database);
}

/// The person decides whether the agent may edit. An editing tool that is called anyway says so, and
/// neither the design nor the project folder changes.
#[test]
fn a_read_only_server_refuses_every_edit() {
    let (scratch, sample, commands) = command_bench();
    let client = scratch.serve(Permission::ReadOnly);
    let before = client.content();
    for tool in all().filter(|tool| tool.run.is_edit()) {
        let arguments = commands.iter().find(|(name, ..)| *name == tool.name).map_or(json!({}), |(_, arguments, ..)| arguments.clone());
        let (kind, message) = client.refused_edit(tool.name, arguments);
        assert_eq!(kind, "not_permitted", "{}", tool.name);
        assert!(message.contains("read-only") && message.contains("--edit"), "{message}");
    }
    assert_eq!(client.content(), before);
    assert_eq!(scratch.saved(), sample.database);

    // Even without the protocol's own list, the project refuses.
    let mut project = Project::new(Session::open(&scratch.0.join("project")).unwrap(), Permission::ReadOnly, None).unwrap();
    let arguments = json!({"name": "x", "base_revision": client.revision()});
    for (tool, option) in [("library.create", "--edit"), ("export.write_gds", "--export-dir"), ("schematic.create_device", "unknown tool")] {
        let refusal = project.run(tool, crate::tools::args::Args(arguments.as_object().unwrap())).err().unwrap();
        assert!(refusal.to_string().contains(option), "{refusal}");
    }
    let unlisted = Client::new(project);
    assert!(unlisted.refused("export.write_gds", json!({})).1.contains("--export-dir"));
}

/// The server tells agents to base an edit on the `revision` of the last answer. That holds after a
/// preview too, so what it shows can be committed, and a preview never vouches for a design that
/// another edit has changed since.
#[test]
fn an_edit_can_be_based_on_the_answer_to_a_preview() {
    let (_scratch, sample, client) = sample_client(Permission::Edit);
    let base = client.revision();
    let shapes = |count: u64| {
        let square = json!({"rect": {"min_nm": [0, 0], "max_nm": [9, 9]}});
        let command = json!({"layout.create_shape": {"view_id": sample.view.0, "layer_id": 11, "geometry": square}});
        json!({"label": "pads", "commands": vec![command; count as usize]})
    };
    let based_on = |mut arguments: Value, answer: &Value| {
        arguments["base_revision"] = answer["revision"].clone();
        arguments
    };
    let first = client.edit("transaction.preview", shapes(1));
    assert_eq!((&first["revision"], &first["revision_after"]), (&json!(base), &json!(base + 1)));
    // Another edit brings the design to the revision that the preview would have made.
    client.edit("library.create", json!({"name": "other"}));
    assert_eq!(client.refused("transaction.commit", based_on(shapes(1), &first)).0, "conflict");

    let preview = client.edit("transaction.preview", shapes(3));
    let committed = client.call("transaction.commit", based_on(shapes(3), &preview));
    assert_eq!((&committed["revision"], &committed["created"]), (&preview["revision_after"], &preview["created"]));
}

/// Null is a value here, and not the same as leaving the net out.
#[test]
fn a_shape_is_untied_from_its_net_with_null() {
    let (_scratch, sample, client) = sample_client(Permission::Edit);
    let (view, shape) = (sample.view.0, sample.shapes[0].0);
    let net = created(&client.edit("net.create", json!({"view_id": view, "name": "vdd"})), "net");
    let counts = client.call("cell.inspect", json!({"cell_id": sample.top.0}))["views"][0].clone();
    assert_eq!((&counts["net_count"], &counts["port_count"]), (&json!(1), &json!(0)));
    let port = created(&client.edit("port.create", json!({"view_id": view, "name": "supply", "net_id": net, "direction": "supply"})), "port");
    assert_eq!(client.call("net.list", json!({"view_id": view}))["nets"], json!([{"net_id": net, "name": "vdd", "global": false}]));
    let ports = json!([{"port_id": port, "name": "supply", "net_id": net, "direction": "supply"}]);
    assert_eq!(client.call("port.list", json!({"view_id": view}))["ports"], ports);
    let shown = || client.call("layout.get_shape", json!({"view_id": view, "shape_id": shape}))["shape"].get("net_id").cloned();
    client.edit("net.assign_shape", json!({"view_id": view, "shape_id": shape, "net_id": net}));
    assert_eq!(shown(), Some(json!(net)));
    assert_eq!(client.refused_edit("net.assign_shape", json!({"view_id": view, "shape_id": shape})).0, "invalid_arguments");
    client.edit("net.assign_shape", json!({"view_id": view, "shape_id": shape, "net_id": null}));
    assert_eq!(shown(), None);
}

#[test]
fn a_transaction_is_all_or_nothing_and_one_undo_step() {
    let (_scratch, sample, client) = sample_client(Permission::Edit);
    let (view, before) = (sample.view.0, client.content());
    let square =
        |x: i64| json!({"layout.create_shape": {"view_id": view, "layer_id": 11, "geometry": {"rect": {"min_nm": [x, 0], "max_nm": [x + 9, 9]}}}});
    let commands = json!([square(0), {"layout.remove_shape": {"view_id": view, "shape_id": sample.shapes[0].0}}, square(50)]);
    let answer = client.edit("transaction.commit", json!({"label": "Swap a pad", "commands": commands}));
    assert_eq!((&answer["created_count"], &answer["changed_cell_ids"]), (&json!(2), &json!([sample.top.0])));
    let entry = &client.call("history.audit_log", json!({}))["entries"][0];
    let revision = client.revision();
    let expected = json!({"revision": revision, "action": "commit", "label": "Swap a pad", "origin": "agent", "origin_name": "layout agent"});
    assert_eq!(*entry, expected);
    client.edit("history.undo", json!({}));
    assert_eq!(client.content(), before);

    let bad = json!([square(0), {"layout.remove_shape": {"view_id": view, "shape_id": 999}}]);
    for tool in ["transaction.commit", "transaction.preview"] {
        let (kind, message) = client.refused_edit(tool, json!({"label": "x", "commands": bad}));
        assert!(kind == "invalid" && message.contains("command 2 of 2 (layout.remove_shape): no shape ShapeId(999)"), "{message}");
    }
    assert_eq!(client.content(), before);
    let unchanged = json!([{"layout.set_shape_layer": {"view_id": view, "shape_id": sample.shapes[0].0, "layer_id": 11}}]);
    let preview = client.edit("transaction.preview", json!({"label": "x", "commands": unchanged}));
    assert!(preview["warnings"][0].as_str().unwrap().contains("changes nothing"), "{preview}");
    assert_eq!(client.edit("transaction.commit", json!({"label": "x", "commands": unchanged}))["changed"], false);

    let many = |count: usize| json!({"label": "many", "commands": (0..count).map(|x| square(x as i64)).collect::<Vec<_>>()});
    let (kind, message) = client.refused_edit("transaction.commit", many(501));
    assert!(kind == "invalid_arguments" && message.contains("at most 500"), "{message}");
}

/// The largest transaction still names everything it created, with IDs as long as they get and with every
/// object in another cell. The lists of the cells and views it changed are cut for that.
#[test]
fn the_largest_transaction_names_all_it_created() {
    let scratch = Scratch::new();
    let limit = crate::tools::MAX_COUNTER;
    scratch.save(&Database::from_parts(DatabaseParts { next_id: limit, ..Database::new().unwrap().to_parts() }).unwrap());
    let client = scratch.serve(Permission::Edit);
    let library = created(&client.edit("library.create", json!({"name": "a"})), "library");
    let commit = |commands: Vec<Value>| {
        let answer = client.edit("transaction.commit", json!({"label": "many", "commands": commands}));
        let created = answer["created"].as_array().unwrap().iter().map(|entry| entry["id"].as_u64().unwrap()).collect::<Vec<_>>();
        assert_eq!((&answer["created_count"], created.len()), (&json!(commands.len()), commands.len()));
        (created, answer)
    };
    let (leaf, _) = commit(vec![json!({"library.create_cell": {"library_id": library, "name": "LEAF"}})]);
    let (cells, _) = commit((0..500).map(|index| json!({"library.create_cell": {"library_id": library, "name": format!("C{index}")}})).collect());
    let (views, _) = commit(cells.iter().map(|cell| json!({"cell.add_view": {"cell_id": cell, "kind": "layout"}})).collect());
    let place = |view: &u64| json!({"cell.place_instance": {"view_id": view, "master_cell_id": leaf[0], "name": "u", "offset_nm": [0, 0]}});
    let (_, answer) = commit(views.iter().map(place).collect());
    assert_eq!((&answer["created"][0]["kind"], &answer["created"][499]["id"]), (&json!("instance"), &json!(limit + 1501)));
    for (count, list, all) in [("changed_cell_count", "changed_cell_ids", cells), ("changed_view_count", "changed_view_ids", views)] {
        assert_eq!((&answer[count], &answer[list]), (&json!(500), &json!(all[..200])));
    }
}

#[test]
fn undo_and_redo_are_the_agents_and_stop_at_the_ends() {
    let (_scratch, _, client) = sample_client(Permission::Edit);
    let nothing = |answer: Value| {
        assert_eq!((&answer["changed"], &answer["revision"], &answer["created_count"]), (&json!(false), &json!(client.revision()), &json!(0)));
        assert!(answer.get("note").is_none(), "no step was dropped");
    };
    let left = |answer: &Value| (answer["undo_steps"].as_u64().unwrap(), answer["redo_steps"].as_u64().unwrap());
    nothing(client.edit("history.undo", json!({})));
    nothing(client.edit("history.redo", json!({})));
    let library = created(&client.edit("library.create", json!({"name": "a"})), "library");
    let edited = client.content();
    let undone = client.edit("history.undo", json!({}));
    assert_eq!((&undone["changed"], &undone["unsaved_changes"]), (&json!(true), &json!(true)));
    assert_eq!((left(&undone), undone.get("note")), ((0, 1), None));
    assert_ne!(client.content(), edited);
    assert_eq!(left(&client.edit("history.redo", json!({}))), (1, 0));
    assert_eq!(client.content(), edited);
    nothing(client.edit("history.redo", json!({})));
    let next = created(&client.edit("library.create", json!({"name": "b"})), "library");
    assert!(next > library, "an ID is never used again");
    let log = client.0.borrow().tools().session.audit_log().unwrap();
    assert_eq!(
        log.iter().map(|entry| entry.action).collect::<Vec<_>>(),
        [AuditAction::Commit, AuditAction::Undo, AuditAction::Redo, AuditAction::Commit]
    );
    assert!(log.iter().all(|entry| entry.origin == Origin::Agent { client: "layout agent".into() }));
    let shown = pages(&client, "history.audit_log", &json!({"limit": 3}), "entries");
    assert_eq!(shown.iter().map(Vec::len).collect::<Vec<_>>(), [3, 1]);
    assert_eq!(shown.concat().iter().map(|entry| entry["action"].as_str().unwrap()).collect::<Vec<_>>(), ["commit", "undo", "redo", "commit"]);
}

/// An agent that comes to the end of undo hears that older edits were dropped, and not before.
#[test]
fn undo_says_when_older_edits_were_dropped() {
    let (_scratch, _, client) = sample_client(Permission::Edit);
    for index in 0..203 {
        client.edit("library.create", json!({"name": format!("l{index}")}));
    }
    for left in (0..200).rev() {
        let undone = client.edit("history.undo", json!({}));
        assert_eq!((&undone["changed"], &undone["undo_steps"], undone.get("note").is_some()), (&json!(true), &json!(left), left == 0));
    }
    let ended = client.edit("history.undo", json!({}));
    let note = "3 earlier edits can no longer be undone: undo keeps at most 200 edits";
    assert_eq!(
        (&ended["changed"], &ended["undo_steps"], &ended["redo_steps"], &ended["note"]),
        (&json!(false), &json!(0), &json!(200), &json!(note))
    );
}

#[test]
fn aligning_and_snapping_say_which_shapes_moved() {
    let (scratch, sample, client) = sample_client(Permission::Edit);
    let view = sample.view.0;
    let ids: Vec<_> = sample.shapes.iter().map(|shape| shape.0).collect();
    let before = client.content();
    let align = |edge: &str| json!({"view_id": view, "shape_ids": [ids[1], ids[0], ids[2]], "edge": edge});
    // The selection spans x from 0 to 300 and y from 0 to 100.
    for (edge, moved) in [("left", vec![ids[1], ids[2]]), ("right", vec![ids[1], ids[0]]), ("top", vec![ids[1], ids[0]]), ("bottom", vec![ids[1]])] {
        let answer = client.edit("layout.align_shapes", align(edge));
        assert_eq!(answer["moved_shape_ids"], json!(moved), "{edge}");
        client.edit("history.undo", json!({}));
        assert_eq!(client.content(), before);
    }
    let centred = json!({"view_id": view, "shape_ids": [ids[0], ids[2]], "edge": "centre_x"});
    assert_eq!(client.edit("layout.align_shapes", centred.clone())["moved_shape_ids"], json!([ids[0], ids[2]]));
    assert_eq!(client.edit("layout.align_shapes", centred)["moved_shape_ids"], json!([]));
    client.edit("history.undo", json!({}));
    // Shape 1 is 53 nm high and would move by half a nanometre.
    let (kind, message) = client.refused_edit("layout.align_shapes", align("centre_y"));
    assert!(kind == "unsupported" && message.contains("not a whole nanometre"), "{message}");

    let snap = |shapes: &[u64]| json!({"view_id": view, "shape_ids": shapes});
    let answer = client.edit("layout.snap_shapes", snap(&[ids[0], ids[1]]));
    assert_eq!((&answer["moved_shape_ids"], &answer["changed"]), (&json!([ids[1]]), &json!(true)));
    client.design(|database| assert_eq!(database.view(sample.view).unwrap().shapes.get(&sample.shapes[1]).unwrap().geometry, rect(105, 5, 160, 60)));
    let (_, message) = client.refused_edit("layout.snap_shapes", snap(&[ids[1], ids[4]]));
    assert!(message.contains(&format!("{:?}", sample.shapes[4])), "{message}");
    for shapes in [&[ids[0], ids[0]][..], &[999]] {
        assert_eq!(client.refused_edit("layout.snap_shapes", snap(shapes)).0, "invalid");
    }

    client.edit("library.create", json!({"name": "unrelated"}));
    let mut database = client.design(Clone::clone);
    for shape in [sample.shapes[3], sample.shapes[4]] {
        database.remove_shape(sample.view, shape).unwrap();
    }
    let off = database.insert_shape(sample.view, LayerId(11), rect(1, 1, 9, 9)).unwrap().0;
    let next = database.insert_shape(sample.view, LayerId(11), rect(2, 2, 8, 8)).unwrap().0;
    scratch.save(&database);
    let client = scratch.serve(Permission::ReadOnly);
    let list = client.call("layout.list_off_grid_shapes", json!({"view_id": view, "limit": 1}));
    assert_eq!((&list["off_grid_count"], &list["shape_ids"], &list["next_after_id"]), (&json!(2), &json!([off]), &json!(off)));
    assert_eq!(pages(&client, "layout.list_off_grid_shapes", &json!({"view_id": view, "limit": 1}), "shape_ids").concat(), [json!(off), json!(next)]);
}

#[test]
fn combining_layers_adds_the_result_and_names_what_fits() {
    let scratch = Scratch::new();
    let mut database = Database::new().unwrap();
    let library = database.create_library("analog").unwrap();
    let cell = database.create_cell(library, "TOP").unwrap();
    let view = database.add_view(cell, ViewKind::Layout).unwrap();
    database.insert_shape(view, LayerId(11), rect(0, 0, 100, 100)).unwrap();
    database.insert_shape(view, LayerId(12), rect(40, 0, 160, 100)).unwrap();
    for column in 0..600 {
        database.insert_shape(view, LayerId(13), rect(10 * column, 0, 10 * column + 5, 5)).unwrap();
    }
    scratch.save(&database);
    let client = scratch.serve(Permission::Edit);
    let combine = |left: u32, right: u32, operation: &str| json!({"view_id": view.0, "left_layer_id": left, "right_layer_id": right, "operation": operation, "output_layer_id": 20});
    let result = |operation: &str| {
        let answer = client.edit("layout.combine_layers", combine(11, 12, operation));
        let shapes = client.call("layout.list_shapes", json!({"view_id": view.0, "layer_id": 20}));
        if answer["changed"] == true {
            client.edit("history.undo", json!({}));
        }
        shapes["shapes"].as_array().unwrap().iter().map(|shape| shape["bounds"].clone()).collect::<Vec<_>>()
    };
    let bounds = |x0: i64, x1: i64| json!({"min_nm": [x0, 0], "max_nm": [x1, 100]});
    assert_eq!(result("difference"), [bounds(0, 40)]);
    assert_eq!(result("intersection"), [bounds(40, 100)]);
    assert_eq!(result("union"), [bounds(0, 160)]);
    assert_eq!(result("xor"), [bounds(0, 40), bounds(100, 160)]);

    let first = client.call("layout.list_shapes", json!({"view_id": view.0, "layer_id": 13}));
    assert_eq!(first["shapes"].as_array().unwrap().len(), 100, "the page of a call that does not say how long");
    let answer = client.edit("layout.combine_layers", combine(13, 13, "union"));
    assert_eq!((&answer["created_count"], answer["created"].as_array().unwrap().len()), (&json!(600), 500));
    let last = &answer["created"][499]["id"];
    let rest = pages(&client, "layout.list_shapes", &json!({"view_id": view.0, "layer_id": 20, "after_id": last}), "shapes").concat();
    assert_eq!(rest.len(), 100, "the shapes that are not named can be listed");
    assert_eq!(client.edit("layout.combine_layers", combine(13, 13, "xor"))["changed"], false);
    assert_eq!(
        client
            .refused_edit(
                "layout.combine_layers",
                json!({"view_id": 999, "left_layer_id": 1, "right_layer_id": 1, "operation": "xor", "output_layer_id": 1})
            )
            .0,
        "invalid"
    );
}

/// Only project.save writes the project, and it never overwrites what another program saved.
#[test]
fn edits_are_in_memory_until_they_are_saved() {
    let (scratch, sample, client) = sample_client(Permission::Edit);
    client.edit("library.create", json!({"name": "digital"}));
    assert_eq!(scratch.saved(), sample.database);
    let state = client.call("project.inspect", json!({}));
    assert_eq!((&state["unsaved_changes"], &state["saved_revision"]), (&json!(true), &json!(sample.database.revision().unwrap().0)));
    let revision = client.revision();
    assert_eq!(client.edit("project.save", json!({})), json!({"revision": revision, "saved_revision": revision, "unsaved_changes": false}));
    assert_eq!(scratch.saved(), client.design(Clone::clone));

    client.edit("library.create", json!({"name": "mine"}));
    let mut other = Session::open(&scratch.0.join("project")).unwrap();
    let base = other.database().unwrap().revision().unwrap();
    let commands = vec![Command::CreateLibrary { name: "theirs".into() }];
    other.execute(Transaction { label: "x".into(), origin: Origin::Person, base, commands }).unwrap();
    other.save().unwrap();
    let (kind, message) = client.refused_edit("project.save", json!({}));
    assert!(kind == "conflict" && message.contains("differs from the one opened"), "{message}");
    assert_eq!(scratch.saved(), *other.database().unwrap());
}

/// A save can fail when the design is already saved, and when it is not. The agent is told which, and can edit on.
#[test]
fn a_save_that_fails_says_whether_the_design_is_saved() {
    for (failing, saved) in [("checked", false), ("committed", true)] {
        let (scratch, sample, client) = sample_client(Permission::Edit);
        let earlier = sample.database.revision().unwrap().0;
        client.edit("library.create", json!({"name": "digital"}));
        let revision = client.revision();
        let fail = move |step: &str| if step == failing { Err(siliconcraft_engine::Refusal::io("test", "disk removed")) } else { Ok(()) };
        let (kind, message) = storage::faults::during_saves(fail, || client.refused_edit("project.save", json!({})));
        let says = if saved { "the design is saved all the same" } else { "nothing was saved" };
        assert!(kind == "io" && message.contains(says), "{message}");
        let state = client.call("project.inspect", json!({}));
        assert_eq!(
            (&state["revision"], &state["saved_revision"], &state["unsaved_changes"]),
            (&json!(revision), &json!(if saved { revision } else { earlier }), &json!(!saved))
        );

        client.edit("library.create", json!({"name": "later"}));
        assert_eq!(client.edit("project.save", json!({}))["unsaved_changes"], false);
        assert_eq!(scratch.saved(), client.design(Clone::clone));
    }
}

/// Library settings hold for agents as they do for people.
#[test]
fn a_read_only_library_cannot_be_edited() {
    let (scratch, mut sample) = (Scratch::new(), sample());
    sample.database.set_read_only(sample.library, true).unwrap();
    scratch.save(&sample.database);
    let client = scratch.serve(Permission::Edit);
    assert_eq!(client.call("library.list", json!({}))["libraries"][0]["read_only"], true);
    let (_, message) = client.refused_edit("layout.remove_shape", json!({"view_id": sample.view.0, "shape_id": sample.shapes[0].0}));
    assert!(message.contains("read-only"), "{message}");
}
