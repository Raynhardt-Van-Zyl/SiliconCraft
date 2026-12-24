//! Compare extraction with a flood fill over unit squares, on small random hierarchies.
//!
//! The model shares no code with the implementation. `Database::flatten` places the shapes, and
//! the model only sees which unit squares each one covers.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use proptest::prelude::*;
use proptest::test_runner::TestCaseResult;
use siliconcraft_database::FlatShape;

use super::*;

type Square = (Coord, Coord);
/// A unit square of a conducting layer.
type Site = (LayerId, Square);

const CONDUCTORS: [LayerId; 4] = [POLY, DIFFUSION, METAL1, METAL2];
/// The layers that belong to the first metal.
const LINKED: [LayerId; 2] = [METAL1_PIN, METAL1_TEXT];

/// The layer whose conductors a label names.
fn target(placed: &PlacedShape) -> LayerId {
    if LINKED.contains(&placed.layer) { METAL1 } else { placed.layer }
}

/// The one name that these labels give, whichever way they write it.
fn name_of(text: &str) -> &str {
    match text {
        "0" | "gnd" | "GND" => "the ground",
        "A" => "a",
        _ => text,
    }
}

/// The unit squares inside a Manhattan boundary: those with an odd number of upright edges to
/// their left.
fn squares(geometry: &Geometry) -> BTreeSet<Square> {
    let points = match geometry {
        Geometry::Rect(r) => vec![r.min, p(r.max.x, r.min.y), r.max, p(r.min.x, r.max.y)],
        Geometry::Polygon(polygon) => polygon.points.clone(),
        _ => Vec::new(),
    };
    let edges: Vec<_> = points.iter().zip(points.iter().cycle().skip(1)).filter(|(a, b)| a.x == b.x).collect();
    let range = |of: fn(&Point) -> Coord| points.iter().map(of).min().unwrap_or(0)..points.iter().map(of).max().unwrap_or(0);
    let mut inside = BTreeSet::new();
    for x in range(|point| point.x) {
        for y in range(|point| point.y) {
            let left = edges.iter().filter(|(a, b)| a.x <= x && a.y.min(b.y) <= y && y < a.y.max(b.y));
            if left.count() % 2 == 1 {
                inside.insert((x, y));
            }
        }
    }
    inside
}

struct Shape {
    placed: PlacedShape,
    squares: BTreeSet<Square>,
}

struct Model {
    /// Conductors and cuts with area, in path and shape order. A separated conductor has one entry for
    /// each part, by lowest and then leftmost square.
    shapes: Vec<Shape>,
    /// Labels: where, what and on which layer.
    labels: Vec<(PlacedShape, Point, String)>,
    /// For each shape, the layers it joins as a cut.
    joins: Vec<BTreeSet<LayerId>>,
    islands: BTreeMap<Site, usize>,
    /// The conductors with no part left.
    covered: Vec<PlacedShape>,
    /// The shapes on linked layers with a square that no metal has, as drawn: the lowest, then leftmost.
    uncovered: Vec<(PlacedShape, Rect, Point)>,
}

fn placed(flat: &FlatShape) -> PlacedShape {
    PlacedShape { path: flat.path.clone(), shape: flat.shape.id, layer: flat.shape.layer }
}

fn beside((x, y): Square) -> [Square; 4] {
    [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)]
}

/// The groups of squares that connect over their sides, by lowest and then leftmost square.
fn parts(mut squares: BTreeSet<Square>) -> Vec<BTreeSet<Square>> {
    let mut parts = Vec::new();
    while let Some(first) = squares.iter().copied().min_by_key(|&(x, y)| (y, x)) {
        let (mut part, mut pending) = (BTreeSet::new(), vec![first]);
        while let Some(square) = pending.pop() {
            if squares.remove(&square) {
                part.insert(square);
                pending.extend(beside(square));
            }
        }
        parts.push(part);
    }
    parts
}

