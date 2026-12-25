//! Random schematics whose transistors are all placed by the command. What was asked for is written down while drawing the
//! schematic, so the layout is compared with that and not with what the command says about itself.

use std::cell::Cell;

use proptest::prelude::*;
use proptest::test_runner::{TestCaseResult, TestRunner};

use super::super::fingers::count_fingers;
use super::*;

/// The nets of the transistors. The substrate is one conductor, so the bulk of every NMOS is on the last.
const NETS: [&str; 5] = ["A", "B", "n", "m", "VSS"];
const PORTS: [&str; 3] = ["A", "B", "VSS"];

/// A device, the width of a finger, the length, the fingers and the copies, and the nets of the pins.
#[derive(Debug, Clone)]
struct Fet {
    device: usize,
    finger_width: i64,
    length: i64,
    fingers: u32,
    copies: u32,
    nets: [usize; 4],
}

const DEVICES: [(&str, bool, bool); 3] = [("nmos_core", false, true), ("pmos_low_vt", true, false), ("pmos_core", true, true)];

impl Fet {
    fn device(&self) -> &'static str {
        DEVICES[self.device].0
    }

    fn nets(&self) -> String {
        let bulk = if DEVICES[self.device].1 { self.nets[3] } else { NETS.len() - 1 };
        [self.nets[0], self.nets[1], self.nets[2], bulk].map(|net| NETS[net]).join(" ")
    }

    /// `w` is the width of all fingers. A copy count of 1 is left out for half of the lengths.
    fn values(&self) -> String {
        let total = self.finger_width * i64::from(self.fingers);
        let copies = if self.copies > 1 || self.has_copies() && self.length % 10 == 0 { format!(" m={}", self.copies) } else { String::new() };
        format!("w={total}n l={}n ng={}{copies}", self.length, self.fingers)
    }

    fn has_copies(&self) -> bool {
        DEVICES[self.device].2
    }

    fn channels(&self) -> Vec<(String, u64, u64)> {
        let one = (self.device().to_owned(), self.finger_width.unsigned_abs(), self.length.unsigned_abs());
        vec![one; (self.fingers * self.copies) as usize]
    }
}

fn fet() -> impl Strategy<Value = Fet> {
    let size = (60_i64..160, 30_i64..60, 1_u32..5, 1_u32..4);
    (0..DEVICES.len(), size, prop::array::uniform4(0..NETS.len())).prop_map(|(device, (width, length, fingers, copies), nets)| {
        let copies = if DEVICES[device].2 { copies } else { 1 };
        Fet { device, finger_width: 5 * width, length: 5 * length, fingers, copies, nets }
    })
}

/// Projects that count fingers, one for each case.
struct Bench {
    scratch: Scratch,
    next: Cell<usize>,
}

impl Bench {
    fn new() -> TestResult<Self> {
        let scratch = Scratch::new()?;
        write_documented_pdk(&scratch.0.join("package"))?;
        Ok(Self { scratch, next: Cell::new(0) })
    }

    fn draw(&self, fets: &[Fet]) -> TestResult<(Chip, ViewId)> {
        self.next.set(self.next.get() + 1);
        let mut chip = Chip::with_package(&self.scratch.0.join(format!("chip{}", self.next.get())), &self.scratch.0.join("package"))?;
        count_fingers(&mut chip)?;
        let parts: Vec<_> = fets.iter().enumerate().map(|(at, fet)| (format!("M{at}"), fet.device(), fet.values(), fet.nets())).collect();
        let parts: Vec<_> = parts.iter().map(|(name, device, values, nets)| (name.as_str(), *device, values.as_str(), nets.as_str())).collect();
        let schematic = chip.schematic("CELL", &labelled(fets).join(" "), &parts)?;
        Ok((chip, schematic))
    }
}

/// The ports that something is on. If there is none it is another net, because a cell without a pin has no symbol.
fn labelled(fets: &[Fet]) -> Vec<&'static str> {
    let is_used = |port: &&str| fets.iter().any(|fet| fet.nets().split(' ').any(|net| net == *port));
    let ports: Vec<_> = PORTS.into_iter().filter(is_used).collect();
    if ports.is_empty() { NETS.into_iter().find(is_used).into_iter().collect() } else { ports }
}

fn failed(error: Box<dyn std::error::Error>) -> TestCaseError {
    TestCaseError::fail(error.to_string())
}

fn cases(count: u32) -> TestRunner {
    TestRunner::new(ProptestConfig { failure_persistence: None, ..ProptestConfig::with_cases(count) })
}

