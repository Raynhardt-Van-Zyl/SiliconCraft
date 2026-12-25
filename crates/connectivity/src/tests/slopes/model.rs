//! Compare extraction with whole outlines at any angle, on small random hierarchies.
//!
//! The model shares no code with the implementation. `Database::flatten` places the shapes, and the model clips every two
//! outlines against each other with fractions. It has no pieces and no index.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use proptest::test_runner::{TestCaseError, TestCaseResult};
use proptest::{prop_assert, prop_assert_eq};

use super::fractions::{F, common_area2, runs_through, share_an_edge};
use super::*;

const CONDUCTORS: [LayerId; 4] = [POLY, DIFFUSION, METAL1, METAL2];
const LINKED: [LayerId; 2] = [METAL1_PIN, METAL1_TEXT];

struct Shape {
    placed: PlacedShape,
    /// Whole, or the unit squares of one part of a separated conductor.
    outlines: Vec<Polygon>,
    is_sloped: bool,
}

fn bounds(outlines: &[Polygon]) -> Rect {
    let corners = || outlines.iter().flat_map(|outline| &outline.points);
    let ends = |of: fn(&Point) -> Coord| (corners().map(of).min().unwrap(), corners().map(of).max().unwrap());
    let ((left, right), (bottom, top)) = (ends(|at| at.x), ends(|at| at.y));
    rect(left, bottom, right, top)
}

fn have_area(a: &Polygon, b: &Polygon) -> bool {
    let (one, other) = (bounds(std::slice::from_ref(a)), bounds(std::slice::from_ref(b)));
    let apart = one.max.x <= other.min.x || other.max.x <= one.min.x || one.max.y <= other.min.y || other.max.y <= one.min.y;
    !apart && common_area2(a, b).sign() == std::cmp::Ordering::Greater
}

impl Shape {
    fn overlaps(&self, other: &Shape) -> bool {
        self.outlines.iter().any(|one| other.outlines.iter().any(|other| have_area(one, other)))
    }

    fn connects(&self, other: &Shape) -> bool {
        self.overlaps(other) || self.outlines.iter().any(|one| other.outlines.iter().any(|other| share_an_edge(one, other)))
    }

    fn is_on(&self, at: Point) -> bool {
        self.outlines.iter().any(|outline| outline.contains(at).unwrap())
    }

    /// The unit squares that it has area in, by their lower left corners.
    fn squares(&self) -> impl Iterator<Item = Point> + '_ {
        let Rect { min, max } = bounds(&self.outlines);
        let squares = (min.y..max.y).flat_map(move |y| (min.x..max.x).map(move |x| p(x, y)));
        squares.filter(|at| self.outlines.iter().any(|outline| have_area(outline, &square(*at))))
    }
}

fn square(at: Point) -> Polygon {
    let Point { x, y } = at;
    Polygon { points: vec![at, p(x + 1, y), p(x + 1, y + 1), p(x, y + 1)] }
}

/// The lowest, then leftmost unit square in which the pin has area outside the metal.
///
/// Between two neighbouring places where edges or grid lines meet or end, the edges have one order from the bottom up. So
/// one point between each two of them shows for the whole area between them whether it is covered.
fn gap(pin: &Polygon, metal: &[&Polygon]) -> Option<Point> {
    let Rect { min, max } = bounds(std::slice::from_ref(pin));
    let edges = |of: &Polygon| of.points.iter().copied().zip(of.points.iter().copied().cycle().skip(1)).collect::<Vec<_>>();
    let (own, others): (Vec<_>, Vec<_>) = (edges(pin), metal.iter().map(|outline| edges(outline)).collect());
    let grid = (min.y..=max.y).map(|y| (p(min.x, y), p(max.x, y)));
    let all: Vec<_> = own.iter().copied().chain(others.iter().flatten().copied()).filter(|(a, b)| a.x != b.x).chain(grid).collect();
    let height = |(a, b): (Point, Point), x: F| F::from(a.y) + (x - a.x.into()) * F::from(b.y - a.y) / F::from(b.x - a.x);
    let mut places: BTreeSet<F> = (min.x..=max.x).map(F::from).collect();
    for (index, &one) in all.iter().enumerate() {
        for &other in &all[..index] {
            // The slopes differ, so the lines meet somewhere.
            let slope = |(a, b): (Point, Point)| F::new((b.y - a.y).into(), (b.x - a.x).into());
            if slope(one) != slope(other) {
                let from = F::from(one.0.x);
                places.insert(from - (height(one, from) - height(other, from)) / (slope(one) - slope(other)));
            }
        }
    }
    let half = F::new(1, 2);
    let places: Vec<F> = places.into_iter().filter(|&x| F::from(min.x) <= x && x <= F::from(max.x)).collect();
    let mut found = BTreeSet::new();
    for ends in places.windows(2) {
        let x = (ends[0] + ends[1]) * half;
        let crosses = |&&(a, b): &&(Point, Point)| a.x != b.x && F::from(a.x.min(b.x)) < x && x < F::from(a.x.max(b.x));
        let heights: BTreeSet<F> = all.iter().filter(crosses).map(|&edge| height(edge, x)).collect();
        for ends in heights.into_iter().collect::<Vec<_>>().windows(2) {
            let y = (ends[0] + ends[1]) * half;
            let is_in = |edges: &Vec<(Point, Point)>| edges.iter().filter(crosses).filter(|&&edge| height(edge, x) < y).count() % 2 == 1;
            if is_in(&own) && !others.iter().any(is_in) {
                let floor = |F(over, under): F| over.div_euclid(under) as Coord;
                found.insert((floor(y), floor(x)));
            }
        }
    }
    found.first().map(|&(y, x)| p(x, y))
}

