use proptest::prelude::*;
use siliconcraft_netlist::parse;
use siliconcraft_waveform::{Complex, Signal, Sweep};

use super::*;

fn transient(step: &str, stop: &str, max_step: Option<&str>) -> Analysis {
    Analysis::Transient { step: step.into(), stop: stop.into(), max_step: max_step.map(str::to_owned) }
}

fn dc(source: &str, start: &str, stop: &str, step: &str) -> Analysis {
    Analysis::DcSweep { source: source.into(), start: start.into(), stop: stop.into(), step: step.into() }
}

fn ac(points_per_decade: u32, start: &str, stop: &str) -> Analysis {
    Analysis::Ac { points_per_decade, start_hz: start.into(), stop_hz: stop.into() }
}

fn plot(quantity: Option<Quantity>, sweep: &[f64], values: Values) -> WaveformSet {
    let sweep = quantity.map(|quantity| Sweep { name: "sweep".into(), quantity, attributes: Vec::new(), values: sweep.to_vec() });
    let signal = Signal { name: "v(out)".into(), quantity: Quantity::Voltage, attributes: Vec::new(), values };
    WaveformSet { analysis: "Some Analysis".into(), sweep, signals: vec![signal], ..WaveformSet::default() }
}

fn real(quantity: Quantity, sweep: &[f64]) -> WaveformSet {
    plot(Some(quantity), sweep, Values::Real(vec![0.5; sweep.len()]))
}

#[test]
fn analyses_become_cards_with_plain_decimals() -> Result<()> {
    let card = |analysis: Analysis| Plan::new(&analysis).map(|plan| plan.card);
    assert_eq!(card(Analysis::OperatingPoint)?, ".op");
    // The last point is at 1.8 V. ngspice may miss it if the card ends there: 0 to 3 V by 0.3 mV ends at 2.9997 V.
    assert_eq!(card(dc("Vin", "-1", "1.8", "10m"))?, ".dc Vin -1 1.8050000000000002 0.01");
    assert_eq!(card(dc("I1", "0", "1", "0.5"))?, ".dc I1 0 1.25 0.5");
    assert_eq!(card(dc("I1", "0", "1", "0.4"))?, ".dc I1 0 1 0.4");
    assert_eq!(card(ac(20, "1", "1MEG"))?, ".ac dec 20 1 1000000");
    assert_eq!(card(transient("1p", "10ns", None))?, ".tran 0.000000000001 0.00000001");
    assert_eq!(card(transient("1n", "1u", Some("0.5n")))?, ".tran 0.000000001 0.000001 0 0.0000000005");
    Ok(())
}

#[test]
fn an_analysis_is_shown_as_it_was_given() {
    for (analysis, card) in [
        (Analysis::OperatingPoint, ".op"),
        (dc("Vin", "-1", "1.8", "10m"), ".dc Vin -1 1.8 10m"),
        (ac(20, "1", "1MEG"), ".ac dec 20 1 1MEG"),
        (transient("1p", "10ns", None), ".tran 1p 10ns"),
        (transient("1p", "10ns", Some("2p")), ".tran 1p 10ns 0 2p"),
    ] {
        assert_eq!(analysis.to_string(), card);
    }
    let refused = Plan::new(&transient("1n", &format!("1.{}", "0".repeat(400)), Some("0"))).expect_err("no longest step").to_string();
    assert!(refused.contains("the analysis \".tran 1n 1.000") && refused.ends_with("a positive longest step") && refused.len() < 500, "{refused}");
}

