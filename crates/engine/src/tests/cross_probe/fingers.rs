//! Instances that stand for several gate fingers, and sources that are tied to their well or substrate by an abutted tap.

use super::*;

mod random;

const HOW: [ParallelTransistors; 3] = [ParallelTransistors::Keep, ParallelTransistors::AddMultipliers, ParallelTransistors::AddWidths];

/// An empty project whose devices count their fingers with `ng`, so that `w=480n ng=2` is two fingers of 240.
fn counting() -> TestResult<Chip> {
    let mut chip = Chip::new()?;
    count_fingers(&mut chip)?;
    Ok(chip)
}

pub(super) fn count_fingers(chip: &mut Chip) -> TestResult {
    for device in chip.session.technology.as_mut().ok_or("no technology")?.devices.iter_mut().filter(|device| device.name != "gate_resistor") {
        device.parameters.push("ng".into());
        device.optional_parameters.push("ng".into());
        device.finger_count = Some("ng".into());
    }
    Ok(())
}

fn probe(chip: &Chip, layout: ViewId, schematic: ViewId, parallel_transistors: ParallelTransistors) -> Result<CrossProbe> {
    let options = CompareOptions { reduction: Reduction { parallel_transistors, ..Reduction::default() }, ..CompareOptions::default() };
    chip.session.cross_probe(layout, schematic, &options)
}

/// The basis, the members of the only link, and whether the answer is complete and certain.
type Seen = (Basis, [Vec<String>; 2], bool, bool);

fn asked(chip: &Chip, probe: &CrossProbe, names: &str) -> TestResult<Seen> {
    let path = if names.is_empty() { vec![] } else { chip.path(probe.views().1, names) };
    let answer = chip.session.probe_instance(probe, &path)?;
    let [link] = &answer.links[..] else { return Err(format!("{names} has {} links", answer.links.len()).into()) };
    assert_eq!(answer.unlinked, []);
    Ok((link.basis, chip.members(probe, link), answer.complete, answer.is_certain()))
}

fn members(layout: &[&str], schematic: &[&str]) -> [Vec<String>; 2] {
    [layout, schematic].map(|side| side.iter().map(|&name| name.to_owned()).collect())
}

const NETS: &str = "Y A VSS VSS";

#[test]
fn an_instance_leads_to_all_of_its_fingers_and_each_finger_back() -> TestResult {
    let mut chip = counting()?;
    let one = chip.schematic("ONE", "Y A VSS", &[("M1", "nmos_core", "w=480n l=100n ng=2", NETS)])?;
    let twice = chip.schematic("TWICE", "Y A VSS", &[("M1", "nmos_core", "w=480n l=100n ng=2 m=2", NETS)])?;
    let block = chip.schematic("BLOCK", "Y A VSS", &[("X1", "ONE", "", "Y A VSS")])?;
    for (schematic, name, count) in [(one, "M1", 2), (twice, "M1", 4), (block, "X1/M1", 2)] {
        let layout = chip.layout(&format!("DRAWN{}", schematic.0), row(&vec![(N, "Y A VSS"); count], "Y A VSS"), &[])?;
        let fingers: Vec<_> = (0..count).map(|at| format!("M_{}_0", 5000 * at + 100)).collect();
        let apart: Vec<_> = fingers.iter().map(String::as_str).collect();
        let together = fingers.join("+");
        for how in HOW {
            let probe = probe(&chip, layout, schematic, how)?;
            let merged = how != ParallelTransistors::Keep;
            let expected = if merged {
                (Basis::Match, members(&[&together], &[name]), true, true)
            } else {
                // All fingers are there, and nothing is certain in a layout that does not match.
                (Basis::NamedNets, members(&apart, &[name]), true, false)
            };
            assert_eq!(asked(&chip, &probe, name)?, expected, "{how:?}");
            assert_eq!(asked(&chip, &probe, "")?, expected, "{how:?}");
            let answer = chip.session.probe_instance(&probe, &chip.path(schematic, name))?;
            assert_eq!(answer.bounds, Some(rect(100, 0, 5000 * count as i64 - 4800, 240)));
            // Widths forget the fingers, and the total width is what was compared.
            let channels = (how != ParallelTransistors::AddWidths).then_some(count as u64);
            assert_eq!((answer.links[0].channels(), answer.links[0].schematic[0][0].channels), ((count as u64, channels), channels));
            for at in 0..count {
                let back = chip.session.probe_point(&probe, p(5000 * at as i64 + 150, 100))?;
                assert_eq!((back.here.len(), &back.links, back.links[0].is_certain()), (1, &answer.links, merged));
            }
        }
    }
    Ok(())
}