pub(super) struct Model {
    /// Conductors and cuts in path and shape order. A separated conductor has one entry for each part.
    shapes: Vec<Shape>,
    labels: Vec<(PlacedShape, Point, String)>,
    /// For each shape, the layers on which it covers a conductor as a cut, and those that it joins.
    lands_on: Vec<BTreeSet<LayerId>>,
    joins: Vec<BTreeSet<LayerId>>,
    nets: Vec<Option<usize>>,
    covered: Vec<PlacedShape>,
    uncovered: Vec<UncoveredPin>,
}

impl Model {
    /// `None` if a separation has to be refused.
    pub(super) fn new(design: &Design, view: ViewId, separations: &[Separation]) -> Result<Option<Self>> {
        let mut flat = design.database.flatten(view)?;
        let placed = |flat: &siliconcraft_database::FlatShape| PlacedShape { path: flat.path.clone(), shape: flat.shape.id, layer: flat.shape.layer };
        flat.sort_by_key(placed);
        let (mut shapes, mut labels) = (Vec::new(), Vec::new());
        for shape in &flat {
            let outline = match &shape.shape.geometry {
                Geometry::Label { at, text } => {
                    labels.push((placed(shape), *at, text.clone()));
                    continue;
                }
                Geometry::Rect(rect) => rect.to_polygon()?,
                Geometry::Polygon(polygon) => polygon.clone(),
                Geometry::Path(path) => path.to_polygon()?,
            };
            let is_sloped = outline.angle_class()? != siliconcraft_geometry::AngleClass::Manhattan;
            shapes.push(Shape { placed: placed(shape), outlines: vec![outline], is_sloped });
        }
        let (pins, shapes): (Vec<_>, Vec<_>) = shapes.into_iter().partition(|shape: &Shape| LINKED.contains(&shape.placed.layer));
        let metal: Vec<_> = shapes.iter().filter(|shape| shape.placed.layer == METAL1).flat_map(|shape| &shape.outlines).collect();
        let uncovered = pins.iter().filter_map(|pin| {
            let gap = gap(&pin.outlines[0], &metal)?;
            Some(UncoveredPin { pin: pin.placed.clone(), conductor: METAL1, bounds: bounds(&pin.outlines), gap })
        });
        let uncovered = uncovered.collect();

        let (mut left, mut covered) = (Vec::new(), Vec::new());
        for shape in &shapes {
            let is_separating = |other: &&Shape| separations.contains(&Separation { conductor: shape.placed.layer, by: other.placed.layer });
            let by: Vec<_> = shapes.iter().filter(is_separating).filter(|by| by.overlaps(shape)).collect();
            if by.is_empty() {
                left.push(Shape { placed: shape.placed.clone(), outlines: shape.outlines.clone(), is_sloped: shape.is_sloped });
                continue;
            }
            let squares: Vec<_> = shape.squares().collect();
            let crosses = |&at: &Point| by.iter().any(|by| runs_through(&by.outlines[0], &rect(at.x, at.y, at.x + 1, at.y + 1)));
            if shape.is_sloped || squares.iter().any(crosses) {
                return Ok(None);
            }
            // Every square is covered whole or not at all.
            let mut squares: BTreeSet<_> = squares.into_iter().filter(|&at| !by.iter().any(|by| have_area(&by.outlines[0], &square(at)))).collect();
            if squares.is_empty() {
                covered.push(shape.placed.clone());
            }
            while let Some(first) = squares.iter().copied().min_by_key(|at| (at.y, at.x)) {
                let (mut part, mut pending) = (Vec::new(), vec![first]);
                while let Some(at) = pending.pop() {
                    if squares.remove(&at) {
                        part.push(square(at));
                        pending.extend([p(at.x + 1, at.y), p(at.x - 1, at.y), p(at.x, at.y + 1), p(at.x, at.y - 1)]);
                    }
                }
                left.push(Shape { placed: shape.placed.clone(), outlines: part, is_sloped: false });
            }
        }
        let mut model = Self { shapes: left, labels, lands_on: Vec::new(), joins: Vec::new(), nets: Vec::new(), covered, uncovered };
        model.join(&design.technology);
        Ok(Some(model))
    }