impl Model {
    fn new(design: &Design, view: ViewId, separations: &[Separation]) -> Result<Self> {
        let mut flat = design.database.flatten(view)?;
        flat.sort_by_key(placed);
        let mut shapes = Vec::new();
        let mut labels = Vec::new();
        for shape in &flat {
            if let Geometry::Label { at, text } = &shape.shape.geometry {
                labels.push((placed(shape), *at, text.clone()));
            } else {
                shapes.push(Shape { placed: placed(shape), squares: squares(&shape.shape.geometry) });
            }
        }
        let (pins, shapes): (Vec<_>, Vec<_>) = shapes.into_iter().partition(|shape: &Shape| LINKED.contains(&shape.placed.layer));
        let metal: BTreeSet<Square> = shapes.iter().filter(|shape| shape.placed.layer == METAL1).flat_map(|shape| shape.squares.clone()).collect();
        let uncovered = pins.into_iter().filter_map(|pin| {
            let gap = pin.squares.difference(&metal).copied().min_by_key(|&(x, y)| (y, x))?;
            let side = |of: fn(&Square) -> Coord| (pin.squares.iter().map(of).min(), pin.squares.iter().map(of).max());
            let ((Some(left), Some(right)), (Some(bottom), Some(top))) = (side(|square| square.0), side(|square| square.1)) else { return None };
            Some((pin.placed, rect(left, bottom, right + 1, top + 1), p(gap.0, gap.1)))
        });
        let uncovered = uncovered.collect();
        let on = |layer| shapes.iter().filter(move |shape: &&Shape| shape.placed.layer == layer).flat_map(|shape| shape.squares.iter().copied());
        let mut away: BTreeMap<LayerId, BTreeSet<Square>> = BTreeMap::new();
        for separation in separations {
            away.entry(separation.conductor).or_default().extend(on(separation.by));
        }
        let mut gone = Vec::new();
        let mut left = Vec::new();
        for Shape { placed, squares } in shapes {
            let Some(away) = away.get(&placed.layer).filter(|away| !away.is_disjoint(&squares)) else {
                left.push(Shape { placed, squares });
                continue;
            };
            let parts = parts(squares.difference(away).copied().collect());
            if parts.is_empty() {
                gone.push(placed.clone());
            }
            left.extend(parts.into_iter().map(|squares| Shape { placed: placed.clone(), squares }));
        }
        let shapes = left;
        let covered: BTreeSet<Site> = shapes.iter().flat_map(|shape| shape.squares.iter().map(|&square| (shape.placed.layer, square))).collect();
        let sites: BTreeSet<Site> = covered.iter().copied().filter(|(layer, _)| CONDUCTORS.contains(layer)).collect();

        // Join the squares under each cut on the layers of every via it completes.
        let mut links: BTreeMap<Site, Vec<Site>> = BTreeMap::new();
        let mut joins = Vec::new();
        for shape in &shapes {
            let mut joined = BTreeSet::new();
            let mut under = BTreeSet::new();
            for via in design.technology.vias.iter().filter(|via| via.cut == shape.placed.layer) {
                let on = |layer| shape.squares.iter().map(|&square| (layer, square)).filter(|site| sites.contains(site)).collect::<Vec<_>>();
                let (bottom, top) = (on(via.bottom), on(via.top));
                if !bottom.is_empty() && !top.is_empty() {
                    joined.extend([via.bottom, via.top]);
                    under.extend(bottom.into_iter().chain(top));
                }
            }
            if let Some(&hub) = under.first() {
                for site in under {
                    links.entry(hub).or_default().push(site);
                    links.entry(site).or_default().push(hub);
                }
            }
            joins.push(joined);
        }

        let mut islands = BTreeMap::new();
        for &first in &sites {
            let number = islands.len();
            let mut pending = vec![first];
            while let Some(site) = pending.pop() {
                if !sites.contains(&site) || islands.contains_key(&site) {
                    continue;
                }
                islands.insert(site, number);
                pending.extend(beside(site.1).map(|square| (site.0, square)));
                pending.extend(links.get(&site).into_iter().flatten());
            }
        }
        Ok(Self { shapes, labels, joins, islands, covered: gone, uncovered })
    }

    /// The island of a shape. A cut has the island of what it joins.
    fn island(&self, index: usize) -> Option<usize> {
        let shape = &self.shapes[index];
        let layer = self.joins[index].first().copied().unwrap_or(shape.placed.layer);
        shape.squares.iter().find_map(|&square| self.islands.get(&(layer, square)).copied())
    }

