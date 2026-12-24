//! Moving labels and pins between a conductor and the layers that belong to it, in random hierarchies.

use std::cell::Cell;

use proptest::prelude::*;
use proptest::test_runner::{Config, RngAlgorithm, TestCaseResult, TestRng, TestRunner};

use super::model::{area, label, placement, wire};
use super::*;

type Drawn = Vec<(LayerId, Geometry)>;
type Placements = Vec<(bool, (Transform, ArraySpec))>;

/// A cell in a cell, and a top view that places both. Every placement is an array in one of the eight orientations.
fn build(shapes: [Drawn; 3], inner: (Transform, ArraySpec), outer: Placements) -> Result<(Design, ViewId)> {
    let mut design = Design::new()?;
    let mut cells = Vec::new();
    for (name, shapes) in ["leaf", "middle", "top"].into_iter().zip(shapes) {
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
    Ok((design, cells[2].1))
}

/// Every shape of the design that `new_layer` gives another layer, moved to it.
fn moved(design: &Design, mut new_layer: impl FnMut(&siliconcraft_database::Shape) -> Option<LayerId>) -> Result<Design> {
    let mut database = design.database.clone();
    for view in design.database.views() {
        for shape in view.shapes.values() {
            if let Some(layer) = new_layer(shape) {
                database.set_shape_layer(view.id, shape.id, layer)?;
            }
        }
    }
    Ok(Design { database, library: design.library, technology: design.technology.clone() })
}

/// As it is drawn, and as a transistor extraction reads it.
fn both(design: &Design, view: ViewId) -> Result<[Connectivity; 2]> {
    let by = [(DIFFUSION, POLY), (METAL1, VIA1), (METAL2, METAL1)].map(|(conductor, by)| Separation { conductor, by });
    Ok([design.extract(view)?, extract_separated(&design.database, view, &design.technology, &by)?])
}

/// A label without its own layer.
fn anywhere(label: &PlacedLabel) -> (Vec<PathStep>, ShapeId, Point, Arc<str>, LayerId) {
    (label.placed.path.clone(), label.placed.shape, label.at, Arc::clone(&label.text), label.target)
}

fn same_but_for_label_layers(one: &Connectivity, other: &Connectivity) -> TestCaseResult {
    prop_assert_eq!(one.nets().len(), other.nets().len());
    for (net, moved) in one.nets().iter().zip(other.nets()) {
        prop_assert_eq!((&net.names, &net.shapes), (&moved.names, &moved.shapes));
        prop_assert_eq!(net.labels.iter().map(anywhere).collect::<Vec<_>>(), moved.labels.iter().map(anywhere).collect::<Vec<_>>());
        // A name is linked if every label that gives it has moved.
        let layers = |name: &str| moved.naming_labels().filter(|label| *label.text == *name).map(|label| label.placed.layer).collect::<BTreeSet<_>>();
        let expected = net.names.iter().map(|name| (name.as_str(), layers(name)));
        prop_assert_eq!(moved.linked_names(), expected.filter(|(_, layers)| !layers.contains(&METAL1) && !layers.contains(&METAL2)).collect());
        prop_assert!(net.linked_names().is_empty());
    }
    let loose = |of: &Connectivity| of.unattached_labels().iter().map(|label| (anywhere(&label.label), label.reason)).collect::<Vec<_>>();
    prop_assert_eq!(loose(one), loose(other));
    prop_assert_eq!((one.shorts()?, one.opens()?), (other.shorts()?, other.opens()?));
    prop_assert_eq!((one.coverage(), one.status()), (other.coverage(), other.status()));
    prop_assert_eq!((one.dangling_cuts(), one.without_area(), one.covered()), (other.dangling_cuts(), other.without_area(), other.covered()));
    prop_assert_eq!((one.uncovered_pins(), other.uncovered_pins()), (&[][..], &[][..]));
    Ok(())
}

/// A label on a conductor of the test technology that has no text layer keeps its own layer.
fn metal_label() -> impl Strategy<Value = (LayerId, Geometry)> {
    (prop::sample::select(vec![METAL1, METAL1, METAL1, METAL2]), 0i64..8, 0i64..8, prop::sample::select(vec!["a", "b", "c"]))
        .prop_map(|(layer, x, y, text)| (layer, Geometry::Label { at: p(x, y), text: text.into() }))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn a_label_means_the_same_on_its_conductor_and_on_a_layer_that_belongs_to_it(
        leaf in prop::collection::vec(prop_oneof![3 => area(), 1 => metal_label()], 0..5),
        middle in prop::collection::vec(prop_oneof![3 => area(), 1 => metal_label()], 0..4),
        top in prop::collection::vec(prop_oneof![3 => area(), 1 => wire()], 0..14),
        labels in prop::collection::vec(metal_label(), 0..9),
        inner in placement(),
        outer in prop::collection::vec((any::<bool>(), placement()), 0..3),
        layers in prop::collection::vec(prop::sample::select(vec![METAL1, METAL1_TEXT, METAL1_PIN]), 18),
    ) {
        // Only labels are on the pin layers here.
        let areas = |shapes: Drawn| shapes.into_iter().filter(|(layer, _)| ![METAL1_PIN, METAL1_TEXT].contains(layer)).collect::<Vec<_>>();
        let (design, view) = build([areas(leaf), areas(middle), areas(top.into_iter().chain(labels).collect())], inner, outer)?;
        let mut layers = layers.into_iter();
        let changed = moved(&design, |shape| {
            let is_name = shape.layer == METAL1 && matches!(shape.geometry, Geometry::Label { .. });
            is_name.then(|| layers.next()).flatten()
        })?;
        for (drawn, changed) in both(&design, view)?.iter().zip(&both(&changed, view)?) {
            same_but_for_label_layers(drawn, changed)?;
        }
    }
}

/// The nets by what they join, whatever their order, without the shapes on these layers.
fn grouping(connectivity: &Connectivity, pins: &BTreeSet<ShapeId>) -> BTreeSet<(Vec<PlacedShape>, Vec<String>)> {
    let shapes = |net: &ExtractedNet| net.shapes.iter().filter(|shape| !pins.contains(&shape.shape)).cloned().collect();
    connectivity.nets().iter().map(|net| (shapes(net), net.names.clone())).collect()
}

/// What makes it right to leave pins out of the nets, and to say so only where they are off their conductor.
///
/// A process may make metal from pin shapes. If every pin is covered, that gives the same nets. If not, the nets are
/// still those of the drawn conductors, and the pin is reported.
#[test]
fn covered_pins_could_be_conductors_without_a_change_and_no_pin_changes_a_net() {
    let pin = || (prop::sample::select(vec![METAL1_PIN, METAL1_TEXT]), 0i64..6, 0i64..6, 1i64..3, 1i64..3);
    let pin = || pin().prop_map(|(layer, x, y, width, height)| (layer, Geometry::Rect(rect(x, y, x + width, y + height))));
    // Pins only come from the line above, and wide metal lies under some of them.
    let area = || area().prop_map(|(layer, geometry)| (if [METAL1_PIN, METAL1_TEXT].contains(&layer) { METAL1 } else { layer }, geometry));
    let plate =
        (-3i64..2, -3i64..2, 4i64..10, 4i64..10).prop_map(|(x, y, width, height)| (METAL1, Geometry::Rect(rect(x, y, x + width, y + height))));
    let drawn = || prop_oneof![3 => wire(), 3 => area(), 1 => label()];
    let shapes = (
        prop::collection::vec(prop_oneof![5 => drawn(), 1 => pin()], 0..5),
        prop::collection::vec(drawn(), 0..4),
        (prop::collection::vec(drawn(), 4..16), prop::collection::vec(plate, 0..3)),
        prop::collection::vec(pin(), 0..3),
    );
    let placements = (placement(), prop::collection::vec((any::<bool>(), placement()), 0..3));
    let (whole, missing) = (Cell::new(0), Cell::new(0));
    let config = Config { cases: 1500, failure_persistence: None, ..Config::default() };
    let mut runner = TestRunner::new_with_rng(config, TestRng::deterministic_rng(RngAlgorithm::ChaCha));
    let run = runner.run(&(shapes, placements), |((leaf, middle, (top, plates), pins), (inner, outer))| {
        let (design, view) = build([leaf, middle, top.into_iter().chain(plates).chain(pins).collect()], inner, outer)?;
        let is_pin = |shape: &siliconcraft_database::Shape| {
            [METAL1_PIN, METAL1_TEXT].contains(&shape.layer) && !matches!(shape.geometry, Geometry::Label { .. })
        };
        let pins: BTreeSet<ShapeId> =
            design.database.views().flat_map(|view| view.shapes.values()).filter(|shape| is_pin(shape)).map(|shape| shape.id).collect();
        // On a layer that belongs to nothing, a shape is not read.
        let without = both(&moved(&design, |shape| is_pin(shape).then_some(TEXT))?, view)?;
        let metal = both(&moved(&design, |shape| is_pin(shape).then_some(METAL1))?, view)?;
        let marked = both(&design, view)?;
        prop_assert_eq!(marked[0].uncovered_pins(), marked[1].uncovered_pins());
        for ((marked, without), metal) in marked.iter().zip(&without).zip(&metal) {
            prop_assert_eq!((marked.nets(), marked.unattached_labels()), (without.nets(), without.unattached_labels()));
            prop_assert_eq!((marked.dangling_cuts(), marked.covered()), (without.dangling_cuts(), without.covered()));
            prop_assert_eq!((marked.shorts()?, marked.opens()?, marked.coverage()), (without.shorts()?, without.opens()?, without.coverage()));
            prop_assert_eq!(without.uncovered_pins(), &[]);
            if marked.uncovered_pins().is_empty() {
                prop_assert_eq!(marked.status(), without.status());
                prop_assert_eq!(grouping(marked, &pins), grouping(metal, &pins));
                prop_assert_eq!(marked.dangling_cuts(), metal.dangling_cuts());
                prop_assert_eq!(marked.nets().len(), metal.nets().len());
            } else {
                prop_assert_eq!(marked.status(), Status::Found);
            }
        }
        if !pins.is_empty() {
            let count = if marked[0].uncovered_pins().is_empty() { &whole } else { &missing };
            count.set(count.get() + 1);
        }
        Ok(())
    });
    if let Err(failure) = run {
        panic!("{failure}");
    }
    assert!(whole.get() > 300 && missing.get() > 300, "{} layouts with covered pins only, {} with another", whole.get(), missing.get());
}
