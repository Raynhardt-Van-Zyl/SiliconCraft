//! Design rule checks, their coverage, and GDSII export.

use std::collections::BTreeMap;

use siliconcraft_engine::{GdsLayer, GdsLimits};

use super::*;

/// A library with one layout of these shapes on layer 11.
fn layout_of(shapes: impl IntoIterator<Item = Geometry>) -> (Database, CellId, ViewId) {
    let mut database = Database::new().unwrap();
    let library = database.create_library("analog").unwrap();
    let cell = database.create_cell(library, "PAD").unwrap();
    let view = database.add_view(cell, ViewKind::Layout).unwrap();
    for shape in shapes {
        database.insert_shape(view, LayerId(11), shape).unwrap();
    }
    (database, cell, view)
}

/// A package with an area rule, a rule that leaves something out, and two that cannot be checked.
fn declare_few_rules(scratch: &Scratch) {
    let rules = "[[rules]]\nid = 'M1.A'\nkind = 'min_area'\nlayer = 11\narea_nm2 = 1000\n\
                 [[rules]]\nid = 'M1.E'\nkind = 'min_enclosure'\ninner = 11\nouter = 12\ninner_beside_outer = 'allowed'\nenclosure_nm = 5\n\
                 [[rules]]\nid = 'M2.D'\nkind = 'density'\nlayer = 12\nmin_percent = 20\nmax_percent = 80\nwindow_nm = 50000\n\
                 [[rules]]\nid = 'ANT'\nkind = 'unsupported'\ndescription = 'antenna ratio'\n";
    fs::write(scratch.0.join("package/rules.toml"), rules).unwrap();
}

/// A result names the rules it covered and the revision it is about, and is stale after any edit.
#[test]
fn a_check_reports_markers_and_coverage_and_goes_stale() {
    let scratch = Scratch::new();
    declare_few_rules(&scratch);
    let (database, _, view) = layout_of([rect(0, 0, 10, 10), rect(100, 0, 200, 100)]);
    scratch.save(&database);
    let client = scratch.serve(Permission::Edit);
    let of_view = json!({"view_id": view.0});
    let coverage = client.call("verification.get_coverage", of_view.clone());
    assert_eq!(coverage["status"], "not_verified");
    assert!(coverage.get("checked_rule_count").is_none() && coverage["reason"].as_str().unwrap().contains("no check"), "{coverage}");

    let report = client.call("verification.run_drc", of_view.clone());
    let revision = client.revision();
    let expected = [("status", json!("failed")), ("revision", json!(revision)), ("view_id", json!(view.0)), ("checked_rule_count", json!(2))];
    for (key, value) in expected {
        assert_eq!(report[key], value, "{report}");
    }
    let beside = json!({"rule_id": "M1.E", "not_judged": "a shape of layer 11 that shares no area with layer 12 is not judged"});
    assert_eq!((&report["checked_rules"], &report["unsupported_rule_count"]), (&json!([{"rule_id": "M1.A"}, beside]), &json!(2)));
    assert_eq!(report["unsupported_rules"][1], json!({"rule_id": "ANT", "reason": "antenna ratio"}));
    assert_eq!((&report["violations_complete"], &report["truncated_rules"]), (&json!(true), &json!([])));
    let violation = json!({
        "rule_id": "M1.A", "message": "area 100 nm^2 is below the minimum 1000 nm^2", "bounds": {"min_nm": [0, 0], "max_nm": [10, 10]},
        "marker_count": 1, "markers_nm": [[[0, 0], [10, 0], [10, 10], [0, 10]]],
    });
    assert_eq!((&report["violation_count"], &report["violations"]), (&json!(1), &json!([violation])));
    assert_eq!((&report["tool"], &report["pdk_name"]), (&json!("SiliconCraft native DRC"), &json!("example")));

    let coverage = client.call("verification.get_coverage", of_view.clone());
    assert_eq!((&coverage["status"], &coverage["checked_revision"], &coverage["violation_count"]), (&json!("failed"), &json!(revision), &json!(1)));
    let rules = pages(&client, "verification.get_coverage", &json!({"view_id": view.0, "limit": 3}), "rules").concat();
    assert_eq!(rules.len(), 4);
    assert_eq!(rules[0], json!({"rule_id": "M1.A", "checked": true}));
    assert_eq!(rules[1], json!({"rule_id": "M1.E", "checked": true, "not_judged": beside["not_judged"]}));
    assert_eq!(rules[3], json!({"rule_id": "ANT", "checked": false, "reason": "antenna ratio"}));
    assert_eq!(coverage["violations_complete"], true);

    // Any edit makes the result stale, and undoing it does not bring the result back.
    let small = client.design(|database| *database.view(view).unwrap().shapes.keys().next().unwrap()).0;
    client.edit("layout.remove_shape", json!({"view_id": view.0, "shape_id": small}));
    client.edit("history.undo", json!({}));
    let coverage = client.call("verification.get_coverage", of_view.clone());
    assert_eq!((&coverage["status"], &coverage["status_when_checked"]), (&json!("stale"), &json!("failed")));
    assert_eq!((&coverage["checked_revision"], &coverage["revision"]), (&json!(revision), &json!(client.revision())));

    client.edit("history.redo", json!({}));
    let report = client.call("verification.run_drc", of_view.clone());
    assert_eq!((&report["status"], &report["violations"]), (&json!("passed_covered_rules"), &json!([])));
    assert_eq!(client.call("verification.get_coverage", of_view)["status"], "passed_covered_rules");
}