#[test]
fn fingers_of_instances_in_parallel_belong_to_all_of_them_together() -> TestResult {
    let mut chip = counting()?;
    let parts = [("M1", "nmos_core", "w=480n l=100n ng=2", NETS), ("M2", "nmos_core", "w=240n l=100n", NETS)];
    let schematic = chip.schematic("PAIR", "Y A VSS", &parts)?;
    let layout = chip.layout("PAIR", row(&[(N, "Y A VSS"); 3], "Y A VSS"), &[])?;
    let fingers = ["M_100_0", "M_5100_0", "M_10100_0"];
    let together = fingers.join("+");
    for how in HOW {
        let probe = probe(&chip, layout, schematic, how)?;
        let (basis, members) = match how {
            ParallelTransistors::Keep => (Basis::NamedNets, members(&fingers, &["M1", "M2"])),
            _ => (Basis::Match, members(&[&together], &["M1+M2"])),
        };
        for name in ["M1", "M2"] {
            assert_eq!(asked(&chip, &probe, name)?, (basis, members.clone(), false, false), "{how:?}");
        }
        assert_eq!(asked(&chip, &probe, "")?, (basis, members, true, basis == Basis::Match), "{how:?}");
        assert!(!chip.session.probe_point(&probe, p(150, 100))?.is_certain());
    }

    // Alike and not in parallel: the drains are nets of their own, which nothing outside tells apart.
    let parts = [("M1", "nmos_core", "w=480n l=100n ng=2", "x A VSS VSS"), ("M2", "nmos_core", "w=480n l=100n ng=2", "y A VSS VSS")];
    let schematic = chip.schematic("ALIKE", "A VSS", &parts)?;
    let layout = chip.layout("ALIKE", row(&[(N, "x A VSS"), (N, "y A VSS"), (N, "x A VSS"), (N, "y A VSS")], "A VSS"), &[])?;
    for how in [ParallelTransistors::AddMultipliers, ParallelTransistors::AddWidths] {
        let probe = probe(&chip, layout, schematic, how)?;
        let both = members(&["M_100_0+M_10100_0", "M_5100_0+M_15100_0"], &["M1", "M2"]);
        assert_eq!(asked(&chip, &probe, "M2")?, (Basis::Match, both.clone(), false, false));
        assert_eq!(asked(&chip, &probe, "")?, (Basis::Match, both, true, true));
        let link = &chip.session.probe_point(&probe, p(150, 100))?.links[0];
        assert!(link.is_match() && link.is_whole() && !link.is_certain());
    }
    Ok(())
}

