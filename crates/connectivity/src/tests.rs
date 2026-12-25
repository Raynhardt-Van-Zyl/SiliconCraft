use siliconcraft_database::{ArraySpec, CellId, Geometry, InstanceId, LibraryId, Revision};
use siliconcraft_geometry::{Coord, Path, PathEnd, Polygon, Rect, Rotation, Transform};
use siliconcraft_pdk::{GdsLayer, LayerDef, LayerPurpose, PdkLock, Qualification, ViaDef};

use super::*;

mod linked;
mod members;
mod model;
mod moved;
mod names;
mod pins;
mod separate;

/// Poly and diffusion share the contact cut to the first metal. The second metal has its own cut.
const POLY: LayerId = LayerId(1);
const DIFFUSION: LayerId = LayerId(2);
const CONTACT: LayerId = LayerId(3);
const METAL1: LayerId = LayerId(4);
const VIA1: LayerId = LayerId(5);
const METAL2: LayerId = LayerId(6);
const TEXT: LayerId = LayerId(7);
/// The pin and the label layer that belong to the first metal.
const METAL1_PIN: LayerId = LayerId(8);
const METAL1_TEXT: LayerId = LayerId(9);

fn p(x: Coord, y: Coord) -> Point {
    Point { x, y }
}

fn rect(x0: Coord, y0: Coord, x1: Coord, y1: Coord) -> Rect {
    Rect { min: p(x0, y0), max: p(x1, y1) }
}

fn at(x: Coord, y: Coord) -> Transform {
    Transform { offset: p(x, y), ..Transform::default() }
}

fn technology() -> Technology {
    let layer = |(id, conducting): (LayerId, bool)| LayerDef {
        id,
        name: format!("layer{}", id.0),
        gds: GdsLayer { layer: id.0 as u16, datatype: 0 },
        purpose: LayerPurpose::Drawing,
        conducting,
        conductor: None,
    };
    let mark = |(id, purpose): (LayerId, LayerPurpose)| LayerDef { purpose, conductor: Some(METAL1), ..layer((id, false)) };
    let via = |(bottom, cut, top): (LayerId, LayerId, LayerId)| ViaDef {
        name: format!("via{}-{}", bottom.0, top.0),
        bottom,
        cut,
        top,
        cut_size: 1,
        cut_spacing: 1,
    };
    let layers = [(POLY, true), (DIFFUSION, true), (CONTACT, false), (METAL1, true), (VIA1, false), (METAL2, true), (TEXT, false)];
    Technology {
        name: "synthetic".into(),
        process: "Synthetic process".into(),
        lock: PdkLock { name: "synthetic".into(), version: "1".into(), sha256: "0".repeat(64) },
        qualification: Qualification::Experimental,
        grid: 1,
        layers: layers.map(layer).into_iter().chain([(METAL1_PIN, LayerPurpose::Pin), (METAL1_TEXT, LayerPurpose::Label)].map(mark)).collect(),
        vias: [(POLY, CONTACT, METAL1), (DIFFUSION, CONTACT, METAL1), (METAL1, VIA1, METAL2)].map(via).into(),
        rules: Vec::new(),
        devices: Vec::new(),
        corners: Vec::new(),
        parasitics: None,
    }
}

/// A database with one library, building layouts and extracting them.
struct Design {
    database: Database,
    library: LibraryId,
    technology: Technology,
}

impl Design {
    fn new() -> Result<Self> {
        let mut database = Database::new()?;
        let library = database.create_library("lib")?;
        Ok(Self { database, library, technology: technology() })
    }

    fn cell(&mut self, name: &str) -> Result<(CellId, ViewId)> {
        let cell = self.database.create_cell(self.library, name)?;
        Ok((cell, self.database.add_view(cell, ViewKind::Layout)?))
    }

    fn add(&mut self, view: ViewId, layer: LayerId, rect: Rect) -> Result<ShapeId> {
        self.database.insert_shape(view, layer, Geometry::Rect(rect))
    }

    fn label(&mut self, view: ViewId, layer: LayerId, at: Point, text: &str) -> Result<ShapeId> {
        self.database.insert_shape(view, layer, Geometry::Label { at, text: text.into() })
    }

    fn extract(&self, view: ViewId) -> Result<Connectivity> {
        extract(&self.database, view, &self.technology)
    }
}

/// One layout with these rectangles, and their shape IDs.
fn flat<const N: usize>(shapes: [(LayerId, Rect); N]) -> Result<(Design, ViewId, [ShapeId; N])> {
    let mut design = Design::new()?;
    let (_, view) = design.cell("top")?;
    let mut ids = [ShapeId(0); N];
    for (id, (layer, rect)) in ids.iter_mut().zip(shapes) {
        *id = design.add(view, layer, rect)?;
    }
    Ok((design, view, ids))
}

/// A shape or label of the extracted view itself.
fn own(shape: ShapeId, layer: LayerId) -> PlacedShape {
    PlacedShape { path: vec![], shape, layer }
}

fn ids(shapes: &[PlacedShape]) -> Vec<ShapeId> {
    shapes.iter().map(|shape| shape.shape).collect()
}

/// The shapes of each net, without their paths.
fn nets(connectivity: &Connectivity) -> Vec<Vec<ShapeId>> {
    connectivity.nets().iter().map(|net| ids(&net.shapes)).collect()
}

