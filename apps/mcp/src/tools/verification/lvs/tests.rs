//! What no small design shows: a comparison without an answer, very long names, and circuits that stand for very
//! many devices.

use proptest::prelude::*;
use siliconcraft_database::ViewKind;
use siliconcraft_engine::Geometry;
use siliconcraft_geometry::Point;
use siliconcraft_lvs::{Mapping, Merge, Terminal};

use super::*;
use crate::tools::reply::MAX_REPLY_BYTES;
use crate::tools::tests::Scratch;

/// A project with one transistor without a tap.
fn transistor() -> (Scratch, Session, ViewId) {
    let (scratch, library) = Scratch::documented();
    let mut database = scratch.saved();
    let cell = database.create_cell(library, "FET").unwrap();
    let view = database.add_view(cell, ViewKind::Layout).unwrap();
    for (layer, [x0, y0, x1, y1]) in [(1, [0, 0, 300, 240]), (2, [100, -20, 200, 260]), (3, [-30, -30, 330, 270])] {
        let area = Rect { min: Point { x: x0, y: y0 }, max: Point { x: x1, y: y1 } };
        database.insert_shape(view, LayerId(layer), Geometry::Rect(area)).unwrap();
    }
    scratch.save(&database);
    let session = scratch.open();
    (scratch, session, view)
}

fn with_text(session: &Session, view: ViewId, circuits: &str, top: &str, limit: usize) -> Result<Compared> {
    let other = Other::Netlist { text: format!("title\n{circuits}"), top: top.to_owned() };
    compare(session, view, other, ParallelTransistors::Keep, limit)
}

/// The transistor compared with one that has the same size.
fn compared() -> (Scratch, Session, Compared) {
    let (scratch, session, view) = transistor();
    let same = ".subckt fet\nM1 d g s b nmos_core_model w=240n l=100n\n.ends";
    let compared = with_text(&session, view, same, "fet", 1).unwrap();
    (scratch, session, compared)
}

/// The limit is lower here, so that the test stays small if the check is missing.
#[test]
fn a_circuit_of_too_many_devices_is_not_compared() {
    assert_eq!((MAX_DEVICES, MAX_NETLIST), (1 << 18, 1 << 18));
    let (_scratch, session, view) = transistor();
    let pair = ".subckt one\nM1 d g s b n w=1u l=1u\n.ends\n.subckt two\nX1 one\nX2 one\n.ends";
    assert!(with_text(&session, view, pair, "two", 2).is_ok());
    let refusal = with_text(&session, view, pair, "two", 1).err().unwrap();
    assert_eq!(refusal.to_string().split(": ").nth(1), Some("\"two\" stands for more than 1 devices, which is more than a layout can have"));
}

#[test]
fn only_a_match_reads_as_a_match() {
    let (_scratch, _session, mut compared) = compared();
    assert!(matches!(compared.report.verdict, Verdict::Incomplete { .. }));
    let matched = Verdict::Matched(Mapping { devices: vec![], nets: vec![] });
    let mismatched = Verdict::Mismatched { mismatches: vec![Mismatch::MisplacedPorts { ports: vec![] }], omitted: 3 };
    let undecided = Verdict::Undecided { reason: "the search reached its limit".into() };
    let partly = |found: &Verdict| Verdict::Incomplete { findings: 1, found: Box::new(found.clone()) };
    let cases = [
        (matched.clone(), "matched", None, "The layout matches: "),
        (mismatched.clone(), "mismatched", None, "The layout does not match: 4 difference(s)"),
        (undecided.clone(), "undecided", None, "Undecided, which is not a match"),
        (partly(&matched), "incomplete", Some("matched"), "neither a match nor a proven difference"),
        (partly(&mismatched), "incomplete", Some("mismatched"), "neither a match nor a proven difference"),
        (partly(&undecided), "incomplete", Some("undecided"), "neither a match nor a proven difference"),
    ];
    for (verdict, status, understood, words) in cases {
        compared.report.verdict = verdict.clone();
        let mut reply = Reply::new();
        compared.describe(&mut reply);
        let shown = Value::Object(reply.into_members());
        assert_eq!((&shown["status"], &shown["matched"]), (&json!(status), &json!(status == "matched")));
        assert_eq!(shown.get("status_of_understood_part"), understood.map(|status| json!(status)).as_ref());
        assert!(shown["meaning"].as_str().unwrap().contains(words), "{shown}");
        let decided = status != "undecided" && understood != Some("undecided");
        assert_eq!(shown.get("undecided_reason"), (!decided).then(|| json!("the search reached its limit")).as_ref());
        // The comparison keeps some differences, and says how many more there are.
        let counts = if matches!(differences(&verdict), ([_], 3)) { (json!(4), Some(json!(3))) } else { (json!(0), None) };
        assert_eq!((shown["difference_count"].clone(), shown.get("differences_not_listed").cloned()), counts);
    }
}