/// Merged, one finger of two is one device against one instance. That is no reason to call it all of the instance.
#[test]
fn an_answer_is_complete_only_if_every_finger_is_drawn_and_no_more() -> TestResult {
    use Basis::{Connections, Match, NamedNets};
    use ParallelTransistors::{AddMultipliers, AddWidths, Keep};
    let mut chip = counting()?;
    let two = chip.schematic("TWO", "Y A VSS", &[("M1", "nmos_core", "w=480n l=100n ng=2", NETS)])?;
    let uneven = chip.schematic("UNEVEN", "Y A VSS", &[("M1", "nmos_core", "w=720n l=100n ng=2", NETS)])?;
    let mut layout = |name: &str, fets: &[Fet]| {
        let fets: Vec<_> = fets.iter().map(|&fet| (fet, "Y A VSS")).collect();
        chip.layout(name, row(&fets, "Y A VSS"), &[])
    };
    let drawn = [layout("ONE", &[N])?, layout("THREE", &[N; 3])?, layout("OTHER", &[N, WIDE])?];
    let [one, three, other] = drawn;
    for (layout, schematic, how, basis, complete, certain) in [
        (one, two, Keep, Connections, false, false),
        (one, two, AddMultipliers, Connections, false, false),
        (one, two, AddWidths, Connections, false, false),
        (three, two, Keep, NamedNets, false, false),
        (three, two, AddMultipliers, Connections, false, false),
        (three, two, AddWidths, Connections, false, false),
        // Every finger is there, and one has another width.
        (other, two, Keep, NamedNets, true, false),
        (other, two, AddMultipliers, NamedNets, true, false),
        (other, two, AddWidths, Connections, false, false),
        // The widths add up to the right one. This option asks for no more.
        (other, uneven, AddMultipliers, NamedNets, true, false),
        (other, uneven, AddWidths, Match, true, true),
    ] {
        let probe = probe(&chip, layout, schematic, how)?;
        let count = probe.extraction().devices().len();
        let (found, members, is_complete, is_certain) = asked(&chip, &probe, "M1")?;
        assert_eq!((found, is_complete, is_certain), (basis, complete, certain), "{count} for {how:?}");
        assert_eq!(members[0].join("+").split('+').count(), count, "every finger is listed, whatever is wrong with it");
        let answer = chip.session.probe_instance(&probe, &[])?;
        assert_eq!((answer.links[0].is_whole(), answer.bounds.is_some()), (complete, true));
        assert_eq!(chip.session.probe_point(&probe, p(150, 100))?.links, answer.links);
    }
    Ok(())
}

/// Two instances that nothing tells apart, on drains of their own. One finger too many on one drain does not stand for the one
/// that is missing on the other, although the numbers add up.
#[test]
fn a_finger_on_the_wrong_net_does_not_make_up_for_a_missing_one() -> TestResult {
    use ParallelTransistors::{AddMultipliers, AddWidths};
    let mut chip = counting()?;
    let part = |name, size, nets| (name, "nmos_core", size, nets);
    let (two, one) = ("w=480n l=100n ng=2", "w=240n l=100n");
    let even = chip.schematic("EVEN", "A VSS", &[part("M1", two, "x A VSS VSS"), part("M2", two, "y A VSS VSS")])?;
    let uneven = chip.schematic("UNEVEN", "A VSS", &[part("M1", two, "x A VSS VSS"), part("M2", one, "y A VSS VSS")])?;
    let mut layout = |name: &str, drains: &[(Fet, &str)]| {
        let nets: Vec<_> = drains.iter().map(|(fet, drain)| (*fet, format!("{drain} A VSS"))).collect();
        chip.layout(name, row(&nets.iter().map(|(fet, nets)| (*fet, nets.as_str())).collect::<Vec<_>>(), "A VSS"), &[])
    };
    let moved = layout("MOVED", &[(N, "x"), (N, "x"), (N, "x"), (N, "y")])?;
    let wide = layout("WIDE", &[(WIDE, "x"), (WIDE, "x"), (WIDE, "y"), (WIDE, "y")])?;
    let three = layout("THREE", &[(WIDE, "x"), (WIDE, "x"), (WIDE, "y")])?;
    for (layout, schematic, how, complete) in [
        (moved, even, AddMultipliers, false),
        (moved, even, AddWidths, false),
        // Every pairing gives each instance its two fingers, all with another width.
        (wide, even, AddMultipliers, true),
        // The instances cannot be told apart, so either could be the one with two fingers here.
        (three, uneven, AddMultipliers, false),
    ] {
        let probe = probe(&chip, layout, schematic, how)?;
        let answer = chip.session.probe_instance(&probe, &[])?;
        let [link] = &answer.links[..] else { return Err("one group".into()) };
        assert_eq!((link.basis, link.layout.len(), link.schematic.len()), (Basis::Connections, 2, 2), "{how:?}");
        assert_eq!((answer.complete, link.is_whole(), answer.is_certain()), (complete, complete, false), "{how:?}: {:?}", link.channels());
    }
    Ok(())
}