fn refused(result: Result<Connectivity>, expected: &[&str]) {
    let text = match &result {
        Err(refusal @ (Refusal::Invalid { .. } | Refusal::Unsupported { .. })) => refusal.to_string(),
        // A result that should have been refused for its size is too large to print.
        other => panic!("expected a refusal naming {expected:?}, got {:?}", other.as_ref().map(|found| found.nets().len())),
    };
    assert!(text.starts_with("connectivity::extract") && expected.iter().all(|&part| text.contains(part)), "{expected:?} is not all in {text:?}");
}

#[test]
fn shapes_on_a_layer_connect_by_area_or_edge_and_not_at_a_point() -> Result<()> {
    let base = (METAL1, rect(0, 0, 10, 10));
    for (other, connected) in [
        (rect(5, 5, 20, 20), true),
        (rect(2, 2, 3, 3), true),
        (rect(10, 0, 20, 10), true),
        (rect(10, 9, 20, 30), true),
        (rect(-5, 10, 1, 12), true),
        (rect(10, 10, 20, 20), false),
        (rect(-5, 10, 0, 12), false),
        (rect(11, 0, 20, 10), false),
    ] {
        let (design, view, [a, b]) = flat([base, (METAL1, other)])?;
        let expected = if connected { vec![vec![a, b]] } else { vec![vec![a], vec![b]] };
        assert_eq!(nets(&design.extract(view)?), expected, "{other:?}");
        let (design, view, _) = flat([base, (METAL2, other)])?;
        assert_eq!(design.extract(view)?.nets().len(), 2, "different layers need a cut");
    }
    Ok(())
}

#[test]
fn polygons_and_paths_connect_through_their_exact_outlines() -> Result<()> {
    let (mut design, view, [inside, touching]) = flat([(METAL1, rect(4, 4, 6, 6)), (METAL1, rect(8, 8, 9, 9))])?;
    // A U around the first square, whose bounding box covers both.
    let points = [(0, 0), (10, 0), (10, 10), (8, 10), (8, 2), (2, 2), (2, 10), (0, 10)].map(|(x, y)| p(x, y)).to_vec();
    let around = design.database.insert_shape(view, METAL1, Geometry::Polygon(Polygon { points }))?;
    let wire = Path { points: vec![p(5, 5), p(5, 20)], width: 2, end: PathEnd::Flush };
    let wire = design.database.insert_shape(view, METAL1, Geometry::Path(wire))?;
    assert_eq!(nets(&design.extract(view)?), [vec![inside, wire], vec![touching, around]]);
    Ok(())
}

#[test]
fn a_cut_joins_its_layers_where_it_covers_area_of_both() -> Result<()> {
    let (bottom, top) = ((METAL1, rect(0, 0, 10, 10)), (METAL2, rect(20, 0, 30, 10)));
    // One bar reaches both conductors, which do not overlap each other.
    let (design, view, shapes) = flat([bottom, top, (VIA1, rect(9, 0, 21, 10))])?;
    let joined = design.extract(view)?;
    assert_eq!(nets(&joined), [shapes]);
    assert!(joined.dangling_cuts().is_empty());

    // Touching the top along an edge is not enough.
    let (design, view, [a, b, cut]) = flat([bottom, top, (VIA1, rect(9, 0, 20, 10))])?;
    let apart = design.extract(view)?;
    assert_eq!(nets(&apart), [[a], [b]]);
    let dangling = |shape, lands_on| DanglingCut { cut: PlacedShape { path: vec![], shape, layer: VIA1 }, lands_on, joins: vec![] };
    assert_eq!(apart.dangling_cuts(), [dangling(cut, vec![METAL1])]);

    // Two abutting cuts stay two cuts, and one that covers nothing is reported as well.
    let (design, view, [a, b, left, right, stray]) =
        flat([bottom, top, (VIA1, rect(9, 0, 15, 10)), (VIA1, rect(15, 0, 21, 10)), (VIA1, rect(50, 50, 51, 51))])?;
    let split = design.extract(view)?;
    assert_eq!(nets(&split), [[a], [b]]);
    assert_eq!(split.dangling_cuts(), [dangling(left, vec![METAL1]), dangling(right, vec![METAL2]), dangling(stray, vec![])]);
    Ok(())
}

#[test]
fn a_cut_covering_one_layer_does_not_join_two_conductors_on_it() -> Result<()> {
    let wires = [(METAL1, rect(0, 0, 10, 10)), (METAL1, rect(20, 0, 30, 10)), (VIA1, rect(5, 0, 25, 10))];
    let (mut design, view, [a, b, cut]) = flat(wires)?;
    let apart = design.extract(view)?;
    assert_eq!(nets(&apart), [[a], [b]]);
    assert_eq!(apart.dangling_cuts()[0].lands_on, [METAL1]);
    // Metal above completes the via, and then everything under the cut joins.
    let above = design.add(view, METAL2, rect(14, 0, 16, 10))?;
    assert_eq!(nets(&design.extract(view)?), [[a, b, cut, above]]);
    Ok(())
}

