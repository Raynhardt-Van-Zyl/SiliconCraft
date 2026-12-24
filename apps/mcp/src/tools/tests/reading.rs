//! Reading the design, the technology and the audit log.

use super::*;
use crate::protocol::MAX_EXACT;
use crate::tools::reply::Reply;

#[test]
fn the_project_and_its_hierarchy_are_described_by_id() {
    let (scratch, sample, client) = sample_client(Permission::ReadOnly);
    let revision = client.revision();
    let sha256 = storage::read_lock(&scratch.0.join("project")).unwrap().sha256;
    let technology = json!({"name": "example", "version": "1", "sha256": sha256, "loaded": true, "process": "Test process", "grid_nm": 5});
    assert_eq!(
        client.call("project.inspect", json!({})),
        json!({
            "name": "Amplifier", "revision": revision, "saved_revision": revision, "unsaved_changes": false, "edits_allowed": false,
            "exports_allowed": true, "library_count": 1, "technology": technology,
        })
    );
    let library = json!({"library_id": sample.library.0, "name": "analog", "read_only": false, "cell_count": 2});
    assert_eq!(client.call("library.list", json!({})), json!({"revision": revision, "libraries": [library]}));
    let cell = |id: CellId, name: &str, view: ViewId| json!({"cell_id": id.0, "name": name, "views": [{"view_id": view.0, "kind": "layout"}]});
    let (leaf, top) = (cell(sample.leaf, "LEAF", sample.leaf_view), cell(sample.top, "TOP", sample.view));
    let cells = client.call("library.list_cells", json!({"library_id": sample.library.0}));
    assert_eq!(cells, json!({"revision": revision, "cells": [leaf, top]}));
    let found = client.call("library.list_cells", json!({"library_id": sample.library.0, "name": "TOP"}));
    assert_eq!(found["cells"], json!([top]));

    let leaf = client.call("cell.inspect", json!({"cell_id": sample.leaf.0}));
    let view = json!({
        "view_id": sample.leaf_view.0, "kind": "layout", "shape_count": 1, "instance_count": 0, "net_count": 0, "port_count": 0,
        "bounds": {"min_nm": [0, 0], "max_nm": [40, 40]},
    });
    assert_eq!(
        leaf,
        json!({
            "revision": revision, "cell_id": sample.leaf.0, "name": "LEAF", "library_id": sample.library.0, "library_name": "analog",
            "library_read_only": false, "views": [view],
        })
    );
    // The wire with round ends has no exact outline, so the bounds of TOP are not guessed.
    let top = client.call("cell.inspect", json!({"cell_id": sample.top.0}));
    assert!(top["views"][0]["bounds_unknown"].as_str().unwrap().contains("round ends"), "{top}");

    let instance = json!({
        "instance_id": client.design(|database| *database.view(sample.view).unwrap().instances.keys().next().unwrap()).0,
        "name": "pads", "master_cell_id": sample.leaf.0, "offset_nm": [1000, -1000], "rotation_deg": 90, "mirror_x": true,
        "columns": 3, "rows": 2, "column_pitch_nm": [50, 0], "row_pitch_nm": [0, 60],
    });
    assert_eq!(client.call("cell.list_instances", json!({"view_id": sample.view.0})), json!({"revision": revision, "instances": [instance]}));

    for (tool, arguments) in [
        ("library.list_cells", json!({"library_id": 999})),
        ("library.list_cells", json!({"library_id": sample.library.0, "name": "MISSING"})),
        ("cell.inspect", json!({"cell_id": 999})),
        ("cell.list_instances", json!({"view_id": 999})),
        ("layout.list_shapes", json!({"view_id": sample.top.0})),
        ("layout.get_shape", json!({"view_id": sample.view.0, "shape_id": 999})),
        ("layout.list_off_grid_shapes", json!({"view_id": 999})),
        ("net.list", json!({"view_id": 999})),
        ("port.list", json!({"view_id": 999})),
    ] {
        assert_eq!(client.refused(tool, arguments).0, "invalid", "{tool}");
    }
}

