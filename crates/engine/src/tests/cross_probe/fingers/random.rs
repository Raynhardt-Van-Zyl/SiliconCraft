//! Random instances with several fingers and the fingers that are drawn for them, some of them wrong. A model that tries
//! every way to pair the nets without a label says what an answer may claim.

use std::cell::Cell;
use std::collections::BTreeSet;

use proptest::prelude::*;
use proptest::test_runner::{TestCaseResult, TestRunner};

use super::*;

/// Two gates and three ends with a name on both sides, and three ends without one in the layout.
const NAMES: [&str; 7] = ["A", "B", "Y", "VSS", "n", "m", "k"];
const FREE: std::ops::Range<usize> = 4..7;

/// The gate and the two ends in order. Transistors with the same are in parallel.
type Class = (usize, [usize; 2]);

fn class(gate: usize, ends: [usize; 2]) -> Class {
    (gate, [ends[0].min(ends[1]), ends[0].max(ends[1])])
}

#[derive(Debug, Clone)]
struct Part {
    at: Class,
    is_wide: bool,
    fingers: u64,
    multiplier: u64,
    /// Whether it is drawn in the placed cell and not at the top.
    is_inside: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Finger {
    at: Class,
    is_wide: bool,
}

/// What is done to the fingers of a layout that would match.
#[derive(Debug, Clone, Copy)]
enum Damage {
    Nothing,
    Remove(prop::sample::Index),
    /// Put it on the nets of another one.
    Move(prop::sample::Index, prop::sample::Index),
    Resize(prop::sample::Index),
    Double(prop::sample::Index),
}

fn width(is_wide: bool) -> i64 {
    if is_wide { WIDE.w } else { N.w }
}

/// Every way to give the free nets of the layout different free nets of the schematic, or none.
fn pairings(left: &[usize], taken: &mut Vec<(usize, Option<usize>)>, found: &mut Vec<Vec<(usize, Option<usize>)>>) {
    let Some((&first, rest)) = left.split_first() else {
        found.push(taken.clone());
        return;
    };
    for to in FREE.map(Some).chain([None]) {
        if to.is_none() || taken.iter().all(|(_, other)| *other != to) {
            taken.push((first, to));
            pairings(rest, taken, found);
            taken.pop();
        }
    }
}

/// For each way to pair the nets, the class of every finger in terms of the schematic, if it has one.
fn placements(drawn: &[Finger]) -> Vec<Vec<Option<Class>>> {
    let free: BTreeSet<usize> = drawn.iter().flat_map(|finger| finger.at.1).filter(|net| FREE.contains(net)).collect();
    let mut found = Vec::new();
    pairings(&free.into_iter().collect::<Vec<_>>(), &mut Vec::new(), &mut found);
    let place = |pairing: &Vec<(usize, Option<usize>)>| {
        let to = |net: usize| pairing.iter().find(|(from, _)| *from == net).map_or(Some(net), |(_, to)| *to);
        drawn.iter().map(|finger| Some(class(finger.at.0, [to(finger.at.1[0])?, to(finger.at.1[1])?]))).collect()
    };
    found.iter().map(place).collect()
}

/// How much of a class is asked for: the fingers by width, or the total width if that is all that counts.
fn asked(parts: &[Part], how: ParallelTransistors, at: Class) -> BTreeMap<bool, i64> {
    amounts(parts.iter().filter(|part| part.at == at).map(|part| (part.is_wide, (part.fingers * part.multiplier) as i64)), how)
}

fn amounts(fingers: impl Iterator<Item = (bool, i64)>, how: ParallelTransistors) -> BTreeMap<bool, i64> {
    let mut found = BTreeMap::new();
    for (is_wide, count) in fingers {
        match how {
            ParallelTransistors::AddWidths => *found.entry(false).or_default() += count * width(is_wide),
            _ => *found.entry(is_wide).or_default() += count,
        }
    }
    found
}

#[derive(Debug, Default)]
struct Seen {
    certain: Cell<usize>,
    grouped: Cell<usize>,
    complete: Cell<usize>,
    partial: Cell<usize>,
}

fn count(cell: &Cell<usize>) {
    cell.set(cell.get() + 1);
}

/// Whether some parts together have fingers of their own in one placement, and which ones: those of all classes and widths that
/// they are in, if no other part is there.
fn own(parts: &[Part], drawn: &[Finger], placement: &[Option<Class>], how: ParallelTransistors, chosen: &[usize]) -> Option<BTreeSet<usize>> {
    let is_same = |a: &Part, b: &Part| a.at == b.at && (how == ParallelTransistors::AddWidths || a.is_wide == b.is_wide);
    let mut found = BTreeSet::new();
    for &at in chosen {
        if parts.iter().enumerate().any(|(other, part)| is_same(&parts[at], part) && !chosen.contains(&other)) {
            return None;
        }
        let is_own = |(finger, class): (&Finger, &Option<Class>)| {
            *class == Some(parts[at].at) && (how == ParallelTransistors::AddWidths || finger.is_wide == parts[at].is_wide)
        };
        found.extend(drawn.iter().zip(placement).enumerate().filter(|(_, pair)| is_own(*pair)).map(|(finger, _)| finger));
    }
    Some(found)
}

fn check(chip: &Chip, views: (ViewId, ViewId), parts: &[Part], drawn: &[Finger], how: ParallelTransistors, seen: &Seen) -> TestCaseResult {
    let probe = probe(chip, views.0, views.1, how)?;
    let placements = placements(drawn);
    let classes: BTreeSet<Class> = parts.iter().map(|part| part.at).collect();
    let in_class = |placement: &[Option<Class>], at: Class| {
        amounts(drawn.iter().zip(placement).filter(|(_, class)| **class == Some(at)).map(|(finger, _)| (finger.is_wide, 1)), how)
    };
    let fits = |placement: &&Vec<Option<Class>>| {
        placement.iter().all(|class| class.is_some_and(|class| classes.contains(&class)))
            && classes.iter().all(|&at| in_class(placement, at) == asked(parts, how, at))
    };
    let fitting: Vec<_> = placements.iter().filter(fits).collect();
    let has_folded = how == ParallelTransistors::Keep && parts.iter().any(|part| part.fingers * part.multiplier > 1);
    prop_assert_eq!(probe.report().matched(), !fitting.is_empty() && !has_folded, "{:?}", probe.report().verdict);

    let name = |at: usize| format!("{}M{at}", if parts[at].is_inside { "X1/" } else { "" });
    let mut questions: Vec<(String, Vec<usize>)> = (0..parts.len()).map(|at| (name(at), vec![at])).collect();
    questions.push((String::new(), (0..parts.len()).collect()));
    let inside: Vec<usize> = (0..parts.len()).filter(|&at| parts[at].is_inside).collect();
    if !inside.is_empty() {
        questions.push(("X1".into(), inside));
    }
    for (path, chosen) in questions {
        let path = if path.is_empty() { vec![] } else { chip.path(views.1, &path) };
        let answer = chip.session.probe_instance(&probe, &path)?;
        let listed: BTreeSet<usize> =
            answer.links.iter().flat_map(|link| link.layout.iter().flatten()).map(|device| (device.channel.min.x / 5000) as usize).collect();
        if answer.is_certain() {
            // Whatever the pairing is, these are the fingers.
            prop_assert!(!fitting.is_empty());
            for placement in &fitting {
                let own = own(parts, drawn, placement, how, &chosen);
                prop_assert_eq!(own.as_ref(), Some(&listed), "{:?}", chosen);
            }
            count(&seen.certain);
        } else if probe.report().matched() {
            count(&seen.grouped);
        }
        if probe.report().matched() {
            let first = own(parts, drawn, fitting[0], how, &chosen);
            let is_only = first.is_some() && fitting.iter().all(|placement| own(parts, drawn, placement, how, &chosen) == first);
            prop_assert_eq!(answer.is_certain(), is_only, "{:?} {:?}", chosen, answer.links);
        }
        if answer.complete && !answer.is_certain() {
            // Some pairing puts exactly these fingers, and as many as are asked for, on the nets of these parts.
            let total = |amounts: BTreeMap<bool, i64>| amounts.into_values().sum::<i64>();
            let is_possible = placements.iter().any(|placement| {
                let classes: BTreeSet<Class> = chosen.iter().map(|&at| parts[at].at).collect();
                let on: BTreeSet<usize> =
                    placement.iter().enumerate().filter(|(_, class)| class.is_some_and(|class| classes.contains(&class))).map(|(at, _)| at).collect();
                on == listed && classes.iter().all(|&at| total(in_class(placement, at)) == total(asked(parts, how, at)))
            });
            prop_assert!(is_possible, "{:?} has {:?} on {:?}", chosen, listed, probe.basis());
            count(&seen.complete);
        } else if !answer.complete && !answer.links.is_empty() {
            count(&seen.partial);
        }
        for (_, reason) in &answer.unlinked {
            match reason {
                NoLink::NoneOfModel => prop_assert!(drawn.is_empty()),
                NoLink::NoneConnectedAlike { same_model } => prop_assert_eq!(*same_model, drawn.len()),
                NoLink::Undetermined => {}
                other => prop_assert!(false, "{:?}", other),
            }
        }
        for link in &answer.links {
            let (channels, asks) = link.channels();
            prop_assert_eq!(channels, link.layout.iter().map(Vec::len).sum::<usize>() as u64);
            let known: u64 = link
                .schematic
                .iter()
                .flatten()
                .map(|device| {
                    let names = chip.names(views.1, &device.path);
                    let part = &parts[names.trim_start_matches("X1/")[1..].parse::<usize>().unwrap()];
                    part.fingers * part.multiplier
                })
                .sum();
            prop_assert_eq!(asks, (how != ParallelTransistors::AddWidths).then_some(known));
        }
    }
    // The way back gives the same group for every finger of it.
    for at in 0..drawn.len() {
        let back = chip.session.probe_point(&probe, p(5000 * at as i64 + 150, 100))?;
        prop_assert_eq!(back.here.len(), 1);
        for link in &back.links {
            let member = &link.schematic[0][0];
            prop_assert!(chip.session.probe_instance(&probe, &member.path)?.links.contains(link));
        }
    }
    Ok(())
}

fn draw(chip: &mut Chip, parts: &[Part], drawn: &[Finger]) -> Result<(ViewId, ViewId)> {
    let nets = |(gate, ends): Class| format!("{} {} {} VSS", NAMES[ends[0]], NAMES[gate], NAMES[ends[1]]);
    let of = |is_inside: bool| -> Vec<(String, String, String)> {
        let own = parts.iter().enumerate().filter(|(_, part)| part.is_inside == is_inside);
        let line = |(at, part): (usize, &Part)| {
            let sizes = format!("w={}n l=100n ng={} m={}", width(part.is_wide) * part.fingers as i64, part.fingers, part.multiplier);
            (format!("M{at}"), sizes, nets(part.at))
        };
        own.map(line).collect()
    };
    let (outer, inner) = (of(false), of(true));
    let mut lines: Vec<_> = outer.iter().map(|(name, sizes, nets)| (name.as_str(), "nmos_core", sizes.as_str(), nets.as_str())).collect();
    // The tap is on `VSS` whatever else is.
    let used =
        |classes: Vec<Class>| (0..NAMES.len()).filter(move |&net| net == 3 || classes.iter().any(|(gate, ends)| *gate == net || ends.contains(&net)));
    let named = |nets: Vec<usize>| nets.into_iter().map(|net| NAMES[net]).collect::<Vec<_>>().join(" ");
    let ports = named(used(parts.iter().filter(|part| part.is_inside).map(|part| part.at).collect()).collect());
    if !inner.is_empty() {
        let inner: Vec<_> = inner.iter().map(|(name, sizes, nets)| (name.as_str(), "nmos_core", sizes.as_str(), nets.as_str())).collect();
        chip.schematic("INNER", &ports, &inner)?;
        lines.push(("X1", "INNER", "", ports.as_str()));
    }
    let labelled = |classes: Vec<Class>| named(used(classes).filter(|net| !FREE.contains(net)).collect());
    let schematic = chip.schematic("TOP", &labelled(parts.iter().map(|part| part.at).collect()), &lines)?;
    let fets: Vec<(Fet, String)> = drawn.iter().map(|finger| (if finger.is_wide { WIDE } else { N }, nets(finger.at))).collect();
    let fets: Vec<_> = fets.iter().map(|(fet, nets)| (*fet, nets.as_str())).collect();
    let layout = chip.layout("DRAWN", row(&fets, &labelled(drawn.iter().map(|finger| finger.at).collect())), &[])?;
    Ok((layout, schematic))
}

#[test]
fn answers_about_fingers_say_no_more_than_every_pairing_allows() -> TestResult {
    let scratch = Scratch::new()?;
    let package = scratch.0.join("package");
    write_documented_pdk(&package)?;
    let ends = || 2..NAMES.len();
    let part = (0..2_usize, ends(), ends(), any::<bool>(), 1..4_u64, 1..3_u64, any::<bool>());
    let part = part.prop_filter_map("no current", |(gate, from, to, is_wide, fingers, multiplier, is_inside)| {
        (from != to).then(|| Part { at: class(gate, [from, to]), is_wide, fingers, multiplier, is_inside })
    });
    let index = any::<prop::sample::Index>;
    let damage = prop_oneof![
        2 => Just(Damage::Nothing),
        1 => index().prop_map(Damage::Remove),
        3 => (index(), index()).prop_map(|(from, to)| Damage::Move(from, to)),
        1 => index().prop_map(Damage::Resize),
        1 => index().prop_map(Damage::Double),
    ];
    let strategy = (prop::collection::vec(part, 1..5), any::<bool>(), prop::collection::vec(damage, 1..3), any::<u32>());
    let (next, seen) = (Cell::new(0), Seen::default());
    let mut runner = TestRunner::new(ProptestConfig { failure_persistence: None, ..ProptestConfig::with_cases(100) });
    runner.run(&strategy, |(mut parts, has_twin, damages, key)| {
        next.set(next.get() + 1);
        // The same with the free nets the other way round, which only values can tell apart.
        if has_twin && parts.len() < 4 {
            let turned = |net: usize| {
                if net == 4 {
                    5
                } else if net == 5 {
                    4
                } else {
                    net
                }
            };
            let twins: Vec<_> = parts.iter().map(|part| Part { at: class(part.at.0, part.at.1.map(turned)), ..part.clone() }).collect();
            parts.extend(twins.into_iter().take(2));
        }
        let mut drawn: Vec<Finger> = Vec::new();
        for part in &parts {
            drawn.extend((0..part.fingers * part.multiplier).map(|_| Finger { at: part.at, is_wide: part.is_wide }));
        }
        for damage in damages {
            match damage {
                Damage::Nothing => {}
                Damage::Remove(at) if drawn.len() > 1 => {
                    drawn.remove(at.index(drawn.len()));
                }
                Damage::Remove(_) => {}
                Damage::Move(from, to) => {
                    let to = drawn[to.index(drawn.len())].at;
                    let from = from.index(drawn.len());
                    drawn[from].at = to;
                }
                Damage::Resize(at) => {
                    let at = at.index(drawn.len());
                    drawn[at].is_wide ^= true;
                }
                Damage::Double(at) => drawn.push(drawn[at.index(drawn.len())]),
            }
        }
        let by = key as usize % drawn.len();
        drawn.rotate_left(by);
        let fail = |error: Box<dyn std::error::Error>| TestCaseError::fail(error.to_string());
        let mut chip = Chip::with_package(&scratch.0.join(format!("chip{}", next.get())), &package).map_err(fail)?;
        count_fingers(&mut chip).map_err(fail)?;
        let views = draw(&mut chip, &parts, &drawn)?;
        for how in HOW {
            check(&chip, views, &parts, &drawn, how, &seen)?;
        }
        Ok(())
    })?;
    assert!([&seen.certain, &seen.grouped, &seen.complete, &seen.partial].iter().all(|count| count.get() > 5), "{seen:?}");
    Ok(())
}