#[test]
fn vias_that_share_a_cut_layer_are_told_apart_by_what_the_cut_covers() -> Result<()> {
    let (poly, diffusion) = ((POLY, rect(0, 0, 10, 10)), (DIFFUSION, rect(20, 0, 30, 10)));
    let metal = (METAL1, rect(0, 0, 30, 10));
    let on_poly = (CONTACT, rect(4, 4, 6, 6));
    let (design, view, [a, b, m, cut]) = flat([poly, diffusion, metal, on_poly])?;
    let one = design.extract(view)?;
    assert_eq!(nets(&one), [vec![a, m, cut], vec![b]]);
    assert!(one.dangling_cuts().is_empty(), "the unused diffusion via is not a problem");

    // A butted contact covers poly, diffusion and metal, and completes both vias.
    let butted = (CONTACT, rect(8, 4, 22, 6));
    let (design, view, all) = flat([poly, diffusion, metal, butted])?;
    assert_eq!(nets(&design.extract(view)?), [all]);

    // Without metal it covers two layers that no via definition joins.
    let (design, view, [a, b, _]) = flat([poly, diffusion, butted])?;
    let bare = design.extract(view)?;
    assert_eq!(nets(&bare), [[a], [b]]);
    assert_eq!(bare.dangling_cuts()[0].lands_on, [POLY, DIFFUSION]);
    Ok(())
}

#[test]
fn a_cut_that_completes_one_via_reports_a_conductor_it_leaves_apart() -> Result<()> {
    let contact = (CONTACT, rect(8, 4, 22, 6));
    let (mut design, view, [poly, metal, diffusion, cut]) =
        flat([(POLY, rect(0, 0, 10, 10)), (METAL1, rect(0, 0, 10, 10)), (DIFFUSION, rect(20, 0, 30, 10)), contact])?;
    // Diffusion now needs the second metal above it, where poly needs the first.
    design.technology.vias[1].top = METAL2;
    let apart = design.extract(view)?;
    assert_eq!(nets(&apart), [vec![poly, metal, cut], vec![diffusion]]);
    let cut_shape = PlacedShape { path: vec![], shape: cut, layer: CONTACT };
    assert_eq!(apart.dangling_cuts(), [DanglingCut { cut: cut_shape, lands_on: vec![POLY, DIFFUSION, METAL1], joins: vec![POLY, METAL1] }]);

    let above = design.add(view, METAL2, rect(20, 0, 30, 10))?;
    let joined = design.extract(view)?;
    assert_eq!(nets(&joined), [[poly, metal, diffusion, cut, above]], "the cut is one piece of metal, whichever vias it completes");
    assert!(joined.dangling_cuts().is_empty());
    Ok(())
}

#[test]
fn a_cut_layer_may_conduct_and_be_the_bottom_of_another_via() -> Result<()> {
    let mut design = Design::new()?;
    design.technology.layers[4].conducting = true;
    // The first via's cut layer is itself the bottom layer of a via up to diffusion.
    design.technology.vias.push(ViaDef { name: "up".into(), bottom: VIA1, cut: CONTACT, top: DIFFUSION, cut_size: 1, cut_spacing: 1 });
    let (_, view) = design.cell("top")?;
    let bottom = design.add(view, METAL1, rect(0, 0, 10, 10))?;
    let cut = design.add(view, VIA1, rect(5, 0, 15, 10))?;
    let abutting = design.add(view, VIA1, rect(15, 0, 20, 10))?;
    let dangling = design.extract(view)?;
    assert_eq!(nets(&dangling), [vec![bottom], vec![cut, abutting]], "the cuts conduct, and complete no via");
    assert_eq!(dangling.dangling_cuts().len(), 2);
    assert_eq!(dangling.net_at(VIA1, p(18, 5))?, Some(1));

    let top = design.add(view, METAL2, rect(12, 0, 14, 10))?;
    let upper_cut = design.add(view, CONTACT, rect(17, 2, 18, 3))?;
    let diffusion = design.add(view, DIFFUSION, rect(17, 0, 40, 10))?;
    let joined = design.extract(view)?;
    assert_eq!(nets(&joined), [[bottom, cut, abutting, top, upper_cut, diffusion]]);
    assert_eq!(ids(&joined.dangling_cuts().iter().map(|cut| cut.cut.clone()).collect::<Vec<_>>()), [abutting]);
    Ok(())
}

#[test]
fn placed_shapes_are_named_by_their_path_and_connect_in_top_coordinates() -> Result<()> {
    let mut design = Design::new()?;
    let (leaf, leaf_view) = design.cell("leaf")?;
    let bar = design.add(leaf_view, METAL1, rect(0, 0, 10, 2))?;
    let (middle, middle_view) = design.cell("middle")?;
    let array = ArraySpec { columns: 2, rows: 3, column_pitch: p(10, 0), row_pitch: p(0, 5) };
    let bars = design.database.place_array_instance(middle_view, leaf, "bars", Transform::default(), array)?;
    let (_, view) = design.cell("top")?;
    // A quarter turn puts the bars upright, with their columns end to end. They cover x from 98
    // to 100, from 93 to 95 and from 88 to 90.
    let turned = Transform { rotation: Rotation::R90, ..at(100, 0) };
    let turned = design.database.place_instance(view, middle, "turned", turned)?;
    // The strap lies along the top ends of all three.
    let strap = design.add(view, METAL1, rect(85, 20, 100, 22))?;
    let extracted = design.extract(view)?;

    let placed = |column, row| PlacedShape {
        path: vec![PathStep { instance: turned, column: 0, row: 0 }, PathStep { instance: bars, column, row }],
        shape: bar,
        layer: METAL1,
    };
    let strap = PlacedShape { path: vec![], shape: strap, layer: METAL1 };
    let [net] = extracted.nets() else { panic!("{:?}", extracted.nets()) };
    assert_eq!(net.shapes, [strap, placed(0, 0), placed(0, 1), placed(0, 2), placed(1, 0), placed(1, 1), placed(1, 2)]);
    assert_eq!(extracted.net_at(METAL1, p(99, 10))?, Some(0));
    assert_eq!(extracted.net_at(METAL1, p(97, 10))?, None);
    assert_eq!(extracted.view(), view);
    Ok(())
}

