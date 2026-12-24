//! Labels on a text or pin layer that belongs to a conductor.

use super::*;

/// The names of each net.
fn names(connectivity: &Connectivity) -> Vec<Vec<&str>> {
    connectivity.nets().iter().map(|net| net.names.iter().map(String::as_str).collect()).collect()
}

fn linked<const N: usize>(names: [(&str, &[LayerId]); N]) -> BTreeMap<String, BTreeSet<LayerId>> {
    names.iter().map(|&(name, layers)| (name.to_owned(), layers.iter().copied().collect())).collect()
}

fn linked_names(net: &ExtractedNet) -> BTreeMap<String, BTreeSet<LayerId>> {
    net.linked_names().into_iter().map(|(name, layers)| (name.to_owned(), layers)).collect()
}

/// For every label its net, or why it has none.
fn found(connectivity: &Connectivity) -> BTreeMap<ShapeId, std::result::Result<usize, UnattachedReason>> {
    let attached = connectivity.nets().iter().enumerate().flat_map(|(net, found)| found.labels.iter().map(move |label| (label, Ok(net))));
    let loose = connectivity.unattached_labels().iter().map(|label| (&label.label, Err(label.reason)));
    attached.chain(loose).map(|(label, result)| (label.placed.shape, result)).collect()
}

/// Two squares that meet at (10, 10), with labels at every point of the grid around them.
#[test]
fn a_label_on_a_linked_layer_is_looked_up_on_its_conductor() -> Result<()> {
    let wires = [(METAL1, rect(0, 0, 10, 10)), (METAL1, rect(10, 10, 20, 20)), (METAL2, rect(0, 10, 10, 20)), (VIA1, rect(30, 30, 31, 31))];
    let (mut design, view, _) = flat(wires)?;
    let mut points = BTreeMap::new();
    for (x, y) in (-1..=21).flat_map(|x| (-1..=21).map(move |y| (x, y))) {
        let mut on = |layer| design.label(view, layer, p(x, y), "a");
        points.insert((x, y), [on(METAL1)?, on(METAL1_PIN)?, on(METAL1_TEXT)?]);
    }
    let extracted = design.extract(view)?;
    let found = found(&extracted);
    for (at, [own, pin, text]) in &points {
        assert_eq!((found[pin], found[text]), (found[own], found[own]), "{at:?}");
    }
    let at = |x, y| found[&points[&(x, y)][2]];
    assert_eq!([at(5, 5), at(10, 3), at(0, 0), at(20, 20)], [Ok(0), Ok(0), Ok(0), Ok(1)]);
    assert_eq!(at(10, 10), Err(UnattachedReason::BetweenNets([0, 1])));
    // One more to the right, and over the second metal alone. The nearest metal is never tried.
    assert_eq!([at(11, 5), at(5, 11), at(-1, 0)], [Err(UnattachedReason::NoConductor); 3]);

    let labels = extracted.nets().iter().flat_map(|net| &net.labels).chain(extracted.unattached_labels().iter().map(|label| &label.label));
    for label in labels {
        assert_eq!((label.target, label.is_linked()), (METAL1, label.placed.layer != METAL1), "the label keeps its own layer");
    }
    Ok(())
}

#[test]
fn what_else_lies_at_the_anchor_plays_no_part() -> Result<()> {
    let stack = [(METAL1, rect(0, 0, 10, 10)), (VIA1, rect(4, 4, 6, 6)), (METAL2, rect(0, 0, 10, 10))];
    let (mut design, view, [metal, _, _]) = flat(stack)?;
    let label = design.label(view, METAL1_TEXT, p(5, 5), "both")?;
    let joined = design.extract(view)?;
    assert_eq!((names(&joined), found(&joined)[&label]), (vec![vec!["both"]], Ok(0)));

    design.database.remove_shape(view, metal)?;
    let above = design.extract(view)?;
    assert_eq!(found(&above)[&label], Err(UnattachedReason::NoConductor), "a cut and the metal above are not the conductor");
    assert_eq!(names(&above), [vec![""; 0]]);
    Ok(())
}