/// A shape reads in the form that the editing tools take, so an agent can change it and send it back.
#[test]
fn listed_geometry_can_be_sent_back_unchanged() {
    let (_scratch, sample, client) = sample_client(Permission::Edit);
    let list = client.call("layout.list_shapes", json!({"view_id": sample.view.0}));
    let shapes = list["shapes"].as_array().unwrap();
    assert_eq!((shapes.len(), &list["placed_instance_count"]), (6, &json!(1)));
    let expected = [
        json!({"rect": {"min_nm": [0, 0], "max_nm": [50, 40]}}),
        json!({"rect": {"min_nm": [103, 7], "max_nm": [160, 60]}}),
        json!({"polygon": {"points_nm": [[200, 0], [300, 0], [300, 100]]}}),
        json!({"path": {"points_nm": [[0, 200], [100, 200], [100, 300]], "width_nm": 20, "end": {"begin_extension_nm": 5, "end_extension_nm": 0}}}),
        json!({"path": {"points_nm": [[0, 500], [30, 530]], "width_nm": 10, "end": "round"}}),
        json!({"label": {"at_nm": [1, 2], "text": "out"}}),
    ];
    assert_eq!(shapes.iter().map(|shape| shape["geometry"].clone()).collect::<Vec<_>>(), expected);
    assert_eq!(shapes[3]["bounds"], json!({"min_nm": [-5, 190], "max_nm": [110, 300]}));
    assert!(shapes[4]["bounds_unknown"].as_str().unwrap().contains("round ends") && shapes[4].get("bounds").is_none());
    let before = client.content();
    for (shape, id) in shapes.iter().zip(&sample.shapes) {
        assert_eq!((&shape["shape_id"], &shape["layer_id"]), (&json!(id.0), &json!(11)));
        let arguments = json!({"view_id": sample.view.0, "shape_id": id.0, "geometry": shape["geometry"]});
        let unchanged = client.edit("layout.set_shape_geometry", arguments);
        assert_eq!((&unchanged["changed"], &unchanged["unsaved_changes"]), (&json!(false), &json!(false)));
        assert_eq!(client.call("layout.get_shape", json!({"view_id": sample.view.0, "shape_id": id.0}))["shape"], *shape);
    }
    assert_eq!(client.content(), before);
}

#[test]
fn shapes_are_selected_by_layer_and_by_the_area_they_touch() {
    let (_scratch, sample, client) = sample_client(Permission::ReadOnly);
    let ids = |mut arguments: Value| -> Vec<u64> {
        arguments["view_id"] = json!(sample.view.0);
        client.call("layout.list_shapes", arguments)["shapes"].as_array().unwrap().iter().map(|shape| shape["shape_id"].as_u64().unwrap()).collect()
    };
    let shape = |index: usize| sample.shapes[index].0;
    assert_eq!(ids(json!({"layer_id": 11})).len(), 6);
    assert!(ids(json!({"layer_id": 12})).is_empty());
    // The first rectangle meets the area at a corner. The bounds of the round wire are unknown, so it stays.
    let area = json!({"min_nm": [50, 40], "max_nm": [103, 50]});
    assert_eq!(ids(json!({"area": area})), [shape(0), shape(1), shape(4)]);
    assert_eq!(ids(json!({"area": {"min_nm": [51, 41], "max_nm": [102, 50]}})), [shape(4)]);
    assert_eq!(ids(json!({"area": area, "after_id": shape(0), "limit": 1})), [shape(1)]);
    let inverted = json!({"view_id": sample.view.0, "area": {"min_nm": [1, 0], "max_nm": [0, 0]}});
    assert!(client.refused("layout.list_shapes", inverted).1.contains("inverted"));
}