/// The same refusals as those of a run, without a tool.
#[test]
fn a_job_can_be_checked_without_ngspice() -> Result<()> {
    let netlist = parse("title\nV1 in 0 1\nR1 in 0 1k\n", Dialect::Ngspice)?;
    let good = NgspiceJob { netlist: &netlist, testbench: "", models: &[], analysis: &Analysis::OperatingPoint };
    assert_eq!(check_ngspice(&good), Ok(()));
    let refused = |job: &NgspiceJob| check_ngspice(job).expect_err("a mistake").to_string();
    assert!(refused(&NgspiceJob { analysis: &dc("V1", "1", "0", "-0.1"), ..good }).contains("a start below its stop"));
    assert!(refused(&NgspiceJob { testbench: ".control", ..good }).contains("a control block"));

    let folder = files::TemporaryFolder::new()?;
    let path = folder.path().join("core.lib");
    let library = b".lib tt\n.model nch nmos level=1\n.endl\n";
    std::fs::write(&path, library).expect("a file");
    let model = |sha256: &str, section: &str| [ModelFile { path: path.clone(), sha256: Some(sha256.to_owned()), section: Some(section.to_owned()) }];
    let sha256 = files::sha256(library);
    assert_eq!(check_ngspice(&NgspiceJob { models: &model(&sha256, "tt"), ..good }), Ok(()));
    assert!(refused(&NgspiceJob { models: &model(&sha256, "ff"), ..good }).contains("no section \"ff\""));
    assert!(refused(&NgspiceJob { models: &model(&"0".repeat(64), "tt"), ..good }).contains("has changed since it was checked"));
    assert!(refused(&NgspiceJob { testbench: ".model NCH nmos", models: &model(&sha256, "tt"), ..good }).contains("both define the model \"nch\""));
    Ok(())
}

#[test]
fn analyses_that_make_no_sense_are_refused() {
    let wrong = [
        dc("R1", "0", "1", "0.1"),
        dc("V", "0", "1", "0.1"),
        dc("V1 0 1 1\n.control", "0", "1", "0.1"),
        dc("V1", "1", "1", "0.1"),
        dc("V1", "0", "1", "0"),
        dc("V1", "1", "0", "-0.1"),
        ac(0, "1", "10"),
        ac(10, "0", "10"),
        ac(10, "10", "10"),
        // Less than one step. ngspice 42 would go on for ever at an infinite frequency.
        ac(20, "1", "1.1"),
        ac(1, "2", "11"),
        transient("0", "1n", None),
        transient("2n", "1n", None),
        transient("1n", "10n", Some("0")),
        transient("1n", "{tstop}", None),
        transient("1n", "10n\n.control", None),
    ];
    for analysis in wrong {
        assert!(matches!(Plan::new(&analysis), Err(Refusal::Invalid { .. })), "{analysis:?}");
    }
}

#[test]
fn a_sweep_must_reach_from_start_to_stop() -> Result<()> {
    let time = |values: &[f64]| real(Quantity::Time, values);
    let voltage = |values: &[f64]| real(Quantity::Voltage, values);
    let frequency = |values: &[f64]| plot(Some(Quantity::Frequency), values, Values::Complex(vec![Complex::default(); values.len()]));

    let plan = Plan::new(&transient("1n", "10n", None))?;
    for complete in [&[0.0, 3e-9, 1e-8][..], &[0.0, 1e-8 * (1.0 + 1e-15)], &[0.0, 9.9999e-9]] {
        assert_eq!(plan.check(&time(complete)), Ok(()), "{complete:?}");
    }
    for partial in [
        &[0.0, 3e-9][..],
        &[0.0, 9.9e-9],
        &[0.0],
        &[5e-9, 1e-8],
        &[1e-9, 1e-8],
        &[0.0, 1.1e-8],
        &[0.0, f64::NAN, 1e-8],
        &[0.0, f64::NAN],
        &[0.0, 1e-8, 2e-9, 1e-8],
        &[],
    ] {
        assert!(plan.check(&time(partial)).is_err(), "{partial:?}");
    }

    // 0, 0.3, 0.6 and 0.9 are all the points up to 1.
    let plan = Plan::new(&dc("V1", "0", "1", "0.3"))?;
    assert_eq!(plan.check(&voltage(&[0.0, 0.3, 0.6, 0.9])), Ok(()));
    for partial in [&[0.0, 0.3, 0.6][..], &[0.3, 0.6, 0.9]] {
        assert!(plan.check(&voltage(partial)).is_err(), "{partial:?}");
    }

    let plan = Plan::new(&ac(1, "1", "500"))?;
    assert_eq!(plan.check(&frequency(&[1.0, 10.0, 100.0])), Ok(()));
    // The points may also be spread so that the last is at the stop frequency.
    assert_eq!(plan.check(&frequency(&[1.0, 500_f64.sqrt(), 500.0])), Ok(()));
    for partial in [&[1.0, 10.0][..], &[10.0, 100.0], &[1.0, 500_f64.sqrt()]] {
        assert!(plan.check(&frequency(partial)).is_err(), "{partial:?}");
    }

    // One point is missing at the end.
    assert!(Plan::new(&dc("V1", "0", "1", "0.5"))?.check(&voltage(&[0.0, 0.5])).is_err());
    assert!(Plan::new(&dc("V1", "0", "1", "1"))?.check(&voltage(&[0.0])).is_err());
    assert!(Plan::new(&ac(1, "1", "100"))?.check(&frequency(&[1.0, 10.0])).is_err());
    // The step is longer than the sweep.
    assert_eq!(Plan::new(&dc("V1", "0", "1", "5"))?.check(&voltage(&[0.0])), Ok(()));
    Ok(())
}