/// Labels of both layers count the same. The path of the short starts and ends on the conductor.
#[test]
fn a_name_on_each_layer_is_a_short_or_an_open() -> Result<()> {
    let (mut design, view, [metal, _]) = flat([(METAL1, rect(0, 0, 10, 10)), (METAL1, rect(20, 0, 30, 10))])?;
    design.label(view, METAL1, p(1, 1), "A")?;
    let other = design.label(view, METAL1_TEXT, p(9, 9), "B")?;
    let shorted = design.extract(view)?;
    let short = Short { net: 0, names: vec!["A".into(), "B".into()], between: ["A".into(), "B".into()], path: vec![own(metal, METAL1)] };
    assert_eq!(shorted.shorts()?, [short]);
    assert_eq!((shorted.opens()?, shorted.status()), (vec![], Status::Found));

    design.database.set_shape_geometry(view, other, Geometry::Label { at: p(21, 1), text: "A".into() })?;
    let open = design.extract(view)?;
    assert_eq!(open.opens()?, [Open { name: "A".into(), nets: vec![0, 1] }]);
    assert_eq!((open.shorts()?, open.status()), (vec![], Status::Found));
    Ok(())
}

/// A chain of three wires, with the names at its ends on the text layer only.
#[test]
fn a_short_between_two_linked_labels_has_its_whole_chain() -> Result<()> {
    let (mut design, view, wires) = flat([10, 0, 20].map(|x| (METAL1, rect(x, 0, x + 10, 2))))?;
    design.label(view, METAL1_TEXT, p(1, 1), "in")?;
    design.label(view, METAL1_PIN, p(29, 1), "out")?;
    let [short] = &design.extract(view)?.shorts()?[..] else { panic!("expected one short") };
    assert_eq!(ids(&short.path), [wires[1], wires[0], wires[2]]);
    Ok(())
}

/// A text label over a label on the metal says nothing new, so an open could still not have shown.
#[test]
fn two_layers_at_one_point_are_one_place() -> Result<()> {
    let (mut design, view, _) = flat([(METAL1, rect(0, 0, 10, 10))])?;
    design.label(view, METAL1, p(5, 5), "VDD")?;
    let text = design.label(view, METAL1_TEXT, p(5, 5), "VDD")?;
    let one = design.extract(view)?;
    assert_eq!((one.coverage(), one.status()), (NameCoverage { names: 1, repeated: 0 }, Status::NotChecked));
    assert_eq!(names(&one), [["VDD"]]);
    design.database.set_shape_geometry(view, text, Geometry::Label { at: p(6, 5), text: "VDD".into() })?;
    let two = design.extract(view)?;
    assert_eq!((two.coverage(), two.status()), (NameCoverage { names: 1, repeated: 1 }, Status::NothingFound));
    Ok(())
}