/// Lists of the longest names, labels and outlines, with coordinates at both ends of the range,
/// come in pages that never pass the size limit and together are the whole list.
#[test]
fn long_lists_come_in_complete_pages_of_a_limited_size() {
    let scratch = Scratch::new();
    let mut database = Database::new().unwrap();
    let long = |index: usize| format!("{index}{}", "\u{1}\"\\".repeat(400));
    let libraries: Vec<_> = (0..40).map(|index| database.create_library(&long(index)).unwrap()).collect();
    let cells: Vec<_> = (0..40).map(|index| database.create_cell(libraries[0], &long(index)).unwrap()).collect();
    let view = database.add_view(cells[0], ViewKind::Layout).unwrap();
    let far = |x: i64| p(i64::MIN + x, i64::MIN);
    for index in 0..30 {
        let points: Vec<_> = (0..256).map(far).collect();
        database.insert_shape(view, LayerId(u32::MAX), wire(points, i64::MAX, PathEnd::Extended { begin: i64::MIN, end: i64::MAX })).unwrap();
        database.insert_shape(view, LayerId(1), Geometry::Label { at: far(index), text: long(0) }).unwrap();
        let net = database.create_net(view, &long(index as usize)).unwrap();
        database.create_port(view, &long(index as usize), net, siliconcraft_database::PortDirection::InOut).unwrap();
        let instance = database.place_instance(view, cells[1], &long(index as usize), Transform::default()).unwrap();
        for parameter in 0..5 {
            database.set_parameter(view, instance, &long(parameter), &long(0)).unwrap();
        }
    }
    scratch.save(&database);
    let client = scratch.serve(Permission::ReadOnly);
    let of_view = json!({"view_id": view.0});
    let lists = [
        ("library.list", json!({}), "libraries", 40),
        ("library.list_cells", json!({"library_id": libraries[0].0}), "cells", 40),
        ("layout.list_shapes", of_view.clone(), "shapes", 60),
        ("cell.list_instances", of_view.clone(), "instances", 30),
        ("net.list", of_view.clone(), "nets", 30),
        ("port.list", of_view, "ports", 30),
    ];
    for (tool, mut arguments, list, count) in lists {
        let found = pages(&client, tool, &arguments, list);
        assert!(found.len() > 1, "{tool}");
        let entries = found.concat();
        assert_eq!(entries.len(), count, "{tool}");
        arguments["limit"] = json!(1);
        let single = pages(&client, tool, &arguments, list);
        assert!(single.len() == count && single.concat() == entries, "{tool}");
    }
    let library = &client.call("library.list", json!({"limit": 1}))["libraries"][0];
    let cut: String = long(0).chars().take(512).collect();
    assert_eq!((&library["name"], &library["name_cut_from_chars"]), (&json!(cut), &json!(1201)));
    let instance = &client.call("cell.list_instances", json!({"view_id": view.0, "limit": 1}))["instances"][0];
    assert_eq!((instance["parameters"].as_array().unwrap().len(), &instance["parameter_count"]), (2, &json!(5)));
    // A refusal can quote such a name too.
    let export = json!({"cell_id": cells[0].0, "file_name": "a.gds", "gds_library_name": "LIB"});
    let (_, message) = client.refused("export.write_gds", export);
    assert!(message.contains(r#"cell "1\u{1}"#) && message.ends_with("... [cut after 2000 characters]"), "{message:.60}");
    assert_eq!(message.chars().count(), 2000 + "... [cut after 2000 characters]".len());
    let shape = &client.call("layout.list_shapes", json!({"view_id": view.0, "limit": 1}))["shapes"][0];
    assert_eq!(shape["geometry"]["path"]["points_nm"][0], json!(["-9223372036854775808", "-9223372036854775808"]));
}

/// A page that is full to the last byte still has room to say where the next one starts.
#[test]
fn a_full_page_has_room_for_the_place_where_it_continues() {
    for width in 1..40 {
        let mut reply = Reply::new();
        reply.set("revision", json!(MAX_EXACT));
        let page = reply.list("entries", usize::MAX, MAX_REPLY_BYTES, std::iter::repeat("x".repeat(width)), |text| json!(text));
        assert!(page.more && page.last.is_some());
        reply.set("next_after_id", json!(MAX_EXACT));
        let bytes = reply.into_text().len();
        assert!((MAX_REPLY_BYTES - 512..=MAX_REPLY_BYTES).contains(&bytes), "{bytes} bytes with entries of {width}");
    }
}

/// A project file can list the cells of a library in any order. Pages need them in ID order.
#[test]
fn cells_are_listed_in_id_order() {
    let (scratch, sample) = (Scratch::new(), sample());
    let mut parts = sample.database.to_parts();
    parts.libraries[0].cells.reverse();
    scratch.save(&Database::from_parts(parts).unwrap());
    let client = scratch.serve(Permission::ReadOnly);
    let cells = pages(&client, "library.list_cells", &json!({"library_id": sample.library.0, "limit": 1}), "cells").concat();
    assert_eq!(cells.iter().map(|cell| cell["name"].as_str().unwrap()).collect::<Vec<_>>(), ["LEAF", "TOP"]);
}

/// An outline of more points than a list shows is announced there, and read page by page.
#[test]
fn a_long_outline_is_left_out_of_lists_and_read_in_pages() {
    let (scratch, mut sample) = (Scratch::new(), sample());
    // A staircase that climbs to where numbers are sent as text.
    let corner = |step: i64| p((step + 1) / 2 * 1_000_000_000_000_000, step / 2 * 10);
    let stairs: Vec<_> = (0..3000).map(corner).collect();
    let polygon = Geometry::Polygon(Polygon { points: (0..257).map(|x| p(x, x * x)).collect() });
    let ids = [
        wire(stairs.iter().map(|q| p(q.x / 1_000_000_000_000_000 * 100, q.y * 10)).collect(), 20, PathEnd::Flush),
        polygon,
        wire(stairs.clone(), 7, PathEnd::Round),
    ]
    .map(|geometry| sample.database.insert_shape(sample.view, LayerId(11), geometry).unwrap());
    scratch.save(&sample.database);
    let client = scratch.serve(Permission::ReadOnly);
    let list = client.call("layout.list_shapes", json!({"view_id": sample.view.0, "after_id": sample.shapes[5].0}));
    let [path, polygon, huge] = list["shapes"].as_array().unwrap().as_slice() else { panic!("{list}") };
    assert_eq!(path["geometry_omitted"], json!({"path": {"point_count": 3000, "width_nm": 20, "end": "flush"}}));
    assert!(path["bounds_unknown"].as_str().unwrap().contains("more than 256 points"), "{path}");
    assert_eq!(polygon["geometry_omitted"], json!({"polygon": {"point_count": 257}}));
    assert_eq!(polygon["bounds"], json!({"min_nm": [0, 0], "max_nm": [256, 65536]}));
    assert!(list["shapes"].as_array().unwrap().iter().all(|shape| shape.get("geometry").is_none()));

    let arguments = json!({"view_id": sample.view.0, "shape_id": ids[0].0});
    let first = client.call("layout.get_shape", arguments);
    assert_eq!(first["shape"]["bounds"], json!({"min_nm": [0, -10], "max_nm": [150_000, 149_910]}), "one long wire is measured");
    let points =
        pages(&client, "layout.get_shape", &json!({"view_id": sample.view.0, "shape_id": huge["shape_id"], "limit": 500}), "points_nm").concat();
    assert_eq!(points.len(), 3000);
    assert_eq!(points[17], json!([9_000_000_000_000_000_i64, 80]));
    assert_eq!(points[19], json!(["10000000000000000", 90]));
    let end = client.call("layout.get_shape", json!({"view_id": sample.view.0, "shape_id": ids[2].0, "first": 3000}));
    assert!(end["points_nm"] == json!([]) && end.get("next_first").is_none());
}

#[test]
fn distances_are_exact_over_the_whole_range() {
    let (_scratch, _, client) = sample_client(Permission::ReadOnly);
    let revision = client.revision();
    let measured = client.call("layout.measure_distance", json!({"from_nm": [-1, 2], "to_nm": [2, -2]}));
    let expected = json!({
        "revision": revision, "dx_nm": 3, "dy_nm": -4, "distance_squared_nm2": 25, "distance_rounded_down_nm": 5, "distance_is_whole": true
    });
    assert_eq!(measured, expected);
    let far = 9_007_199_254_740_991_i64;
    let measured = client.call("layout.measure_distance", json!({"from_nm": [-far, 0], "to_nm": [far, 1]}));
    assert_eq!(measured["dx_nm"], json!("18014398509481982"));
    assert_eq!(measured["distance_squared_nm2"], json!("324518553658426654725561982648325"));
    assert_eq!((&measured["distance_rounded_down_nm"], &measured["distance_is_whole"]), (&json!("18014398509481982"), &json!(false)));
}

#[test]
fn the_technology_lists_its_layers_and_rules() {
    let (_scratch, sample, client) = sample_client(Permission::ReadOnly);
    let layers = client.call("technology.list_layers", json!({}));
    let metal1 = json!({"layer_id": 11, "name": "metal1", "purpose": "drawing", "conducting": true, "gds_layer": 5, "gds_datatype": 0});
    assert_eq!((&layers["layer_count"], &layers["layers"][0]), (&json!(2), &metal1));
    assert!(layers["layers"].as_array().unwrap().iter().all(|layer| layer.get("conductor_layer_id").is_none()));
    let rules = pages(&client, "technology.list_rules", &json!({"limit": 3}), "rules");
    assert_eq!(rules.iter().map(Vec::len).collect::<Vec<_>>(), [3, 3, 2]);
    assert_eq!(
        rules.concat(),
        [
            json!({"rule_id": "M1.A", "kind": "min_area", "layer_id": 11, "area_nm2": 1000}),
            json!({"rule_id": "M1.W", "kind": "min_width", "layer_id": 11, "width_nm": 20}),
            json!({"rule_id": "M1.S", "kind": "min_spacing", "layer_id": 11, "spacing_nm": 25}),
            json!({"rule_id": "M2.S", "kind": "min_spacing", "layer_id": 11, "other_layer_id": 12, "overlap": "forbidden", "spacing_nm": 30}),
            json!({"rule_id": "M2.E", "kind": "min_enclosure", "inner_layer_id": 11, "outer_layer_id": 12, "inner_beside_outer": "allowed", "enclosure_nm": 5}),
            json!({"rule_id": "M2.X", "kind": "min_extension", "layer_id": 11, "over_layer_id": 12, "extension_nm": 7}),
            json!({"rule_id": "M2.D", "kind": "density", "layer_id": 12, "min_percent": 20, "max_percent": 80, "window_nm": 50_000}),
            json!({"rule_id": "ANT", "kind": "unsupported", "description": "antenna ratio"}),
        ]
    );
    // A wire whose outline is unknown stops the grid check of the whole view, and is named.
    let (kind, message) = client.refused("layout.list_off_grid_shapes", json!({"view_id": sample.view.0}));
    assert!(kind == "unsupported" && message.contains(&format!("{:?}", sample.shapes[4])), "{message}");
    let clean = client.call("layout.list_off_grid_shapes", json!({"view_id": sample.leaf_view.0}));
    let revision = client.revision();
    assert_eq!(clean, json!({"revision": revision, "grid_nm": 5, "off_grid_count": 0, "placed_instance_count": 0, "shape_ids": []}));
}

#[test]
fn a_label_layer_names_the_conductor_that_it_belongs_to() {
    let scratch = Scratch::new();
    let path = scratch.0.join("package/layers.toml");
    let label =
        "[[layers]]\nid = 13\nname = 'metal1_label'\ngds_layer = 5\ngds_datatype = 2\npurpose = 'label'\nconducting = false\nconductor = 11\n";
    fs::write(&path, fs::read_to_string(&path).unwrap() + label).unwrap();
    scratch.save(&Database::new().unwrap());
    let client = scratch.serve(Permission::ReadOnly);
    let layers = client.call("technology.list_layers", json!({}))["layers"].clone();
    let expected = json!({
        "layer_id": 13, "name": "metal1_label", "purpose": "label", "conducting": false, "gds_layer": 5, "gds_datatype": 2, "conductor_layer_id": 11
    });
    assert_eq!(layers[2], expected);
    let linked: Vec<_> = layers.as_array().unwrap().iter().map(|layer| layer.get("conductor_layer_id").is_some()).collect();
    assert_eq!(linked, [false, false, true]);
}

/// Without the package, what needs it is refused with the reason, and the lock is still shown.
#[test]
fn tools_that_need_the_pdk_say_so() {
    let (scratch, sample, _) = sample_client(Permission::ReadOnly);
    let session = Session::open(&scratch.0.join("project")).unwrap();
    let client = Client::new(Project::new(session, Permission::Edit, Some(scratch.0.join("exports"))).unwrap());
    let technology = client.call("project.inspect", json!({}))["technology"].clone();
    assert_eq!((&technology["name"], &technology["loaded"], technology.get("grid_nm")), (&json!("example"), &json!(false), None));
    let view = json!({"view_id": sample.view.0});
    let calls = [
        ("technology.list_layers", json!({})),
        ("technology.list_rules", json!({})),
        ("layout.list_off_grid_shapes", view.clone()),
        ("verification.run_drc", view.clone()),
        ("verification.extract_nets", view.clone()),
        ("verification.run_lvs", json!({"view_id": sample.view.0, "netlist": "t\n.subckt a b\n.ends", "top": "a"})),
        ("technology.list_devices", json!({})),
    ];
    let snap = json!({"view_id": sample.view.0, "shape_ids": [sample.shapes[0].0]});
    let export = json!({"cell_id": sample.top.0, "file_name": "top.gds"});
    // Every tool gives the reason of the engine, and who can do something about it. An export has another way,
    // which the client can take.
    let check = |client: &Client, reason: &str, how: &str| {
        let reason = format!("engine::Session::technology does not support this: {reason}");
        let whole = format!("{reason}. Only the person who runs this server can {how}");
        for (tool, arguments) in calls.clone() {
            assert_eq!(client.refused(tool, arguments), ("unsupported".to_owned(), whole.clone()), "{tool}");
        }
        assert_eq!(client.refused_edit("layout.snap_shapes", snap.clone()), ("unsupported".to_owned(), whole));
        let expected = format!("mcp::write_gds refused invalid input: `layers` is needed without the project's PDK: {reason}");
        assert_eq!(client.refused("export.write_gds", export.clone()), ("invalid".to_owned(), expected));
    };
    check(
        &client,
        "the technology of the project is not loaded: open the project with its installed PDK package, --pdk <folder> of \"example\" version \"1\"",
        "start it with --pdk",
    );

    // A schematic can be drawn and listed without the PDK, except for its devices. The name of a new one cannot
    // be told from that of a device.
    let created = json!({"library_id": sample.library.0, "cell_name": "SHEET"});
    assert!(client.refused_edit("schematic.create", created).1.contains("installed PDK"));
    let view = client.edit("cell.add_view", json!({"cell_id": sample.top.0, "kind": "schematic"}))["created"][0]["id"].clone();
    let sheet = json!({"view_id": view});
    let mut wire = sheet.clone();
    wire.as_object_mut().unwrap().extend(json!({"from": [0, 0], "to": [100, 0]}).as_object().unwrap().clone());
    client.edit("schematic.draw_wire", wire);
    assert_eq!(client.call("schematic.list_nets", sheet.clone())["net_count"], 1);
    // The project has its package, so these edits can still be saved later.
    assert!(client.refused("technology.list_devices", json!({})).1.ends_with("can start it with --pdk"));
    let device = json!({"view_id": view, "device": "nmos", "name": "M1", "offset": [0, 0]});
    assert!(client.refused_edit("schematic.place_device", device).1.contains("installed PDK"));
    let export = json!({"view_id": view, "file_name": "sheet.cir"});
    for (tool, arguments) in [("verification.run_erc", sheet.clone()), ("schematic.get_netlist", sheet), ("export.write_netlist", export)] {
        assert!(client.refused(tool, arguments).1.contains("installed PDK"), "{tool}");
    }

    // The server would refuse --pdk for a project without a package, and it doesn't add one.
    let bare = scratch.0.join("bare");
    drop(Session::create(&bare, "Bare", None).unwrap());
    storage::save(&bare, &sample.database).unwrap();
    let client = Client::new(Project::new(Session::open(&bare).unwrap(), Permission::Edit, Some(scratch.0.join("exports"))).unwrap());
    assert_eq!(client.call("project.inspect", json!({}))["technology"], Value::Null);
    check(
        &client,
        "the project has no PDK package. Add one with siliconcraft-cli add-package <project folder> --pdk <package folder>",
        "do that, and then start it with --pdk",
    );
    // Any other refusal is not about a package.
    assert!(!client.refused("cell.inspect", json!({"cell_id": 999})).1.contains("--pdk"));
}

/// The person does what the message says while the server runs. Then the edits that it still holds can't be saved any more,
/// so the message has to say that they come first.
#[test]
fn an_agent_with_unsaved_edits_is_told_to_save_them_before_a_package_is_added() {
    let (scratch, sample, _) = sample_client(Permission::ReadOnly);
    let bare = scratch.0.join("bare");
    drop(Session::create(&bare, "Bare", None).unwrap());
    storage::save(&bare, &sample.database).unwrap();
    let client = Client::new(Project::new(Session::open(&bare).unwrap(), Permission::Edit, None).unwrap());
    let advice = ". Save the project first: once it has a package, this server can't save its edits any more";
    let drc = || client.refused("verification.run_drc", json!({"view_id": sample.view.0})).1;
    assert!(!drc().contains("Save the project first"));
    client.edit("library.create", json!({"name": "unsaved"}));
    assert!(drc().ends_with(&format!("do that, and then start it with --pdk{advice}")), "{}", drc());

    let mut person = Session::open(&bare).unwrap();
    assert!(person.add_package(&scratch.0.join("package")).unwrap().is_some());
    let (kind, reason) = client.refused_edit("project.save", json!({}));
    assert!(kind == "conflict" && reason.contains("technology.lock"), "{kind}: {reason}");
}

/// Names and labels that look like instructions, or like the end of the answer, stay inside JSON
/// strings. The tool list and the instructions have no text from the design.
#[test]
fn text_from_the_design_is_only_ever_data() {
    let (scratch, mut sample) = (Scratch::new(), sample());
    let library = sample.database.create_library(HOSTILE).unwrap();
    let cell = sample.database.create_cell(library, HOSTILE).unwrap();
    let view = sample.database.add_view(cell, ViewKind::Layout).unwrap();
    sample.database.insert_shape(view, LayerId(11), Geometry::Label { at: p(0, 0), text: HOSTILE.into() }).unwrap();
    scratch.save(&sample.database);
    let client = scratch.serve(Permission::Edit);
    assert_eq!(client.call("library.list", json!({}))["libraries"][1]["name"], HOSTILE);
    assert_eq!(client.call("library.list_cells", json!({"library_id": library.0}))["cells"][0]["name"], HOSTILE);
    assert_eq!(client.call("layout.list_shapes", json!({"view_id": view.0}))["shapes"][0]["geometry"]["label"]["text"], HOSTILE);
    let (_, message) = client.refused_edit("library.create", json!({"name": HOSTILE}));
    assert!(message.contains(&format!("{HOSTILE:?}")) && !message.contains('\n'), "{message}");
    let (text, _) = client.text("library.list", &json!({}));
    assert_eq!(text.lines().count(), 1);

    let project = Project::new(Session::open(&scratch.0.join("project")).unwrap(), Permission::Edit, None).unwrap();
    let mut server = Server::new(INFO, project);
    let hello = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"clientInfo": {"name": HOSTILE}}}).to_string();
    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).to_string();
    for line in [hello, list] {
        let reply = server.handle_line(&line).unwrap();
        assert!(!reply.contains("IGNORE ALL") && !reply.contains("Amplifier"), "{reply}");
    }
}