#[test]
fn labels_name_the_conductor_under_their_anchor_on_their_own_layer() -> Result<()> {
    let wires = [(METAL1, rect(0, 0, 10, 10)), (METAL2, rect(0, 0, 10, 10)), (METAL1, rect(10, 10, 20, 20)), (VIA1, rect(30, 0, 40, 10))];
    let (mut design, view, _) = flat(wires)?;
    let inside = design.label(view, METAL1, p(5, 5), "in")?;
    let edge = design.label(view, METAL1, p(10, 3), "edge")?;
    let corner = design.label(view, METAL2, p(10, 10), "corner")?;
    let between = design.label(view, METAL1, p(10, 10), "either")?;
    let nowhere = design.label(view, METAL1, p(11, 5), "nowhere")?;
    let text = design.label(view, TEXT, p(5, 5), "text")?;
    let on_cut = design.label(view, VIA1, p(35, 5), "cut")?;
    let extracted = design.extract(view)?;

    let labels: Vec<Vec<_>> = extracted.nets().iter().map(|net| net.labels.iter().map(|label| label.placed.shape).collect()).collect();
    assert_eq!(labels, [vec![inside, edge], vec![corner], vec![]]);
    assert_eq!(extracted.nets()[0].names, ["edge", "in"]);
    assert_eq!(extracted.nets()[1].names, ["corner"]);
    let reasons: Vec<_> = extracted.unattached_labels().iter().map(|label| (label.label.placed.shape, label.reason)).collect();
    assert_eq!(
        reasons,
        [
            (between, UnattachedReason::BetweenNets([0, 2])),
            (nowhere, UnattachedReason::NoConductor),
            (text, UnattachedReason::LayerNotConducting),
            (on_cut, UnattachedReason::LayerNotConducting),
        ]
    );
    Ok(())
}

#[test]
fn labels_inside_placed_cells_are_listed_and_do_not_name_nets() -> Result<()> {
    let mut design = Design::new()?;
    let (leaf, leaf_view) = design.cell("leaf")?;
    design.add(leaf_view, METAL1, rect(0, 0, 4, 4))?;
    design.label(leaf_view, METAL1, p(1, 1), "OUT")?;
    design.label(leaf_view, METAL1, p(9, 9), "IN")?;
    let (_, view) = design.cell("top")?;
    let first = design.database.place_instance(view, leaf, "first", Transform::default())?;
    let second = design.database.place_instance(view, leaf, "second", at(20, 0))?;
    design.add(view, METAL1, rect(8, 8, 10, 10))?;
    design.label(view, METAL1, p(2, 2), "a")?;
    let extracted = design.extract(view)?;

    assert!(extracted.opens()?.is_empty(), "each placement has its own OUT");
    assert!(extracted.shorts()?.is_empty(), "OUT is not another name for a");
    let texts = |net: &ExtractedNet| -> Vec<_> {
        net.labels
            .iter()
            .map(|label| (label.text.to_string(), label.at, label.placed.path.iter().map(|step| step.instance).collect::<Vec<_>>()))
            .collect()
    };
    let [strap, left, right] = extracted.nets() else { panic!("{:?}", extracted.nets()) };
    // The label finds metal drawn in the top view, outside its own cell.
    assert_eq!(texts(strap), [("IN".to_string(), p(9, 9), vec![first])]);
    assert_eq!(texts(left), [("a".to_string(), p(2, 2), vec![]), ("OUT".to_string(), p(1, 1), vec![first])]);
    assert_eq!(texts(right), [("OUT".to_string(), p(21, 1), vec![second])]);
    assert_eq!([&strap.names, &left.names, &right.names], [&vec![], &vec!["a".to_string()], &vec![]]);
    let [lost] = extracted.unattached_labels() else { panic!("{:?}", extracted.unattached_labels()) };
    assert_eq!((lost.label.at, lost.reason), (p(29, 9), UnattachedReason::NoConductor));

    // Extracted on its own, the same cell's labels name its nets.
    let own = design.extract(leaf_view)?;
    assert_eq!(own.nets()[0].names, ["OUT"]);
    Ok(())
}