    /// The islands around a grid point.
    fn islands_at(&self, layer: LayerId, at: Point) -> BTreeSet<usize> {
        let around = [(at.x, at.y), (at.x - 1, at.y), (at.x, at.y - 1), (at.x - 1, at.y - 1)];
        around.iter().filter_map(|&square| self.islands.get(&(layer, square)).copied()).collect()
    }

    fn touching(&self, a: usize, b: usize) -> bool {
        let (left, right) = (&self.shapes[a], &self.shapes[b]);
        let (one, other) = (left.placed.layer, right.placed.layer);
        if one == other {
            return CONDUCTORS.contains(&one)
                && left
                    .squares
                    .iter()
                    .any(|&square| right.squares.contains(&square) || beside(square).iter().any(|next| right.squares.contains(next)));
        }
        (self.joins[a].contains(&other) || self.joins[b].contains(&one)) && !left.squares.is_disjoint(&right.squares)
    }

    fn under(&self, index: usize, at: Point) -> bool {
        [(at.x, at.y), (at.x - 1, at.y), (at.x, at.y - 1), (at.x - 1, at.y - 1)].iter().any(|square| self.shapes[index].squares.contains(square))
    }

    /// The distance of every shape from the shapes in `from`, by brute force.
    fn distances(&self, from: Vec<usize>) -> BTreeMap<usize, usize> {
        let mut distances: BTreeMap<usize, usize> = from.iter().map(|&index| (index, 0)).collect();
        let mut pending = VecDeque::from(from);
        while let Some(index) = pending.pop_front() {
            let next = distances[&index] + 1;
            for other in 0..self.shapes.len() {
                if !distances.contains_key(&other) && self.touching(index, other) {
                    distances.insert(other, next);
                    pending.push_back(other);
                }
            }
        }
        distances
    }
}

/// The unit squares in the rectangles, or `None` if two of them overlap.
fn filled(rectangles: &[Rect]) -> Option<BTreeSet<Square>> {
    let mut filled = BTreeSet::new();
    let mut all = rectangles.iter().flat_map(|rect| (rect.min.x..rect.max.x).flat_map(|x| (rect.min.y..rect.max.y).map(move |y| (x, y))));
    all.all(|square| filled.insert(square)).then_some(filled)
}

fn check(design: &Design, view: ViewId) -> TestCaseResult {
    prop_assert_eq!(design.extract(view)?, extract_separated(&design.database, view, &design.technology, &[])?);
    check_separated(design, view, &[])
}

