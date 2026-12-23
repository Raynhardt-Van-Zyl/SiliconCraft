use std::collections::{BTreeMap, BTreeSet};

use proptest::prelude::*;
use proptest::test_runner::TestCaseResult;
use siliconcraft_database::LibraryId;
use siliconcraft_geometry::{Path, PathEnd, Polygon, Rotation};

use super::*;

fn p(x: i64, y: i64) -> Point {
    Point { x, y }
}

fn rect(x: i64, y: i64, width: i64, height: i64) -> Geometry {
    Geometry::Rect(Rect { min: p(x, y), max: p(x + width, y + height) })
}

fn cover(geometry: &Geometry) -> Result<Cover> {
    let detail = match geometry {
        Geometry::Rect(_) => Detail::Box,
        Geometry::Label { .. } => Detail::Anchor,
        _ => Detail::Exact,
    };
    Ok(Cover { bounds: geometry.bounding_box()?, detail })
}

fn everything() -> WideBox {
    WideBox { min: [-(1 << 100); 2], max: [1 << 100; 2] }
}

/// A placed shape: its path, its ID, its layer and its box.
type Placed = (Vec<PathStep>, ShapeId, LayerId, [[i128; 2]; 2]);

/// What a walk said about a group, and which call it was.
struct Seen {
    call: usize,
    bounds: WideBox,
    layers: Vec<LayerId>,
    shapes: u64,
    labels: bool,
    repeat: Option<Repeat>,
    place: Option<Place>,
}

/// Goes into every group, except that it passes or stops at one call.
#[derive(Default)]
struct Recorder {
    layers: Vec<LayerId>,
    calls: usize,
    at: Option<(usize, Step)>,
    shapes: Vec<Placed>,
    groups: Vec<Seen>,
    unvisited: Vec<(WideBox, Vec<LayerId>)>,
}

impl Recorder {
    fn step(&mut self) -> Step {
        let call = self.calls;
        self.calls += 1;
        self.at.filter(|&(at, _)| at == call).map_or(Step::Into, |(_, step)| step)
    }

    fn names(&self, layers: LayerSet<'_>) -> Vec<LayerId> {
        layers.positions().map(|position| self.layers[position]).collect()
    }
}

impl Walker for Recorder {
    fn group(&mut self, group: &Group<'_>) -> Result<Step> {
        let layers = self.names(group.layers);
        self.groups.push(Seen {
            call: self.calls,
            bounds: group.bounds,
            layers,
            shapes: group.shapes,
            labels: group.labels,
            repeat: group.repeat,
            place: group.place,
        });
        Ok(self.step())
    }

    fn shape(&mut self, shape: &GroupedShape<'_>) -> Result<Step> {
        let step = self.step();
        if step != Step::Stop {
            self.shapes.push((shape.path.to_vec(), shape.shape, self.layers[shape.layer], [shape.bounds.min, shape.bounds.max]));
        }
        Ok(step)
    }

    fn unvisited(&mut self, bounds: &WideBox, layers: LayerSet<'_>) -> Result<()> {
        let layers = self.names(layers);
        self.unvisited.push((*bounds, layers));
        Ok(())
    }
}

fn record(groups: &LayoutGroups, area: &WideBox, at: Option<(usize, Step)>) -> Result<Recorder> {
    let mut recorder = Recorder { layers: groups.layers().to_vec(), at, ..Recorder::default() };
    groups.walk(area, &mut recorder)?;
    recorder.shapes.sort();
    Ok(recorder)
}

/// Every placed shape by flattening the design.
fn flattened(database: &Database, view: ViewId, area: &WideBox) -> Result<Vec<Placed>> {
    let mut all = Vec::new();
    for flat in database.flatten(view)? {
        let bounds = WideBox::from(flat.shape.geometry.bounding_box()?);
        if bounds.touches(area) {
            all.push((flat.path, flat.shape.id, flat.shape.layer, [bounds.min, bounds.max]));
        }
    }
    all.sort();
    Ok(all)
}

type ShapeSpec = (bool, u32, i64, i64, i64, i64);
type PlaceSpec = (usize, u8, bool, (i64, i64), (u32, u32), (i64, i64), (i64, i64));
type BranchSpec = (Vec<ShapeSpec>, Vec<PlaceSpec>);
/// The shapes of a group without the paths to them.
type Contents = Vec<(ShapeId, [[i128; 2]; 2])>;

