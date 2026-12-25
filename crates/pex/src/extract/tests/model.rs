//! The wires of small random layouts, compared with a count of unit squares and with other drawings of the same layout.
//!
//! The model shares no code with the implementation: it sees which unit squares each rectangle covers, and nothing else.

use proptest::prelude::*;
use proptest::test_runner::TestCaseResult;
use siliconcraft_database::ArraySpec;
use siliconcraft_geometry::{Rotation, Transform};

use super::*;

type Square = (Coord, Coord);
type Site = (LayerId, Square);
type Shapes = Vec<(LayerId, Rect)>;

const CONDUCTORS: [LayerId; 4] = [ACTIVE, GATE, METAL1, METAL2];
const WIRES: [LayerId; 3] = [GATE, METAL1, METAL2];
/// Bottom, cut and top.
const VIAS: [[LayerId; 3]; 3] = [[ACTIVE, CONTACT, METAL1], [GATE, CONTACT, METAL1], [METAL1, VIA1, METAL2]];

fn squares(rect: &Rect) -> impl Iterator<Item = Square> + use<> {
    let (columns, rows) = (rect.min.x..rect.max.x, rect.min.y..rect.max.y);
    rows.flat_map(move |y| columns.clone().map(move |x| (x, y)))
}

fn beside((x, y): Square) -> [Square; 4] {
    [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)]
}

/// By layer: area, edge and overlapped area in unit squares and unit edges.
type Counted = BTreeMap<LayerId, (i128, i128, i128)>;

/// The nets with a gate or a metal, by their lowest, then leftmost square on their lowest layer.
fn count(shapes: &Shapes) -> BTreeMap<(LayerId, Coord, Coord), Counted> {
    let mut drawn: BTreeSet<Site> = BTreeSet::new();
    for (layer, rect) in shapes.iter().filter(|(layer, _)| CONDUCTORS.contains(layer)) {
        drawn.extend(squares(rect).map(|square| (*layer, square)));
    }
    let is_drawn = |layer: LayerId, square: Square| drawn.contains(&(layer, square));
    // The channel is no conductor.
    let sites: BTreeSet<Site> = drawn.iter().copied().filter(|&(layer, square)| layer != ACTIVE || !is_drawn(GATE, square)).collect();

    // The sites that one cut joins: those under it on both layers of every via that it completes.
    let mut joined: BTreeMap<Site, Vec<Site>> = BTreeMap::new();
    for (cut, rect) in shapes {
        let mut under = BTreeSet::new();
        for [bottom, _, top] in VIAS.iter().filter(|via| via[1] == *cut) {
            let on = |layer: LayerId| squares(rect).map(move |square| (layer, square)).filter(|site| sites.contains(site)).collect::<Vec<_>>();
            let (bottom, top) = (on(*bottom), on(*top));
            if !bottom.is_empty() && !top.is_empty() {
                under.extend(bottom.into_iter().chain(top));
            }
        }
        if let Some(&first) = under.first() {
            for &site in &under {
                joined.entry(first).or_default().push(site);
                joined.entry(site).or_default().push(first);
            }
        }
    }

    let mut left = sites;
    let mut nets = BTreeMap::new();
    while let Some(start) = left.pop_first() {
        let (mut net, mut pending) = (vec![start], vec![start]);
        while let Some((layer, square)) = pending.pop() {
            let next = beside(square).into_iter().map(|square| (layer, square)).chain(joined.get(&(layer, square)).cloned().unwrap_or_default());
            for site in next {
                if left.remove(&site) {
                    net.push(site);
                    pending.push(site);
                }
            }
        }
        net.retain(|(layer, _)| WIRES.contains(layer));
        let mut counted = Counted::new();
        for &(layer, square) in &net {
            let (area, edge, overlapped) = counted.entry(layer).or_default();
            if layer == GATE && is_drawn(ACTIVE, square) {
                continue;
            }
            *area += 1;
            *edge += beside(square).into_iter().filter(|&other| !is_drawn(layer, other)).count() as i128;
            *overlapped += i128::from(CONDUCTORS.iter().any(|&other| other != layer && is_drawn(other, square)));
        }
        if let Some(place) = net.iter().map(|&(layer, (x, y))| (layer, y, x)).min() {
            nets.insert(place, counted);
        }
    }
    nets
}