fn check_separated(design: &Design, view: ViewId, separations: &[Separation]) -> TestCaseResult {
    let extracted = extract_separated(&design.database, view, &design.technology, separations)?;
    let model = Model::new(design, view, separations)?;
    prop_assert_eq!(extracted.covered(), &model.covered[..]);
    let pins = extracted.uncovered_pins().iter().map(|pin| (pin.pin.clone(), pin.bounds, pin.gap));
    prop_assert_eq!(pins.collect::<Vec<_>>(), &model.uncovered[..]);
    prop_assert!(extracted.uncovered_pins().iter().all(|pin| pin.conductor == METAL1));

    // The same shapes in the same nets, numbered by first shape.
    let mut numbers = BTreeMap::new();
    let mut nets: Vec<Vec<PlacedShape>> = Vec::new();
    for (index, shape) in model.shapes.iter().enumerate() {
        if let Some(island) = model.island(index) {
            let number = *numbers.entry(island).or_insert(nets.len());
            nets.resize(nets.len().max(number + 1), Vec::new());
            nets[number].push(shape.placed.clone());
        }
    }
    prop_assert_eq!(extracted.nets().iter().map(|net| net.shapes.clone()).collect::<Vec<_>>(), nets);

    // Every shape leads back to its net and to the squares it covers.
    let mut covered = vec![BTreeMap::<LayerId, BTreeSet<Square>>::new(); extracted.nets().len()];
    let mut occurrences: BTreeMap<&PlacedShape, (BTreeSet<usize>, BTreeSet<Square>)> = BTreeMap::new();
    for (index, shape) in model.shapes.iter().enumerate() {
        let net = model.island(index).map(|island| numbers[&island]);
        let (nets, squares) = occurrences.entry(&shape.placed).or_default();
        nets.extend(net);
        squares.extend(&shape.squares);
        if let Some(net) = net {
            covered[net].entry(shape.placed.layer).or_default().extend(&shape.squares);
        }
    }
    for (placed, (nets, squares)) in occurrences {
        match (extracted.net_of(placed), nets.len()) {
            (net, 0 | 1) => prop_assert_eq!(net, Ok(nets.first().copied())),
            (Err(Refusal::Unsupported { reason, .. }), count) => {
                let expected = format!("{count} nets: {}", nets.iter().map(ToString::to_string).collect::<Vec<_>>().join(", "));
                prop_assert!(reason.contains(&expected), "{:?} is not in {:?}", expected, reason);
            }
            (net, _) => prop_assert!(false, "{:?} instead of {:?}", net, nets),
        }
        prop_assert_eq!(extracted.nets_of(placed)?, nets.into_iter().collect::<Vec<_>>());
        prop_assert_eq!(filled(extracted.rectangles_of(placed)?), Some(squares));
    }
    for placed in &model.covered {
        prop_assert_eq!(extracted.net_of(placed), Ok(None));
        prop_assert_eq!(extracted.nets_of(placed), Ok(vec![]));
        prop_assert_eq!(extracted.rectangles_of(placed)?, &[]);
    }
    for (net, covered) in covered.iter().enumerate() {
        let regions = extracted.net_regions(net)?.into_iter().map(|(layer, region)| (layer, filled(region.rectangles())));
        prop_assert_eq!(regions.collect::<BTreeMap<_, _>>(), covered.iter().map(|(&layer, squares)| (layer, Some(squares.clone()))).collect());
        let rectangles = extracted.net_rectangles(net)?;
        let squares = |rects: &[Rect]| rects.iter().flat_map(|rect| filled(&[*rect]).unwrap_or_default()).collect::<BTreeSet<_>>();
        prop_assert_eq!(&rectangles.iter().map(|(&layer, rects)| (layer, squares(rects))).collect::<BTreeMap<_, _>>(), covered);
        if !separations.is_empty() {
            continue; // The rectangles of a cut shape can be on several nets.
        }
        let shapes = extracted.nets()[net].shapes.iter();
        let mut drawn = BTreeMap::<_, Vec<_>>::new();
        for shape in shapes {
            drawn.entry(shape.layer).or_default().extend_from_slice(extracted.rectangles_of(shape)?);
        }
        prop_assert_eq!(rectangles, drawn);
    }

    // A cut joins every layer it covers, or is reported.
    let mut dangling = Vec::new();
    for (shape, joined) in model.shapes.iter().zip(&model.joins).filter(|(shape, _)| !CONDUCTORS.contains(&shape.placed.layer)) {
        let vias = design.technology.vias.iter().filter(|via| via.cut == shape.placed.layer);
        let layers: BTreeSet<_> = vias.flat_map(|via| [via.bottom, via.top]).collect();
        let covers = |layer: &LayerId| shape.squares.iter().any(|&square| model.islands.contains_key(&(*layer, square)));
        let lands_on: Vec<_> = layers.into_iter().filter(covers).collect();
        let joins: Vec<_> = joined.iter().copied().collect();
        if joins.is_empty() || joins != lands_on {
            dangling.push(DanglingCut { cut: shape.placed.clone(), lands_on, joins });
        }
    }
    prop_assert_eq!(extracted.dangling_cuts(), dangling);

    // Every label is on its net or reported, and only labels of the top view name nets.
    let mut labels = vec![Vec::new(); extracted.nets().len()];
    let mut names = vec![BTreeSet::new(); extracted.nets().len()];
    let mut unattached = Vec::new();
    for (placed, at, text) in &model.labels {
        let islands: Vec<_> = model.islands_at(target(placed), *at).into_iter().map(|island| numbers[&island]).collect();
        match islands[..] {
            [net] => {
                labels[net].push(placed);
                if placed.path.is_empty() {
                    names[net].insert(text.clone());
                }
            }
            [a, b] => unattached.push((placed, UnattachedReason::BetweenNets([a.min(b), a.max(b)]))),
            _ if CONDUCTORS.contains(&target(placed)) => unattached.push((placed, UnattachedReason::NoConductor)),
            _ => unattached.push((placed, UnattachedReason::LayerNotConducting)),
        }
    }
    for (net, (labels, names)) in extracted.nets().iter().zip(labels.iter().zip(&names)) {
        prop_assert_eq!(&net.labels.iter().map(|label| &label.placed).collect::<Vec<_>>(), labels);
        prop_assert_eq!(&net.names, &names.iter().cloned().collect::<Vec<_>>());
    }
    prop_assert_eq!(extracted.unattached_labels().iter().map(|label| (&label.label.placed, label.reason)).collect::<Vec<_>>(), unattached);

    for layer in CONDUCTORS {
        for (x, y) in (-14..=14).flat_map(|x| (-14..=14).map(move |y| (x, y))) {
            let island = model.islands.get(&(layer, (x, y)));
            prop_assert_eq!(extracted.net_on_square(layer, p(x, y)), Ok(island.map(|island| numbers[island])));
            let islands: Vec<_> = model.islands_at(layer, p(x, y)).into_iter().map(|island| numbers[&island]).collect();
            prop_assert_eq!(extracted.nets_at(layer, p(x, y))?, islands.iter().copied().collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>());
            match (extracted.net_at(layer, p(x, y)), &islands[..]) {
                (found, []) => prop_assert_eq!(found, Ok(None)),
                (found, [net]) => prop_assert_eq!(found, Ok(Some(*net))),
                (found, _) => {
                    let refused = matches!(found, Err(Refusal::Unsupported { .. }));
                    prop_assert!(refused, "{:?}", found);
                }
            }
        }
    }

    // Opens and shorts follow from the names. The chain is the shortest, with the lowest shapes
    // from its end back to its start.
    let mut opens = Vec::new();
    let mut seen = BTreeSet::new();
    for name in names.iter().flatten().collect::<BTreeSet<_>>() {
        let nets: Vec<_> = (0..names.len()).filter(|&net| names[net].iter().any(|other| name_of(other) == name_of(name))).collect();
        if seen.insert(name_of(name)) && nets.len() > 1 {
            opens.push(Open { name: name.clone(), nets });
        }
    }
    prop_assert_eq!(extracted.opens()?, &opens[..]);

    // What could be checked, and the names that need a layer other than the conductor's own.
    let on_a_net = |net: usize| extracted.nets()[net].labels.iter().filter(|label| label.placed.path.is_empty());
    let mut places: BTreeMap<&str, BTreeSet<(LayerId, Point)>> = BTreeMap::new();
    for label in (0..names.len()).flat_map(on_a_net) {
        places.entry(name_of(&label.text)).or_default().insert((target(&label.placed), label.at));
    }
    let repeated = places.values().filter(|places| places.len() > 1).count();
    prop_assert_eq!(extracted.coverage(), NameCoverage { names: places.len(), repeated });
    for net in 0..names.len() {
        prop_assert!(extracted.nets()[net].naming_labels().eq(on_a_net(net)));
        let (linked, own): (Vec<_>, Vec<_>) = on_a_net(net).partition(|label| LINKED.contains(&label.placed.layer));
        let mut expected: BTreeMap<&str, BTreeSet<LayerId>> = BTreeMap::new();
        for label in linked.iter().filter(|label| own.iter().all(|own| name_of(&own.text) != name_of(&label.text))) {
            expected.entry(&label.text).or_default().insert(label.placed.layer);
        }
        prop_assert_eq!(extracted.nets()[net].linked_names(), expected);
    }

    let mut shorts = Vec::new();
    let is_shorted = |names: &BTreeSet<String>| names.iter().map(|name| name_of(name)).collect::<BTreeSet<_>>().len() > 1;
    let loose = extracted.unattached_labels().len() + extracted.dangling_cuts().len() + extracted.without_area().len();
    let is_found = loose + extracted.uncovered_pins().len() + opens.len() > 0 || names.iter().any(is_shorted);
    let is_checked = places.len() > 1 || repeated > 0;
    let status = if is_found {
        Status::Found
    } else if is_checked {
        Status::NothingFound
    } else {
        Status::NotChecked
    };
    prop_assert_eq!(extracted.status(), status);
    for (number, names) in names.iter().enumerate().filter(|(_, names)| is_shorted(names)) {
        let on_net = |placed: &PlacedShape| extracted.nets()[number].labels.iter().any(|label| label.placed == *placed);
        let naming: Vec<_> = model.labels.iter().filter(|(placed, ..)| placed.path.is_empty() && on_net(placed)).collect();
        let first = names.first().cloned().unwrap_or_default();
        // The name that a shape carries besides the first one.
        let other = |index: usize| {
            let on = |(placed, at, _): &&&(PlacedShape, Point, String)| target(placed) == model.shapes[index].placed.layer && model.under(index, *at);
            naming.iter().filter(on).map(|(_, _, text)| text).filter(|text| name_of(text) != name_of(&first)).min()
        };
        let start = |index: usize| {
            let on = |(placed, at, _): &&&(PlacedShape, Point, String)| target(placed) == model.shapes[index].placed.layer && model.under(index, *at);
            naming.iter().filter(on).map(|(_, _, text)| text).filter(|text| name_of(text) == name_of(&first)).min()
        };
        let distances = model.distances((0..model.shapes.len()).filter(|&index| start(index).is_some()).collect());
        let ends = distances.iter().filter(|&(&index, _)| other(index).is_some());
        let Some((distance, mut index)) = ends.map(|(&index, &distance)| (distance, index)).min() else {
            return Err(TestCaseError::fail("the model finds no chain between two names of a net"));
        };
        let end = other(index).cloned().unwrap_or_default();
        let mut path = vec![model.shapes[index].placed.clone()];
        for step in (0..distance).rev() {
            let previous = (0..model.shapes.len()).find(|other| distances.get(other) == Some(&step) && model.touching(*other, index));
            index = previous.ok_or_else(|| TestCaseError::fail("the model lost its chain"))?;
            path.push(model.shapes[index].placed.clone());
        }
        path.reverse();
        let between = [start(index).cloned().unwrap_or_default(), end];
        shorts.push(Short { net: number, names: names.iter().cloned().collect(), between, path });
    }
    prop_assert_eq!(extracted.shorts()?, shorts);
    Ok(())
}

