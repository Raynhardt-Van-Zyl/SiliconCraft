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
    transistor_beside(&[], &[], &[])
}

/// The same with other texts in the package, and with more rectangles and labels.
fn transistor_beside(changes: &[(&str, &str)], shapes: &[(u32, [i64; 4])], labels: &[(u32, [i64; 2], String)]) -> (Scratch, Session, ViewId) {
    let (scratch, library) = Scratch::documented_with(changes);
    let mut database = scratch.saved();
    let cell = database.create_cell(library, "FET").unwrap();
    let view = database.add_view(cell, ViewKind::Layout).unwrap();
    let transistor = [(1, [0, 0, 300, 240]), (2, [100, -20, 200, 260]), (3, [-30, -30, 330, 270])];
    for &(layer, [x0, y0, x1, y1]) in transistor.iter().chain(shapes) {
        let area = Rect { min: Point { x: x0, y: y0 }, max: Point { x: x1, y: y1 } };
        database.insert_shape(view, LayerId(layer), Geometry::Rect(area)).unwrap();
    }
    for (layer, [x, y], text) in labels {
        database.insert_shape(view, LayerId(*layer), Geometry::Label { at: Point { x: *x, y: *y }, text: text.clone() }).unwrap();
    }
    scratch.save(&database);
    let session = scratch.open();
    (scratch, session, view)
}

fn with_text(session: &Session, view: ViewId, circuits: &str, top: &str, limits: Limits) -> Result<Compared> {
    let other = Other::Netlist { text: format!("title\n{circuits}"), top: top.to_owned() };
    compare(session, view, other, ParallelTransistors::Keep, limits)
}

/// Limits of which only that on the devices, or only that on the names and values, can be reached.
fn devices(devices: usize) -> Limits {
    Limits { devices, text: usize::MAX }
}

fn characters(text: usize) -> Limits {
    Limits { devices: usize::MAX, text }
}

/// The transistor compared with one that has the same size.
fn compared() -> (Scratch, Session, Compared) {
    compared_with_same(transistor())
}

fn compared_with_same((scratch, session, view): (Scratch, Session, ViewId)) -> (Scratch, Session, Compared) {
    let same = ".subckt fet\nM1 d g s b nmos_core_model w=240n l=100n\n.ends";
    let compared = with_text(&session, view, same, "fet", LIMITS).unwrap();
    (scratch, session, compared)
}

/// The limits are lower here, so that the tests stay small if a check is missing.
#[test]
fn a_circuit_of_too_many_devices_is_not_compared() {
    assert_eq!((LIMITS.devices, MAX_NETLIST), (1 << 18, 1 << 18));
    let (_scratch, session, view) = transistor();
    let pair = ".subckt one\nM1 d g s b n w=1u l=1u\n.ends\n.subckt two\nX1 one\nX2 one\n.ends";
    assert!(with_text(&session, view, pair, "two", devices(2)).is_ok());
    let refusal = with_text(&session, view, pair, "two", devices(1)).err().unwrap();
    assert_eq!(refusal.to_string().split(": ").nth(1), Some("\"two\" stands for more than 1 devices, which is more than a layout can have"));
}