#[test]
fn a_plot_must_be_what_the_analysis_gives() -> Result<()> {
    let point = plot(None, &[], Values::Real(vec![1.8]));
    let op = Plan::new(&Analysis::OperatingPoint)?;
    let tran = Plan::new(&transient("1n", "10n", None))?;
    assert_eq!(op.check(&point), Ok(()));
    let reason = tran.check(&point).expect_err("an operating point is no transient");
    assert!(reason.contains("\"Some Analysis\"") && reason.contains(".tran"), "{reason}");
    assert!(op.check(&real(Quantity::Time, &[0.0, 1e-8])).is_err());
    assert!(tran.check(&real(Quantity::Voltage, &[0.0, 1e-8])).is_err());

    let complex = Values::Complex(vec![Complex::default(); 2]);
    assert!(tran.check(&plot(Some(Quantity::Time), &[0.0, 1e-8], complex)).is_err(), "a transient is real");
    let plan = Plan::new(&ac(1, "1", "10"))?;
    assert!(plan.check(&real(Quantity::Frequency, &[1.0, 10.0])).is_err(), "an AC analysis is complex");

    for value in [f64::NAN, f64::INFINITY] {
        assert!(op.check(&plot(None, &[], Values::Real(vec![value]))).is_err_and(|reason| reason.contains("finite")));
        let values = Values::Complex(vec![Complex { re: 0.0, im: value }, Complex::default()]);
        assert!(plan.check(&plot(Some(Quantity::Frequency), &[1.0, 10.0], values)).is_err());
    }
    let empty = WaveformSet { signals: Vec::new(), ..point };
    assert!(op.check(&empty).is_err_and(|reason| reason.contains("no signals")));
    Ok(())
}

#[test]
fn a_signal_that_was_saved_must_be_in_the_plot() {
    let mut plot = real(Quantity::Time, &[0.0, 1e-8]);
    for (name, quantity) in [("i(v1)", Quantity::Current), ("i(@m1[id])", Quantity::Current), ("@m1[gm]", Quantity::Other("admittance".into()))] {
        plot.signals.push(Signal { name: name.into(), quantity, attributes: Vec::new(), values: Values::Real(vec![0.0; 2]) });
    }
    let missing = |saved: &str| missing_signal(&[saved.to_owned()], &plot).map(str::to_owned);
    // Ground has no signal, and the last ones stand for more than one or for the sweep.
    for present in ["v(out)", "out", "i(v1)", "@m1[id]", "@m1[gm]", "0", "v(0)", "gnd", "v(gnd)", "all", "allv", "time", "frequency"] {
        assert_eq!(missing(present), None, "{present:?}");
    }
    for absent in ["v(gnd!)", "i(gnd)", "v(gnd", "v(in)", "in", "i(r1)", "i(out)", "vdb(out)", "@m1[vth]", "v1", "v(v1)", "ou"] {
        assert_eq!(missing(absent).as_deref(), Some(absent));
    }
}