/// A rectangle or an L on the grid. Metal is more common, so that nets grow large enough to
/// have long chains.
pub(super) fn area() -> impl Strategy<Value = (LayerId, Geometry)> {
    let layer = prop::sample::select(vec![POLY, DIFFUSION, CONTACT, METAL1, METAL1, METAL1, METAL1, VIA1, METAL2, METAL2, METAL1_PIN, METAL1_TEXT]);
    (layer, 0i64..6, 0i64..6, 1i64..4, 1i64..4, any::<bool>()).prop_map(|(layer, x, y, width, height, notch)| {
        let (right, top) = (x + width, y + height);
        if notch && width > 1 && height > 1 {
            let points = vec![p(x, y), p(right, y), p(right, y + 1), p(x + 1, y + 1), p(x + 1, top), p(x, top)];
            (layer, Geometry::Polygon(Polygon { points }))
        } else {
            (layer, Geometry::Rect(rect(x, y, right, top)))
        }
    })
}

pub(super) fn label() -> impl Strategy<Value = (LayerId, Geometry)> {
    let layer = prop::sample::select(vec![METAL1, METAL1, METAL1, METAL2, METAL2, POLY, VIA1, TEXT, METAL1_PIN, METAL1_TEXT, METAL1_TEXT]);
    let text = prop::sample::select(vec!["a", "a", "A", "b", "b", "0", "gnd", "GND"]);
    (layer, 0i64..8, 0i64..8, text).prop_map(|(layer, x, y, text)| (layer, Geometry::Label { at: p(x, y), text: text.into() }))
}