/// With a tolerance for `m`, a match allows a finger to be missing. The numbers are known, so no answer calls it whole.
#[test]
fn a_match_that_allows_another_number_of_fingers_does_not_make_the_answer_certain() -> TestResult {
    let mut chip = counting()?;
    let schematic = chip.schematic("TWO", "Y A VSS", &[("M1", "nmos_core", "w=480n l=100n ng=2", NETS)])?;
    let layout = chip.layout("ONE", row(&[(N, "Y A VSS")], "Y A VSS"), &[])?;
    let check = siliconcraft_lvs::Check::Within { ppm: 500_000 };
    let parameters = vec![siliconcraft_lvs::ParameterRule { element: 'M', parameter: "m".into(), check }];
    let probe = chip.session.cross_probe(layout, schematic, &CompareOptions { parameters, ..CompareOptions::default() })?;
    assert_eq!(asked(&chip, &probe, "M1")?, (Basis::Match, members(&["M_100_0"], &["M1"]), false, false));
    assert!(!chip.session.probe_point(&probe, p(150, 100))?.is_certain());
    Ok(())
}

/// Two devices with one model in parallel, each as two fingers. The numbers of instances and of transistors differ, so
/// what counts is how many channels of each device there are.
#[test]
fn devices_that_share_a_model_are_counted_by_their_channels() -> TestResult {
    for (twins, asks, is_other) in [(2, "ng=2", false), (1, "ng=2", true), (3, "ng=2", true), (1, "ng=4", false)] {
        let mut chip = counting()?;
        let technology = chip.session.technology.as_mut().ok_or("no technology")?;
        let nmos = technology.devices.iter().find(|device| device.name == "nmos_core").ok_or("no device")?;
        let mut twin = siliconcraft_pdk::DeviceDef { name: "nmos_twin".into(), ..nmos.clone() };
        twin.layout.as_mut().ok_or("no layout")?.markers.push(LOW_VT);
        technology.devices.push(twin);
        let width = if asks == "ng=4" { "w=960n" } else { "w=480n" };
        let twin = format!("{width} l=100n {asks}");
        let parts = [("M1", "nmos_core", "w=480n l=100n ng=2", NETS), ("M2", "nmos_twin", twin.as_str(), NETS)];
        let schematic = chip.schematic("CELL", "Y A VSS", &parts)?;
        let mut shapes = row(&[(N, "Y A VSS"); 4], "Y A VSS");
        shapes.extend((0..twins).map(|at| 5000 * at).map(|x| (LOW_VT, boxed(x - 30, -30, x + 330, 270))));
        let layout = chip.layout("CELL", shapes, &[])?;
        let probe = probe(&chip, layout, schematic, ParallelTransistors::Keep)?;
        let answer = chip.session.probe_instance(&probe, &[])?;
        assert_eq!((answer.links.len(), answer.links[0].basis, answer.is_certain()), (1, Basis::NamedNets, false));
        assert_eq!(answer.links[0].other_type, is_other, "{twins} drawn of {asks}");
        // With a channel missing it is not known which device has too few. Both have some, so they are the same two.
        assert_eq!(answer.complete, asks == "ng=2");
    }
    Ok(())
}

/// Declare `nmos_twin`, which is an `nmos_core` under a marker with the same model.
fn add_twin(chip: &mut Chip) -> TestResult {
    let technology = chip.session.technology.as_mut().ok_or("no technology")?;
    let nmos = technology.devices.iter().find(|device| device.name == "nmos_core").ok_or("no device")?;
    let mut twin = siliconcraft_pdk::DeviceDef { name: "nmos_twin".into(), ..nmos.clone() };
    twin.layout.as_mut().ok_or("no layout")?.markers.push(LOW_VT);
    technology.devices.push(twin);
    Ok(())
}