#[test]
fn the_circuit_file_starts_with_a_fixed_title_and_ends_with_the_analysis() -> Result<()> {
    let netlist = parse("*ng_script\n.subckt cell a b\nR1 a b 1k\n.ends cell\nX1 in 0 cell\n", Dialect::Ngspice)?;
    let job = NgspiceJob { netlist: &netlist, testbench: "V1 in 0 1", models: &[], analysis: &Analysis::OperatingPoint };
    let expected = "SiliconCraft\n.lib models-1.spice tt\n.subckt cell a b\nR1 a b 1k\n.ends cell\nX1 in 0 cell\nV1 in 0 1\n.op\n.end\n";
    let (text, saved, defined) = circuit(&job, &[], ".lib models-1.spice tt\n", ".op")?;
    assert_eq!((text.as_str(), saved.as_slice()), (expected, &[][..]));
    assert_eq!(defined.names, [(cards::Kind::Subcircuit, "cell".to_owned())].into());
    let saving = NgspiceJob { testbench: "V1 in 0 1\n.save v(in)", ..job };
    assert_eq!(circuit(&saving, &[], "", ".op")?.1, ["v(in)"]);
    // The netlist can ask for signals too.
    let bench = parse("title\nV1 in 0 1\nR1 in 0 1k\n.save i(V1)\n", Dialect::Ngspice)?;
    assert_eq!(circuit(&NgspiceJob { netlist: &bench, testbench: ".save v(in)", ..job }, &[], "", ".op")?.1, ["i(v1)", "v(in)"]);

    let refused = circuit(&NgspiceJob { testbench: "V1 in 0 1\n.control", ..job }, &[], "", ".op").expect_err("a control block");
    assert!(refused.to_string().contains("line 2 of the testbench"), "{refused}");
    let refused = circuit(&NgspiceJob { testbench: "+ .control", ..job }, &[], "", ".op").expect_err("a loose continuation");
    assert!(refused.to_string().contains("line 1 of the testbench"), "{refused}");
    // Nobody has seen the text of a netlist, so a line number alone would not help.
    let listing = parse("title\nR1 a 0 1k\n.options list\n", Dialect::Ngspice)?;
    let refused = circuit(&NgspiceJob { netlist: &listing, ..job }, &[], "", ".op").expect_err("an option that is not passed on").to_string();
    assert!(refused.contains("line 2 of the netlist: \".options list\": the option \"list\" is not one"), "{refused}");
    let including = Netlist { includes: vec!["/etc/passwd".into()], ..netlist.clone() };
    let refused = circuit(&NgspiceJob { netlist: &including, ..job }, &[], "", ".op").expect_err("an include");
    assert!(refused.to_string().contains("\"/etc/passwd\""), "{refused}");
    Ok(())
}

#[test]
fn models_with_sections_need_one_of_them() -> Result<()> {
    let model = |section: Option<&str>| ModelFile { path: "corners.lib".into(), sha256: None, section: section.map(str::to_owned) };
    let sections = b".lib tt\n.endl\n.lib ss\n.endl\n";
    assert_eq!(include(&model(Some("TT")), sections, "models-1.spice")?, ".lib models-1.spice TT\n");
    assert_eq!(include(&model(None), b".model d1 d", "models-1.spice")?, ".include models-1.spice\n");
    let unnamed = include(&model(None), sections, "m").expect_err("no section is named").to_string();
    assert!(unnamed.contains("the sections tt, ss"), "{unnamed}");
    let many: String = (0..5000).map(|number| format!(".lib corner{number}\n.endl\n")).collect();
    let unnamed = include(&model(None), many.as_bytes(), "m").expect_err("no section is named").to_string();
    assert!(unnamed.contains("corner0, corner1, ") && unnamed.contains(" and 4980 more; name one") && unnamed.len() < 1000, "{unnamed}");
    for section in ["ff", "", "tt ss", "tt\n.control"] {
        assert!(include(&model(Some(section)), sections, "m").is_err_and(|refusal| refusal.to_string().contains("no section")), "{section:?}");
    }
    let refused = include(&model(None), b"* models\n.include more.spice", "m").expect_err("a nested file").to_string();
    assert!(refused.contains("line 2 of corners.lib"), "{refused}");
    Ok(())
}