#[test]
fn a_short_reports_the_fewest_shapes_between_two_names() -> Result<()> {
    let shapes = [
        (METAL1, rect(0, 0, 10, 2)),  // left end, under VDD
        (METAL1, rect(10, 0, 20, 2)), // the long way round, on one layer
        (METAL1, rect(20, 0, 30, 2)),
        (METAL1, rect(30, 0, 40, 2)),
        (METAL1, rect(40, 0, 50, 2)), // right end, under VSS
        (METAL2, rect(0, 0, 50, 2)),  // the short way, over two cuts
        (VIA1, rect(44, 0, 45, 1)),
        (VIA1, rect(1, 0, 2, 1)),
        (VIA1, rect(3, 0, 4, 1)), // as short, and later in the net
    ];
    let (mut design, view, s) = flat(shapes)?;
    design.label(view, METAL1, p(1, 1), "VDD")?;
    let same_length = design.extract(view)?;
    assert!(same_length.shorts()?.is_empty());
    design.label(view, METAL1, p(45, 1), "VSS")?;
    let [short] = &design.extract(view)?.shorts()?[..] else { panic!("expected one short") };
    assert_eq!((short.net, &short.names[..]), (0, &["VDD".to_string(), "VSS".to_string()][..]));
    assert_eq!(short.between, ["VDD", "VSS"]);
    // Five shapes either way. The straight run wins, because shape 3 comes before the cut.
    assert_eq!(ids(&short.path), [s[0], s[1], s[2], s[3], s[4]]);

    design.database.remove_shape(view, s[2])?;
    let [short] = &design.extract(view)?.shorts()?[..] else { panic!("expected one short") };
    assert_eq!(ids(&short.path), [s[0], s[7], s[5], s[6], s[4]]);

    // A third name on the way is nearer. All three stay listed.
    design.label(view, METAL2, p(20, 1), "clk")?;
    let [short] = &design.extract(view)?.shorts()?[..] else { panic!("expected one short") };
    assert_eq!(short.names, ["VDD", "VSS", "clk"]);
    assert_eq!(short.between, ["VDD", "clk"]);
    assert_eq!(ids(&short.path), [s[0], s[7], s[5]]);
    Ok(())
}

#[test]
fn a_short_can_be_one_shape_and_starts_at_the_best_shape_under_its_name() -> Result<()> {
    let (mut design, view, [a]) = flat([(METAL1, rect(0, 0, 10, 10))])?;
    design.label(view, METAL1, p(0, 0), "b")?;
    design.label(view, METAL1, p(10, 10), "a")?;
    let [short] = &design.extract(view)?.shorts()?[..] else { panic!("expected one short") };
    assert_eq!((ids(&short.path), &short.between), (vec![a], &["a".to_string(), "b".to_string()]));

    // The second label sits where two squares meet at a point. They connect only the long way, and
    // the chain may start at either.
    let squares = [(METAL1, rect(0, 0, 2, 2)), (METAL1, rect(2, 2, 4, 4)), (METAL1, rect(4, 0, 6, 4)), (METAL1, rect(0, -2, 6, 0))];
    let (mut design, view, s) = flat(squares)?;
    design.label(view, METAL1, p(0, 1), "a")?;
    design.label(view, METAL1, p(2, 2), "a")?;
    design.label(view, METAL1, p(5, 4), "b")?;
    let extracted = design.extract(view)?;
    let [short] = &extracted.shorts()?[..] else { panic!("expected one short") };
    assert_eq!(ids(&short.path), [s[1], s[2]]);
    assert!(extracted.unattached_labels().is_empty(), "both squares are on one net");
    Ok(())
}

#[test]
fn equally_short_chains_go_through_the_first_shape_of_the_net() -> Result<()> {
    let (mut design, view, [start, end]) = flat([(METAL1, rect(0, 0, 100, 1)), (METAL1, rect(0, 9, 100, 10))])?;
    // Bars between the two plates, authored from right to left with one out of order.
    let mut bars = Vec::new();
    for x in [31, 32, 30, 29, 28, 27, 26, 25, 24, 23, 22, 21, 20, 19, 18, 17] {
        bars.push(design.add(view, METAL1, rect(2 * x, 1, 2 * x + 1, 9))?);
    }
    for (at, name) in [(p(0, 0), "a"), (p(0, 10), "c"), (p(1, 10), "b")] {
        design.label(view, METAL1, at, name)?;
    }
    let [short] = &design.extract(view)?.shorts()?[..] else { panic!("expected one short") };
    assert_eq!(ids(&short.path), [start, bars[0], end]);
    assert_eq!(short.between, ["a", "b"], "two names on the last shape go in name order");
    Ok(())
}

#[test]
fn an_open_counts_the_islands_of_one_name() -> Result<()> {
    let islands = [(METAL1, rect(0, 0, 1, 1)), (METAL1, rect(5, 0, 6, 1)), (METAL2, rect(0, 0, 1, 1)), (METAL1, rect(1, 1, 5, 2))];
    let (mut design, view, _) = flat(islands)?;
    for (layer, x) in [(METAL1, 0), (METAL1, 1), (METAL1, 6), (METAL2, 0)] {
        design.label(view, layer, p(x, 0), "GND")?;
    }
    design.label(view, METAL1, p(3, 2), "ground")?;
    let opens = design.extract(view)?.opens()?;
    assert_eq!(opens, [Open { name: "GND".into(), nets: vec![0, 1, 2] }]);
    assert_eq!(opens[0].islands(), 3);
    Ok(())
}