fn shapes(least: usize) -> impl Strategy<Value = Vec<ShapeSpec>> {
    prop::collection::vec((prop::bool::weighted(0.2), prop::sample::select(vec![1u32, 7, 70]), -20i64..20, -20i64..20, 0i64..9, 0i64..9), least..12)
}

fn places() -> impl Strategy<Value = Vec<PlaceSpec>> {
    let step = -14i64..=14;
    let pitches = prop_oneof![
        (step.clone(), step.clone()).prop_map(|(x, y)| ((x, 0), (0, y))),
        (step.clone(), step.clone()).prop_map(|(x, y)| ((0, y), (x, 0))),
        (step.clone(), step.clone(), step.clone(), step.clone()).prop_map(|(a, b, c, d)| ((a, b), (c, d))),
        (step.clone(), step.clone(), -2i64..=2).prop_map(|(x, y, times)| ((x, y), (x * times, y * times))),
    ];
    let place = (0usize..2, 0u8..4, any::<bool>(), (-30i64..30, -30i64..30), (1u32..5, 1u32..5), pitches)
        .prop_map(|(master, turns, mirror, at, counts, (columns, rows))| (master, turns, mirror, at, counts, columns, rows));
    prop::collection::vec(place, 0..4)
}

/// Two leaf cells, two cells that place them and a top cell that places those.
fn design(leaves: &[Vec<ShapeSpec>], branches: &[BranchSpec]) -> Result<(Database, ViewId)> {
    let mut database = Database::new()?;
    let library = database.create_library("lib")?;
    let mut below: Vec<CellId> = Vec::new();
    let mut last = ViewId(0);
    let leaves = leaves.iter().map(|shapes| (shapes.clone(), Vec::new()));
    let all: Vec<_> = leaves.chain(branches.iter().cloned()).collect();
    for (number, (shapes, places)) in all.iter().enumerate() {
        let cell = database.create_cell(library, &format!("c{number}"))?;
        last = database.add_view(cell, ViewKind::Layout)?;
        for &(label, layer, x, y, width, height) in shapes {
            let geometry = if label { Geometry::Label { at: p(x, y), text: "a".into() } } else { rect(x, y, width, height) };
            database.insert_shape(last, LayerId(layer), geometry)?;
        }
        for (index, &(master, turns, mirror_x, at, (columns, rows), column_pitch, row_pitch)) in places.iter().enumerate() {
            let transform = Transform { mirror_x, rotation: Rotation::from_quarter_turns(turns), offset: p(at.0, at.1) };
            let array = ArraySpec { columns, rows, column_pitch: p(column_pitch.0, column_pitch.1), row_pitch: p(row_pitch.0, row_pitch.1) };
            // The two cells of the level below, or the last two for the top cell.
            let master = below[if number < 4 { master } else { 2 + master }];
            database.place_array_instance(last, master, &format!("x{index}"), transform, array)?;
        }
        below.push(cell);
    }
    Ok((database, last))
}

fn designs() -> impl Strategy<Value = (Vec<Vec<ShapeSpec>>, Vec<BranchSpec>)> {
    (prop::collection::vec(shapes(0), 2), prop::collection::vec((shapes(0), places()), 3))
}

fn within(outer: &WideBox, inner: &[[i128; 2]; 2]) -> bool {
    (0..2).all(|axis| outer.min[axis] <= inner[0][axis] && inner[1][axis] <= outer.max[axis])
}

fn around<'a>(shapes: impl Iterator<Item = &'a Placed>) -> Option<WideBox> {
    shapes.fold(None, |whole: Option<WideBox>, (_, _, _, [min, max])| {
        let next = WideBox { min: *min, max: *max };
        Some(whole.map_or(next, |whole| WideRect::from(whole).union(next.into()).into()))
    })
}