#[test]
fn a_name_has_one_meaning_in_a_circuit_and_its_models() -> Result<()> {
    let library = b".lib tt\n.model nch.1 nmos level=1\n.model d1 d\n.param dvt=0\n.options scale=1u\n.global vpb!\n.subckt res a b\n.model own r\n\
        .param inner=1\n.ends\n.endl\n.lib ss\n.model only_ss d\n.param dvt=1\n.endl\n";
    let corner = |section: &str| ModelFile { path: "corners.lib".into(), sha256: None, section: Some(section.to_owned()) };
    let run = |netlist: &str, testbench: &str, sections: &[&str]| {
        let netlist = parse(&format!("title\n{netlist}\n"), Dialect::Ngspice)?;
        let job = NgspiceJob { netlist: &netlist, testbench, models: &[], analysis: &Analysis::OperatingPoint };
        let (_, _, defined) = circuit(&job, &[], "", ".op")?;
        let models: Vec<_> = sections.iter().map(|section| corner(section)).collect();
        refuse_second_meanings(&defined, &netlist, models.iter().map(|model| (model, &library[..])))
    };
    for (netlist, testbench) in [
        ("M1 d g s b nch w=1u l=1u", ".param other=1\n.options reltol=1e-4"),
        // The first is a model in a subcircuit of the library, and the second is in another section.
        (".model own r", ".model only_ss d"),
        (".model res r\n.param d1=1", ""),
        // The net is the same one for both.
        (".global VPB!\n.subckt cell a\nR1 a vpb! 1k\n.ends", ""),
        (".subckt cell a\nR1 a 0 1k\n.ends\nR2 vpb! 0 1k", ""),
    ] {
        assert_eq!(run(netlist, testbench, &["tt"]), Ok(()), "{netlist} {testbench}");
    }
    let circuit = "the circuit and corners.lib both define";
    for (netlist, testbench, expected) in [
        (".model NCH nmos", "", "the model \"nch\""),
        (".model nch.2 nmos", "", "the model \"nch\""),
        ("", ".model D1 d", "the model \"d1\""),
        (".param DVT=1", "", "the parameter or function \"dvt\""),
        ("", ".func dvt(x) {x}", "the parameter or function \"dvt\""),
        (".options scale=1", "", "the option \"scale\""),
        (".subckt RES a b\nR1 a b 1\n.ends", "", "the subcircuit \"res\""),
    ] {
        let refused = run(netlist, testbench, &["tt"]).expect_err("two meanings").to_string();
        assert!(refused.contains(&format!("{circuit} {expected}")), "{refused}");
    }
    let refused = run("", "", &["tt", "ss"]).expect_err("two values").to_string();
    assert!(refused.contains("corners.lib and corners.lib both define the parameter or function \"dvt\""), "{refused}");
    for netlist in [".subckt cell a vpb!\nR1 a vpb! 1k\n.ends", ".subckt cell a\nR1 a VPB! 1k\n.ends", ".subckt cell a\nX1 a vpb! other\n.ends"] {
        let refused = run(netlist, "", &["tt"]).expect_err("a net that is not its own any more").to_string();
        assert!(refused.contains("\"vpb!\" one net in every subcircuit, but \"cell\" has a net of its own"), "{refused}");
    }
    Ok(())
}

/// ngspice 42 shows a subcircuit the parameters of the circuits that place it, before those outside every subcircuit.
/// So `vtn` of a circuit around a transistor of the library would be the threshold voltage of that transistor.
#[test]
fn a_circuit_around_a_library_device_does_not_set_its_parameters() -> Result<()> {
    let library = b".param vtn=0.5 shift=0\n.subckt nfet d g s b w=1u\n.model core nmos (vto={vtn})\nM1 d g s b core w={w}\n.ends\n";
    let run = |netlist: &str, testbench: &str| {
        let netlist = parse(&format!("title\n{netlist}\n"), Dialect::Ngspice)?;
        let job = NgspiceJob { netlist: &netlist, testbench, models: &[], analysis: &Analysis::OperatingPoint };
        let (_, _, defined) = circuit(&job, &[], "", ".op")?;
        let model = ModelFile { path: "core.lib".into(), sha256: None, section: None };
        refuse_second_meanings(&defined, &netlist, std::iter::once((&model, &library[..])))
    };
    let cell = ".subckt cell a y\nX1 y a 0 0 nfet\n.ends";
    for wrapper in [".subckt around a y VTN=0.1\nX1 a y cell\n.ends", ".subckt around a y\nX1 a y cell\nR1 a y 1k\n.param r=1 vtn=0.1\n.ends"] {
        for (netlist, testbench) in [(format!("{cell}\n{wrapper}"), ""), (cell.to_owned(), wrapper)] {
            let refused = run(&netlist, testbench).expect_err("another transistor").to_string();
            assert!(refused.contains("core.lib defines the parameter \"vtn\", and a subcircuit of the circuit"), "{refused}");
        }
    }
    // Nothing of the library is in the first one, and the names of the others are their own.
    for own in [".subckt load a b vtn=1k\nR1 a b {vtn}\n.ends", ".subckt around a y w=2u\n.param core=1\nX1 a y cell\n.ends"] {
        assert_eq!(run(&format!("{cell}\n{own}"), ""), Ok(()), "{own}");
    }
    Ok(())
}