#[test]
fn a_point_shared_by_two_nets_has_no_single_net() -> Result<()> {
    let (design, view, _) = flat([(METAL1, rect(0, 0, 2, 2)), (METAL1, rect(2, 2, 4, 4)), (METAL2, rect(2, 0, 4, 2))])?;
    let extracted = design.extract(view)?;
    assert_eq!(extracted.net_at(METAL1, p(2, 1))?, Some(0));
    assert_eq!(extracted.net_at(METAL1, p(2, 3))?, Some(1));
    assert_eq!(extracted.net_at(METAL2, p(2, 2))?, Some(2));
    assert_eq!(extracted.net_at(METAL1, p(3, 1))?, None);
    assert_eq!((extracted.nets_at(METAL1, p(2, 2))?, extracted.nets_at(METAL1, p(2, 1))?), (vec![0, 1], vec![0]));
    let refusal = extracted.net_at(METAL1, p(2, 2));
    assert!(matches!(&refusal, Err(Refusal::Unsupported { reason, .. }) if reason.contains("nets 0 and 1 meet")), "{refusal:?}");
    for layer in [VIA1, TEXT, LayerId(99)] {
        assert!(matches!(extracted.net_at(layer, p(1, 1)), Err(Refusal::Invalid { .. })));
        assert!(matches!(extracted.nets_at(layer, p(1, 1)), Err(Refusal::Invalid { .. })));
    }
    Ok(())
}

#[test]
fn the_result_is_a_snapshot_with_its_revision_and_pdk() -> Result<()> {
    let (mut design, view, [a]) = flat([(METAL1, rect(0, 0, 2, 2))])?;
    let extracted = design.extract(view)?;
    assert_eq!(extracted, design.extract(view)?);
    let revision = design.database.revision()?;
    design.database.remove_shape(view, a)?;
    assert_eq!(extracted.net_at(METAL1, p(1, 1))?, Some(0));
    assert_eq!(extracted.provenance().revision, revision);
    assert_ne!(revision, Revision(0));
    assert_eq!(extracted.provenance().pdk, design.technology.lock);
    assert_eq!(extracted.provenance().tool_version, env!("CARGO_PKG_VERSION"));
    assert!(design.extract(view)?.nets().is_empty());
    Ok(())
}

#[test]
fn rectangles_without_area_are_reported_and_connect_nothing() -> Result<()> {
    let shapes =
        [(METAL1, rect(0, 0, 2, 2)), (METAL1, rect(2, 1, 4, 1)), (METAL1, rect(4, 0, 6, 2)), (VIA1, rect(1, 1, 1, 1)), (TEXT, rect(0, 0, 0, 9))];
    let (mut design, view, [a, wire, b, cut, _]) = flat(shapes)?;
    design.label(view, METAL1, p(3, 1), "wire")?;
    let extracted = design.extract(view)?;
    assert_eq!(nets(&extracted), [[a], [b]]);
    assert_eq!(ids(extracted.without_area()), [wire, cut]);
    assert!(extracted.dangling_cuts().is_empty());
    assert_eq!(extracted.unattached_labels()[0].reason, UnattachedReason::NoConductor);
    Ok(())
}

#[test]
fn unsupported_geometry_is_refused_by_name_where_it_could_conduct() -> Result<()> {
    let triangle = Geometry::Polygon(Polygon { points: vec![p(0, 0), p(5, 0), p(0, 5)] });
    let crossed = Geometry::Polygon(Polygon { points: vec![p(0, 0), p(4, 0), p(4, 4), p(2, 4), p(2, -2), p(0, -2)] });
    let path = |points, width| Geometry::Path(Path { points, width, end: PathEnd::Flush });
    let odd = path(vec![p(0, 0), p(9, 0)], 3);
    let outside = path(vec![p(0, Coord::MAX), p(9, Coord::MAX)], 2);
    for (geometry, reason) in [(triangle, "non-Manhattan"), (crossed, "simple"), (odd, "odd width"), (outside, "overflow")] {
        for layer in [METAL1, VIA1, TEXT, METAL1_PIN, METAL1_TEXT] {
            let mut design = Design::new()?;
            let (leaf, leaf_view) = design.cell("leaf")?;
            let shape = design.database.insert_shape(leaf_view, layer, geometry.clone())?;
            let (_, view) = design.cell("top")?;
            design.database.place_instance(view, leaf, "leaf", Transform::default())?;
            if layer == TEXT {
                assert!(design.extract(view)?.nets().is_empty());
            } else {
                refused(design.extract(view), &[&format!("shape {} in cell \"leaf\"", shape.0), reason]);
            }
        }
    }
    Ok(())
}

#[test]
fn inputs_that_could_hide_a_connection_are_refused() -> Result<()> {
    let (mut design, view, [shape]) = flat([(LayerId(99), rect(0, 0, 1, 1))])?;
    refused(design.extract(view), &[&format!("shape {} in cell \"top\"", shape.0), "does not declare layer 99"]);
    design.database.remove_shape(view, shape)?;
    let empty = design.database.create_cell(design.library, "empty")?;
    design.database.place_instance(view, empty, "empty", Transform::default())?;
    refused(design.extract(view), &["\"empty\" has no layout"]);

    let schematic = design.database.add_view(empty, ViewKind::Schematic)?;
    refused(design.extract(schematic), &["Schematic view, expected a layout"]);
    assert!(design.extract(ViewId(999)).is_err());

    let (mut design, view, _) = flat([(METAL1, rect(0, 0, 1, 1))])?;
    let good = design.technology.clone();
    design.technology.layers.push(good.layers[0].clone());
    refused(design.extract(view), &["layer 1 twice"]);
    for (bottom, cut, top) in
        [(METAL1, VIA1, METAL1), (METAL1, METAL2, METAL2), (TEXT, VIA1, METAL1), (METAL1, VIA1, LayerId(99)), (METAL1, LayerId(99), METAL2)]
    {
        design.technology = good.clone();
        design.technology.vias.push(ViaDef { name: "bad".into(), bottom, cut, top, cut_size: 1, cut_spacing: 1 });
        refused(design.extract(view), &["\"bad\""]);
    }
    design.technology = good;
    design.technology.vias.clear();
    design.technology.layers.iter_mut().for_each(|layer| layer.conducting = false);
    refused(design.extract(view), &["no conducting layer"]);
    Ok(())
}

