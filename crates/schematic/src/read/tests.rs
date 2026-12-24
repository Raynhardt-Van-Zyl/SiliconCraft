use siliconcraft_database::{ArraySpec, Geometry, NetId};
use siliconcraft_pdk::LayerId;

use super::*;
use crate::nets;
use crate::testing::{Bench, InOut, Input, at, p, refusal};

const NETS: &str = "schematic::nets";

#[test]
fn a_view_with_anything_unknown_is_refused_as_a_whole() -> Result<()> {
    let mut bench = Bench::new()?;
    let (_, view) = bench.schematic("top")?;
    bench.wire(view, (0, 0), (10, 0))?;
    let (_, geometry) = Item::Junction(p(5, 5)).to_shape()?;
    let stray = bench.db.insert_shape(view, LayerId(1), geometry)?;
    let reason = refusal(nets(&bench.db, view), NETS);
    assert!(reason.contains(&format!("{stray:?}")) && reason.contains("layer 1"), "{reason}");
    Ok(())
}

#[test]
fn graphics_connect_and_name_nothing() -> Result<()> {
    let mut bench = Bench::new()?;
    let (_, view) = bench.schematic("top")?;
    bench.wire(view, (0, 0), (10, 0))?;
    bench.wire(view, (0, 5), (10, 5))?;
    let before = nets(&bench.db, view)?;
    let line = Geometry::Path(Wire { from: p(0, 0), to: p(0, 5) }.path());
    for geometry in [line, Geometry::Label { at: p(0, 0), text: "a name".into() }] {
        bench.add(view, Item::Graphic(geometry))?;
    }
    let after = nets(&bench.db, view)?;
    assert_eq!((after.nets, after.loose), (before.nets, before.loose));
    Ok(())
}

#[test]
fn arrays_are_refused_by_name() -> Result<()> {
    let mut bench = Bench::new()?;
    let cell = bench.device("one", &[("p", (0, 0), InOut)])?;
    let (_, view) = bench.schematic("top")?;
    let single = ArraySpec { columns: 1, rows: 1, column_pitch: p(0, 0), row_pitch: p(0, 0) };
    bench.db.place_array_instance(view, cell, "M1", at(0, 0), single)?;
    assert!(refusal(nets(&bench.db, view), NETS).contains("instance \"M1\" is an array"));
    Ok(())
}

#[test]
fn instances_need_a_plain_name_and_a_symbol() -> Result<()> {
    let mut bench = Bench::new()?;
    let cell = bench.device("one", &[("p", (0, 0), InOut)])?;
    let bare = bench.db.create_cell(bench.library, "bare")?;
    let (_, view) = bench.schematic("top")?;
    bench.place(view, cell, "_ok", 0, 0)?;
    assert!(nets(&bench.db, view).is_ok());
    let clean = bench.clone();
    let named = bench.place(view, cell, "M1<3:0>", 0, 0)?;
    let reason = refusal(nets(&bench.db, view), NETS);
    assert!(reason.contains(&format!("{named:?}")) && reason.contains("M1<3:0>"), "{reason}");

    let mut bench = clean;
    bench.place(view, bare, "I2", 0, 0)?;
    assert_eq!(refusal(nets(&bench.db, view), NETS), "instance \"I2\": cell \"bare\" has no symbol");
    Ok(())
}

#[test]
fn port_records_are_checked() -> Result<()> {
    let mut bench = Bench::new()?;
    let (_, view) = bench.schematic("top")?;
    let port = bench.port(view, "a", Input)?;
    let clean = bench.clone();
    let mut refused = |change: fn(&mut siliconcraft_database::CellView), expected: &str| -> Result<()> {
        bench.db = clean.db.clone();
        bench.change(|parts| parts.views.iter_mut().filter(|found| found.id == view).for_each(change))?;
        let reason = refusal(nets(&bench.db, view), NETS);
        assert!(reason.contains(expected), "{expected:?} gave {reason}");
        Ok(())
    };
    refused(|view| view.nets.values_mut().for_each(|net| net.global = true), "net \"a\" is global")?;
    refused(|view| view.nets.values_mut().for_each(|net| net.name = "b".into()), "port \"a\" is on the net record Some(\"b\")")?;
    refused(|view| view.ports.values_mut().for_each(|port| port.name = "_a".into()), "starts with _")?;
    refused(|view| view.ports.values_mut().for_each(|port| port.name = "a[0]".into()), "write d3")?;

    // Two ports of one name share the one net record that can have it. The record is changed outside the
    // database, which is free to refuse it first.
    let mut twins = clean.db.view(view)?.clone();
    let id = siliconcraft_database::PortId(u64::MAX);
    twins.ports.insert(id, siliconcraft_database::Port { id, ..twins.ports.get(&port).unwrap().clone() });
    assert!(refusal(check_ports(&twins, NETS), NETS).contains("both named \"a\""));
    Ok(())
}

#[test]
fn net_records_without_a_port_mean_nothing() -> Result<()> {
    let mut bench = Bench::new()?;
    let (_, view) = bench.schematic("top")?;
    let before = nets(&bench.db, view)?.nets;
    let record: NetId = bench.db.create_net(view, "any name at all")?;
    assert_eq!(nets(&bench.db, view)?.nets, before);
    assert!(bench.db.view(view)?.nets.contains_key(&record));
    Ok(())
}

#[test]
fn pins_are_counted_before_any_is_placed() -> Result<()> {
    let mut bench = Bench::new()?;
    let cell = bench.device("two", &[("a", (0, 0), InOut), ("b", (5, 0), InOut)])?;
    let (_, view) = bench.schematic("top")?;
    for (index, name) in ["I0", "I1", "I2"].into_iter().enumerate() {
        // The last one has a pin outside the coordinate range, which only placing it would find.
        bench.place(view, cell, name, if index == 2 { i64::MAX } else { 0 }, 0)?;
    }
    let read = |limit| Sheet::read(&bench.db, view, &mut Masters::default(), limit, "test").map(|sheet| sheet.pins.len());
    assert!(refusal(read(5), "test").contains("6 instance pins, more than the limit of 5"));
    assert!(refusal(read(6), "test").contains("pin \"b\" of instance \"I2\" would be outside the coordinate range"));
    bench.db.remove_instance(view, bench.db.view(view)?.instances.keys().copied().last().unwrap())?;
    let read = |limit| Sheet::read(&bench.db, view, &mut Masters::default(), limit, "test").map(|sheet| sheet.pins.len());
    assert_eq!((read(4), read(5)), (Ok(4), Ok(4)));
    assert!(read(3).is_err());
    Ok(())
}