fn found(wires: &Wires) -> BTreeMap<(LayerId, Coord, Coord), Counted> {
    let layers = |net: &NetWires| {
        net.layers.iter().map(|wire| (wire.layer, (wire.area_nm2, wire.edge_nm, wire.overlapped_nm2.unwrap_or(-1)))).collect::<Counted>()
    };
    wires.nets.iter().filter_map(|net| net.place.map(|(layer, at)| ((layer, at.y, at.x), layers(net)))).collect()
}

/// Everything about the nets that does not depend on where they are.
fn measured(wires: &Wires) -> Vec<(Vec<LayerWire>, Option<String>)> {
    let mut nets: Vec<_> = wires.nets.iter().map(|net| (net.layers.clone(), net.femtofarads.clone())).collect();
    nets.sort_by_key(|net| format!("{net:?}"));
    nets
}

fn shapes(most: usize) -> impl Strategy<Value = Shapes> {
    // Cuts are small, so that they do not join everything.
    let conductor = (prop::sample::select(CONDUCTORS.to_vec()), 0i64..9, 0i64..9, 1i64..7, 1i64..7);
    let cut = (prop::sample::select(vec![CONTACT, VIA1]), 0i64..12, 0i64..12, 1i64..3, 1i64..3);
    let shape = prop_oneof![5 => conductor, 1 => cut].prop_map(|(layer, x, y, width, height)| (layer, rect([x, y, x + width, y + height])));
    prop::collection::vec(shape, 0..most)
}

fn transform() -> impl Strategy<Value = Transform> {
    let rotation = prop::sample::select(vec![Rotation::R0, Rotation::R90, Rotation::R180, Rotation::R270]);
    (rotation, any::<bool>(), -20i64..20, -20i64..20).prop_map(|(rotation, mirror_x, x, y)| Transform { offset: Point { x, y }, rotation, mirror_x })
}