    fn join(&mut self, technology: &Technology) {
        for cut in &self.shapes {
            let vias: Vec<_> = technology.vias.iter().filter(|via| via.cut == cut.placed.layer).collect();
            let covers = |layer: &LayerId| self.shapes.iter().any(|shape| shape.placed.layer == *layer && shape.overlaps(cut));
            let lands_on: BTreeSet<_> = vias.iter().flat_map(|via| [via.bottom, via.top]).filter(covers).collect();
            let complete = vias.iter().filter(|via| lands_on.contains(&via.bottom) && lands_on.contains(&via.top));
            self.joins.push(complete.flat_map(|via| [via.bottom, via.top]).collect());
            self.lands_on.push(lands_on);
        }
        self.nets = vec![None; self.shapes.len()];
        let mut count = 0;
        for first in 0..self.shapes.len() {
            let on_a_net = CONDUCTORS.contains(&self.shapes[first].placed.layer) || !self.joins[first].is_empty();
            if self.nets[first].is_some() || !on_a_net {
                continue;
            }
            for (node, _) in self.distances(vec![first]) {
                self.nets[node] = Some(count);
            }
            count += 1;
        }
    }

    fn touching(&self, a: usize, b: usize) -> bool {
        let (one, other) = (&self.shapes[a], &self.shapes[b]);
        if one.placed.layer == other.placed.layer {
            return CONDUCTORS.contains(&one.placed.layer) && one.connects(other);
        }
        (self.joins[a].contains(&other.placed.layer) || self.joins[b].contains(&one.placed.layer)) && one.overlaps(other)
    }

    /// The distance of every shape from those in `from`.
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

    fn is_empty(&self) -> bool {
        !self.shapes.iter().any(|shape| shape.is_sloped)
    }
}

fn is_unsupported<T: std::fmt::Debug>(found: &Result<T>, expected: &[&str]) -> bool {
    matches!(found, Err(Refusal::Unsupported { reason, .. }) if expected.iter().all(|&part| reason.contains(part)))
}

/// Compare everything that a result says with the model. Gives whether the layout had a sloped edge and was not refused.
pub(super) fn check(design: &Design, view: ViewId, separations: &[Separation]) -> std::result::Result<bool, TestCaseError> {
    let extracted = extract_separated(&design.database, view, &design.technology, separations);
    let Some(model) = Model::new(design, view, separations)? else {
        prop_assert!(is_unsupported(&extracted, &["sloped edge", "separate"]), "{:?}", extracted);
        return Ok(false);
    };
    let extracted = extracted?;
    prop_assert_eq!(extracted.covered(), &model.covered[..]);
    prop_assert_eq!(extracted.uncovered_pins(), &model.uncovered[..]);
    let count = model.nets.iter().flatten().max().map_or(0, |last| last + 1);
    let mut nets = vec![Vec::new(); count];
    for (shape, net) in model.shapes.iter().zip(&model.nets) {
        nets.extend(net.is_none().then(Vec::new));
        nets[net.unwrap_or(count)].push(shape.placed.clone());
        nets.truncate(count);
    }
    prop_assert_eq!(extracted.nets().iter().map(|net| net.shapes.clone()).collect::<Vec<_>>(), nets);
    let dangling = model.shapes.iter().zip(model.lands_on.iter().zip(&model.joins));
    let dangling = dangling.filter(|(shape, (lands_on, joins))| !CONDUCTORS.contains(&shape.placed.layer) && (joins.is_empty() || joins != lands_on));
    let layers = |layers: &BTreeSet<LayerId>| layers.iter().copied().collect::<Vec<_>>();
    let dangling =
        dangling.map(|(shape, (lands_on, joins))| DanglingCut { cut: shape.placed.clone(), lands_on: layers(lands_on), joins: layers(joins) });
    prop_assert_eq!(extracted.dangling_cuts(), dangling.collect::<Vec<_>>());

    check_geometry(&model, &extracted, count)?;
    check_places(&model, &extracted)?;
    check_names(&model, &extracted, count)?;
    Ok(!model.is_empty())
}

