use std::ffi::OsString;

use siliconcraft_engine::Database;

use super::*;

const NEEDED: &str = "chip --base b --ours o --theirs t";

fn parsed(line: &str) -> Result<MergeCommand> {
    let args: Vec<OsString> = line.split(' ').map(OsString::from).collect();
    parse(args.iter().map(OsString::as_os_str))
}

fn request(line: &str) -> (MergeRequest, bool) {
    match parsed(line) {
        Ok(MergeCommand::Run { request, json }) => (request, json),
        other => panic!("{other:?}"),
    }
}

fn cell(name: &str) -> CellName {
    CellName { library: "analog".into(), cell: name.into() }
}

fn layout(name: &str) -> ViewName {
    ViewName { cell: cell(name), kind: ViewKind::Layout }
}

#[test]
fn reads_every_option() {
    let folders = |take| MergeRequest { project: "chip".into(), base: "b".into(), ours: "o".into(), theirs: "t".into(), take, replace: false };
    assert_eq!(request(NEEDED), (folders(vec![]), false));
    let take = vec![("layouts/V3.json".into(), Side::Theirs), ("layouts/V6.json".into(), Side::Ours), ("views/V3.json".into(), Side::Theirs)];
    let options = "--take-theirs layouts/V3.json --json --take-ours layouts/V6.json --take-theirs views/V3.json";
    assert_eq!(request(&format!("{options} {NEEDED}")), (folders(take), true));
    assert_eq!(request(&format!("{NEEDED} --replace")), (MergeRequest { replace: true, ..folders(vec![]) }, false));
    assert_eq!(request("--base b --ours o --theirs t -- --chip").0.project, PathBuf::from("--chip"));
    for line in ["--help", "-h", "help", &format!("{NEEDED} --help")] {
        assert_eq!(parsed(line), Ok(MergeCommand::Help));
    }
    assert_eq!(parsed("--version"), Ok(MergeCommand::Version));
}

#[test]
fn refuses_arguments_that_are_missing_repeated_or_unknown() {
    for (line, expected) in [
        ("--base b --ours o --theirs t", "takes the project folder <dir>"),
        ("chip --ours o --theirs t", "--base is required: the folder of the project in the last commit that both branches have"),
        ("chip --base b --theirs t", "--ours is required"),
        ("chip --base b --ours o", "--theirs is required"),
        ("chip more --base b --ours o --theirs t", "unexpected argument \"more\""),
        ("chip --base b --base c", "--base is given more than once"),
        ("chip --merge x", "unexpected option \"--merge\" of merge"),
        ("chip --base --ours", "--base requires a value"),
        ("chip --take-ours", "--take-ours requires a value"),
    ] {
        let reason = parsed(line).unwrap_err().to_string();
        assert!(reason.contains(expected), "{line}: {reason}");
    }
}

#[test]
fn the_help_has_every_option_and_short_lines() {
    for option in ["--base", "--ours", "--theirs", "--take-ours", "--take-theirs", "--replace", "--json"] {
        assert!(HELP.contains(&format!("{option} <")) || HELP.contains(&format!("[{option}]")), "{option}");
    }
    // A command is one line, however long, so that it can be pasted.
    assert!(HELP.lines().all(|line| line.len() <= 120 || line.starts_with("  siliconcraft-cli merge ./amplifier ")));
}