pub(super) fn placement() -> impl Strategy<Value = (Transform, ArraySpec)> {
    let transform = (any::<bool>(), 0u8..4, -2i64..6, -2i64..6).prop_map(|(mirror_x, turns, x, y)| Transform {
        mirror_x,
        rotation: Rotation::from_quarter_turns(turns),
        offset: p(x, y),
    });
    let array = (1u32..4, 1u32..3, -3i64..4, -3i64..4, -3i64..4, -3i64..4).prop_map(|(columns, rows, a, b, c, d)| ArraySpec {
        columns,
        rows,
        column_pitch: p(a, b),
        row_pitch: p(c, d),
    });
    (transform, array)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    #[test]
    fn extraction_matches_a_flood_fill_over_unit_squares(
        leaf in prop::collection::vec(prop_oneof![3 => area(), 1 => label()], 0..5),
        middle in prop::collection::vec(prop_oneof![3 => area(), 1 => label()], 0..4),
        top in prop::collection::vec(area(), 0..16),
        labels in prop::collection::vec(label(), 0..9),
        inner in placement(),
        outer in prop::collection::vec((any::<bool>(), placement()), 0..3),
        separate_contacts in any::<bool>(),
    ) {
        let mut design = Design::new()?;
        if separate_contacts {
            // The two vias on the contact layer then have no layer in common.
            design.technology.vias[1].top = METAL2;
        }
        let mut cells = Vec::new();
        for (name, shapes) in [("leaf", leaf), ("middle", middle), ("top", top.into_iter().chain(labels).collect())] {
            let (cell, view) = design.cell(name)?;
            for (layer, geometry) in shapes {
                design.database.insert_shape(view, layer, geometry)?;
            }
            cells.push((cell, view));
        }
        design.database.place_array_instance(cells[1].1, cells[0].0, "inner", inner.0, inner.1)?;
        for (index, (deep, (transform, array))) in outer.into_iter().enumerate() {
            design.database.place_array_instance(cells[2].1, cells[usize::from(deep)].0, &format!("outer{index}"), transform, array)?;
        }
        check(&design, cells[2].1)?;
    }

    #[test]
    fn separated_extraction_matches_the_flood_fill_with_the_covered_squares_taken_out(
        leaf in prop::collection::vec(prop_oneof![4 => wire(), 1 => label()], 0..5),
        top in prop::collection::vec(wire(), 0..12),
        labels in prop::collection::vec(label(), 0..6),
        placements in prop::collection::vec(placement(), 0..3),
        chosen in prop::sample::subsequence(vec![(DIFFUSION, POLY), (POLY, DIFFUSION), (METAL1, METAL2), (METAL1, VIA1), (METAL2, POLY)], 1..4),
    ) {
        let mut design = Design::new()?;
        let (leaf_cell, leaf_view) = design.cell("leaf")?;
        let (_, view) = design.cell("top")?;
        for (view, shapes) in [(leaf_view, leaf), (view, top.into_iter().chain(labels).collect())] {
            for (layer, geometry) in shapes {
                design.database.insert_shape(view, layer, geometry)?;
            }
        }
        for (index, (transform, array)) in placements.into_iter().enumerate() {
            design.database.place_array_instance(view, leaf_cell, &format!("leaf{index}"), transform, array)?;
        }
        let separations: Vec<_> = chosen.into_iter().map(|(conductor, by)| Separation { conductor, by }).collect();
        check_separated(&design, view, &separations)?;

        // Where nothing covers a separated conductor, separating it changes nothing.
        let whole = Model::new(&design, view, &[])?;
        let squares = |layer| whole.shapes.iter().filter(move |shape| shape.placed.layer == layer).flat_map(|shape| &shape.squares).collect::<BTreeSet<_>>();
        if separations.iter().all(|&Separation { conductor, by }| squares(conductor).is_disjoint(&squares(by))) {
            let separated = extract_separated(&design.database, view, &design.technology, &separations)?;
            prop_assert_eq!(separated.separations().len(), separations.len());
            prop_assert_eq!(Connectivity { separations: Vec::new(), ..separated }, design.extract(view)?);
        }
    }
}

/// An area on the grid, with many long wires on the layers that separate and are separated.
pub(super) fn wire() -> impl Strategy<Value = (LayerId, Geometry)> {
    let layer = prop::sample::select(vec![POLY, DIFFUSION, METAL1, METAL2]);
    let long = (layer, 0i64..7, 1i64..8, any::<bool>()).prop_map(|(layer, track, length, upright)| {
        let wire = if upright { rect(track, 0, track + 1, length) } else { rect(0, track, length, track + 1) };
        (layer, Geometry::Rect(wire))
    });
    prop_oneof![area(), long]
}