/// Whatever a design and a netlist hold, what every page has leaves room for the longest entry.
#[test]
fn the_longest_names_leave_room_for_every_difference() {
    let (_scratch, session, mut compared) = compared();
    let long = "\u{1}".repeat(5000);
    let net = || NetRef { net: long.clone(), counterpart: Some(long.clone()) };
    let pair = || Pair { layout: long.clone(), schematic: long.clone() };
    let terminal = || Terminal { device: long.clone(), terminal: "gate" };
    let mismatches = [
        Mismatch::Ports { layout: vec![net(); 500], schematic: vec![net(); 500] },
        Mismatch::MisplacedPorts { ports: vec![net(); 500] },
        Mismatch::Devices { side: Side::Layout, element: 'M', model: Some(long.clone()), names: vec![long.clone(); 500] },
        Mismatch::Devices { side: Side::Schematic, element: 'M', model: None, names: vec![long.clone(); 500] },
        Mismatch::Connection { layout: net(), schematic: net(), terminals: vec![(terminal(), terminal()); 500] },
        Mismatch::Model { layout: Some(long.clone()), schematic: None, devices: vec![pair(); 500] },
        Mismatch::Parameter {
            element: 'M',
            parameter: long.clone(),
            layout: Some(long.clone()),
            schematic: Some(long.clone()),
            as_text: true,
            devices: vec![pair(); 500],
        },
    ];
    let merge = || Merge { device: long.clone(), from: vec![long.clone(); 2] };
    compared.report.layout_merges = vec![merge(); 3];
    compared.report.schematic_defaults = vec![(long.clone(), long.clone()); 500];
    compared.described = json!({"netlist_title": text(&long), "top": text(&long)});
    let entries: Vec<Value> = mismatches.iter().map(|mismatch| compared.show_difference(&session, mismatch)).collect();
    compared.report.verdict = Verdict::Undecided { reason: long.clone() };
    let mut reply = Reply::new();
    compared.describe(&mut reply);
    let head = reply.into_text().len();
    for entry in entries {
        let bytes = entry.to_string().len();
        assert!(head + bytes + 1000 < MAX_REPLY_BYTES, "{head} and {bytes}");
        assert!(entry["message_cut_from_chars"].is_u64(), "{entry}");
    }
}

/// `levels` circuits, each with ten of the one before.
fn tower(levels: usize) -> Netlist {
    let mut text = "title\n.subckt c0 a\nM1 a a a a n\n.ends\n".to_owned();
    for level in 1..=levels {
        let parts: String = (0..10).map(|i| format!("X{i} a C{}\n", level - 1)).collect();
        text += &format!(".subckt c{level} a\n{parts}.ends\n");
    }
    parse(&text, Dialect::Ngspice).unwrap()
}

