//! Which labels give one name, and what follows for shorts, opens and what could be checked.

use super::*;

/// Wires of 4 by 4 at every tenth nanometre, with labels at these places along them.
fn labelled(labels: &[(Coord, &str)]) -> Result<Connectivity> {
    let (mut design, view, _) = flat([0, 10, 20].map(|x| (METAL1, rect(x, 0, x + 4, 4))))?;
    for &(x, text) in labels {
        design.label(view, METAL1, p(x, 0), text)?;
    }
    design.extract(view)
}

fn open(name: &str, nets: &[usize]) -> Open {
    Open { name: name.into(), nets: nets.into() }
}

#[test]
fn one_net_with_a_name_written_in_several_ways_is_no_short() -> Result<()> {
    for texts in [&["gnd", "0"][..], &["0", "GND"], &["Gnd", "gNd"], &["0", "gnd", "GND"], &["vdd", "VDD"], &["Out", "OUT", "out"], &["a b", "A B"]] {
        let labels: Vec<_> = (0..).zip(texts.iter().copied()).collect();
        let extracted = labelled(&labels)?;
        assert_eq!((extracted.shorts()?, extracted.opens()?), (vec![], vec![]), "{texts:?}");
        assert_eq!((extracted.coverage(), extracted.status()), (NameCoverage { names: 1, repeated: 1 }, Status::NothingFound), "{texts:?}");
        let mut written = texts.to_vec();
        written.sort_unstable();
        assert_eq!(extracted.nets()[0].names, written, "every label is listed as it is written");
    }
    Ok(())
}

#[test]
fn a_name_on_separate_metal_is_an_open_however_it_is_written() -> Result<()> {
    for (labels, expected) in [
        (&[(0, "gnd"), (10, "0")][..], open("0", &[0, 1])),
        (&[(0, "0"), (20, "GND")], open("0", &[0, 2])),
        (&[(10, "GND"), (20, "gnd")], open("GND", &[1, 2])),
        // A net that writes it in two ways is one piece.
        (&[(0, "gnd"), (1, "0"), (2, "Gnd"), (10, "GND"), (20, "0")], open("0", &[0, 1, 2])),
        (&[(0, "vdd"), (10, "VDD")], open("VDD", &[0, 1])),
    ] {
        let extracted = labelled(labels)?;
        assert_eq!((extracted.opens()?, extracted.shorts()?), (vec![expected], vec![]), "{labels:?}");
        assert_eq!((extracted.coverage(), extracted.status()), (NameCoverage { names: 1, repeated: 1 }, Status::Found), "{labels:?}");
    }
    // They are sorted as they are written, and not as they are compared.
    let extracted = labelled(&[(0, "b"), (1, "a"), (2, "0"), (10, "B"), (11, "a"), (12, "gnd"), (20, "a")])?;
    assert_eq!(extracted.opens()?, [open("0", &[0, 1]), open("B", &[0, 1]), open("a", &[0, 1, 2])]);
    Ok(())
}

#[test]
fn other_names_stay_apart() -> Result<()> {
    for [one, other] in [["gnd", "gnd!"], ["0", "00"], ["0", "vss"], ["gnd", " gnd"], ["gnd", "x1.gnd"], ["o", "0"], ["\u{e9}", "\u{c9}"]] {
        let shorted = labelled(&[(0, one), (1, other)])?;
        assert_eq!((shorted.shorts()?.len(), shorted.status()), (1, Status::Found), "{one:?} {other:?}");
        let apart = labelled(&[(0, one), (10, other)])?;
        assert_eq!((apart.opens()?, apart.status()), (vec![], Status::NothingFound), "{one:?} {other:?}");
        assert_eq!(apart.coverage(), NameCoverage { names: 2, repeated: 0 });
    }
    Ok(())
}

/// Labels at one point are on one net, so two ways to write a name there show no more than one.
#[test]
fn what_was_checked_counts_names_and_not_ways_to_write_them() -> Result<()> {
    let coverage = |names, repeated| NameCoverage { names, repeated };
    for (labels, names, status) in [
        (&[(0, "gnd"), (0, "0")][..], coverage(1, 0), Status::NotChecked),
        (&[(0, "0"), (0, "GND"), (0, "gnd")], coverage(1, 0), Status::NotChecked),
        (&[(0, "gnd"), (0, "0"), (1, "0")], coverage(1, 1), Status::NothingFound),
        (&[(0, "0"), (1, "0"), (0, "gnd")], coverage(1, 1), Status::NothingFound),
        (&[(0, "gnd"), (0, "0"), (10, "VDD")], coverage(2, 0), Status::NothingFound),
        (&[(0, "gnd"), (1, "0"), (10, "VDD"), (11, "vdd")], coverage(2, 2), Status::NothingFound),
        (&[(0, "gnd"), (0, "0"), (0, "VDD")], coverage(2, 0), Status::Found),
    ] {
        let extracted = labelled(labels)?;
        assert_eq!((extracted.coverage(), extracted.status()), (names, status), "{labels:?}");
    }
    Ok(())
}