fn drawn(shapes: &Shapes) -> Result<Wires> {
    let mut design = Design::new()?;
    let (_, view) = design.cell("top", shapes)?;
    design.wires(view)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(600))]

    #[test]
    fn wires_match_a_count_of_unit_squares(shapes in shapes(16)) {
        let wires = drawn(&shapes)?;
        let counted = count(&shapes);
        prop_assert_eq!(&found(&wires), &counted);
        for net in &wires.nets {
            // In units of 10^-9 fF: the value per um2 for each nm2, and 1000 times the value per um for each nm.
            let values = BTreeMap::from([(GATE, (100, 50)), (METAL1, (40, 40)), (METAL2, (20, 30))]);
            let sum: i128 = net.layers.iter().map(|wire| wire.area_nm2 * values[&wire.layer].0 + 1000 * wire.edge_nm * values[&wire.layer].1).sum();
            let text = format!("{}.{:09}", sum / 1_000_000_000, sum % 1_000_000_000);
            prop_assert_eq!(net.femtofarads.as_deref(), Some(text.trim_end_matches('0').trim_end_matches('.')));
        }
    }

    /// In a placed cell, turned, mirrored and moved, and in a cell in that cell.
    #[test]
    fn a_placed_cell_has_the_wires_that_it_has_by_itself(shapes in shapes(12), outer in transform(), inner in transform(), split in 0usize..12) {
        let alone = measured(&drawn(&shapes)?);
        let mut design = Design::new()?;
        let (leaf, _) = design.cell("leaf", &shapes)?;
        let (middle, inside) = design.cell("middle", &[])?;
        design.database.place_instance(inside, leaf, "X1", inner)?;
        let (_, top) = design.cell("top", &[])?;
        design.database.place_instance(top, middle, "X1", outer)?;
        prop_assert_eq!(&measured(&design.wires(top)?), &alone);

        // Some shapes in the cell and the others around it.
        let (below, here) = shapes.split_at(split.min(shapes.len()));
        let mut design = Design::new()?;
        let (leaf, _) = design.cell("leaf", below)?;
        let (_, top) = design.cell("top", here)?;
        design.database.place_instance(top, leaf, "X1", Transform::default())?;
        prop_assert_eq!(measured(&design.wires(top)?), alone);
    }

    #[test]
    fn the_drawing_and_the_order_of_the_shapes_change_no_wire(
        shapes in shapes(12), seams in prop::collection::vec((any::<bool>(), 1i64..6, any::<bool>()), 12), order in any::<u64>()
    ) {
        // Divide each conductor at a seam, or draw one of its halves twice. A cut in two halves can be another via.
        let mut other = Shapes::new();
        for ((layer, rect), (upright, at, twice)) in shapes.iter().zip(seams) {
            let (mut first, mut second) = (*rect, *rect);
            if CONDUCTORS.contains(layer) && upright && at < rect.max.x - rect.min.x {
                (first.max.x, second.min.x) = (rect.min.x + at, rect.min.x + at);
            } else if CONDUCTORS.contains(layer) && at < rect.max.y - rect.min.y {
                (first.max.y, second.min.y) = (rect.min.y + at, rect.min.y + at);
            }
            other.extend([(*layer, first), (*layer, second)]);
            other.extend(twice.then_some((*layer, first)));
        }
        other.sort_by_key(|(layer, rect)| (u64::from(layer.0) * 31 + (rect.min.x * 7 + rect.min.y * 13 + rect.max.x) as u64).wrapping_mul(order | 1));
        prop_assert_eq!(found(&drawn(&other)?), found(&drawn(&shapes)?));
    }

    #[test]
    fn an_array_has_the_wires_of_its_elements(
        shapes in shapes(6), columns in 1u32..4, rows in 1u32..4, dx in 3i64..12, dy in 3i64..12, skew in -3i64..3
    ) {
        let mut design = Design::new()?;
        let (leaf, _) = design.cell("leaf", &shapes)?;
        let (_, top) = design.cell("top", &[])?;
        let array = ArraySpec { columns, rows, column_pitch: Point { x: dx, y: skew }, row_pitch: Point { x: 0, y: dy } };
        design.database.place_array_instance(top, leaf, "X1", Transform::default(), array)?;
        let mut all = Shapes::new();
        for (column, row) in (0..i64::from(columns)).flat_map(|column| (0..i64::from(rows)).map(move |row| (column, row))) {
            let (x, y) = (column * dx, column * skew + row * dy);
            all.extend(shapes.iter().map(|(layer, r)| (*layer, rect([r.min.x + x, r.min.y + y, r.max.x + x, r.max.y + y]))));
        }
        prop_assert_eq!(found(&design.wires(top)?), count(&all));
    }

    /// Metal2 above everything changes what is overlapped and nothing else, as long as no cut joins it.
    #[test]
    fn a_wire_on_another_layer_changes_no_value(shapes in shapes(12), above in (0i64..9, 0i64..9, 1i64..12, 1i64..12)) {
        let below: Shapes = shapes.into_iter().filter(|(layer, _)| ![METAL2, VIA1].contains(layer)).collect();
        let (x, y, width, height) = above;
        let mut both = below.clone();
        both.push((METAL2, rect([x, y, x + width, y + height])));
        check_only_overlaps(&drawn(&below)?, &drawn(&both)?)?;
    }
}

fn check_only_overlaps(before: &Wires, after: &Wires) -> TestCaseResult {
    let places = |wires: &Wires| {
        let nets = wires.nets.iter().filter_map(|net| net.place.map(|(layer, at)| ((layer, at.y, at.x), net.clone())));
        nets.collect::<BTreeMap<_, _>>()
    };
    let (before, mut after) = (places(before), places(after));
    for (place, net) in before {
        let mut changed = after.remove(&place).unwrap_or_default();
        for (now, then) in changed.layers.iter_mut().zip(&net.layers) {
            prop_assert!(now.overlapped_nm2 >= then.overlapped_nm2 && now.overlapped_nm2 <= Some(now.area_nm2));
            now.overlapped_nm2 = then.overlapped_nm2;
        }
        prop_assert_eq!(changed, net);
    }
    prop_assert_eq!(after.len(), 1);
    Ok(())
}
