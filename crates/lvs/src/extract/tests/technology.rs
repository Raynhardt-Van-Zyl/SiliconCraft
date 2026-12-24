//! Technologies that recognition cannot rely on, and what the scope says about the rest.

use siliconcraft_pdk::BulkTap;

use super::*;

#[test]
fn the_documented_package_can_be_edited_and_loaded_with_another_device() -> Result<()> {
    // Two devices that differ by a marker only, through the loader and not only in memory.
    let technology = package(|name, text| match name {
        "devices.toml" => {
            let start = text.find("[[devices]]").unwrap();
            let end = text.find("[[devices]]\nname = \"pmos_low_vt\"").unwrap();
            let marked = text[start..end].replace("\"nmos_core\"", "\"nmos_low_vt\"").replace("implant = 3\n", "implant = 3\nmarkers = [6]\n");
            format!("{text}\n{marked}")
        }
        _ => text.to_owned(),
    })?;
    assert_eq!(technology.devices.len(), 5);
    let (bench, view) = drawn(technology, &nmos_with(&[], &[(LOW_VT, rect(-30, -30, 330, 270))]), &NMOS_LABELS)?;
    let extraction = bench.extract(view)?;
    assert_eq!((extraction.findings(), extraction.devices()[0].device.as_str()), (&[][..], "nmos_low_vt"));
    Ok(())
}

type Change<'a> = &'a dyn Fn(&mut Technology);

#[test]
fn technologies_whose_layers_say_two_things_are_refused() -> Result<()> {
    let run = |change: Change<'_>| {
        let mut technology = documented();
        for layer in [TAP, GATE2] {
            declare(&mut technology, layer, true);
        }
        declare(&mut technology, THICK, false);
        change(&mut technology);
        let (bench, view) = drawn(technology, &NMOS, &NMOS_LABELS)?;
        bench.extract(view)
    };
    assert_eq!(run(&|_| ())?.findings(), []);
    let conducts = |technology: &mut Technology, layer: LayerId, conducting| {
        technology.layers.iter_mut().find(|known| known.id == layer).unwrap().conducting = conducting;
    };
    let cases: [(Change<'_>, &str); 15] = [
        (&|t| t.devices.retain(|device| device.layout.is_none()), "declares no device with a layout, so no transistor can be recognised"),
        (&|t| layout_of(t, "nmos_core").markers = vec![NWELL], "layer 5 as its n-type well, and it is also used as marker layer"),
        (
            &|t| layout_of(t, "nmos_core").markers = vec![PPLUS],
            "device \"nmos_core\" has layer 4 as its marker, and it is also used as p-type implant",
        ),
        (&|t| layout_of(t, "nmos_core").well = Some(NWELL), "layer 5 as its n-type well, and it is also used as p-type well layer"),
        (&|t| layout_of(t, "pmos_low_vt").implant = Some(NPLUS), "layer 3 as its p-type implant, and it is also used as n-type implant layer"),
        (&|t| layout_of(t, "pmos_low_vt").gate = ACTIVE, "layer 1 as its gate, and it is also used as active layer"),
        (&|t| layout_of(t, "nmos_core").active = LayerId(99), "the active layer 99, which the technology does not declare"),
        (&|t| layout_of(t, "nmos_core").markers = vec![LayerId(99)], "the marker layer 99, which the technology does not declare"),
        (&|t| conducts(t, GATE, false), "the gate layer 2, which does not conduct"),
        (&|t| conducts(t, NWELL, true), "the n-type well layer 5, which conducts, so its shapes would be nets of their own"),
        (&|t| t.devices[0].terminals.truncate(3), "device \"nmos_core\" has 3 terminals, and a MOS transistor has 4"),
        (&|t| layout_of(t, "pmos_low_vt").well = None, "is a PMOS transistor without a well"),
        (&|t| t.devices[0].kind = DeviceKind::Resistor, "is a Resistor with the layout of a MOS transistor"),
        (&|t| t.devices[0].spice_model = "a b".into(), "has the model \"a b\", which cannot be a name in a netlist"),
        (&|t| t.devices[0].parameters.push("W".into()), "declares the parameter \"W\" twice"),
    ];
    for (change, expected) in cases {
        let text = refusal(run(change));
        assert!(text.starts_with("lvs::extract_netlist") && text.contains(expected), "{expected:?} is not in {text:?}");
    }
    Ok(())
}