/// One long name of an instance is in front of every name below it, so few devices can take all the memory.
#[test]
fn a_circuit_that_repeats_long_names_is_not_compared() {
    assert_eq!(LIMITS.text, 1 << 28);
    let (_scratch, session, view) = transistor();
    let ten: String = (0..10).map(|i| format!("M{i} a n{i} a a n\n")).collect();
    let named = |name: &str| format!(".subckt top a\nX{name} a low\n.ends\n.subckt low a\n{ten}.ends");
    assert!(with_text(&session, view, &named("1"), "top", characters(10_000)).is_ok());
    let refusal = with_text(&session, view, &named(&"x".repeat(1000)), "top", characters(10_000)).err().unwrap();
    let reason = "the names and values in \"top\" have more than 10000 characters once its subcircuits are written out, with 32 more for each; \
                  use shorter names";
    assert_eq!(refusal.to_string().split(": ").nth(1), Some(reason));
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
    // Names from 60 layers of metal1, and labels on 60 layers without a conductor.
    let layer = |id: u32| {
        let conductor = if id < 160 { "conductor = 11\n" } else { "" };
        let name = "x".repeat(100);
        format!(
            "[[layers]]\nid = {id}\nname = '{name}{id}'\ngds_layer = {id}\ngds_datatype = 0\npurpose = 'label'\nconducting = false\n{conductor}\n"
        )
    };
    let layers = (100..220).map(layer).collect::<String>() + "[[layers]]\nid = 15\n";
    let labels: Vec<_> = (100..220).flat_map(|layer| (0..40).map(move |i| (layer, [5010, 10], format!("name_{layer}_{i}")))).collect();
    let bench = transistor_beside(&[("[[layers]]\nid = 15\n", &layers)], &[(11, [5000, 0, 5100, 100])], &labels);
    let (_scratch, session, mut compared) = compared_with_same(bench);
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
    // Short enough that one fits in its list.
    let ground = || GroundPort { side: Side::Schematic, subcircuit: "\u{1}".repeat(60), port: "gnd".to_owned(), instances: 1 };
    compared.report.ground_ports = vec![ground(); 500];
    compared.described = json!({"netlist_title": text(&long), "top": text(&long)});
    let mut entries: Vec<Value> = mismatches.iter().map(|mismatch| compared.show_difference(&session, mismatch)).collect();
    let conductor = Some(LayerId(11));
    let label = Finding { problem: siliconcraft_lvs::Problem::LooseLabel { text: long.clone(), conductor }, places: vec![] };
    entries.push(show_finding(&label));
    compared.report.verdict = Verdict::Undecided { reason: long.clone() };
    let mut reply = Reply::new();
    compared.describe(&mut reply);
    let shown = reply.into_members();
    let layers = shown["names_from_other_layers"].as_array().unwrap();
    assert!(layers.len() > 20 && layers.iter().all(|layer| layer["names"][0].is_string() && layer["names_cut_from"] == 40), "{layers:?}");
    assert_eq!(shown["names_from_other_layers_cut_from"], 60);
    assert_eq!(shown["not_covered"]["layers_without_conductor"]["layers_cut_from"], 60);
    assert_eq!(shown["ports_named_gnd_on_other_nets"].as_array().unwrap().len(), 1);
    assert_eq!(shown["ports_named_gnd_on_other_nets_cut_from"], 500);
    let head = Value::Object(shown).to_string().len();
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
        for (at, (own, parts)) in circuits.iter().enumerate() {
            text += &format!(".subckt c{at} a\n");
            (0..*own).for_each(|i| text += &format!("M{i} a a a a n\n"));
            for (i, part) in parts.iter().enumerate() {
                let name = if at == 0 { "unknown".to_owned() } else { format!("c{}", part.index(at)) };
                text += &format!("X{i} a {name}\n");
            }
            text += ".ends\n";
        }
        let netlist = parse(&text, Dialect::Ngspice).unwrap();
        let (top, size) = (format!("c{}", circuits.len() - 1), walk(&circuits, circuits.len() - 1));
        prop_assert!(check_size(&netlist, &top, devices(size)).is_ok());
        prop_assert!(size == 0 || check_size(&netlist, &top, devices(size - 1)).is_err());
    }
}

#[test]
fn a_circuit_is_counted_before_it_is_written_out() {
    let netlist = tower(30);
    let count = |top: &str, limit: usize| check_size(&netlist, top, devices(limit)).is_ok();
    assert!(count("c2", 100) && !count("c2", 99));
    assert!(count("C0", 1) && !count("c0", 0));
    // Ten to the thirtieth is beyond any counter.
    assert!(!count("c30", usize::MAX - 1));
    // What is not under the top does not count, and what is unknown is left to the comparison.
    assert!(count("c1", 10) && count("nothing", 1));

    // An empty circuit is counted too: a million of them take as much time to walk.
    let empty = parse("title\n.subckt e a\n.ends\n.subckt p a\nX1 a e\nX2 a e\nX3 a model\n.ends", Dialect::Ngspice).unwrap();
    assert!(check_size(&empty, "p", devices(3)).is_ok() && check_size(&empty, "p", devices(2)).is_err());
    // A circuit inside itself ends the count, and the comparison refuses it.
    let endless = parse("title\n.subckt p a\nX1 a q\nX2 a q\n.ends\n.subckt q a\nX1 a p\nM1 a a a a n\n.ends", Dialect::Ngspice).unwrap();
    assert!(check_size(&endless, "p", LIMITS).is_ok());
    // A chain of very many levels does not take the stack.
    let deep: String = (0..5000).map(|i| format!(".subckt d{i} a\nX1 a d{}\n.ends\n", i + 1)).collect();
    let deep = parse(&format!("title\n{deep}.subckt d5000 a\nM1 a a a a n\n.ends"), Dialect::Ngspice).unwrap();
    assert!(check_size(&deep, "d0", devices(1)).is_ok() && check_size(&deep, "d0", devices(0)).is_err());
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
    assert!(check_size(&netlist, "top", devices(9_000_000)).is_ok() && check_size(&netlist, "top", devices(8_999_999)).is_err());
    let counting = started.elapsed();
    assert!(counting < 4 * reading, "{counting:?} to count, {reading:?} to read");
}