/// The outlines, boxes and rectangles of each shape and each net.
fn check_geometry(model: &Model, extracted: &Connectivity, count: usize) -> TestCaseResult {
    let mut occurrences: BTreeMap<&PlacedShape, Vec<usize>> = BTreeMap::new();
    for (index, shape) in model.shapes.iter().enumerate() {
        occurrences.entry(&shape.placed).or_default().push(index);
    }
    for (placed, parts) in occurrences {
        let drawn: Vec<_> = parts.iter().flat_map(|&part| &model.shapes[part].outlines).cloned().collect();
        prop_assert_eq!(extracted.bounds_of(placed), Ok(Some(bounds(&drawn))));
        let on: BTreeSet<_> = parts.iter().filter_map(|&part| model.nets[part]).collect();
        prop_assert_eq!(extracted.nets_of(placed)?, on.into_iter().collect::<Vec<_>>());
        let outlines = extracted.outlines_of(placed)?;
        let area2 = |outlines: &[Polygon]| outlines.iter().map(|outline| outline.signed_area2().unwrap()).collect::<Vec<_>>();
        prop_assert!(area2(&outlines).iter().all(|&area| area > 0));
        prop_assert_eq!(area2(&outlines).iter().sum::<i128>(), area2(&drawn).iter().map(|area| area.abs()).sum::<i128>());
        for drawn in &drawn {
            let common = outlines.iter().fold(F::from(0), |sum, outline| sum + common_area2(outline, drawn));
            prop_assert_eq!(common, F(drawn.signed_area2()?.abs(), 1));
        }
        let rectangles = extracted.rectangles_of(placed);
        if model.shapes[parts[0]].is_sloped {
            let named = format!("shape {} on layer {} has a sloped edge", placed.shape.0, placed.layer.0);
            prop_assert!(is_unsupported(&rectangles, &[&named, "outlines_of"]), "{:?}", rectangles);
        } else {
            prop_assert_eq!(rectangles?.iter().map(Rect::to_polygon).collect::<Result<Vec<_>>>()?, outlines);
        }
    }
    for placed in &model.covered {
        prop_assert_eq!((extracted.bounds_of(placed), extracted.outlines_of(placed)), (Ok(None), Ok(vec![])));
    }
    for net in 0..count {
        let on_net = || model.shapes.iter().zip(&model.nets).filter(move |(_, on)| **on == Some(net)).map(|(shape, _)| shape);
        let drawn: Vec<_> = on_net().flat_map(|shape| &shape.outlines).cloned().collect();
        prop_assert_eq!(extracted.net_bounds(net), Ok(bounds(&drawn)));
        let first =
            on_net().find(|shape| shape.is_sloped).map(|shape| format!("shape {} on layer {} has", shape.placed.shape.0, shape.placed.layer.0));
        match first {
            Some(named) => {
                let (rectangles, regions) = (extracted.net_rectangles(net), extracted.net_regions(net));
                prop_assert!(is_unsupported(&rectangles, &[&named]) && is_unsupported(&regions, &[&named]), "{:?} {:?}", rectangles, regions);
            }
            None => prop_assert!(extracted.net_rectangles(net).is_ok() && extracted.net_regions(net).is_ok()),
        }
    }
    let beyond = matches!(extracted.net_bounds(count), Err(Refusal::Invalid { .. }));
    prop_assert!(beyond, "there is no net {}", count);
    Ok(())
}