/// ngspice 42 connects a net or port `b` of a library subcircuit to the net that the circuit makes global, and not to
/// the net on the line that places it.
#[test]
fn a_global_net_is_not_one_that_the_library_has_for_itself() -> Result<()> {
    let library = b".lib tt\n.model other r\n.subckt nfet d g s b w=1u\nM1 d g ss b core w = {w}\nRs ss s 1\nR0 s 0 1\nRg s gnd 1\n\
        .subckt inner a\nR1 a 0 1\n.ends\nB1 d s i=v(deep,s)*1\nE1 x1 s vol=\'v(net_e)\'\nF1 x2 s vol=\'v(net_f)\'\n\
        G1 x3 s cur=\'v(net_g)\'\nH1 x4 s vol=\'v(net_h)\'\n.ends\n.endl\n\
        .lib ss\n.subckt only_ss q\nR1 q 0 1\n.ends\n.endl\n";
    let run = |global: &str| {
        let netlist = parse(&format!("title\n.global {global}\nR1 vdd 0 1k\n"), Dialect::Ngspice)?;
        let job = NgspiceJob { netlist: &netlist, testbench: "", models: &[], analysis: &Analysis::OperatingPoint };
        let (_, _, defined) = circuit(&job, &[], "", ".op")?;
        let model = ModelFile { path: "core.lib".into(), sha256: None, section: Some("tt".into()) };
        refuse_second_meanings(&defined, &netlist, std::iter::once((&model, &library[..])))
    };
    for net in ["b", "SS", "deep", "net_e", "net_f", "net_g", "net_h"] {
        let refused = run(&format!("vdd {net}")).expect_err("a net of the library").to_string();
        let expected = format!("the circuit makes {:?} one net in every subcircuit, but core.lib has a subcircuit", net.to_ascii_lowercase());
        assert!(refused.contains(&expected), "{refused}");
    }
    for net in ["vdd", "0", "gnd", "q", "w", "other", "nfet"] {
        assert_eq!(run(net), Ok(()), "{net}");
    }
    Ok(())
}