/// The shapes that a walk misses when it passes a group are those that the group says it has.
fn expect_group(groups: &LayoutGroups, texts: &BTreeSet<ShapeId>, of: &Recorder, position: usize) -> std::result::Result<Contents, TestCaseError> {
    let Seen { call, bounds, layers, shapes, labels, repeat, .. } = &of.groups[position];
    let rest: BTreeSet<Placed> = record(groups, &everything(), Some((*call, Step::Past)))?.shapes.into_iter().collect();
    let inside: Vec<&Placed> = of.shapes.iter().filter(|shape| !rest.contains(*shape)).collect();
    prop_assert_eq!(inside.len() as u64, *shapes);
    prop_assert_eq!(around(inside.iter().copied()), Some(*bounds));
    prop_assert_eq!(&inside.iter().map(|shape| shape.2).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>(), layers);
    prop_assert_eq!(inside.iter().any(|shape| texts.contains(&shape.1)), *labels);
    if let Some(Repeat { element, pitch }) = repeat {
        // The elements are told apart by the step where the paths of the group differ.
        let depth = (0..).find(|&depth| inside.iter().any(|shape| shape.0[depth] != inside[0].0[depth]));
        let depth = depth.ok_or_else(|| TestCaseError::fail("a repeat of one element"))?;
        let mut elements: BTreeMap<(u32, u32), Vec<&Placed>> = BTreeMap::new();
        for shape in &inside {
            elements.entry((shape.0[depth].column, shape.0[depth].row)).or_default().push(shape);
        }
        let mut corners = [BTreeSet::new(), BTreeSet::new()];
        for shapes in elements.values() {
            let Some(bounds) = around(shapes.iter().copied()) else { continue };
            for axis in 0..2 {
                prop_assert_eq!(bounds.max[axis].abs_diff(bounds.min[axis]), element[axis]);
                corners[axis].insert(bounds.min[axis]);
            }
        }
        for axis in 0..2 {
            let steps: BTreeSet<u128> = corners[axis].iter().zip(corners[axis].iter().skip(1)).map(|(a, b)| b.abs_diff(*a)).collect();
            prop_assert!(steps.iter().all(|step| *step == pitch[axis]), "steps {:?} and pitch {:?}", steps, pitch);
            prop_assert_eq!(steps.is_empty(), pitch[axis] == 0);
        }
    }
    let mut same: Vec<_> = inside.iter().map(|shape| (shape.1, shape.3)).collect();
    same.sort();
    Ok(same)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(96))]

    #[test]
    fn a_full_walk_finds_every_placed_shape_once(
        (leaves, branches) in designs(), (x, y, width, height) in (-150i128..150, -150i128..150, 0i128..150, 0i128..150),
    ) {
        let (database, view) = design(&leaves, &branches)?;
        let groups = LayoutGroups::build(&database, view, cover)?;
        for area in [everything(), WideBox { min: [x, y], max: [x + width, y + height] }] {
            prop_assert_eq!(record(&groups, &area, None)?.shapes, flattened(&database, view, &area)?);
        }
        let all = flattened(&database, view, &everything())?;
        prop_assert_eq!(groups.shapes(), all.len() as u64);
        prop_assert_eq!(groups.bounds(), around(all.iter()));
        prop_assert_eq!(groups.left_out(), &LeftOut::default());
    }

    #[test]
    fn a_group_says_what_is_in_it((leaves, branches) in designs()) {
        let (database, view) = design(&leaves, &branches)?;
        let groups = LayoutGroups::build(&database, view, cover)?;
        let full = record(&groups, &everything(), None)?;
        let flat = database.flatten(view)?;
        let texts = flat.iter().filter(|flat| matches!(flat.shape.geometry, Geometry::Label { .. })).map(|flat| flat.shape.id).collect();
        let mut places: BTreeMap<Place, Contents> = BTreeMap::new();
        for position in 0..full.groups.len().min(200) {
            let inside = expect_group(&groups, &texts, &full, position)?;
            if let Some(place) = full.groups[position].place {
                let known = places.entry(place).or_insert_with(|| inside.clone());
                prop_assert_eq!(&*known, &inside, "two groups with one place");
            }
        }
    }

    #[test]
    fn a_stopped_walk_reports_where_the_rest_is(
        (leaves, branches) in designs(), (x, y, width, height) in (-150i128..150, -150i128..150, 0i128..150, 0i128..150),
    ) {
        let (database, view) = design(&leaves, &branches)?;
        let groups = LayoutGroups::build(&database, view, cover)?;
        let area = WideBox { min: [x, y], max: [x + width, y + height] };
        let full = record(&groups, &area, None)?;
        prop_assert!(full.unvisited.is_empty());
        for at in 0..full.calls.min(150) {
            let part = record(&groups, &area, Some((at, Step::Stop)))?;
            prop_assert_eq!(part.calls, at + 1);
            expect_the_rest_reported(&full, &part)?;
        }
        // Too many waiting parts end a walk in the same way.
        for max_waiting in 0..4 {
            let mut part = Recorder { layers: groups.layers().to_vec(), ..Recorder::default() };
            groups.walk_within(&area, &mut part, max_waiting)?;
            expect_the_rest_reported(&full, &part)?;
        }
    }
}