#[test]
fn a_tap_that_looks_like_a_source_is_refused() -> Result<()> {
    // The well tap of a PMOS device in no drawn n-type implant, and another device whose source is in the well only.
    let mut technology = documented();
    layout_of(&mut technology, "pmos_low_vt").bulk_tap.as_mut().unwrap().implant = None;
    let run = |technology: &Technology| {
        let (bench, view) = drawn(technology.clone(), &NMOS, &NMOS_LABELS)?;
        bench.extract(view)
    };
    assert_eq!(run(&technology)?.findings(), []);
    layout_of(&mut technology, "pmos_low_vt").implant = None;
    let text = refusal(run(&technology));
    assert!(text.contains("the source and drain of device \"pmos_low_vt\" have the active, implant and well layers of a declared tap"), "{text}");
    // An active layer of its own tells the tap apart again.
    declare(&mut technology, TAP, true);
    layout_of(&mut technology, "pmos_low_vt").bulk_tap =
        Some(BulkTap { active: TAP, implant: None, via: "active_contact".into(), abutted_min: None });
    assert_eq!(run(&technology)?.findings(), []);
    Ok(())
}

#[test]
fn views_and_shapes_that_cannot_be_read_are_refused_by_name() -> Result<()> {
    let mut bench = Bench::new()?;
    let (cell, view) = bench.cell("top")?;
    let schematic = bench.database.add_view(cell, ViewKind::Schematic)?;
    assert!(refusal(bench.extract(schematic)).contains("is a Schematic view, expected a layout"));

    // A triangle matters on every layer that plays a part, and on no other.
    declare(&mut bench.technology, TEXT, false);
    for (layer, matters) in
        [(ACTIVE, true), (GATE, true), (NPLUS, true), (NWELL, true), (LOW_VT, true), (CONTACT, true), (METAL2, true), (TEXT, false)]
    {
        let triangle = bench.database.insert_shape(view, layer, Geometry::Polygon(Polygon { points: vec![p(0, 0), p(90, 0), p(0, 90)] }))?;
        let result = bench.extract(view);
        if matters {
            let text = refusal(result);
            assert!(text.contains(&triangle.0.to_string()) && text.contains("\"top\"") && text.contains("Manhattan"), "{text}");
        } else {
            assert_eq!(result?.scope().unread_layers, [TEXT]);
        }
        bench.database.remove_shape(view, triangle)?;
    }
    Ok(())
}

#[test]
fn the_scope_lists_what_the_netlist_does_not_say() -> Result<()> {
    let mut technology = documented();
    for layer in [THICK, DEEP_NWELL, TEXT] {
        declare(&mut technology, layer, false);
    }
    let mut bench = Bench::on(technology)?;
    let (used, used_view) = bench.cell("used")?;
    let (unused, unused_view) = bench.cell("unused")?;
    let (_, view) = bench.cell("top")?;
    bench.draw(view, &NMOS)?;
    for (layer, at, text) in NMOS_LABELS {
        bench.label(view, layer, at, text)?;
    }
    bench.draw(used_view, &[(THICK, rect(0, 0, 9, 9)), (TEXT, rect(5, 5, 5, 9)), (ACTIVE, rect(5000, 0, 5100, 100))])?;
    bench.draw(unused_view, &[(DEEP_NWELL, rect(0, 0, 9, 9))])?;
    bench.label(view, TEXT, p(50, 100), "source")?;
    bench.label(used_view, TEXT, p(50, 100), "not counted")?;
    bench.database.place_instance(view, used, "used", Transform::default())?;
    let empty = bench.database.place_instance(view, unused, "unused", Transform::default())?;
    // Only a file can hold an array without elements.
    let mut parts = bench.database.to_parts();
    let placed = parts.views.iter_mut().find(|known| known.id == view).and_then(|view| view.instances.get_mut(&empty)).unwrap();
    placed.array = Some(ArraySpec { columns: 0, rows: 3, column_pitch: p(10, 0), row_pitch: p(0, 10) });
    bench.database = Database::from_parts(parts)?;

    let extraction = bench.extract(view)?;
    assert_eq!(extraction.findings(), []);
    let scope = extraction.scope();
    assert_eq!(scope.unread_layers, [THICK], "a layer that conducts or has a role is read, and an empty array places nothing");
    assert_eq!(scope.unrecognised, [Unrecognised { device: "gate_resistor".into(), kind: DeviceKind::Resistor }]);
    assert_eq!(scope.not_given, [("nmos_core".to_owned(), vec!["m".to_owned()])]);
    assert_eq!((scope.shared_models.len(), scope.idle_diffusion, scope.labels_not_read, scope.ports), (0, 1, 1, PortSource::Labels));
    let report = compared(&extraction, NMOS_NETLIST, &CompareOptions::default())?;
    assert_eq!(report.layout.as_ref(), Some(scope));
    assert!(report.matched());
    Ok(())
}