/// The comparison refuses a source, but only once it has written all of them out.
#[test]
fn the_values_of_a_source_are_counted() {
    let is_within = |given: &str, points: &str| {
        let text = format!("title\n.subckt low a p={given}\nV1 a 0 PWL(0 {{p}}{points})\n.ends\n.subckt top a\nX1 a low\nX2 a low\n.ends");
        check_size(&parse(&text, Dialect::Ngspice).unwrap(), "top", characters(2000)).is_ok()
    };
    assert!(is_within("1", " 1 2"));
    assert!(!is_within(&"1".repeat(1000), " 1 2"));
    assert!(!is_within("1", &" 1 2".repeat(300)));
}

/// The largest circuits with names as tools write them are not refused.
#[test]
fn a_circuit_of_as_many_devices_as_a_layout_can_have_is_within_the_limits() {
    let mut text = "title\n.subckt level_0 in out vdd vss\n".to_owned();
    (0..4).for_each(|i| text += &format!("MN{i} out in net_{i} vss nmos_core_model w={{2*wn}} l=0.1u m=2\n"));
    text += ".param wn=1u\n.ends\n";
    for level in 1..=8 {
        let parts: String = (0..4).map(|i| format!("XI{i} in net_{i} vdd vss level_{}\n", level - 1)).collect();
        text += &format!(".subckt level_{level} in out vdd vss\n{parts}.ends\n");
    }
    let netlist = parse(&text, Dialect::Ngspice).unwrap();
    assert!(check_size(&netlist, "level_8", LIMITS).is_ok());
    assert!(check_size(&netlist, "level_8", Limits { devices: LIMITS.devices - 1, ..LIMITS }).is_err());
}

proptest! {
    /// The characters that are counted are those of the circuit once it is written out, or a few more. So a long name
    /// or value counts wherever it comes from: an instance, a net outside or inside, a port, a model or a parameter.
    #[test]
    fn the_characters_of_a_written_out_circuit_are_counted(
        lengths in proptest::array::uniform12(prop_oneof![4 => 0..8_usize, 1 => 200..300_usize]),
        parts in proptest::collection::vec((0..4_usize, 1..4_usize), 1..5),
    ) {
        let long = |at: usize| "x".repeat(lengths[at]);
        let mut text = format!("title\n.global glob{}\n.param outer=2\n", long(0));
        text += &format!(".subckt c0 port{} other p=word{} q=1\n.param local={{2*q}}\n", long(2), long(3));
        text += &format!(".model own{} nmos version=ver{}\n", long(4), long(5));
        text += &format!("M1 port{} in{} glob{} 0 own{} w={{local}} kind={{p}} type={{p}}\n", long(2), long(6), long(0), long(4));
        text += &format!("M2{} other in{} other other own{} name{}={{outer}}\n.ends\n", long(7), long(6), long(4), long(9));
        for (at, &(own, instances)) in parts.iter().enumerate() {
            text += &format!(".subckt c{} port other p=word\n", at + 1);
            (0..own).for_each(|i| text += &format!("M{i} port other n{i} n0 nch{}\n", long(8)));
            (0..instances).for_each(|i| text += &format!("X{i}{} port net{i}{} c{at} p=given{}\n", long(10), long(11), long(3)));
            text += ".ends\n";
        }
        let top = format!("c{}", parts.len());
        let netlist = parse(&text, Dialect::Ngspice).unwrap();
        let flat = siliconcraft_netlist::flatten(&netlist, &top).unwrap();
        let mut words: Vec<&str> = Vec::new();
        for device in &flat.devices {
            words.push(&device.name);
            words.extend(device.terminals.iter().chain(&device.model).map(String::as_str));
        }
        for model in &flat.models {
            words.extend([model.name.as_str(), &model.kind]);
        }
        let given = flat.devices.iter().map(|device| &device.parameters).chain(flat.models.iter().map(|model| &model.parameters));
        words.extend(given.flatten().flat_map(|(name, value)| [name.as_str(), value]));
        let nets: BTreeSet<&str> = flat.devices.iter().flat_map(|device| &device.terminals).map(String::as_str).collect();
        words.extend(nets);
        // Every instance has its place too, and what it is given.
        let inside = flat.devices.iter().filter_map(|device| device.name.split_once('.'));
        let places: BTreeSet<&str> = inside.flat_map(|(_, name)| name.match_indices('.').map(|(end, _)| &name[..=end])).collect();
        let given = format!("given{}", long(3));
        words.extend(places.iter().flat_map(|place| [place, "p", given.as_str()]));
        let written: usize = words.iter().map(|word| word.len() + 32).sum();
        prop_assert!(check_size(&netlist, &top, characters(written - 1)).is_err());
        // A value can be shorter than the longest one it could be.
        prop_assert!(check_size(&netlist, &top, characters(3 * written)).is_ok());
    }
}