#[test]
fn a_report_says_what_came_from_where_and_what_to_check() -> Result<()> {
    let (request, _) = request(NEEDED);
    let nothing_new = Merged {
        database: Database::new()?,
        changes: vec![(Side::Ours, Place::Library("pads".into()), Change::Removed), (Side::Theirs, Place::Cell(cell("INV")), Change::Added)],
        left_out: vec![],
        made_twice: vec![],
        renumbered: vec![],
        dropped_links: vec![],
        check_again: vec![],
    };
    let folder = |is_new, kept: Option<&str>, later_work: Option<&str>| Folder {
        is_new,
        kept: kept.map(str::to_owned),
        later_work: later_work.map(str::to_owned),
    };
    let expected = "Merged both designs into chip at revision 0\nOurs, since the base\n  removed library \"pads\"\nTheirs, since the base\n  added \
                    cell \"INV\" in library \"analog\"\nEvery cell is as in ours or as in theirs, with all that it places. No electrical or design \
                    rule was checked.";
    assert_eq!(merged_text(&request, &nothing_new, &folder(true, None, None))?, expected);
    // The same result again can be that of an earlier merge, so nobody may read it as the one that was asked for.
    let again = merged_text(&request, &nothing_new, &folder(false, None, None))?;
    let (first, rest) = again.split_once('\n').unwrap_or_default();
    assert!(first.starts_with("Nothing was written, because chip already had this merged design at revision 0. If Git has merged"), "{first}");
    assert_eq!(Some(rest), expected.split_once('\n').map(|(_, rest)| rest));
    let json: Value = serde_json::from_str(&merged_json(&request, &nothing_new, &folder(false, None, None), JSON_LISTS)?).unwrap();
    assert_eq!((&json["status"], &json["kept"], &json["replaced"]), (&json!("merged_before"), &Value::Null, &Value::Null));

    // Where to find what was there before, and that something of it is not in the result.
    let replaced = folder(true, Some("before-merge-2"), Some("chip has library \"late\""));
    let text = merged_text(&request, &nothing_new, &replaced)?;
    let lines: Vec<_> = text.lines().collect();
    let expected = "Not in the result, because of --replace: chip has library \"late\". If the three folders are from an earlier merge, the branches are \
                    not merged yet";
    assert_eq!(lines[1], expected);
    assert!(lines[2].starts_with("The project as it was is in chip/before-merge-2, which Git ignores. To go back, remove design.json and "));
    assert_eq!(lines[3], "Ours, since the base");
    let json: Value = serde_json::from_str(&merged_json(&request, &nothing_new, &replaced, JSON_LISTS)?).unwrap();
    assert_eq!((&json["kept"], &json["replaced"]), (&json!("chip/before-merge-2"), &json!("chip has library \"late\"")));
    let again = merged_text(&request, &nothing_new, &folder(false, Some("before-merge-1"), None))?;
    assert_eq!(again.lines().nth(1), Some("The last copy that a merge has kept is chip/before-merge-1"));

    let run = |theirs, count, merged| IdRun { theirs, count, merged };
    let merged = Merged {
        changes: (0..25).map(|n| (Side::Theirs, Place::View(layout(&format!("C{n}"))), Change::Changed)).collect(),
        left_out: vec![(Side::Theirs, layout("ONE"))],
        made_twice: vec![Place::Cell(cell("INV"))],
        renumbered: vec![run(12, 1, 13), run(15, 4, 20), run(u64::MAX - 1, 2, 30)],
        dropped_links: vec![DroppedLink { view: layout("TOP"), placed: "M1".into(), from: Side::Theirs, why: LinkLoss::Differs }],
        check_again: vec![
            CheckAgain { cell: cell("TOP"), redrawn: vec![cell("INV"), cell("BUF")] },
            CheckAgain { cell: cell("TWO"), redrawn: vec![] },
        ],
        ..nothing_new
    };
    let new = folder(true, None, None);
    let text = merged_text(&request, &merged, &new)?;
    let lines: Vec<_> = text.lines().collect();
    assert_eq!((lines[1], lines[2]), ("Theirs, since the base", "  changed the layout of cell \"C0\" in library \"analog\""));
    assert_eq!(lines[22], "  and 5 more. Use --json to list them");
    assert_eq!(
        lines[23..25],
        ["Not in the result, because the other version was taken", "  theirs: the layout of cell \"ONE\" in library \"analog\""]
    );
    assert_eq!(lines[26], "  cell \"INV\" in library \"analog\"");
    let last = format!("  {} to {} are now 30 to 31", u64::MAX - 1, u64::MAX);
    assert_eq!(lines[28..31], ["  12 is now 13", "  15 to 18 are now 20 to 23", &last]);
    assert!(lines[31].starts_with("Placed cells that no longer record which instance they are for."));
    let dropped = "  \"M1\" in the layout of cell \"TOP\" in library \"analog\", from theirs: the instance of that name in the merged schematic is not \
                   shown to be the same one";
    assert_eq!(lines[32], dropped);
    assert!(lines[33].ends_with("Run schematic erc, drc, nets and lvs on them"));
    assert_eq!(lines[34..36], ["  cell \"TOP\" in library \"analog\"", "  cell \"TWO\" in library \"analog\""]);
    assert_eq!(lines[37], "  every instance of \"INV\" in the schematic of cell \"TOP\" in library \"analog\"");
    assert_eq!(lines.len(), 39);
    assert!(!text.contains("erified"));

    let json: Value = serde_json::from_str(&merged_json(&request, &merged, &new, JSON_LISTS)?).unwrap();
    assert_eq!((&json["status"], &json["revision"], &json["left_out"]), (&json!("merged"), &json!(0), &json!({})));
    assert_eq!(json["changes"].as_array().map(Vec::len), Some(25));
    assert_eq!(json["changes"][24], json!({ "side": "theirs", "change": "changed", "library": "analog", "cell": "C24", "view": "layout" }));
    assert_eq!(json["not_taken"], json!([{ "side": "theirs", "library": "analog", "cell": "ONE", "view": "layout" }]));
    assert_eq!(json["made_twice"], json!([{ "library": "analog", "cell": "INV" }]));
    assert_eq!(json["renumbered"][1], json!({ "theirs": 15, "count": 4, "merged": 20 }));
    let dropped = json!({ "library": "analog", "cell": "TOP", "view": "layout", "placed": "M1", "from": "theirs", "why": "differs" });
    assert_eq!(json["dropped_records"], json!([dropped]));
    let symbols = json!([{ "library": "analog", "cell": "INV" }, { "library": "analog", "cell": "BUF" }]);
    assert_eq!(json["check_again"][0], json!({ "library": "analog", "cell": "TOP", "redrawn_symbols": symbols }));

    // What there is no room for is counted.
    let short: Value = serde_json::from_str(&merged_json(&request, &merged, &new, 1)?).unwrap();
    let left_out = json!({
        "changes": 25, "check_again": 1, "dropped_records": 1, "made_twice": 1, "not_taken": 1, "redrawn_symbols": 1, "renumbered": 3
    });
    assert_eq!(short["left_out"], left_out);
    Ok(())
}

