use proptest::prelude::*;
use proptest::sample::select;
use siliconcraft_geometry::{Path, PathEnd};

use super::*;
use crate::testing::{Bench, Ground, InOut, Input, Output, Supply, at, p, refusal};

const WHAT: &str = "schematic::symbol";
const GENERATE: &str = "schematic::generate_symbol";

#[test]
fn a_stored_symbol_reads_back_in_port_order() -> Result<()> {
    let mut bench = Bench::new()?;
    let cell = bench.db.create_cell(bench.library, "amp")?;
    let view = bench.db.add_view(cell, ViewKind::Symbol)?;
    for (name, direction) in [("out", Output), ("in", Input)] {
        bench.port(view, name, direction)?;
    }
    let text = Geometry::Label { at: p(9, 9), text: "amp (v2)".into() };
    for item in [Item::Pin { at: p(0, 0), name: "in".into() }, Item::Graphic(text.clone()), Item::Pin { at: p(50, 0), name: "out".into() }] {
        bench.add(view, item)?;
    }
    let pins =
        vec![SymbolPin { name: "out".into(), at: p(50, 0), direction: Output }, SymbolPin { name: "in".into(), at: p(0, 0), direction: Input }];
    assert_eq!(symbol(&bench.db, cell)?, Symbol { cell, pins, graphics: vec![text] });
    Ok(())
}

fn change_nets(bench: &mut Bench, change: fn(&mut siliconcraft_database::Net)) -> Result<()> {
    bench.change(|parts| parts.views.iter_mut().flat_map(|view| view.nets.values_mut()).for_each(change))
}

#[test]
fn a_symbol_that_does_not_match_its_ports_is_refused() -> Result<()> {
    let mut bench = Bench::new()?;
    let cell = bench.device("one", &[("a", (0, 0), Input)])?;
    let view = bench.db.find_view(cell, ViewKind::Symbol)?.unwrap();
    let clean = bench.clone();
    let mut refused = |change: fn(&mut Bench, siliconcraft_database::ViewId) -> Result<()>, expected: &str| -> Result<()> {
        bench = clean.clone();
        change(&mut bench, view)?;
        let reason = refusal(symbol(&bench.db, cell), WHAT);
        assert!(reason.starts_with("the symbol of cell \"one\": ") && reason.contains(expected), "{expected:?} gave {reason}");
        Ok(())
    };
    refused(|bench, view| bench.port(view, "b", Input).map(|_| ()), "port \"b\" has no pin")?;
    refused(|bench, view| bench.add(view, Item::Pin { at: p(5, 0), name: "b".into() }).map(|_| ()), "pin \"b\" has no port")?;
    refused(|bench, view| bench.add(view, Item::Pin { at: p(5, 0), name: "a".into() }).map(|_| ()), "two pins \"a\"")?;
    refused(|bench, view| bench.add(view, Item::Pin { at: p(0, 0), name: "b".into() }).map(|_| ()), "are both at")?;
    refused(|bench, view| bench.wire(view, (0, 0), (5, 0)).map(|_| ()), "has no meaning there")?;
    refused(|bench, _| change_nets(bench, |net| net.global = true), "net \"a\" is global")?;
    refused(|bench, _| change_nets(bench, |net| net.name = "z".into()), "port \"a\" is on the net record Some(\"z\")")?;
    refused(
        |bench, view| {
            let other = bench.device("other", &[])?;
            bench.place(view, other, "I1", 0, 0).map(|_| ())
        },
        "places instance \"I1\"",
    )?;
    let bare = bench.db.create_cell(bench.library, "bare")?;
    assert_eq!(refusal(symbol(&bench.db, bare), WHAT), "cell \"bare\" has no symbol");
    Ok(())
}

fn generated(ports: &[(&str, PortDirection)]) -> Result<Symbol> {
    let mut bench = Bench::new()?;
    let (cell, view) = bench.schematic("cell")?;
    for &(name, direction) in ports {
        bench.port(view, name, direction)?;
    }
    generate_symbol(&bench.db, cell)
}