/// No tool or argument sets a verification state: whatever an agent writes, only a check changes it.
#[test]
fn an_agent_cannot_mark_a_design_as_verified() {
    let (_scratch, sample, client) = sample_client(Permission::Edit);
    let status = || client.call("verification.get_coverage", json!({"view_id": sample.leaf_view.0}))["status"].clone();
    client.edit("transaction.commit", json!({"label": "DRC passed", "commands": [{"library.create": {"name": "passed_covered_rules"}}]}));
    assert_eq!(status(), "not_verified");
    for tool in all().filter(|tool| tool.name.starts_with("verification.")) {
        // All that a call can say is what to check and which page to show.
        let schema = tool.definition()["inputSchema"]["properties"].clone();
        let known = ["first", "limit", "merge_parallel", "netlist", "schematic_view_id", "show", "top", "view_id"];
        assert!(schema.as_object().unwrap().keys().all(|key| known.contains(&key.as_str())), "{}: {schema}", tool.name);
    }
    // A check that is refused names the shape to change, and leaves no result either.
    let (kind, message) = client.refused("verification.run_drc", json!({"view_id": sample.view.0}));
    let slanted = format!("rule \"M1.A\" on layer 11: {:?} in cell \"TOP\": ", sample.shapes[2]);
    assert!(kind == "unsupported" && message.contains(&slanted), "{message}");
    assert_eq!(client.call("verification.get_coverage", json!({"view_id": sample.view.0}))["status"], "not_verified");
    assert_eq!(client.refused("verification.run_drc", json!({"view_id": 999})).0, "invalid");
    assert_eq!(client.refused("verification.get_coverage", json!({"view_id": 999})).0, "invalid");
}

/// Two views are checked in turn, and each keeps its own state.
#[test]
fn each_view_has_its_own_result() {
    let scratch = Scratch::new();
    declare_few_rules(&scratch);
    let (mut database, _, good) = layout_of([rect(0, 0, 100, 100)]);
    let library = database.libraries().next().unwrap().id;
    let cell = database.create_cell(library, "BAD").unwrap();
    let bad = database.add_view(cell, ViewKind::Layout).unwrap();
    database.insert_shape(bad, LayerId(11), rect(0, 0, 1, 1)).unwrap();
    scratch.save(&database);
    let client = scratch.serve(Permission::ReadOnly);
    for (view, status) in [(good, "passed_covered_rules"), (bad, "failed"), (good, "passed_covered_rules")] {
        assert_eq!(client.call("verification.run_drc", json!({"view_id": view.0}))["status"], status);
    }
    for (view, status) in [(good, "passed_covered_rules"), (bad, "failed")] {
        assert_eq!(client.call("verification.get_coverage", json!({"view_id": view.0}))["status"], status);
    }
}

#[test]
fn many_violations_and_markers_come_in_pages() {
    let scratch = Scratch::new();
    declare_few_rules(&scratch);
    // 300 dots, then one staircase of 40 steps that is a single small island of 40 rectangles.
    let dots = (0..300).map(|index| rect(100 * index, 0, 100 * index + 5, 5));
    let steps = (0..40).map(|step| rect(step, 1000 + step, step + 2, 1001 + step));
    let (database, _, view) = layout_of(dots.chain(steps));
    scratch.save(&database);
    let client = scratch.serve(Permission::ReadOnly);
    let found = pages(&client, "verification.run_drc", &json!({"view_id": view.0}), "violations");
    assert!(found.len() > 1);
    let found = found.concat();
    assert_eq!(found.len(), 301);
    assert_eq!(found, pages(&client, "verification.run_drc", &json!({"view_id": view.0, "limit": 7}), "violations").concat());
    let island = &found[300];
    assert_eq!((&island["marker_count"], island["markers_nm"].as_array().unwrap().len()), (&json!(40), 32));
    assert_eq!(island["bounds"], json!({"min_nm": [0, 1000], "max_nm": [41, 1040]}), "the bounds cover the markers that are not listed");
}