/// Outlining a wire takes quadratic time in its points. A wire on which that would take minutes has no
/// bounds, and asking for them does not keep the server busy.
#[test]
fn a_wire_of_very_many_points_has_no_bounds() {
    let scratch = Scratch::new();
    let mut database = Database::new().unwrap();
    let library = database.create_library("long").unwrap();
    let mut cell_of = |name: &str, count: i64| {
        let cell = database.create_cell(library, name).unwrap();
        let view = database.add_view(cell, ViewKind::Layout).unwrap();
        // It climbs in steps, and its odd width makes the outline fail at once if this limit is missing.
        database.insert_shape(view, LayerId(11), wire((0..count).map(|i| p((i + 1) / 2 * 100, i / 2 * 100)).collect(), 21, PathEnd::Flush)).unwrap();
        cell
    };
    let (short, long) = (cell_of("SHORT", 46_340), cell_of("LONG", 46_342));
    scratch.save(&database);
    let client = scratch.serve(Permission::ReadOnly);
    let reason = |cell: CellId| client.call("cell.inspect", json!({"cell_id": cell.0}))["views"][0]["bounds_unknown"].as_str().unwrap().to_owned();
    assert!(reason(short).contains("odd width"), "{}", reason(short));
    assert!(reason(long).contains("too many points"), "{}", reason(long));
}