fn places(symbol: &Symbol) -> Vec<(&str, i64, i64)> {
    symbol.pins.iter().map(|pin| (pin.name.as_str(), pin.at.x, pin.at.y)).collect()
}

#[test]
fn generated_symbols_have_a_fixed_shape() -> Result<()> {
    let inverter = generated(&[("A", Input), ("Y", Output), ("VDD", Supply), ("VSS", Ground)])?;
    assert_eq!(places(&inverter), [("A", -200, 200), ("Y", 600, 200), ("VDD", 200, 600), ("VSS", 200, -200)]);
    let lead = |from: (i64, i64), to: (i64, i64)| {
        Geometry::Path(Path { points: vec![p(from.0, from.1), p(to.0, to.1)], width: 10, end: PathEnd::HalfWidth })
    };
    let expected = [
        Geometry::Rect(Rect { min: p(0, 0), max: p(400, 400) }),
        lead((0, 200), (-200, 200)),
        lead((400, 200), (600, 200)),
        lead((200, 400), (200, 600)),
        lead((200, 0), (200, -200)),
    ];
    assert_eq!(inverter.graphics, expected);

    let nand = generated(&[("A", Input), ("B", Input), ("Y", Output), ("VDD", Supply), ("VSS", Ground)])?;
    assert_eq!(places(&nand), [("A", -200, 400), ("B", -200, 200), ("Y", 600, 400), ("VDD", 200, 800), ("VSS", 200, -200)]);

    // Bidirectional ports come after outputs, whatever the port order.
    let mixed = generated(&[("io", InOut), ("o1", Output), ("o2", Output), ("v1", Supply), ("v2", Supply)])?;
    assert_eq!(places(&mixed), [("io", 800, 200), ("o1", 800, 600), ("o2", 800, 400), ("v1", 200, 1000), ("v2", 400, 1000)]);
    Ok(())
}

#[test]
fn a_symbol_needs_ports_to_come_from() -> Result<()> {
    assert!(refusal(generated(&[]), GENERATE).contains("has no ports"));
    let mut bench = Bench::new()?;
    let cell = bench.device("dev", &[("a", (0, 0), Input)])?;
    assert!(refusal(generate_symbol(&bench.db, cell), GENERATE).contains("cell \"dev\" has no schematic"));
    let (cell, view) = bench.schematic("cell")?;
    bench.port(view, "d[0]", Input)?;
    assert!(refusal(generate_symbol(&bench.db, cell), GENERATE).starts_with("the schematic of cell \"cell\": PortId("));
    Ok(())
}

proptest! {
    #[test]
    fn generated_symbols_can_be_stored_and_wired(directions in prop::collection::vec(select(vec![Input, Output, InOut, Supply, Ground]), 1..24)) {
        let mut bench = Bench::new()?;
        let (cell, view) = bench.schematic("cell")?;
        for (index, &direction) in directions.iter().enumerate() {
            bench.port(view, &format!("p{index}"), direction)?;
        }
        let before = bench.db.clone();
        let made = generate_symbol(&bench.db, cell)?;
        prop_assert_eq!(&bench.db, &before);
        prop_assert_eq!(made.pins.iter().map(|pin| pin.direction).collect::<Vec<_>>(), directions.clone());
        let Geometry::Rect(body) = &made.graphics[0] else { panic!("no body") };
        for pin in &made.pins {
            prop_assert!(pin.at.x % PIN_PITCH == 0 && pin.at.y % PIN_PITCH == 0 && !body.contains(pin.at)?);
        }
        // Reading it back also checks that no two pins are at one point.
        bench.store(&made)?;
        prop_assert_eq!(symbol(&bench.db, cell)?, made);

        let (_, top) = bench.schematic("top")?;
        bench.db.place_instance(top, cell, "X1", at(-400, 1000))?;
        prop_assert_eq!(crate::nets(&bench.db, top)?.nets.len(), directions.len());
    }
}