/// The chain goes from the ground, wherever and however it is labelled, to the nearest other name.
#[test]
fn a_short_starts_at_the_nearest_label_of_its_first_name() -> Result<()> {
    let wires: [_; 5] = std::array::from_fn(|index| (METAL1, rect(10 * index as Coord, 0, 10 * index as Coord + 10, 2)));
    let (mut design, view, s) = flat(wires)?;
    design.label(view, METAL1, p(5, 1), "0")?;
    design.label(view, METAL1, p(45, 1), "vdd")?;
    let short = |design: &Design| -> Result<Short> {
        let [short] = &design.extract(view)?.shorts()?[..] else { panic!("expected one short") };
        Ok(short.clone())
    };
    assert_eq!(ids(&short(&design)?.path), s);

    design.label(view, METAL1, p(25, 1), "gnd")?;
    design.label(view, METAL1, p(35, 1), "VDD")?;
    let found = short(&design)?;
    assert_eq!(found.names, ["0", "VDD", "gnd", "vdd"]);
    assert_eq!((found.between, ids(&found.path)), (["gnd".to_string(), "VDD".to_string()], vec![s[2], s[3]]), "the labels at its ends");

    // Of the labels on the first shape, the first in name order is told.
    design.label(view, METAL1, p(24, 1), "GND")?;
    assert_eq!(short(&design)?.between, ["GND", "VDD"]);

    // The same on one shape of several rectangles, with a label on each.
    let mut design = Design::new()?;
    let (_, view) = design.cell("top")?;
    let points = [(0, 0), (10, 0), (10, 10), (8, 10), (8, 2), (2, 2), (2, 10), (0, 10)].map(|(x, y)| p(x, y)).to_vec();
    design.database.insert_shape(view, METAL1, Geometry::Polygon(Polygon { points }))?;
    for (x, y, text) in [(1, 9, "gnd"), (9, 9, "0"), (5, 1, "Gnd"), (5, 0, "vdd")] {
        design.label(view, METAL1, p(x, y), text)?;
    }
    assert_eq!(design.extract(view)?.shorts()?[0].between, ["0", "vdd"]);
    Ok(())
}

#[test]
fn the_labels_of_a_name_are_found_however_they_write_it() -> Result<()> {
    let extracted = labelled(&[(0, "gnd"), (1, "vdd"), (2, "0"), (3, "VDD"), (4, "gnd")])?;
    let at = |name: &str| extracted.nets()[0].labels_named(name).map(|label| (label.at.x, label.text.to_string())).collect::<Vec<_>>();
    let ground = [(0, "gnd".to_string()), (2, "0".to_string()), (4, "gnd".to_string())];
    for name in ["0", "gnd", "GND"] {
        assert_eq!(at(name), ground);
    }
    assert_eq!(at("Vdd"), [(1, "vdd".to_string()), (3, "VDD".to_string())]);
    assert_eq!(at("vss"), []);
    Ok(())
}

/// A label inside a placed cell names nothing, `gnd` and `0` like any other.
#[test]
fn the_ground_of_a_placed_cell_names_no_net() -> Result<()> {
    let mut design = Design::new()?;
    let (leaf, leaf_view) = design.cell("leaf")?;
    design.add(leaf_view, METAL1, rect(0, 0, 4, 4))?;
    design.label(leaf_view, METAL1, p(1, 1), "gnd")?;
    let (_, view) = design.cell("top")?;
    design.database.place_instance(view, leaf, "left", Transform::default())?;
    design.database.place_instance(view, leaf, "right", at(20, 0))?;
    design.label(view, METAL1, p(2, 2), "0")?;
    let extracted = design.extract(view)?;
    assert_eq!((extracted.opens()?, extracted.shorts()?), (vec![], vec![]));
    assert_eq!((extracted.nets()[0].labels_named("gnd").count(), extracted.nets()[1].labels_named("gnd").count()), (1, 0));
    Ok(())
}

/// A small design can place a million labels on one net. Whoever asks for the labels of each open does not go through
/// them every time: no more labels are looked at than the upper bound that the iterator gives.
#[test]
fn the_labels_of_a_name_are_found_without_those_of_placed_cells() -> Result<()> {
    let mut design = Design::new()?;
    let (leaf, leaf_view) = design.cell("leaf")?;
    design.label(leaf_view, METAL1, p(1, 1), "gnd")?;
    let (_, view) = design.cell("top")?;
    let array = ArraySpec { columns: 30, rows: 30, column_pitch: p(2, 0), row_pitch: p(0, 2) };
    design.database.place_array_instance(view, leaf, "labels", Transform::default(), array)?;
    // The labels of the view come after the instance in the design, and before its labels on the net.
    design.add(view, METAL1, rect(0, 0, 100, 100))?;
    for text in ["0", "vdd", "gnd"] {
        design.label(view, METAL1, p(1, 1), text)?;
    }
    let extracted = design.extract(view)?;
    let net = &extracted.nets()[0];
    assert_eq!((net.labels.len(), net.names.len()), (903, 3));
    assert_eq!((net.labels_named("GND").count(), net.labels_named("GND").size_hint().1), (2, Some(3)));
    assert_eq!((net.naming_labels().count(), net.naming_labels().size_hint().1), (3, Some(3)));
    Ok(())
}