#[test]
fn conflicts_are_told_with_their_files_and_the_way_on() -> Result<()> {
    let (mut request, _) = request(NEEDED);
    request.ours = "../merge-ours/amplifier/".into();
    let file = |version, file: &str| (version, file.to_owned());
    let conflict = |problem, files| FileConflict { problem, files };
    let views = [Version::Base, Version::Ours, Version::Theirs].map(|version| file(version, "layouts/V3.json")).to_vec();
    let one = [conflict(MergeProblem::View(layout("ONE")), views)];
    let expected = "Nothing was written to chip, because there is 1 conflict between ours and theirs\nBoth sides changed the layout of cell \"ONE\" in \
                    library \"analog\" in different ways\n  base: b/layouts/V3.json\n  ours: ../merge-ours/amplifier/layouts/V3.json\n  theirs: \
                    t/layouts/V3.json\n  To take one version of it whole, add one of these and run this again\n    --take-ours layouts/V3.json\n    \
                    --take-theirs layouts/V3.json";
    assert_eq!(conflicts_text(&request, &one), expected);

    let by = Side::Theirs;
    let library = file(Version::Ours, "libraries/L1.json");
    let others = [
        conflict(MergeProblem::Removed { place: Place::Cell(cell("BUF")), by }, vec![file(Version::Ours, "layouts/V3.json")]),
        conflict(MergeProblem::Removed { place: Place::View(layout("BUF")), by: Side::Ours }, vec![]),
        conflict(MergeProblem::PlacesRemoved { view: layout("TOP"), instance: "X3".into(), master: cell("BUF"), by }, vec![]),
        conflict(MergeProblem::ReadOnly { library: "pads".into() }, vec![library]),
        conflict(MergeProblem::Cycle { placements: (0..22).map(|n| (layout(&format!("C{n}")), "X".into())).collect() }, vec![]),
    ];
    let text = conflicts_text(&request, &others);
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines[0], "Nothing was written to chip, because there are 5 conflicts between ours and theirs");
    assert_eq!(lines[1], "Cell \"BUF\" in library \"analog\" was removed in theirs and changed in ours");
    assert_eq!(lines[3], "The layout of cell \"BUF\" in library \"analog\" was removed in ours and changed in theirs");
    let places = "The layout of cell \"TOP\" in library \"analog\" places cell \"BUF\" in library \"analog\" as \"X3\", which was removed in theirs";
    assert_eq!(lines[4], places);
    assert_eq!(lines[5], "Both sides made library \"pads\", and only one of the two is read-only");
    assert_eq!(lines[8], "  the layout of cell \"C0\" in library \"analog\" places the next one as \"X\"");
    assert_eq!(lines[28], "  and 2 more. Use --json to list them");
    assert!(lines[29].contains("merge --help says what to change in ours or theirs") && !text.contains("--take-"), "{text}");

    let json: Value = serde_json::from_str(&conflicts_json(&request, &others, JSON_LISTS)?).unwrap();
    assert_eq!((&json["status"], json["conflicts"].as_array().map(Vec::len)), (&json!("conflicts"), Some(5)));
    let removed = &json["conflicts"][0];
    assert_eq!((&removed["problem"], &removed["removed_by"], &removed["cell"]), (&json!("removed_and_changed"), &json!("theirs"), &json!("BUF")));
    let files = json!([{ "version": "ours", "file": "layouts/V3.json", "path": "../merge-ours/amplifier/layouts/V3.json" }]);
    assert_eq!((&removed["files"], removed.get("take")), (&files, None));
    assert_eq!(json["conflicts"][2]["master"], json!({ "library": "analog", "cell": "BUF" }));
    assert_eq!(json["conflicts"][4]["placements"].as_array().map(Vec::len), Some(22));
    let json: Value = serde_json::from_str(&conflicts_json(&request, &one, JSON_LISTS)?).unwrap();
    assert_eq!((&json["conflicts"][0]["take"], &json["conflicts"][0]["view"]), (&json!("layouts/V3.json"), &json!("layout")));

    let many: Vec<_> = (0..23).map(|_| one[0].clone()).collect();
    assert!(conflicts_text(&request, &many).ends_with("\nand 3 more. Use --json to list them"));
    Ok(())
}