/// One small cell in an array can break a rule more often than a report lists. The answer says that the list is not
/// complete, and so does the coverage later.
#[test]
fn a_list_of_violations_that_was_cut_off_says_so() {
    let scratch = Scratch::new();
    declare_few_rules(&scratch);
    let (mut database, dot, _) = layout_of([rect(0, 0, 5, 5)]);
    let library = database.libraries().next().unwrap().id;
    let cell = database.create_cell(library, "FIELD").unwrap();
    let view = database.add_view(cell, ViewKind::Layout).unwrap();
    let (column_pitch, row_pitch) = (Point { x: 10, y: 0 }, Point { x: 0, y: 10 });
    let array = ArraySpec { columns: 600, rows: 500, column_pitch, row_pitch };
    database.place_array_instance(view, dot, "dots", Transform::default(), array).unwrap();
    scratch.save(&database);
    let client = scratch.serve(Permission::ReadOnly);
    let report = client.call("verification.run_drc", json!({"view_id": view.0, "limit": 1}));
    assert_eq!((&report["status"], &report["violations_complete"]), (&json!("failed"), &json!(false)));
    assert_eq!((&report["truncated_rule_count"], &report["truncated_rules"]), (&json!(1), &json!([{"rule_id": "M1.A"}])));
    assert!(report["violation_count"].as_u64().unwrap() < 600 * 500, "{report}");
    let coverage = client.call("verification.get_coverage", json!({"view_id": view.0}));
    assert_eq!((&coverage["violation_count"], &coverage["violations_complete"]), (&report["violation_count"], &json!(false)));
}

/// The names of very many rules do not take the room of the violations. The coverage has them all.
#[test]
fn violations_are_shown_beside_very_many_rules() {
    let scratch = Scratch::new();
    let id = |kind: &str, index: usize| format!("{kind}.{index:03}.{}", "x".repeat(100));
    let area = |index: usize| format!("[[rules]]\nid = '{}'\nkind = 'min_area'\nlayer = 11\narea_nm2 = 26\n", id("A", index));
    let other = |index: usize| format!("[[rules]]\nid = '{}'\nkind = 'unsupported'\ndescription = 'later'\n", id("U", index));
    fs::write(scratch.0.join("package/rules.toml"), (0..300).map(area).chain((0..300).map(other)).collect::<String>()).unwrap();
    let (database, _, view) = layout_of([rect(0, 0, 5, 5)]);
    scratch.save(&database);
    let client = scratch.serve(Permission::ReadOnly);
    let report = client.call("verification.run_drc", json!({"view_id": view.0}));
    for kind in ["checked", "unsupported"] {
        assert_eq!(report[format!("{kind}_rule_count")], 300);
        assert!((1..300).contains(&report[format!("{kind}_rules")].as_array().unwrap().len()), "{report}");
    }
    let found = pages(&client, "verification.run_drc", &json!({"view_id": view.0}), "violations").concat();
    assert_eq!(
        found.iter().map(|violation| violation["rule_id"].clone()).collect::<Vec<_>>(),
        (0..300).map(|i| json!(id("A", i))).collect::<Vec<_>>()
    );
    let rules = pages(&client, "verification.get_coverage", &json!({"view_id": view.0}), "rules").concat();
    assert_eq!(
        (rules.len(), &rules[299], &rules[300]),
        (600, &json!({"rule_id": id("A", 299), "checked": true}), &json!({"rule_id": id("U", 0), "checked": false, "reason": "later"}))
    );
}

fn exports(scratch: &Scratch) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(scratch.0.join("exports")).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