#[test]
fn a_name_is_linked_only_if_the_net_would_lose_it() -> Result<()> {
    for (layers, expected) in [
        (&[METAL1_TEXT][..], linked([("VDD", &[METAL1_TEXT])])),
        (&[METAL1, METAL1_TEXT], linked([])),
        (&[METAL1_TEXT, METAL1], linked([])),
        (&[METAL1_TEXT, METAL1_PIN, METAL1_TEXT], linked([("VDD", &[METAL1_PIN, METAL1_TEXT])])),
        (&[METAL1], linked([])),
        (&[], linked([])),
    ] {
        let (mut design, view, _) = flat([(METAL1, rect(0, 0, 10, 10))])?;
        for (x, &layer) in (0..).zip(layers) {
            design.label(view, layer, p(x, 5), "VDD")?;
        }
        assert_eq!(linked_names(&design.extract(view)?.nets()[0]), expected, "{layers:?}");
    }
    // Each name for itself, however it is written.
    let (mut design, view, _) = flat([(METAL1, rect(0, 0, 10, 10))])?;
    for (layer, text) in [(METAL1, "a"), (METAL1_TEXT, "A"), (METAL1_TEXT, "b"), (METAL1_PIN, "B"), (METAL1_TEXT, "gnd")] {
        design.label(view, layer, p(1, 1), text)?;
    }
    let expected = linked([("B", &[METAL1_PIN]), ("b", &[METAL1_TEXT]), ("gnd", &[METAL1_TEXT])]);
    assert_eq!(linked_names(&design.extract(view)?.nets()[0]), expected);
    design.label(view, METAL1, p(1, 1), "0")?;
    assert_eq!(linked_names(&design.extract(view)?.nets()[0]), linked([("B", &[METAL1_PIN]), ("b", &[METAL1_TEXT])]), "the net keeps the ground");
    Ok(())
}

/// They are local to their cell on this layer too.
#[test]
fn linked_labels_in_placed_cells_are_attached_and_name_nothing() -> Result<()> {
    let mut design = Design::new()?;
    let (leaf, leaf_view) = design.cell("leaf")?;
    design.add(leaf_view, METAL1, rect(0, 0, 4, 4))?;
    let out = design.label(leaf_view, METAL1_TEXT, p(1, 1), "OUT")?;
    let lost = design.label(leaf_view, METAL1_TEXT, p(9, 9), "IN")?;
    let (_, view) = design.cell("top")?;
    design.database.place_array_instance(
        view,
        leaf,
        "leaves",
        Transform { rotation: Rotation::R90, ..at(0, 0) },
        ArraySpec { columns: 2, rows: 1, column_pitch: p(0, 20), row_pitch: p(0, 0) },
    )?;
    let extracted = design.extract(view)?;
    assert_eq!(names(&extracted), [vec![""; 0], vec![]]);
    let labels: Vec<_> = extracted.nets().iter().flat_map(|net| &net.labels).map(|label| (label.placed.shape, label.at, label.target)).collect();
    assert_eq!(labels, [(out, p(-1, 1), METAL1), (out, p(-1, 21), METAL1)]);
    assert!(extracted.nets().iter().all(|net| net.linked_names().is_empty()));
    let loose: Vec<_> = extracted.unattached_labels().iter().map(|label| (label.label.placed.shape, label.label.at, label.reason)).collect();
    assert_eq!(loose, [(lost, p(-9, 9), UnattachedReason::NoConductor), (lost, p(-9, 29), UnattachedReason::NoConductor)]);
    assert_eq!(extracted.coverage(), NameCoverage { names: 0, repeated: 0 });

    // Extracted by itself, the cell gets its names from them.
    assert_eq!(names(&design.extract(leaf_view)?), [["OUT"]]);
    Ok(())
}

/// Without the link, the same layer names nothing, and its shapes are not even read.
#[test]
fn a_pin_or_label_layer_without_a_conductor_is_told_apart() -> Result<()> {
    let (mut design, view, _) = flat([(METAL1, rect(0, 0, 10, 10)), (METAL1_PIN, rect(0, 0, 20, 20)), (METAL1_TEXT, rect(5, 5, 5, 5))])?;
    let label = design.label(view, METAL1_TEXT, p(5, 5), "a")?;
    let linked = design.extract(view)?;
    assert_eq!((names(&linked), linked.uncovered_pins().len(), linked.without_area().len()), (vec![vec!["a"]], 1, 1));

    design.technology.layers.iter_mut().for_each(|layer| layer.conductor = None);
    let extracted = design.extract(view)?;
    assert_eq!(found(&extracted), BTreeMap::from([(label, Err(UnattachedReason::LayerNotConducting))]));
    let loose = &extracted.unattached_labels()[0].label;
    assert_eq!((loose.target, loose.is_linked()), (METAL1_TEXT, false));
    assert_eq!((extracted.uncovered_pins(), extracted.without_area()), (&[][..], &[][..]));
    Ok(())
}