fn expect_the_rest_reported(full: &Recorder, part: &Recorder) -> TestCaseResult {
    let visited: BTreeSet<&Placed> = part.shapes.iter().collect();
    prop_assert_eq!(visited.len(), part.shapes.len());
    for shape in full.shapes.iter().filter(|shape| !visited.contains(shape)) {
        let reported = part.unvisited.iter().any(|(bounds, layers)| within(bounds, &shape.3) && layers.contains(&shape.2));
        prop_assert!(reported, "{:?} is neither visited nor reported", shape);
    }
    Ok(())
}

fn library() -> Result<(Database, LibraryId)> {
    let mut database = Database::new()?;
    let library = database.create_library("lib")?;
    Ok((database, library))
}

fn layout(database: &mut Database, library: LibraryId, name: &str) -> Result<(CellId, ViewId)> {
    let cell = database.create_cell(library, name)?;
    Ok((cell, database.add_view(cell, ViewKind::Layout)?))
}

#[test]
fn labels_mark_the_groups_they_are_in() -> Result<()> {
    let (mut database, library) = library()?;
    let (leaf, leaf_view) = layout(&mut database, library, "leaf")?;
    let (_, top) = layout(&mut database, library, "top")?;
    for x in 0..9 {
        database.insert_shape(top, LayerId(1), rect(x * 10, 0, 5, 5))?;
    }
    database.insert_shape(leaf_view, LayerId(1), Geometry::Label { at: p(0, 0), text: "a".into() })?;
    database.insert_shape(leaf_view, LayerId(2), rect(0, 0, 5, 5))?;
    let array = ArraySpec { columns: 3, rows: 1, column_pitch: p(10, 0), row_pitch: p(0, 0) };
    database.place_array_instance(top, leaf, "x", Transform { offset: p(0, 50), ..Transform::default() }, array)?;
    let groups = LayoutGroups::build(&database, top, cover)?;
    for Seen { bounds, labels, .. } in record(&groups, &everything(), None)?.groups {
        assert_eq!(labels, bounds.max[1] > 5, "{bounds:?}");
    }
    Ok(())
}

#[test]
fn what_cannot_be_indexed_is_named_and_the_rest_is_kept() -> Result<()> {
    let (mut database, library) = library()?;
    let (pad, _) = {
        let cell = database.create_cell(library, "PAD")?;
        (cell, ())
    };
    let (mid, mid_view) = layout(&mut database, library, "mid")?;
    let (empty, _) = layout(&mut database, library, "empty")?;
    let (_, top) = layout(&mut database, library, "top")?;
    let array = ArraySpec { columns: 3, rows: 2, column_pitch: p(10, 0), row_pitch: p(0, 10) };
    database.place_array_instance(mid_view, pad, "p", Transform::default(), array)?;
    let round = |end| Geometry::Path(Path { points: vec![p(0, 0), p(10, 0)], width: 4, end });
    database.insert_shape(mid_view, LayerId(3), round(PathEnd::Round))?;
    database.place_instance(top, pad, "p", Transform::default())?;
    database.place_instance(top, mid, "m", Transform::default())?;
    database.place_instance(top, empty, "e", Transform::default())?;
    let first = database.insert_shape(top, LayerId(2), round(PathEnd::Round))?;
    database.insert_shape(top, LayerId(1), round(PathEnd::Flush))?;

    let groups = LayoutGroups::build(&database, top, cover)?;
    assert_eq!(groups.layers(), [LayerId(1)], "layers of shapes that are left out are not listed");
    assert_eq!(groups.shapes(), 1);
    let left_out = groups.left_out();
    assert_eq!((left_out.shapes, &left_out.cells_without_layout), (2, &vec![(pad, 7)]));
    let named = left_out.first.as_ref().map(|(view, shape, reason)| (*view, *shape, reason.contains("round ends")));
    assert_eq!(named, Some((top, first, true)));
    assert!(super::super::HierarchySpatialIndex::build(&database, top).is_err(), "the other index refuses the layout");
    Ok(())
}