/// An export is the current design in a new file of the export folder, and nothing is ever replaced.
#[test]
fn an_export_is_a_new_file_in_the_export_folder() {
    let scratch = Scratch::new();
    let (database, cell, view) = layout_of([rect(0, 0, 50, 40)]);
    scratch.save(&database);
    let client = scratch.serve(Permission::Edit);
    let square = json!({"rect": {"min_nm": [90, 0], "max_nm": [95, 5]}});
    client.edit("layout.create_shape", json!({"view_id": view.0, "layer_id": 12, "geometry": square}));

    let answer = client.call("export.write_gds", json!({"cell_id": cell.0, "file_name": "pad.gds"}));
    let written = fs::read(scratch.0.join("exports/pad.gds")).unwrap();
    let revision = client.revision();
    assert_eq!(answer, json!({"revision": revision, "file_name": "pad.gds", "bytes": written.len(), "unsaved_changes": true}));
    let gds = |layer: u16, datatype: u16| GdsLayer { layer, datatype };
    let encode = |library: &str, layers: [GdsLayer; 2], limits: GdsLimits| {
        let layers = BTreeMap::from([(LayerId(11), layers[0]), (LayerId(12), layers[1])]);
        client.0.borrow().tools().session.export_gds("analog", "PAD", library, layers, limits).unwrap()
    };
    assert_eq!(written, encode("analog", [gds(5, 0), gds(6, 0)], GdsLimits::Current), "the layers are those of the PDK");

    let layers = json!([{"layer_id": 11, "gds_layer": 1, "gds_datatype": 2}, {"layer_id": 12, "gds_layer": 3, "gds_datatype": 4}]);
    let arguments = |file: &str, layers: &Value| json!({"cell_id": cell.0, "file_name": file, "gds_library_name": "OUT", "layers": layers, "gds_limits": "release_6"});
    client.call("export.write_gds", arguments("own.gds", &layers));
    assert_eq!(fs::read(scratch.0.join("exports/own.gds")).unwrap(), encode("OUT", [gds(1, 2), gds(3, 4)], GdsLimits::Release6));

    fs::write(scratch.0.join("exports/kept.gds"), "precious").unwrap();
    let (kind, message) = client.refused("export.write_gds", arguments("kept.gds", &layers));
    assert!(kind == "invalid" && message.contains("already exists"), "{message}");
    assert_eq!(fs::read(scratch.0.join("exports/kept.gds")).unwrap(), b"precious");
    let twice = json!([layers[0], layers[1], {"layer_id": 11, "gds_layer": 9, "gds_datatype": 9}]);
    let missing = json!([layers[0]]);
    let high = json!([{"layer_id": 11, "gds_layer": 64, "gds_datatype": 0}, layers[1]]);
    for (layers, reason) in [(twice, "mapped more than once"), (missing, "unmapped layer"), (high, "0..=63")] {
        let (_, message) = client.refused("export.write_gds", arguments("bad.gds", &layers));
        assert!(message.contains(reason), "{message}");
    }
    assert_eq!(client.refused("export.write_gds", json!({"cell_id": 999, "file_name": "bad.gds"})).0, "invalid");
    assert_eq!(exports(&scratch), ["kept.gds", "own.gds", "pad.gds"]);
}

/// Only the caller's choice makes a file that older readers may refuse.
#[test]
fn long_outlines_are_exported_only_on_request() {
    let scratch = Scratch::new();
    let zigzag = wire((0..201).map(|x| p(x, x % 2)).collect(), 2, PathEnd::Flush);
    let (database, cell, _) = layout_of([zigzag]);
    scratch.save(&database);
    let client = scratch.serve(Permission::ReadOnly);
    let mut arguments = json!({"cell_id": cell.0, "file_name": "coil.gds"});
    for limits in [None, Some("current"), Some("release_6")] {
        if let Some(limits) = limits {
            arguments["gds_limits"] = json!(limits);
        }
        assert!(client.refused("export.write_gds", arguments.clone()).1.contains("201 points"));
    }
    arguments["gds_limits"] = json!("long_records");
    client.call("export.write_gds", arguments);
    assert_eq!(exports(&scratch), ["coil.gds"]);
}

/// No file name leads out of the export folder or to a device.
#[test]
fn an_export_cannot_leave_its_folder() {
    let scratch = Scratch::new();
    let (database, cell, _) = layout_of([rect(0, 0, 50, 40)]);
    scratch.save(&database);
    let client = scratch.serve(Permission::Edit);
    let outside = scratch.0.join("outside.gds").to_str().unwrap().to_owned();
    let paths = ["../out.gds", "..\\out.gds", "sub/out.gds", "/out.gds", "C:out.gds", "out.gds:stream", "out.gds/..", "..gds", "out", "", &outside];
    for path in paths {
        assert_eq!(client.refused("export.write_gds", json!({"cell_id": cell.0, "file_name": path})).0, "invalid_arguments", "{path}");
    }
    for device in ["nul.gds", "CON.gds", "Com1.gds", "lpt9.old.gds", "aux.gds"] {
        assert!(client.refused("export.write_gds", json!({"cell_id": cell.0, "file_name": device})).1.contains("device"), "{device}");
    }
    assert_eq!(exports(&scratch), <[&str; 0]>::default());
    let mut around: Vec<_> = fs::read_dir(&scratch.0).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
    around.sort();
    assert_eq!(around, ["exports", "package", "project"]);
    for file in ["console.gds", "com10.gds", "null.gds"] {
        client.call("export.write_gds", json!({"cell_id": cell.0, "file_name": file}));
    }
    assert_eq!(exports(&scratch), ["com10.gds", "console.gds", "null.gds"]);
}