/// [`Technology`] is a plain struct, so what a package may not declare is refused here as well.
#[test]
fn a_technology_with_a_wrong_conductor_is_refused() -> Result<()> {
    let (mut design, view, _) = flat([(METAL1, rect(0, 0, 10, 10))])?;
    let good = design.technology.clone();
    let at = |technology: &Technology, layer: LayerId| technology.layers.iter().position(|other| other.id == layer).unwrap();
    let (pin, text, poly, via) = (at(&good, METAL1_PIN), at(&good, METAL1_TEXT), at(&good, POLY), at(&good, VIA1));
    let mut refuse = |change: &dyn Fn(&mut Technology), expected: &[&str]| {
        design.technology = good.clone();
        change(&mut design.technology);
        refused(design.extract(view), expected);
        let separated = extract_separated(&design.database, view, &design.technology, &[Separation { conductor: DIFFUSION, by: POLY }]);
        refused(separated, expected);
    };
    let to = |layer: LayerId| move |technology: &mut Technology| technology.layers[pin].conductor = Some(layer);
    refuse(&|technology| technology.layers[pin].purpose = LayerPurpose::Marker, &["\"layer8\" (ID 8)", "purpose pin or label"]);
    refuse(&|technology| technology.layers[pin].conducting = true, &["\"layer8\" (ID 8)", "conducts itself"]);
    refuse(&to(METAL1_PIN), &["\"layer8\" (ID 8)", "the layer itself"]);
    refuse(&to(LayerId(99)), &["\"layer8\" (ID 8) has conductor 99", "not a layer"]);
    refuse(&to(METAL1_TEXT), &["\"layer8\" (ID 8) has conductor 9", "has a conductor itself"]);
    refuse(&to(TEXT), &["\"layer8\" (ID 8) has conductor 7", "does not conduct"]);
    refuse(
        &|technology| {
            technology.layers[poly].purpose = LayerPurpose::Fill;
            technology.layers[pin].conductor = Some(POLY);
        },
        &["\"layer8\" (ID 8) has conductor 1", "not for drawing"],
    );
    let marked = ViaDef { name: "marked".into(), bottom: METAL1, cut: METAL1_TEXT, top: METAL2, cut_size: 1, cut_spacing: 1 };
    refuse(&|technology| technology.vias.push(marked.clone()), &["\"layer9\" (ID 9)", "a via has its cuts on \"layer9\""]);
    refuse(
        &|technology| {
            technology.layers[via].conducting = true;
            technology.layers[text].conductor = Some(VIA1);
        },
        &["\"layer9\" (ID 9) has conductor 5", "a via has its cuts on \"layer5\""],
    );
    Ok(())
}

/// Why a cut layer may not be the conductor. The pin lies wholly on two cuts that complete no via, and drawn as a cut
/// itself it would complete one. So "covered" would not mean that nothing is missing.
#[test]
fn a_covered_shape_on_a_cut_layer_could_still_connect() -> Result<()> {
    let shapes = [
        (METAL1, rect(0, 0, 10, 10)),
        (METAL2, rect(20, 0, 30, 10)),
        (VIA1, rect(5, 0, 15, 10)),
        (VIA1, rect(15, 0, 25, 10)),
        (VIA1, rect(5, 0, 25, 10)),
    ];
    let (mut design, view, [.., last]) = flat(shapes)?;
    design.technology.layers[4].conducting = true;
    assert_eq!(design.extract(view)?.nets().len(), 1);
    design.database.remove_shape(view, last)?;
    let apart = design.extract(view)?;
    assert_eq!((apart.nets().len(), apart.dangling_cuts().len()), (3, 2));
    Ok(())
}
