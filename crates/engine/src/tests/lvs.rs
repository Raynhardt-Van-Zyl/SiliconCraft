//! Extracting and comparing transistors through a session.

use siliconcraft_lvs::{DesignRevision, Problem, Verdict};
use siliconcraft_netlist::{Dialect, Netlist, parse};

use super::*;

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

const ACTIVE: LayerId = LayerId(1);
const GATE: LayerId = LayerId(2);

/// An unsaved project with a generated NMOS transistor of 300 by 100 in the cell `FET`, with its pins labelled.
fn project(scratch: &Scratch) -> std::result::Result<(Session, ViewId), Box<dyn std::error::Error>> {
    let package = scratch.0.join("package");
    write_documented_pdk(&package)?;
    let mut session = Session::create(&scratch.0.join("project"), "Transistor", Some(&package))?;
    let library = session.execute(transaction(Revision(0), vec![create_library("analog")]))?;
    let [Created::Library(id)] = library.created[..] else { return Err("expected a library".into()) };
    let params = MosParams { device: "nmos_core".into(), finger_width: 300, length: 100, fingers: 1, multiplier: 1, bulk_contact: true };
    let mut cell = siliconcraft_pcell::nmos(session.technology()?, &params)?;
    for (pin, name) in cell.pins.iter().zip(["d", "g", "s", "b"]) {
        cell.shapes.push((pin.islands[0].layer, Geometry::Label { at: pin.islands[0].area.min, text: name.into() }));
    }
    let layouts = vec![LayoutDefinition { name: "FET".into(), shapes: cell.shapes, placements: vec![] }];
    session.execute(transaction(library.revision, vec![Command::AppendLayouts { library: id, layouts }]))?;
    let view = session.find_layout("analog", "FET")?;
    Ok((session, view))
}

fn schematic(width: &str) -> Result<Netlist> {
    parse(&format!("one transistor\n.subckt fet d g s b\nM1 d g s b nmos_core_model w={width} l=100n\n.ends\n"), Dialect::Ngspice)
}

#[test]
fn a_comparison_follows_unsaved_edits_and_earlier_results_stay() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, view) = project(&scratch)?;
    let first = session.database()?.revision()?;
    let (narrow, wide) = (schematic("300n")?, schematic("0.31u")?);
    let options = CompareOptions::default();
    let run = |session: &Session, netlist: &Netlist| session.run_lvs(view, LvsSource { netlist, top: "fet" }, &options);
    let (extraction, report) = run(&session, &narrow)?;
    assert!(report.matched() && !run(&session, &wide)?.1.matched());
    assert_eq!(extraction, session.extract_layout_netlist(view)?);
    assert_eq!((extraction.view(), extraction.provenance().revision), (view, first));
    assert_eq!(extraction.provenance().pdk, session.technology()?.lock);
    let provenance = report.provenance.as_ref().ok_or("no provenance")?;
    assert_eq!((provenance.revision, &provenance.pdk), (first, &session.technology()?.lock));

    // Active above and below the channel makes it 10 wider. The implant is there already.
    let device = &extraction.devices()[0];
    let active = |shape: &&Shape| shape.layer == ACTIVE && shape.geometry.bounding_box().is_ok_and(|area| area.min.y == device.channel.min.y);
    let shape = session.database()?.view(view)?.shapes.values().find(active).ok_or("no active")?;
    let mut area = shape.geometry.bounding_box()?;
    area.max.y += 10;
    let edit = Command::SetShapeGeometry { view, shape: shape.id, geometry: Geometry::Rect(area) };
    let edit = session.execute(transaction(first, vec![edit]))?;
    let (after, report) = run(&session, &wide)?;
    assert!(report.matched() && !run(&session, &narrow)?.1.matched());
    assert_eq!((after.devices()[0].width, after.provenance().revision), (310, edit.revision));
    assert_eq!((extraction.devices()[0].width, extraction.provenance().revision), (300, first), "the earlier result is a snapshot");

    // The options can name the design, and then it has to be this one.
    let mut design = DesignRevision { revision: edit.revision, pdk: session.technology()?.lock.clone() };
    let with = |design: &DesignRevision| {
        let options = CompareOptions { design: Some(design.clone()), ..CompareOptions::default() };
        session.run_lvs(view, LvsSource { netlist: &wide, top: "fet" }, &options).map(|(_, report)| report.matched())
    };
    assert!(with(&design)?);
    design.revision = first;
    assert!(matches!(with(&design), Err(Refusal::Invalid { reason, .. }) if reason.contains("was extracted from revision")));
    Ok(())
}

#[test]
fn a_layout_that_is_not_understood_never_matches() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, view) = project(&scratch)?;
    let netlist = schematic("300n")?;
    let base = session.database()?.revision()?;
    let channel = session.extract_layout_netlist(view)?.devices()[0].channel;
    // A corner of gate at the edge of the channel bends it.
    let corner = Rect { min: Point { x: channel.max.x, y: channel.max.y - 10 }, max: Point { x: channel.max.x + 10, y: channel.max.y } };
    session.execute(transaction(base, vec![Command::AddShape { view, layer: GATE, geometry: Geometry::Rect(corner) }]))?;
    let (extraction, report) = session.run_lvs(view, LvsSource { netlist: &netlist, top: "fet" }, &CompareOptions::default())?;
    assert_eq!(extraction.findings().len(), 1);
    assert_eq!(extraction.findings()[0].problem, Problem::ChannelNotRectangle);
    assert!(matches!(report.verdict, Verdict::Incomplete { findings: 1, .. }) && !report.matched());
    assert!(extraction.netlist().is_err());

    session.undo()?.ok_or("nothing to undo")?;
    assert!(session.run_lvs(view, LvsSource { netlist: &netlist, top: "fet" }, &CompareOptions::default())?.1.matched());
    Ok(())
}

#[test]
fn extraction_needs_a_verified_pdk_with_devices() -> TestResult {
    let scratch = Scratch::new()?;
    let (mut session, view) = project(&scratch)?;
    session.save()?;
    let unverified = Session::open(&session.dir)?;
    assert!(matches!(unverified.extract_layout_netlist(view), Err(Refusal::Unsupported { reason, .. }) if reason.contains("installed PDK")));
    let package = scratch.0.join("bare");
    write_installed_pdk(&package)?;
    let mut bare = Session::create(&scratch.0.join("layout"), "Layout", Some(&package))?;
    let library = bare.execute(transaction(Revision(0), vec![create_library("analog")]))?;
    let [Created::Library(id)] = library.created[..] else { return Err("expected a library".into()) };
    let layouts = vec![LayoutDefinition { name: "FET".into(), shapes: vec![], placements: vec![] }];
    bare.execute(transaction(library.revision, vec![Command::AppendLayouts { library: id, layouts }]))?;
    let refusal = bare.extract_layout_netlist(bare.find_layout("analog", "FET")?);
    assert!(matches!(refusal, Err(Refusal::Unsupported { reason, .. }) if reason.contains("declares no device with a layout")));
    Ok(())
}