/// Merged, there is one transistor of each device on both sides, and the number of channels is right in all. One of the
/// two has a finger too many all the same, and the other one too few.
#[test]
fn a_finger_of_one_device_does_not_make_up_for_one_of_another() -> TestResult {
    for (drawn, is_other) in [([3, 2], true), ([2, 3], false), ([2, 2], false)] {
        let mut chip = counting()?;
        add_twin(&mut chip)?;
        let parts = [("M1", "nmos_core", "w=480n l=100n ng=2", NETS), ("M2", "nmos_twin", "w=1440n l=100n ng=3", NETS)];
        let schematic = chip.schematic("CELL", "Y A VSS", &parts)?;
        let fets: Vec<_> = [N, WIDE].into_iter().zip(drawn).flat_map(|(fet, count)| vec![(fet, "Y A VSS"); count]).collect();
        let mut shapes = row(&fets, "Y A VSS");
        let twins = fets.iter().enumerate().filter(|(_, (fet, _))| fet.w == WIDE.w);
        shapes.extend(twins.map(|(at, _)| 5000 * at as i64).map(|x| (LOW_VT, boxed(x - 30, -30, x + 330, 510))));
        let layout = chip.layout("CELL", shapes, &[])?;
        let probe = probe(&chip, layout, schematic, ParallelTransistors::AddMultipliers)?;
        let answer = chip.session.probe_instance(&probe, &[])?;
        assert_eq!(answer.links.iter().any(|link| link.other_type), is_other, "{drawn:?}");
        assert_eq!(answer.is_certain(), drawn == [2, 3]);
    }
    Ok(())
}

/// Three transistors on drains that no label tells apart. With added widths nobody knows how many channels are asked for, and
/// two of one device do not stand for two of the other all the same.
#[test]
fn devices_are_counted_where_the_number_of_channels_is_not_known() -> TestResult {
    for (twins, is_same) in [(1, false), (2, true)] {
        let mut chip = counting()?;
        add_twin(&mut chip)?;
        let part = |name, device, nets| (name, device, "w=240n l=100n", nets);
        let parts = [part("M1", "nmos_core", "x A VSS VSS"), part("M2", "nmos_twin", "y A VSS VSS"), part("M3", "nmos_twin", "z A VSS VSS")];
        let schematic = chip.schematic("CELL", "A VSS", &parts)?;
        let mut shapes = row(&[(N, "x A VSS"), (N, "y A VSS"), (N, "z A VSS")], "A VSS");
        shapes.extend((0..twins).map(|at| 5000 * at).map(|x| (LOW_VT, boxed(x - 30, -30, x + 330, 270))));
        let layout = chip.layout("CELL", shapes, &[])?;
        let probe = probe(&chip, layout, schematic, ParallelTransistors::AddWidths)?;
        let answer = chip.session.probe_instance(&probe, &[])?;
        let [link] = &answer.links[..] else { return Err("one group".into()) };
        assert_eq!((link.basis, link.channels(), answer.complete), (Basis::Match, (3, None), true));
        assert_eq!((link.other_type, answer.is_certain()), (!is_same, is_same), "{twins}");
    }
    Ok(())
}

/// An empty project whose taps may abut other diffusion if they hold a square of 250.
fn with_abutted_taps() -> TestResult<Chip> {
    let mut chip = Chip::new()?;
    for device in &mut chip.session.technology.as_mut().ok_or("no technology")?.devices {
        if let Some(tap) = device.layout.as_mut().and_then(|layout| layout.bulk_tap.as_mut()) {
            tap.abutted_min = Some(250);
        }
    }
    Ok(chip)
}

/// A transistor 600 wide and 100 long, whose source goes on under the implant of the substrate's tap from `edge` on.
fn tied(edge: i64) -> Shapes {
    vec![
        (ACTIVE, boxed(0, 0, 1000, 600)),
        (GATE, boxed(400, -180, 500, 780)),
        (NPLUS, boxed(-30, -30, edge, 630)),
        (PPLUS, boxed(edge, -30, 1030, 630)),
        (ACTIVE, label(50, 100, "D")),
        (GATE, label(450, 700, "G")),
        (ACTIVE, label(600, 100, "S")),
    ]
}