proptest! {
    /// The count is that of a walk through every instance.
    #[test]
    fn the_count_is_that_of_the_written_out_circuit(
        circuits in proptest::collection::vec((0..4_usize, proptest::collection::vec(any::<prop::sample::Index>(), 0..4)), 1..7)
    ) {
        fn walk(circuits: &[(usize, Vec<prop::sample::Index>)], at: usize) -> usize {
            let (devices, parts) = &circuits[at];
            devices + parts.iter().map(|part| if at == 0 { 1 } else { walk(circuits, part.index(at)).max(1) }).sum::<usize>()
        }
        let mut text = "title\n".to_owned();
        for (at, (devices, parts)) in circuits.iter().enumerate() {
            text += &format!(".subckt c{at} a\n");
            (0..*devices).for_each(|i| text += &format!("M{i} a a a a n\n"));
            for (i, part) in parts.iter().enumerate() {
                let name = if at == 0 { "unknown".to_owned() } else { format!("c{}", part.index(at)) };
                text += &format!("X{i} a {name}\n");
            }
            text += ".ends\n";
        }
        let netlist = parse(&text, Dialect::Ngspice).unwrap();
        let (top, size) = (format!("c{}", circuits.len() - 1), walk(&circuits, circuits.len() - 1));
        prop_assert!(check_size(&netlist, &top, size).is_ok());
        prop_assert!(size == 0 || check_size(&netlist, &top, size - 1).is_err());
    }
}

#[test]
fn a_circuit_is_counted_before_it_is_written_out() {
    let netlist = tower(30);
    let count = |top: &str, limit: usize| check_size(&netlist, top, limit).is_ok();
    assert!(count("c2", 100) && !count("c2", 99));
    assert!(count("C0", 1) && !count("c0", 0));
    // Ten to the thirtieth is beyond any counter.
    assert!(!count("c30", usize::MAX - 1));
    // What is not under the top does not count, and what is unknown is left to the comparison.
    assert!(count("c1", 10) && count("nothing", 1));

    // An empty circuit is counted too: a million of them take as much time to walk.
    let empty = parse("title\n.subckt e a\n.ends\n.subckt p a\nX1 a e\nX2 a e\nX3 a model\n.ends", Dialect::Ngspice).unwrap();
    assert!(check_size(&empty, "p", 3).is_ok() && check_size(&empty, "p", 2).is_err());
    // A circuit inside itself ends the count, and the comparison refuses it.
    let endless = parse("title\n.subckt p a\nX1 a q\nX2 a q\n.ends\n.subckt q a\nX1 a p\nM1 a a a a n\n.ends", Dialect::Ngspice).unwrap();
    assert!(check_size(&endless, "p", 100).is_ok());
    // A chain of very many levels does not take the stack.
    let deep: String = (0..5000).map(|i| format!(".subckt d{i} a\nX1 a d{}\n.ends\n", i + 1)).collect();
    let deep = parse(&format!("title\n{deep}.subckt d5000 a\nM1 a a a a n\n.ends"), Dialect::Ngspice).unwrap();
    assert!(check_size(&deep, "d0", 1).is_ok() && check_size(&deep, "d0", 0).is_err());
}

/// Counting takes no longer than reading the text did, however often a circuit is used.
#[test]
fn a_circuit_that_is_used_very_often_is_counted_once() {
    let parts = |circuit: &str| (0..3000).map(|i| format!("X{i} a {circuit}\n")).collect::<String>();
    let text = format!("title\n.subckt top a\n{}.ends\n.subckt mid a\n{}.ends\n.subckt low a\nM1 a a a a n\n.ends", parts("mid"), parts("low"));
    let started = std::time::Instant::now();
    let netlist = parse(&text, Dialect::Ngspice).unwrap();
    let reading = started.elapsed();
    let started = std::time::Instant::now();
    assert!(check_size(&netlist, "top", 9_000_000).is_ok() && check_size(&netlist, "top", 8_999_999).is_err());
    let counting = started.elapsed();
    assert!(counting < 4 * reading, "{counting:?} to count, {reading:?} to read");
}