#[test]
fn a_view_that_is_not_a_layout_is_refused() -> Result<()> {
    let (mut database, library) = library()?;
    let cell = database.create_cell(library, "c")?;
    let schematic = database.add_view(cell, ViewKind::Schematic)?;
    assert!(matches!(LayoutGroups::build(&database, schematic, cover), Err(Refusal::Invalid { .. })));
    Ok(())
}

#[test]
fn layer_sets_have_a_limit() -> Result<()> {
    let (mut database, library) = library()?;
    let (_, top) = layout(&mut database, library, "top")?;
    for layer in 0..130 {
        database.insert_shape(top, LayerId(layer), rect(0, 0, 1, 1))?;
    }
    // 17 + 3 + 1 nodes and the cell itself, with three words each.
    let bytes = 22 * 3 * 8;
    assert!(LayoutGroups::build_within(&database, top, cover, bytes).is_ok());
    assert!(matches!(LayoutGroups::build_within(&database, top, cover, bytes - 1), Err(Refusal::Unsupported { .. })));
    Ok(())
}

#[test]
fn a_set_lists_its_positions() {
    let words = [1 | 1 << 63, 0, 0b110];
    let set = LayerSet::from_words(&words);
    assert_eq!(set.positions().collect::<Vec<_>>(), [0, 63, 129, 130]);
    assert_eq!([0, 1, 63, 130, 131, 500].map(|position| set.contains(position)), [true, false, true, true, false, false]);
    assert!(set.intersects(LayerSet::from_words(&[0, 0, 0b100])));
    assert!(!set.intersects(LayerSet::from_words(&[2, u64::MAX, 1])));
    let shared = |other: &[u64]| set.shared(LayerSet::from_words(other)).collect::<Vec<_>>();
    assert_eq!((shared(&[u64::MAX; 4]), shared(&[1 << 63, 9, 0b011]), shared(&[1])), (vec![0, 63, 129, 130], vec![63, 129], vec![0]));
}

#[test]
fn huge_arrays_and_deep_hierarchies_are_offered_in_few_groups() -> Result<()> {
    // Goes into a group unless it is small, and remembers places.
    struct Sparing {
        steps: u64,
        small: u128,
        places: BTreeSet<Place>,
    }
    impl Walker for Sparing {
        fn group(&mut self, group: &Group<'_>) -> Result<Step> {
            self.steps += 1;
            assert!(self.steps < 100_000, "the walk does not end");
            let small = (0..2).all(|axis| group.bounds.max[axis].abs_diff(group.bounds.min[axis]) <= self.small);
            let seen = group.place.is_some_and(|place| !self.places.insert(place));
            Ok(if small || seen { Step::Past } else { Step::Into })
        }
        fn shape(&mut self, _: &GroupedShape<'_>) -> Result<Step> {
            self.steps += 1;
            Ok(Step::Into)
        }
        fn unvisited(&mut self, _: &WideBox, _: LayerSet<'_>) -> Result<()> {
            Err(Refusal::invalid("test", "the walk ended early"))
        }
    }
    let steps = |database: &Database, view| -> Result<u64> {
        let mut walker = Sparing { steps: 0, small: 0, places: BTreeSet::new() };
        LayoutGroups::build(database, view, cover)?.walk(&everything(), &mut walker)?;
        Ok(walker.steps)
    };
    let (mut database, lib) = library()?;
    let (leaf, leaf_view) = layout(&mut database, lib, "leaf")?;
    database.insert_shape(leaf_view, LayerId(1), rect(0, 0, 50, 50))?;
    database.insert_shape(leaf_view, LayerId(1), rect(900, 900, 50, 50))?;
    let (_, top) = layout(&mut database, lib, "top")?;
    let array = ArraySpec { columns: 1_000_000, rows: 1_000_000, column_pitch: p(0, 0), row_pitch: p(0, 0) };
    database.place_array_instance(top, leaf, "x", Transform::default(), array)?;
    assert_eq!(LayoutGroups::build(&database, top, cover)?.shapes(), 2_000_000_000_000);
    assert!(steps(&database, top)? < 1_000);

    let (mut database, lib) = library()?;
    let (mut below, view) = layout(&mut database, lib, "c0")?;
    database.insert_shape(view, LayerId(1), rect(0, 0, 5, 5))?;
    let mut top = view;
    for level in 1..=1_000 {
        let (cell, view) = layout(&mut database, lib, &format!("c{level}"))?;
        database.place_instance(view, below, "a", Transform::default())?;
        database.place_instance(view, below, "b", Transform::default())?;
        (below, top) = (cell, view);
    }
    assert_eq!(LayoutGroups::build(&database, top, cover)?.shapes(), u64::MAX);
    assert!(steps(&database, top)? < 5_000);
    Ok(())
}