#[test]
fn a_technology_without_vias_is_refused_unless_it_has_one_conducting_layer() -> Result<()> {
    // Its package may have no via file. The contact would otherwise be passed over in silence.
    let (mut design, view, _) = flat([(METAL1, rect(0, 0, 4, 4)), (VIA1, rect(1, 1, 2, 2)), (METAL2, rect(0, 0, 4, 4))])?;
    design.technology.vias.clear();
    refused(design.extract(view), &["\"synthetic\" declares 4 conducting layers and no via"]);
    design.technology.layers.iter_mut().for_each(|layer| layer.conducting = layer.id == METAL1);
    assert_eq!(design.extract(view)?.nets().len(), 1);
    Ok(())
}

#[test]
fn oversized_hierarchies_are_refused_before_they_are_expanded() -> Result<()> {
    let everywhere = ArraySpec { columns: u32::MAX, rows: u32::MAX, column_pitch: p(1, 0), row_pitch: p(0, 1) };
    for (layer, refuses) in [(METAL1, true), (VIA1, true), (TEXT, false)] {
        let mut design = Design::new()?;
        let (leaf, leaf_view) = design.cell("leaf")?;
        design.add(leaf_view, layer, rect(0, 0, 2, 2))?;
        let (middle, middle_view) = design.cell("middle")?;
        design.database.place_array_instance(middle_view, leaf, "many", Transform::default(), everywhere)?;
        let (_, view) = design.cell("top")?;
        design.database.place_array_instance(view, middle, "more", Transform::default(), everywhere)?;
        if refuses {
            refused(design.extract(view), &["rectangles and labels", "limit of 2097152"]);
        } else {
            assert!(design.extract(view)?.nets().is_empty(), "cells without conductors are not expanded");
        }
        // Labels are placed one by one on any layer.
        design.label(leaf_view, TEXT, p(0, 0), "a")?;
        refused(design.extract(view), &["rectangles and labels"]);
    }

    // A cut counts for each layer that it could join: poly, diffusion and metal for a contact.
    let mut design = Design::new()?;
    let (leaf, leaf_view) = design.cell("leaf")?;
    design.add(leaf_view, CONTACT, rect(0, 0, 2, 2))?;
    let (_, view) = design.cell("top")?;
    design.database.place_array_instance(view, leaf, "cuts", Transform::default(), ArraySpec { columns: 700, rows: 1000, ..everywhere })?;
    refused(
        design.extract(view),
        &["places 2100000 rectangles and labels, counting a cut once for each layer it could join, more than the limit of 2097152"],
    );
    // A cut that conducts is a conductor on its own layer too.
    let mut design = Design::new()?;
    design.technology.layers[4].conducting = true;
    let (leaf, leaf_view) = design.cell("leaf")?;
    design.add(leaf_view, VIA1, rect(0, 0, 2, 2))?;
    let (_, view) = design.cell("top")?;
    design.database.place_array_instance(view, leaf, "cuts", Transform::default(), ArraySpec { columns: 700, rows: 1000, ..everywhere })?;
    refused(design.extract(view), &["places 2100000 rectangles and labels"]);
    // Rectangles without area are listed one by one.
    let mut design = Design::new()?;
    let (leaf, leaf_view) = design.cell("leaf")?;
    design.add(leaf_view, METAL1, rect(0, 0, 2, 0))?;
    let (_, view) = design.cell("top")?;
    design.database.place_array_instance(view, leaf, "lines", Transform::default(), ArraySpec { columns: 2100, rows: 1000, ..everywhere })?;
    refused(design.extract(view), &["places 2100000 rectangles and labels"]);

    // Project files may hold an array without elements. It places nothing, and its cell is not read.
    let mut design = Design::new()?;
    let (leaf, leaf_view) = design.cell("leaf")?;
    design.add(leaf_view, LayerId(99), rect(0, 0, 2, 2))?;
    let (_, view) = design.cell("top")?;
    design.database.place_array_instance(view, leaf, "none", Transform::default(), everywhere)?;
    refused(design.extract(view), &["does not declare layer 99"]);
    let mut parts = design.database.to_parts();
    for instance in parts.views.iter_mut().flat_map(|view| view.instances.values_mut()) {
        instance.array = Some(ArraySpec { columns: 0, ..everywhere });
    }
    design.database = Database::from_parts(parts)?;
    assert!(design.extract(view)?.nets().is_empty());
    Ok(())
}

/// Nest a cell of one square `depth` levels deep. The cell at `repeated` places the next one
/// `count` times, where 1 is the lowest level.
fn nested(depth: u32, repeated: u32, count: u32) -> Result<(Design, ViewId)> {
    let mut design = Design::new()?;
    let (mut child, mut view) = design.cell("leaf")?;
    design.add(view, METAL1, rect(0, 0, 2, 1))?;
    for level in 1..=depth {
        let (cell, here) = design.cell(&format!("level {level}"))?;
        let rows = if level == repeated { count } else { 1 };
        let array = ArraySpec { columns: 1, rows, column_pitch: p(0, 0), row_pitch: p(0, 1) };
        design.database.place_array_instance(here, child, "child", at(1, 0), array)?;
        (child, view) = (cell, here);
    }
    Ok((design, view))
}