/// The tap and the source are one net, which is also that of the bulk. A tap that is too small ties nothing.
#[test]
fn a_source_that_is_tied_to_the_substrate_is_one_net_with_its_tap() -> TestResult {
    let mut chip = with_abutted_taps()?;
    let schematic = chip.schematic("FET", "D G S", &[("M1", "nmos_core", "w=600n l=100n", "D G S S")])?;
    let good = chip.layout("GOOD", tied(700), &[])?;
    let narrow = chip.layout("NARROW", tied(800), &[])?;
    let m1 = chip.path(schematic, "M1");
    let channel = rect(400, 0, 500, 600);

    let probe = chip.probe(good, schematic)?;
    let answer = chip.session.probe_instance(&probe, &m1)?;
    assert_eq!((answer.bounds, answer.is_certain(), answer.links[0].bulk_open), (Some(channel), true, false));
    // The box of the net is around both parts, and the bulk has no net of its own.
    let source = placed_net("S", number(&probe, "S"), rect(500, 0, 1000, 600));
    let (_, counterpart) = chip.session.probe_net(&probe, &net(&[], "S"))?;
    assert!(counterpart.is_certain());
    assert_eq!(linked(counterpart.clone()).layout, std::slice::from_ref(&source));
    assert_eq!((probe.extraction().bodies().len(), probe.extraction().bodies()[0].net.as_str()), (1, "S"));
    // In the source, on the edge of the implants and in the tap there is that net and no transistor.
    for x in [600, 700, 900] {
        let there = chip.session.probe_point(&probe, p(x, 300))?;
        assert_eq!((there.here, there.nets), (vec![], vec![(vec![ACTIVE], source.clone(), counterpart.clone())]), "{x}");
    }
    let shapes = chip.session.channel_shapes(&probe, "M_400_0")?;
    assert_eq!(shapes.iter().map(|shape| shape.layer).collect::<Vec<_>>(), [ACTIVE, GATE]);
    let nets: Vec<_> = chip.session.probe_shape(&probe, &shapes[0])?.nets.into_iter().map(|(_, net, _)| net.name).collect();
    assert_eq!(nets, ["D", "S"]);

    // A tap of 200, where the process asks for 250. The metal of the tap would conduct all the same, but nothing says that
    // the substrate is on it.
    let probe = chip.probe(narrow, schematic)?;
    assert!(matches!(&probe.report().verdict, Verdict::Incomplete { findings: 2, .. }), "{:?}", probe.extraction().findings());
    let answer = chip.session.probe_instance(&probe, &m1)?;
    assert_eq!((answer.bounds, answer.complete, answer.is_certain(), answer.links[0].bulk_open), (Some(channel), true, false, true));
    let (_, counterpart) = chip.session.probe_net(&probe, &net(&[], "S"))?;
    assert_eq!((counterpart.is_certain(), linked(counterpart).layout), (false, vec![source]));
    assert!(!chip.session.probe_point(&probe, p(900, 300))?.is_certain());
    Ok(())
}

/// A PMOS beside that transistor, tied to its well on a net that no label names.
#[test]
fn a_well_that_is_tied_to_a_source_is_found_without_a_label() -> TestResult {
    let mut chip = with_abutted_taps()?;
    let mut both = tied(700);
    both.extend([
        (ACTIVE, boxed(5000, 0, 6000, 600)),
        (GATE, boxed(5400, -180, 5550, 780)),
        (PPLUS, boxed(4970, -30, 5700, 630)),
        (LOW_VT, boxed(4970, -30, 5700, 630)),
        (NPLUS, boxed(5700, -30, 6030, 630)),
        (NWELL, boxed(4700, -300, 6300, 900)),
        (ACTIVE, label(5050, 100, "E")),
        (GATE, label(5450, 700, "H")),
    ]);
    let parts = [("M1", "nmos_core", "w=600n l=100n", "D G S S"), ("M2", "pmos_low_vt", "w=600n l=150n", "E H well well")];
    let schematic = chip.schematic("PAIR", "D G S E H", &parts)?;
    let layout = chip.layout("PAIR", both, &[])?;
    let probe = chip.probe(layout, schematic)?;
    let body = probe.extraction().bodies().iter().find(|body| body.net != "S").ok_or("no well")?.net.clone();
    let well = placed_net(&body, number(&probe, &body), rect(5550, 0, 6000, 600));
    let (_, counterpart) = chip.session.probe_net(&probe, &net(&[], "well"))?;
    assert!(body.starts_with("_net") && counterpart.is_certain());
    assert_eq!(linked(counterpart.clone()).layout, std::slice::from_ref(&well));
    assert_eq!(chip.session.probe_point(&probe, p(5900, 300))?.nets, [(vec![ACTIVE], well, counterpart)]);
    assert!(chip.session.probe_instance(&probe, &chip.path(schematic, "M2"))?.is_certain());
    Ok(())
}