#[test]
fn a_placed_transistor_has_exactly_the_channels_that_are_asked_for() -> TestResult {
    let bench = Bench::new()?;
    let strategy = (fet(), any::<bool>(), any::<bool>(), 0_u8..4, -900_i64..900, -900_i64..900);
    cases(150).run(&strategy, |(fet, bulk_contact, mirror_x, turns, x, y)| {
        let (mut chip, schematic) = bench.draw(std::slice::from_ref(&fet)).map_err(failed)?;
        let to = Transform { mirror_x, rotation: Rotation::from_quarter_turns(turns), offset: p(5 * x, 5 * y) };
        let request = PlaceRequest { bulk_contact, ..request(schematic, placed_at(&chip, schematic, "M0", to)) };
        let base = chip.base();
        let report = chip.session.place_layouts(&request, base, Origin::Person)?;
        let layout = report.layout.ok_or_else(|| TestCaseError::fail("no layout"))?;
        prop_assert_eq!(transistors(&chip, layout)?, fet.channels());
        // Lying on its side it is as clean as upright.
        let violations = chip.session.run_drc(layout)?.violations;
        prop_assert!(violations.is_empty(), "{:?}", violations);
        let bounds = chip.session.database.bounding_box(layout)?;
        prop_assert_eq!(report.placed[0].bounds, bounds);
        // Every pin is where metal is, and only the bulk can be without one.
        for (pin, terminal) in report.placed[0].pins.iter().zip(["d", "g", "s", "b"]) {
            let islands = if terminal != "b" { fet.copies as usize } else { usize::from(bulk_contact) };
            prop_assert_eq!((pin.terminal.as_str(), pin.islands.len()), (terminal, islands));
        }
        Ok(())
    })?;
    Ok(())
}

fn check(bench: &Bench, fets: &[Fet], first: &[bool]) -> TestCaseResult {
    let (mut chip, schematic) = bench.draw(fets).map_err(failed)?;
    // Some by name, and then what is missing.
    let names: Vec<_> = (0..fets.len()).filter(|at| first[*at]).map(|at| format!("M{at}")).collect();
    let mut placed = Vec::new();
    if !names.is_empty() {
        let which = named(&chip, schematic, &names.join(" "));
        placed.extend(place(&mut chip, schematic, which)?.placed);
    }
    let report = place(&mut chip, schematic, MISSING)?;
    prop_assert_eq!((report.present.len(), report.placed.len()), (names.len(), fets.len() - names.len()));
    placed.extend(report.placed);
    let layout = report.layout.ok_or_else(|| TestCaseError::fail("no layout"))?;
    let mut channels: Vec<_> = fets.iter().flat_map(Fet::channels).collect();
    channels.sort();
    prop_assert_eq!(transistors(&chip, layout)?, channels);
    let violations = chip.session.run_drc(layout)?.violations;
    prop_assert!(violations.is_empty(), "{:?}", violations);

    let nets: Vec<(&PlacedLayout, String)> = placed.iter().map(|cell| (cell, fets[cell.name[1..].parse::<usize>().unwrap()].nets())).collect();
    let nets: Vec<(&PlacedLayout, &str)> = nets.iter().map(|(cell, nets)| (*cell, nets.as_str())).collect();
    wire(&mut chip, layout, &nets, &labelled(fets).join(" "))?;
    let options = CompareOptions {
        reduction: Reduction { parallel_transistors: ParallelTransistors::AddMultipliers, ..Reduction::default() },
        ..CompareOptions::default()
    };
    let probe = chip.session.cross_probe(layout, schematic, &options)?;
    prop_assert!(probe.report().matched(), "{:?}", probe.report());
    let again = place(&mut chip, schematic, MISSING)?;
    prop_assert!(!again.needs_attention() && again.present.len() == fets.len());
    for present in &again.present {
        prop_assert_eq!((&present.state, &present.check), (&PresentState::Current, &LinkCheck::Agrees(Basis::Match)), "{}", present.name);
    }

    // Nothing but the record itself depends on it.
    let answers = |chip: &Chip, probe: &CrossProbe| -> Result<Vec<InstanceAnswer>> {
        (0..fets.len()).map(|at| chip.session.probe_instance(probe, &[chip.instance(schematic, &format!("M{at}"))])).collect()
    };
    let with = answers(&chip, &probe)?;
    for (at, answer) in with.iter().enumerate() {
        let cell = placed.iter().find(|cell| cell.name == format!("M{at}")).map(|cell| cell.bounds);
        prop_assert_eq!(answer.meant.as_ref().and_then(|meant| meant.bounds), cell);
    }
    unlink(&mut chip, layout)?;
    let bare = chip.session.cross_probe(layout, schematic, &options)?;
    prop_assert_eq!(format!("{:?}", bare.report()), format!("{:?}", probe.report()));
    let without: Vec<_> = with.into_iter().map(|answer| InstanceAnswer { meant: None, ..answer }).collect();
    prop_assert_eq!(answers(&chip, &bare)?, without);
    Ok(())
}

#[test]
fn placed_and_wired_as_reported_a_random_circuit_matches() -> TestResult {
    let bench = Bench::new()?;
    let strategy = (prop::collection::vec(fet(), 1..6), prop::array::uniform5(any::<bool>()));
    cases(60).run(&strategy, |(fets, first)| check(&bench, &fets, &first))?;
    Ok(())
}