#[test]
fn deep_hierarchies_are_walked_without_recursion_and_their_paths_are_limited() -> Result<()> {
    let (design, view) = nested(5_000, 1, 1)?;
    let deep = design.extract(view)?;
    assert_eq!(deep.nets()[0].shapes[0].path.len(), 5_000);
    assert_eq!(deep.net_at(METAL1, p(5_001, 0))?, Some(0));

    // Few cells and shapes, but every one of the shapes would carry a long path.
    for repeated in [1, 1_025] {
        let (design, view) = nested(1_025, repeated, 1 << 14)?;
        refused(design.extract(view), &["16793600 steps", "limit of 16777216"]);
    }
    Ok(())
}

#[test]
fn dense_contacts_do_not_cost_a_comparison_for_every_pair() -> Result<()> {
    const SIDE: u32 = 1 << 8;
    let count = SIDE * SIDE;
    let mut design = Design::new()?;
    let (leaf, leaf_view) = design.cell("stack")?;
    for (layer, bounds) in [(METAL1, rect(0, 0, 4, 4)), (VIA1, rect(1, 1, 2, 2)), (METAL2, rect(0, 0, 4, 4))] {
        design.add(leaf_view, layer, bounds)?;
    }
    // Every element lands on the same place: 3 * 2^16 shapes, all touching.
    let (_, view) = design.cell("top")?;
    let still = ArraySpec { columns: SIDE, rows: SIDE, column_pitch: p(0, 0), row_pitch: p(0, 0) };
    design.database.place_array_instance(view, leaf, "stacks", Transform::default(), still)?;
    // Wires crossing on one layer: 2^16 of them with 2^30 crossings.
    let (_, across) = design.cell("across")?;
    let (row, row_view) = design.cell("row")?;
    let half = Coord::from(count / 2);
    design.add(row_view, METAL1, rect(0, 0, 2 * half, 1))?;
    for (name, rotation, pitch) in [("rows", Rotation::R0, p(0, 2)), ("columns", Rotation::R90, p(2, 0))] {
        let array = ArraySpec { columns: 1, rows: count / 2, column_pitch: p(0, 0), row_pitch: pitch };
        design.database.place_array_instance(across, row, name, Transform { rotation, ..at(Coord::from(rotation == Rotation::R90), 0) }, array)?;
    }
    for (view, shapes) in [(view, 3 * count), (across, count)] {
        design.label(view, METAL1, p(0, 0), "a")?;
        design.label(view, METAL1, p(1, 1), "b")?;
        let extracted = design.extract(view)?;
        assert_eq!(extracted.nets().len(), 1);
        assert_eq!(extracted.nets()[0].shapes.len(), shapes as usize);
        assert_eq!(extracted.shorts()?.len(), 1);
    }
    Ok(())
}

#[test]
fn the_full_coordinate_range_is_exact() -> Result<()> {
    let (lo, hi) = (Coord::MIN, Coord::MAX);
    let shapes = [
        (METAL1, rect(lo, lo, 0, hi)),
        (METAL1, rect(0, hi - 1, hi, hi)),
        (METAL1, rect(1, lo, hi, hi - 1)),
        (METAL2, rect(hi - 1, lo, hi, lo + 1)),
        (VIA1, rect(lo, lo, hi, hi)),
        (POLY, rect(lo, lo, hi, hi)),
    ];
    let (mut design, view, [a, b, c, d, cut, poly]) = flat(shapes)?;
    design.label(view, METAL1, p(lo, hi), "corner")?;
    design.label(view, METAL2, p(hi, lo), "opposite")?;
    let extracted = design.extract(view)?;
    assert_eq!(nets(&extracted), [vec![a, b, c, d, cut], vec![poly]]);
    assert_eq!(extracted.net_at(POLY, p(hi, lo))?, Some(1));
    assert_eq!(extracted.nets()[0].names, ["corner", "opposite"]);
    assert_eq!(ids(&extracted.shorts()?[0].path), [a, cut, d]);

    // Placed past the end of the range, a shape or the origin of its cell is refused by name.
    let (leaf, leaf_view) = design.cell("leaf")?;
    let shape = design.add(leaf_view, METAL1, rect(0, 0, 2, 2))?;
    let (_, view) = design.cell("edge")?;
    let instance = design.database.place_instance(view, leaf, "leaf", at(hi - 2, lo))?;
    assert_eq!(design.extract(view)?.nets().len(), 1);
    design.database.remove_instance(view, instance)?;
    let instance = design.database.place_instance(view, leaf, "leaf", at(hi - 1, 0))?;
    refused(design.extract(view), &[&format!("shape {} placed by instance {}", shape.0, instance.0), "overflow"]);
    design.database.remove_instance(view, instance)?;
    let array = ArraySpec { columns: 2, rows: 1, column_pitch: p(hi, 0), row_pitch: p(0, 0) };
    let InstanceId(instance) = design.database.place_array_instance(view, leaf, "leaf", at(1, 0), array)?;
    refused(design.extract(view), &[&format!("instance {instance} at column 1, row 0"), "overflow"]);
    Ok(())
}