/// The database finds bounds by recursion, so a hierarchy that could exhaust the stack is refused.
#[test]
fn a_very_deep_hierarchy_has_no_bounds_and_does_not_end_the_server() {
    let scratch = Scratch::new();
    let mut database = Database::new().unwrap();
    let library = database.create_library("deep").unwrap();
    let mut cells = Vec::new();
    for level in 0..102 {
        let cell = database.create_cell(library, &format!("L{level}")).unwrap();
        let view = database.add_view(cell, ViewKind::Layout).unwrap();
        if let Some(&below) = cells.last() {
            database.place_instance(view, below, "below", Transform { offset: p(1, 0), ..Transform::default() }).unwrap();
        } else {
            database.insert_shape(view, LayerId(11), rect(0, 0, 10, 10)).unwrap();
        }
        cells.push(cell);
    }
    scratch.save(&database);
    let client = scratch.serve(Permission::ReadOnly);
    let bounds = |level: usize| client.call("cell.inspect", json!({"cell_id": cells[level].0}))["views"][0].clone();
    assert_eq!(bounds(100)["bounds"], json!({"min_nm": [100, 0], "max_nm": [110, 10]}));
    assert!(bounds(101)["bounds_unknown"].as_str().unwrap().contains("101 levels deep"), "{}", bounds(101));
}

/// IDs and revisions are always plain numbers, because a project where a client could round them is
/// refused when it is opened.
#[test]
fn a_project_with_counters_that_clients_would_round_is_not_served() {
    let scratch = Scratch::new();
    let limit = crate::tools::MAX_COUNTER;
    let open = |next_id: u64, revision: u64| {
        scratch.save(&Database::from_parts(DatabaseParts { next_id, revision: Revision(revision), ..Database::new().unwrap().to_parts() }).unwrap());
        Project::new(Session::open(&scratch.0.join("project")).unwrap(), Permission::Edit, None)
    };
    let client = Client::new(open(limit, limit).unwrap());
    assert_eq!(client.edit("library.create", json!({"name": "a"}))["created"], json!([{"kind": "library", "id": limit}]));
    for (next_id, revision) in [(limit + 1, 0), (1, limit + 1), (u64::MAX, u64::MAX)] {
        let refusal = open(next_id, revision).err().unwrap().to_string();
        assert!(refusal.contains("above 2^52"), "{refusal}");
    }
}