/// Every point and every unit square around the layout, and the labels.
fn check_places(model: &Model, extracted: &Connectivity) -> TestCaseResult {
    let (mut points, mut squares) = (BTreeMap::<_, BTreeSet<usize>>::new(), BTreeMap::<_, BTreeSet<usize>>::new());
    for (shape, net) in model.shapes.iter().zip(&model.nets).filter(|(shape, _)| CONDUCTORS.contains(&shape.placed.layer)) {
        let (Rect { min, max }, layer, net) = (bounds(&shape.outlines), shape.placed.layer, net.unwrap());
        for at in (min.y..=max.y).flat_map(|y| (min.x..=max.x).map(move |x| p(x, y))).filter(|&at| shape.is_on(at)) {
            points.entry((layer, at)).or_default().insert(net);
        }
        for at in shape.squares() {
            squares.entry((layer, at)).or_default().insert(net);
        }
    }
    let on = |places: &BTreeMap<_, BTreeSet<usize>>, place| places.get(&place).into_iter().flatten().copied().collect::<Vec<_>>();
    for (layer, at) in CONDUCTORS.into_iter().flat_map(|layer| (-20..=24).flat_map(move |y| (-20..=24).map(move |x| (layer, p(x, y))))) {
        let nets = on(&points, (layer, at));
        prop_assert_eq!(extracted.nets_at(layer, at)?, &nets[..], "{:?}", at);
        match nets[..] {
            [] => prop_assert_eq!(extracted.net_at(layer, at), Ok(None)),
            [net] => prop_assert_eq!(extracted.net_at(layer, at), Ok(Some(net))),
            [first, second, ..] => {
                let (found, named) = (extracted.net_at(layer, at), format!("nets {first} and {second} meet"));
                prop_assert!(is_unsupported(&found, &[&named]), "{:?} at {:?}", found, at);
            }
        }
        let found = extracted.net_on_square(layer, at);
        match on(&squares, (layer, at))[..] {
            [] => prop_assert_eq!(found, Ok(None)),
            [net] => prop_assert_eq!(found, Ok(Some(net))),
            ref nets => {
                let text = found.unwrap_err().to_string();
                let named =
                    nets.iter().enumerate().flat_map(|(at, second)| nets[..at].iter().map(move |first| format!("nets {first} and {second} both")));
                prop_assert!(
                    named.into_iter().any(|named| text.contains(&named)) && text.contains(&format!("{at:?} on layer {}", layer.0)),
                    "{}",
                    text
                );
            }
        }
    }
    let mut unattached = Vec::new();
    let mut labels = vec![Vec::new(); extracted.nets().len()];
    for (placed, at, _) in &model.labels {
        let target = if LINKED.contains(&placed.layer) { METAL1 } else { placed.layer };
        match on(&points, (target, *at))[..] {
            _ if !CONDUCTORS.contains(&target) => unattached.push((placed, UnattachedReason::LayerNotConducting)),
            [] => unattached.push((placed, UnattachedReason::NoConductor)),
            [net] => labels[net].push(placed),
            [first, second, ..] => unattached.push((placed, UnattachedReason::BetweenNets([first, second]))),
        }
    }
    prop_assert_eq!(extracted.unattached_labels().iter().map(|label| (&label.label.placed, label.reason)).collect::<Vec<_>>(), unattached);
    let found = extracted.nets().iter().map(|net| net.labels.iter().map(|label| &label.placed).collect::<Vec<_>>());
    prop_assert_eq!(found.collect::<Vec<_>>(), labels);
    Ok(())
}

/// Shorts with their chains, and opens. The names here differ in more than how they are written.
fn check_names(model: &Model, extracted: &Connectivity, count: usize) -> TestCaseResult {
    let naming = |net: usize| extracted.nets()[net].labels.iter().filter(|label| label.placed.path.is_empty());
    let names: Vec<BTreeSet<String>> = (0..count).map(|net| naming(net).map(|label| label.text.to_string()).collect()).collect();
    let mut shorts = Vec::new();
    for (net, names) in names.iter().enumerate().filter(|(_, names)| names.len() > 1) {
        let first = names.first().cloned().unwrap_or_default();
        // The least name on a shape that is the first of the net, or that is another one.
        let name = |index: usize, is_first: bool| {
            let shape = &model.shapes[index];
            let on = naming(net).filter(|label| label.target == shape.placed.layer && shape.is_on(label.at)).map(|label| label.text.to_string());
            on.filter(|text| (*text == first) == is_first).min()
        };
        let distances = model.distances((0..model.shapes.len()).filter(|&index| name(index, true).is_some()).collect());
        let ends = distances.iter().filter(|&(&index, _)| name(index, false).is_some());
        let (distance, mut index) = ends.map(|(&index, &distance)| (distance, index)).min().unwrap();
        let end = name(index, false).unwrap_or_default();
        let mut path = vec![model.shapes[index].placed.clone()];
        for step in (0..distance).rev() {
            index = (0..model.shapes.len()).find(|other| distances.get(other) == Some(&step) && model.touching(*other, index)).unwrap();
            path.push(model.shapes[index].placed.clone());
        }
        path.reverse();
        shorts.push(Short { net, names: names.iter().cloned().collect(), between: [first, end], path });
    }
    prop_assert_eq!(extracted.shorts()?, shorts);
    let mut opens = Vec::new();
    for name in names.iter().flatten().collect::<BTreeSet<_>>() {
        let nets: Vec<_> = (0..count).filter(|&net| names[net].contains(name)).collect();
        if nets.len() > 1 {
            opens.push(Open { name: name.clone(), nets });
        }
    }
    prop_assert_eq!(extracted.opens()?, opens);
    Ok(())
}