#[test]
fn an_array_can_leave_the_coordinate_range() -> Result<()> {
    let (mut database, library) = library()?;
    let (leaf, leaf_view) = layout(&mut database, library, "leaf")?;
    let shape = database.insert_shape(leaf_view, LayerId(1), rect(0, 0, 10, 10))?;
    let (_, top) = layout(&mut database, library, "top")?;
    let array = ArraySpec { columns: 5, rows: 1, column_pitch: p(i64::MAX / 2, 0), row_pitch: p(0, 0) };
    database.place_array_instance(top, leaf, "x", Transform::default(), array)?;
    let groups = LayoutGroups::build(&database, top, cover)?;
    let far = 4 * i128::from(i64::MAX / 2);
    assert_eq!(groups.bounds(), Some(WideBox { min: [0, 0], max: [far + 10, 10] }));
    let last = record(&groups, &WideBox { min: [far, 0], max: [far + 1, 1] }, None)?;
    assert_eq!(last.shapes.iter().map(|shape| (shape.0[0].column, shape.1, shape.3[0])).collect::<Vec<_>>(), [(4, shape, [far, 0])]);
    Ok(())
}

#[test]
fn a_placement_follows_a_path_through_arrays() -> Result<()> {
    let (mut database, library) = library()?;
    let (leaf, leaf_view) = layout(&mut database, library, "leaf")?;
    database.insert_shape(leaf_view, LayerId(1), Geometry::Polygon(Polygon { points: vec![p(1, 2), p(9, 3), p(4, 8)] }))?;
    let (mid, mid_view) = layout(&mut database, library, "mid")?;
    let turned = Transform { mirror_x: true, rotation: Rotation::R90, offset: p(100, 7) };
    let array = ArraySpec { columns: 3, rows: 2, column_pitch: p(20, 1), row_pitch: p(-3, 30) };
    database.place_array_instance(mid_view, leaf, "x", turned, array)?;
    let (_, top) = layout(&mut database, library, "top")?;
    database.place_instance(top, mid, "m", Transform { rotation: Rotation::R270, offset: p(-5, 11), ..Transform::default() })?;
    for flat in database.flatten(top)? {
        let Geometry::Polygon(polygon) = &flat.shape.geometry else { continue };
        let placement = Placement::along(&database, top, &flat.path)?;
        let own = [p(1, 2), p(9, 3), p(4, 8)];
        let mut placed = own.iter().map(|&point| placement.place(point)).collect::<Result<Vec<_>>>()?;
        placed.sort();
        let mut expected: Vec<[i128; 2]> = polygon.points.iter().map(|point| [point.x.into(), point.y.into()]).collect();
        expected.sort();
        assert_eq!(placed, expected);
        assert_eq!(placement.local(placement.place(own[1])?)?, [9, 3]);
    }
    let missing = PathStep { instance: siliconcraft_database::InstanceId(999), column: 0, row: 0 };
    assert!(Placement::along(&database, top, &[missing]).is_err());
    let path = database.flatten(top)?.remove(0).path;
    assert!(Placement::along(&database, top, &[path[0], PathStep { column: 3, ..path[1] }]).is_err());
    Ok(())
}