/// `.global gnd` in a library says what is so anyway. The port `gnd` of a cell in it is a reason to refuse a circuit.
#[test]
fn the_ground_of_a_library_is_that_of_the_circuit() -> Result<()> {
    let folder = std::env::temp_dir().join(format!("siliconcraft ground {}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("cells.lib");
    std::fs::write(&path, ".lib tt\n.global GND 0\n.subckt inv a y vdd gnd\nR1 y gnd 1\n.ends\n.endl\n").unwrap();
    let models = [ModelFile { path, sha256: None, section: Some("tt".into()) }];
    let run = |circuit: &str| {
        let netlist = parse(&format!("title\n{circuit}\n"), Dialect::Ngspice)?;
        check_ngspice(&NgspiceJob { netlist: &netlist, testbench: "V1 a gnd 1", models: &models, analysis: &Analysis::OperatingPoint })
    };
    let results = [
        ".subckt cell a y\nX1 a y y gnd inv\nR1 a gnd 1k\nR2 y 0 1k\n.ends\nX1 a y cell",
        ".subckt cell a y gnd\nX1 a y y gnd inv\nR1 a 0 1k\n.ends\nX1 a y 0 cell",
        ".subckt cell a y vss\nX1 a y y vss inv\n.ends\nX1 a y vss cell",
    ]
    .map(run);
    std::fs::remove_dir_all(folder).unwrap();
    assert_eq!(results[..2], [Ok(()), Ok(())]);
    let refused = results[2].as_ref().expect_err("another net").to_string();
    assert!(refused.contains("of the netlist: \"X1 a y y vss inv\" connects \"vss\" to the port \"gnd\" of \"inv\""), "{refused}");
    Ok(())
}

/// The port that ngspice 42 does not see can be in any text, and the refusal says where.
#[test]
fn a_card_that_ngspice_reads_differently_is_refused_in_every_text() {
    let folder = std::env::temp_dir().join(format!("siliconcraft cards {}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("cells.lib");
    let run = |library: &str, circuit: &str, testbench: &str| {
        std::fs::write(&path, library).unwrap();
        let netlist = parse(&format!("title\n{circuit}\n"), Dialect::Ngspice)?;
        let models = [ModelFile { path: path.clone(), sha256: None, section: None }];
        check_ngspice(&NgspiceJob { netlist: &netlist, testbench, models: &models, analysis: &Analysis::OperatingPoint })
    };
    let cell = |ports: &str| format!("* cells\n.subckt load {ports}\nR1 p gnd 1k\n.ends load");
    let results = [
        run(&cell("p,gnd"), "X1 y vss load", ""),
        run(&cell("p w=1 gnd"), "X1 y vss load", ""),
        run(&cell("p, gnd w=1"), "X1 y vss load", ""),
        run("", "R1 y 0 1", &format!("X1 y vss load\n{}", cell("p\tw=1\n+ gnd"))),
        run(&cell("p"), "X1 y vss load", ""),
        run(&cell("p gnd"), "X1 y 0 load", ".model 1m r"),
        run(&cell("p, gnd\n+ params: w=1 ; note"), "X1 y 0 load w=2", ".global vdd\nX2 (y,gnd) load"),
    ];
    std::fs::remove_dir_all(&folder).unwrap();
    let library = path.display().to_string();
    let expected = [
        format!("line 2 of {library}: \".subckt load p,gnd\": \"p,gnd\": ngspice 42 does not split this card at a comma"),
        format!("line 2 of {library}: \".subckt load p w=1 gnd\": \"gnd\" behind the parameter \"w\""),
        "line 1 of the netlist: \"X1 y vss load\" connects \"vss\" to the port \"gnd\" of \"load\"".to_owned(),
        "line 3 of the testbench: \".subckt load p w=1  gnd\": \"gnd\" behind the parameter \"w\"".to_owned(),
        "line 1 of the netlist: \"X1 y vss load\": the number of nets is 2, but the number of ports of \"load\" is 1".to_owned(),
        "line 1 of the testbench: ngspice 42 takes the model name \"1m\" on an element for a number".to_owned(),
    ];
    for (result, expected) in results.iter().zip(expected) {
        let refused = result.as_ref().expect_err(&expected).to_string();
        assert!(refused.contains(&expected), "{refused}");
    }
    assert_eq!(results[6], Ok(()));
}

#[test]
fn reads_only_the_documented_version_line() {
    let banner =
        |version: &str| format!("******\n** ngspice-{version} : Circuit level simulation program\n** The U. C. Berkeley CAD Group\n******\n");
    for known in ["26", "42", "43.2", "44+"] {
        assert_eq!(version(&banner(known)), Some(known.to_owned()));
        assert_eq!(version(&banner(known).replace('\n', "\r\n")), Some(known.to_owned()));
    }
    for unknown in ["", "x", "42-beta", "42.", ".1", "+", "4 2"] {
        assert_eq!(version(&banner(unknown)), None, "{unknown:?}");
    }
    assert_eq!(version("ngspice-42"), None);
    assert_eq!(version(&banner("42").repeat(2)), None, "two versions leave a doubt");
}

#[test]
fn lines_of_the_log_that_spoil_the_result() {
    let problems = [
        "Error on line 5 or its substitute:",
        "ERROR: fatal error in ngspice, exit(1)",
        "doAnalyses: TRAN:  Timestep too small; time = 1.2e-09, timestep = 1.25e-20: trouble with node \"out\"",
        "Warning: singular matrix:  check node x1.n2",
        "No convergence in DC operating point",
        "run simulation(s) aborted",
        "doAnalyses: iteration limit reached",
        "tran simulation(s) failed",
        "could not find a valid modelname",
        "Warning: Could not set temperature to 27 100",
        "Simulation interrupted due to error!",
        // The raw file holds zeros for it.
        "Warning: unrecognized variable - @m9[id]",
        "simulation failed at time step 12",
    ];
    for line in problems {
        assert_eq!(classify(line), Notice::Problem, "{line:?}");
    }
    let warnings = [
        "Warning: Dynamic gmin stepping failed",
        "Note: Starting source stepping",
        "Warning: v1: no DC value, transient time 0 value used",
        "unrecognized parameter (foo) - ignored",
    ];
    for line in warnings {
        assert_eq!(classify(line), Notice::Warning, "{line:?}");
    }
    let harmless =
        ["", "Doing analysis at TEMP = 27.000000", "No. of Data Rows : 58", "error   1.8", "x1.error\t-2.5e-12", "err_amp ready", "Total errors: 0"];
    for line in harmless {
        assert_eq!(classify(line), Notice::Nothing, "{line:?}");
    }
    assert_eq!(classify("Error: 5"), Notice::Problem);
}

proptest! {
    /// A simulator adds the step again and again, so its points are off by rounding. The sweep that
    /// it gives is accepted, and refused without its first or its last point. The number of steps is
    /// known without a division here: `steps` whole ones and `part` hundredths of another.
    #[test]
    fn a_dc_sweep_is_accepted_only_whole(start in -5000_i64..5000, step in 1_i64..500, steps in 0_i64..400, part in 0_i64..100) {
        prop_assume!(steps > 0 || part > 0);
        // In units of 1e-5.
        let decimal = |value: i64| format!("{value}e-5");
        let (low, by) = (start * 100, step * 100);
        let plan = Plan::new(&dc("V1", &decimal(low), &decimal(low + by * steps + step * part), &decimal(by)))?;
        let by: f64 = decimal(by).parse()?;
        let mut value: f64 = decimal(low).parse()?;
        let mut points = vec![value];
        for _ in 0..steps {
            value += by;
            points.push(value);
        }
        let check = |points: &[f64]| plan.check(&real(Quantity::Voltage, points));
        prop_assert_eq!(check(&points), Ok(()));
        prop_assert!(check(&points[1..]).is_err() && check(&points[..points.len() - 1]).is_err());
    }

    /// The same for frequencies, with the points on the decades or spread from start to stop.
    #[test]
    fn an_ac_sweep_is_accepted_only_whole(points_per_decade in 1_u32..200, start in 1_u32..1000, factor in 1.01_f64..1e6) {
        let low = f64::from(start);
        let high: f64 = format!("{:.6}", low * factor).parse()?;
        let plan = Plan::new(&ac(points_per_decade, &start.to_string(), &format!("{high:.6}")))?;
        let check = |points: &[f64]| {
            plan.check(&plot(Some(Quantity::Frequency), points, Values::Complex(vec![Complex::default(); points.len()])))
        };
        let ratio = 10_f64.powf(1.0 / f64::from(points_per_decade));
        prop_assume!(high >= low * ratio * 1.000001);
        let grid: Vec<f64> = std::iter::successors(Some(low), |value| Some(value * ratio)).take_while(|value| *value <= high).collect();
        prop_assert_eq!(check(&grid), Ok(()));
        prop_assert!(check(&grid[1..]).is_err() && check(&grid[..grid.len() - 1]).is_err());
        let steps = grid.len() - 1;
        let spread: Vec<f64> = (0..=steps).map(|step| low * (high / low).powf(step as f64 / steps as f64)).collect();
        prop_assert_eq!(check(&spread), Ok(()));
        prop_assert!(check(&spread[1..]).is_err() && check(&spread[..steps]).is_err());
    }
}
