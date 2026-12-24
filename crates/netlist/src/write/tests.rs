use proptest::prelude::*;
use proptest::sample::select;

use super::*;
use crate::{AcStimulus, Directive, FrequencySpacing, Stimulus, Sweep, TimeFunction, parse};

const DIALECTS: [Dialect; 3] = [Dialect::Spice3, Dialect::Ngspice, Dialect::Cdl];

fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_owned).collect()
}

fn resistor(name: &str, nets: &str, value: &str) -> DeviceInstance {
    DeviceInstance {
        name: name.into(),
        element: 'R',
        terminals: words(nets),
        value: Some(value.into()),
        model: None,
        parameters: Vec::new(),
        stimulus: None,
    }
}

/// ngspice reads both names as one net, so nothing has to be changed for it.
#[test]
fn a_netlist_keeps_the_names_it_has_for_the_ground() -> Result<()> {
    let cards = [
        ".global gnd",
        ".subckt inv a GND",
        "R1 a gnd 1",
        "R2 a 0 1",
        ".ends inv",
        "R1 b Gnd 1",
        "X1 b gnd inv",
        "X2 b 0 inv",
        ".save v(gnd) v(b,GND) v(0)",
        ".ic v(gnd)=0",
        ".nodeset v(0)=0",
    ];
    let text = format!("title\n{}\n.end\n", cards.join("\n"));
    assert_eq!(write(&parse(&text, Dialect::Ngspice)?, Dialect::Ngspice)?, text);
    Ok(())
}

fn example() -> Netlist {
    let mos = DeviceInstance {
        name: "M1".into(),
        element: 'M',
        terminals: words("y a vss vss"),
        value: None,
        model: Some("nch".into()),
        parameters: vec![("w".into(), "1u".into()), ("l".into(), "{2 * lmin}".into())],
        stimulus: None,
    };
    let diode = DeviceInstance { name: "D1".into(), element: 'D', value: None, model: Some("dio".into()), ..resistor("", "vss a", "") };
    let half = Subcircuit {
        name: "half".into(),
        ports: words("a y vss"),
        parameters: vec![("n".into(), "2".into())],
        local_parameters: vec![("lmin".into(), "0.13u".into()), ("w".into(), "'n * lmin'".into())],
        models: Vec::new(),
        devices: vec![mos, diode],
        instances: Vec::new(),
    };
    let x1 = SubcircuitInstance {
        name: "X1".into(),
        subcircuit: "half".into(),
        connections: words("in out 0"),
        parameters: vec![("n".into(), "3".into())],
    };
    Netlist {
        title: String::new(),
        includes: vec!["models/a.sp".into(), "my models/b.sp".into()],
        parameters: vec![("n".into(), "{k}".into()), ("k".into(), "3".into())],
        subcircuits: vec![half],
        devices: vec![resistor("R1", "out 0", "10k")],
        instances: vec![x1],
        ..Netlist::default()
    }
}

/// The example with one of each card that CDL does not have.
fn testbench() -> Netlist {
    let ac = AcStimulus { magnitude: "1".into(), phase: "0".into() };
    let sine =
        TimeFunction::Sine { offset: "0.9".into(), amplitude: "{a}".into(), frequency: Some("1meg".into()), delay: None, damping: None, phase: None };
    let source = |name: &str, nets: &str, stimulus| DeviceInstance { value: None, stimulus: Some(stimulus), ..resistor(name, nets, "") };
    let supply = DeviceInstance { element: 'V', ..source("V1", "vdd 0", Stimulus { dc: Some("1.8".into()), ..Stimulus::default() }) };
    let input = DeviceInstance { element: 'I', ..source("I1", "0 in", Stimulus { dc: None, ac: Some(ac), function: Some(sine) }) };
    let model = |name: &str| Model { name: name.into(), kind: "nmos".into(), parameters: vec![("vto".into(), "0.4".into())] };
    let sweep = Sweep { source: "V1".into(), start: "0".into(), stop: "1.8".into(), step: "10m".into() };
    let mut netlist = example();
    netlist.globals = words("vdd vss!");
    netlist.models = vec![model("nch"), Model { parameters: Vec::new(), ..model("other") }];
    netlist.subcircuits[0].models = vec![model("nch")];
    netlist.devices.extend([supply, input]);
    netlist.directives = vec![
        Directive::OperatingPoint,
        Directive::DcSweep { inner: sweep, outer: None },
        Directive::Save(words("v(a,b) all")),
        Directive::InitialConditions(vec![("out".into(), "0".into()), ("x1.n".into(), "{a}".into())]),
        Directive::Temperature("27".into()),
        Directive::Options(vec![("reltol".into(), Some("1e-4".into())), ("noacct".into(), None)]),
    ];
    netlist
}

#[test]
fn a_testbench_has_one_exact_form() -> Result<()> {
    let expected = "
.include models/a.sp
.include \"my models/b.sp\"
.param n={k}
.param k=3
.global vdd
.global vss!
.model nch nmos vto=0.4
.model other nmos
.subckt half a y vss n=2
.param lmin=0.13u
.param w='n * lmin'
.model nch nmos vto=0.4
M1 y a vss vss nch w=1u l={2 * lmin}
D1 vss a dio
.ends half
R1 out 0 10k
V1 vdd 0 DC 1.8
I1 0 in AC 1 0 SIN(0.9 {a} 1meg)
X1 in out 0 half n=3
.op
.dc V1 0 1.8 10m
.save v(a,b) all
.ic v(out)=0 v(x1.n)={a}
.temp 27
.options reltol=1e-4 noacct
.end
";
    let netlist = testbench();
    assert_eq!(write(&netlist, Dialect::Ngspice)?, expected);
    assert_eq!(parse(expected, Dialect::Ngspice)?, netlist);

    // SPICE3 has neither global nets nor .temp, and CDL has none of all this.
    let refused = |netlist: &Netlist, dialect, reason: &str| {
        let refusal = write(netlist, dialect).expect_err(reason).to_string();
        assert!(refusal.contains(reason), "{reason:?} gave {refusal}");
    };
    refused(&netlist, Dialect::Spice3, "global net \"vdd\": SPICE3 has no .global card");
    let mut spice3 = Netlist { globals: Vec::new(), ..netlist.clone() };
    refused(&spice3, Dialect::Spice3, ".temp: SPICE3 has no .temp card");
    spice3.directives.remove(4);
    assert_eq!(parse(&write(&spice3, Dialect::Spice3)?, Dialect::Spice3)?, spice3);
    let only = |change: fn(&mut Netlist, Netlist)| {
        let mut only = Netlist::default();
        change(&mut only, netlist.clone());
        only
    };
    refused(&only(|n, from| n.globals = from.globals), Dialect::Cdl, "global net \"vdd\": the card \".global\" is not read in CDL");
    refused(&only(|n, from| n.models = from.models), Dialect::Cdl, "model \"nch\" in the main circuit: the card \".model\" is not read in CDL");
    refused(
        &only(|n, from| n.subcircuits = from.subcircuits),
        Dialect::Cdl,
        "model \"nch\" in subcircuit \"half\": the card \".model\" is not read in CDL",
    );
    refused(&only(|n, from| n.directives = from.directives), Dialect::Cdl, ".op: the card \".op\" is not read in CDL");
    refused(&only(|n, from| n.devices = from.devices), Dialect::Cdl, "\"V1\" in the main circuit: \"V1\" would be a V or I source");
    Ok(())
}

#[test]
fn each_dialect_has_one_exact_form() -> Result<()> {
    let body = "\
.include models/a.sp
.include \"my models/b.sp\"
.param n={k}
.param k=3
.subckt half a y vss n=2
.param lmin=0.13u
.param w='n * lmin'
M1 y a vss vss nch w=1u l={2 * lmin}
D1 vss a dio
.ends half
R1 out 0 10k
";
    let mut netlist = example();
    assert_eq!(write(&netlist, Dialect::Cdl)?, format!("{body}X1 in out 0 / half n=3\n"));
    netlist.title = "Half a gate".into();
    for dialect in [Dialect::Spice3, Dialect::Ngspice] {
        assert_eq!(write(&netlist, dialect)?, format!("Half a gate\n{body}X1 in out 0 half n=3\n.end\n"));
    }
    assert_eq!(write(&Netlist::default(), Dialect::Spice3)?, "\n.end\n");
    assert_eq!(write(&Netlist::default(), Dialect::Cdl)?, "");
    Ok(())
}

/// The stimulus of `I1` in the testbench.
fn stimulus(netlist: &mut Netlist) -> &mut Stimulus {
    netlist.devices[2].stimulus.as_mut().unwrap()
}

/// A pulse with a gap in its arguments, unless there is a delay.
fn pulse(rise: Option<&str>, delay: Option<&str>) -> TimeFunction {
    let owned = |text: Option<&str>| text.map(str::to_owned);
    let (initial, pulsed) = ("0".into(), "1".into());
    TimeFunction::Pulse { initial, pulsed, delay: owned(delay), rise: owned(rise), fall: None, width: None, period: None }
}

/// One change to a netlist that can be written, and what the refusal must name.
#[test]
fn what_would_not_read_back_is_refused_by_name() {
    type Change = fn(&mut Netlist);
    let changes: [(Change, &str); 45] = [
        (|n| n.title = "a\nb".into(), "title: the title has a control character"),
        (|n| n.title = "a\r".into(), "title: the title has a control character"),
        (|n| n.title = "\u{feff}a".into(), "title: the title has a control character"),
        (|n| n.title = ".subckt a".into(), "title: SPICE reads the first line as the title"),
        (|n| n.includes[0] = "a\nb".into(), "include \"a\\nb\": the line has a control character"),
        (|n| n.includes[0] = "a'\"b".into(), "include \"a'\\\"b\": .include takes one path"),
        (|n| n.includes[0].clear(), "include \"\": .include takes one path"),
        (|n| n.parameters[0].0 = "a.b".into(), "parameter \"a.b\" in the main circuit: the parameter name \"a.b\" is not made of"),
        (|n| n.parameters[0].0 = "K".into(), "parameter \"k\" in the main circuit: the parameter \"k\" is defined twice"),
        (|n| n.subcircuits[0].local_parameters[1].0 = "N".into(), "parameter \"N\" in subcircuit \"half\": the parameter \"N\" is defined twice"),
        (|n| n.devices[0].name = "R 1".into(), "\"R 1\" in the main circuit"),
        (|n| n.devices[0].name = "C1".into(), "\"C1\" in the main circuit: \"C1 out 0 10k\" would not read back"),
        (|n| n.devices[0].name = "E1".into(), "\"E1\" in the main circuit: \"E1\" is not an M"),
        (|n| n.devices[0].name = "V1".into(), "\"V1\" in the main circuit: \"V1 out 0 10k\" would not read back"),
        (|n| n.devices[0].stimulus = Some(Stimulus::default()), "\"R1 out 0 10k\" would not read back"),
        (|n| n.devices[1].stimulus = None, "\"V1 vdd 0\" would not read back"),
        (|n| n.devices[1].value = Some("5".into()), "\"V1\" in the main circuit: \"V1\": a second DC value"),
        (|n| n.devices[1].model = Some("AC".into()), "\"V1 vdd 0 AC DC 1.8\" would not read back"),
        (|n| n.devices[1].parameters = vec![("m".into(), "2".into())], "the parameter \"m\" of a source"),
        (|n| n.devices[1].element = 'I', "\"V1 vdd 0 DC 1.8\" would not read back"),
        (|n| n.devices[1].terminals.push("b".into()), "\"V1\" in the main circuit: \"V1\": a second DC value"),
        (|n| stimulus(n).dc = Some("AC".into()), "the DC value should be a number"),
        (|n| stimulus(n).dc = Some("1 AC 2".into()), "\"I1\" in the main circuit"),
        (|n| stimulus(n).ac = Some(AcStimulus { magnitude: "vdd".into(), phase: "0".into() }), "\"vdd\" is not a number; put a parameter in braces"),
        (|n| stimulus(n).function = Some(pulse(Some("1n"), None)), "\"I1 0 in AC 1 0 PULSE(0 1 1n)\" would not read back"),
        (|n| n.globals[0] = "a b".into(), "global net \"a b\": \".global a b\" would not read back"),
        (|n| n.models[0].kind = "xnor".into(), "model \"nch\" in the main circuit: \"xnor\", the kind of the model"),
        (|n| n.models[0].name = "5".into(), "model \"5\" in the main circuit: the number \"5\" stands where a model name"),
        (|n| n.models[1].name = "NCH".into(), "model \"NCH\" in the main circuit: the model \"NCH\" is defined twice"),
        (|n| n.models[0].parameters[0].1 = "1 2".into(), "model \"nch\" in the main circuit"),
        (|n| n.directives[2] = Directive::Save(words("v(a, b)")), ".save: \".save v(a, b)\" would not read back"),
        (|n| n.directives.push(Directive::Options(Vec::new())), ".options: .options names no option"),
        (|n| n.directives.push(Directive::Options(vec![("TEMP".into(), Some("1".into()))])), "the option temp is set twice"),
        (|n| n.devices[0].element = 'r', "\"R1\" in the main circuit"),
        (|n| n.devices[0].value = Some("big".into()), "would not read back"),
        (|n| n.devices[0].terminals.push("x".into()), "\"R1\" in the main circuit"),
        (|n| n.devices.push(resistor("r1", "a b", "1")), "\"r1\" in the main circuit: the element name \"r1\" is used twice"),
        (|n| n.instances[0].name = "Y1".into(), "\"Y1\" in the main circuit"),
        (|n| n.instances[0].connections[0].clear(), "\"X1\" in the main circuit"),
        (|n| n.subcircuits[0].name = "a b".into(), "subcircuit \"a b\""),
        (|n| n.subcircuits[0].ports[1] = "A".into(), "subcircuit \"half\": subcircuit \"half\" has port \"A\" twice"),
        (|n| n.subcircuits.push(n.subcircuits[0].clone()), "subcircuit \"half\": subcircuit \"half\" is defined twice"),
        (|n| n.subcircuits[0].devices[0].model = None, "\"M1\" in subcircuit \"half\""),
        (|n| n.subcircuits[0].devices[0].parameters[0].1 = "1 2".into(), "\"M1\" in subcircuit \"half\""),
        (|n| n.subcircuits[0].devices[0].terminals[0] = "a\r\nR9".into(), "\"M1\" in subcircuit \"half\": the line has a control character"),
    ];
    for (change, place) in changes {
        let mut netlist = testbench();
        change(&mut netlist);
        let refusal = write(&netlist, Dialect::Ngspice).expect_err(place).to_string();
        assert!(refusal.starts_with("netlist::write ") && refusal.contains(place), "{place:?} gave {refusal}");
    }
    let titled = Netlist { title: "a".into(), ..Netlist::default() };
    assert!(write(&titled, Dialect::Cdl).is_err_and(|refusal| refusal.to_string().contains("no title line")));
}

/// Names and values: mostly plain, sometimes text that breaks a line.
fn text(plain: &'static [&'static str], nasty: u32) -> impl Strategy<Value = String> + Clone {
    let odd = select(vec![
        "", " ", "a b", " a", "a ", "a\nb", "a\r", "a\tb", "+", "*", "/", "//", ";", "$", "$a", "a$", "a;", "=", "a=b", "{a}", "{a b}", "{", "'a b'",
        "'", "\"", "(", ",", "\\", "a:", "0", "1", "-1k", "10A", "é", "\u{feff}", ".", ".end", "off", "R1", "M1", "a.b", "A",
    ]);
    prop_oneof![1000 - nasty => select(plain).prop_map(str::to_owned), nasty => prop_oneof![odd.prop_map(str::to_owned), "[ -~]{0,3}"]]
}

fn list(item: impl Strategy<Value = String> + Clone, count: impl Into<prop::collection::SizeRange>) -> impl Strategy<Value = Vec<String>> {
    prop::collection::vec(item, count)
}

fn parameters(nasty: u32) -> impl Strategy<Value = Vec<(String, String)>> {
    let values = text(&["1u", "2", "wn", "{a + {b}}", "'a * 2'"], nasty);
    (0_usize..3, values.clone(), values, text(&["w"], nasty), text(&["l"], nasty))
        .prop_map(|(count, a, b, w, l)| [(w, a), (l, b)].into_iter().take(count).collect())
}

/// What `.param` cards define. The names differ from those of `parameters`, as they must in one circuit.
fn definitions(nasty: u32) -> impl Strategy<Value = Vec<(String, String)>> {
    let values = text(&["1u", "x", "{a + {b}}", "'a * 2'", "2*w"], nasty);
    prop::collection::vec((text(&["p"], nasty), values), 0..3)
        .prop_map(|parameters| parameters.into_iter().enumerate().map(|(at, (name, value))| (format!("{name}{at}"), value)).collect())
}

/// One spelling of each net, so that CDL accepts them.
const NETS: &[&str] = &["a", "b", "c", "d", "0", "VDD", "n$1", "x1.n", "bus[3]", "in+"];

fn device(nasty: u32) -> impl Strategy<Value = DeviceInstance> {
    let shape = select(vec![
        ('M', 4, false, true),
        ('Q', 3, false, true),
        ('Q', 4, false, true),
        ('D', 2, false, true),
        ('R', 2, true, false),
        ('R', 2, true, true),
        ('C', 2, false, true),
        ('L', 2, true, false),
    ]);
    let breaks = move |plain| prop::bool::weighted(f64::from(nasty) / 1000.0).prop_map(move |change| plain ^ change);
    shape.prop_flat_map(move |(element, nets, value, model)| {
        let value = (breaks(value), text(&["1", "2.5k", "{x}", "'a b'"], nasty));
        let model = (breaks(model), text(&["nch", "m.1", "Rpoly"], nasty));
        (Just(element), list(text(NETS, nasty), nets), value, model, parameters(nasty)).prop_map(|(element, terminals, value, model, parameters)| {
            let given = |(given, text): (bool, String)| given.then_some(text);
            DeviceInstance { name: String::new(), element, terminals, value: given(value), model: given(model), parameters, stimulus: None }
        })
    })
}

/// A source that ngspice has. SPICE3 does not have all of them.
fn source(nasty: u32) -> impl Strategy<Value = DeviceInstance> {
    let value = text(&["0", "1.8", "-5m", "{x}", "'a b'", "vdd"], nasty);
    let dc = prop::option::of(value.clone());
    let magnitude = text(&["1", "-5m", "{x}", "'a b'"], nasty);
    let ac = prop::option::of((magnitude, value.clone()).prop_map(|(magnitude, phase)| AcStimulus { magnitude, phase }));
    // How many of the arguments after the required ones are given. Odd text can leave a gap.
    let gap = prop::bool::weighted(f64::from(nasty) / 1000.0);
    let function = (0_usize..5, prop::collection::vec(value.clone(), 8), 0_usize..6, gap, prop::bool::ANY);
    let function = function.prop_map(|(shape, texts, count, gap, is_voltage)| {
        let mut texts = texts.into_iter();
        let mut next = || texts.next().unwrap_or_default();
        let (a, b) = (next(), next());
        let mut optional = (0..6).map(|at| (at < count && !(gap && at == 1)).then_some(next()));
        let mut given = || optional.next().flatten();
        let function = match shape {
            0 => return (None, is_voltage),
            1 => TimeFunction::Pulse { initial: a, pulsed: b, delay: given(), rise: given(), fall: given(), width: given(), period: given() },
            2 => TimeFunction::Sine { offset: a, amplitude: b, frequency: given(), delay: given(), damping: given(), phase: given() },
            3 => TimeFunction::Exponential {
                initial: a,
                pulsed: b,
                rise_delay: "1n".into(),
                rise_constant: given(),
                fall_delay: given(),
                fall_constant: given(),
            },
            _ => {
                let (repeat_from, delay) = if is_voltage { (given(), given()) } else { (None, None) };
                let points = [(Some(a), Some(b)), (given(), given())].into_iter().filter_map(|(time, value)| Some((time?, value?)));
                TimeFunction::PiecewiseLinear { points: points.collect(), repeat_from, delay }
            }
        };
        (Some(function), is_voltage)
    });
    let multiplier = prop::option::of(value);
    (list(text(NETS, nasty), 2), dc, ac, function, multiplier).prop_map(|(terminals, dc, ac, (function, is_voltage), multiplier)| DeviceInstance {
        name: String::new(),
        element: if is_voltage { 'V' } else { 'I' },
        terminals,
        value: None,
        model: None,
        parameters: multiplier.filter(|_| !is_voltage).map(|value| ("m".to_owned(), value)).into_iter().collect(),
        stimulus: Some(Stimulus { dc, ac, function }),
    })
}

fn models(nasty: u32) -> impl Strategy<Value = Vec<Model>> {
    let kind = text(&["nmos", "PMOS", "d", "r", "npn"], nasty);
    let values = text(&["54", "4.8.2", "{x}", "nch", "'a * b'"], nasty);
    let model = (text(&["nch.", "m", "Dx_"], nasty), kind, prop::collection::vec((text(&["p"], nasty), values), 0..3));
    let model = model.prop_map(|(name, kind, parameters)| Model { name, kind, parameters });
    prop::collection::vec(model, 0..3).prop_map(|mut models| {
        for (at, model) in models.iter_mut().enumerate() {
            model.name += &at.to_string();
            model.parameters.iter_mut().enumerate().for_each(|(at, (name, _))| *name += &at.to_string());
        }
        models
    })
}

/// At most one of each kind, so that nothing is set twice.
fn directives(nasty: u32) -> impl Strategy<Value = Vec<Directive>> {
    let value = text(&["0", "1n", "2.5k", "{x}", "'a b'"], nasty);
    let sweep = (text(&["V1", "temp"], nasty), value.clone(), value.clone(), value.clone());
    let sweep = sweep.prop_map(|(source, start, stop, step)| Sweep { source, start, stop, step });
    let spacing = select(vec![FrequencySpacing::Decade, FrequencySpacing::Octave, FrequencySpacing::Linear]);
    let voltages = || {
        let nets = prop::sample::subsequence(vec!["a", "x1.b", "VDD"], 1..=3);
        (nets, list(value.clone(), 3)).prop_map(|(nets, values)| nets.into_iter().map(str::to_owned).zip(values).collect::<Vec<_>>())
    };
    let option = prop::option::of(text(&["1e-4", "gear", "{x}"], nasty));
    let cards = (
        (sweep.clone(), prop::option::of(sweep)).prop_map(|(inner, outer)| Directive::DcSweep { inner, outer }),
        (spacing, value.clone(), value.clone(), value.clone()).prop_map(|(spacing, points, start, stop)| Directive::Ac {
            spacing,
            points,
            start,
            stop,
        }),
        (value.clone(), value.clone(), list(value.clone(), 0..=2), any::<bool>()).prop_map(|(step, stop, rest, use_initial_conditions)| {
            let mut rest = rest.into_iter();
            Directive::Transient { step, stop, start: rest.next(), max_step: rest.next(), use_initial_conditions }
        }),
        list(text(&["v(a)", "v(x1.a,0)", "@M1[gm]", "all", "i(V1)"], nasty), 1..4).prop_map(Directive::Save),
        voltages().prop_map(Directive::InitialConditions),
        voltages().prop_map(Directive::NodeSet),
        value.clone().prop_map(Directive::Temperature),
        (option, text(&["reltol", "method"], nasty)).prop_map(|(value, name)| Directive::Options(vec![(name, value)])),
    );
    (cards, prop::sample::subsequence((0_usize..9).collect::<Vec<_>>(), 0..=4)).prop_map(|((a, b, c, d, e, f, g, h), chosen)| {
        let all = [Directive::OperatingPoint, a, b, c, d, e, f, g, h];
        all.into_iter().enumerate().filter(|(at, _)| chosen.contains(at)).map(|(_, directive)| directive).collect()
    })
}

type Elements = (Vec<DeviceInstance>, Vec<SubcircuitInstance>);

fn elements(nasty: u32) -> impl Strategy<Value = Elements> {
    let instance = (list(text(NETS, nasty), 0..4), text(&["s0", "s1", "other"], nasty), parameters(nasty))
        .prop_map(|(connections, subcircuit, parameters)| SubcircuitInstance { name: String::new(), subcircuit, connections, parameters });
    let suffixes = list(text(&[""], nasty), 6);
    let device = prop_oneof![2 => device(nasty), 1 => source(nasty)];
    (prop::collection::vec(device, 0..4), prop::collection::vec(instance, 0..3), suffixes).prop_map(|(mut devices, mut instances, suffixes)| {
        let mut suffixes = suffixes.into_iter().zip(0..);
        for device in &mut devices {
            let (suffix, index) = suffixes.next().unwrap_or_default();
            device.name = format!("{}{index}{suffix}", device.element);
        }
        for instance in &mut instances {
            let (suffix, index) = suffixes.next().unwrap_or_default();
            instance.name = format!("x{index}{suffix}");
        }
        (devices, instances)
    })
}

fn netlists(nasty: u32) -> impl Strategy<Value = Netlist> {
    let subcircuit = (0..=NETS.len(), parameters(nasty), definitions(nasty), models(nasty), elements(nasty), text(&[""], nasty));
    let title = text(&["", "Title", "* a ; b", "+ 1", "  M1 d g"], nasty);
    let includes = list(text(&["a.sp", "a b.sp", "$X/a,b.sp", "it's", "\"q\"", "é"], nasty), 0..3);
    let circuit = (definitions(nasty), list(text(NETS, nasty), 0..3), models(nasty), elements(nasty), directives(nasty));
    (title, includes, prop::collection::vec(subcircuit, 0..3), circuit).prop_map(
        |(title, includes, subcircuits, (parameters, globals, models, (devices, instances), directives))| {
            let subcircuits = (0..).zip(subcircuits).map(|(index, (ports, defaults, local_parameters, models, (devices, instances), suffix))| {
                let ports = NETS.iter().filter(|net| **net != "0").take(ports).map(|net| (*net).to_owned()).collect();
                Subcircuit { name: format!("s{index}{suffix}"), ports, parameters: defaults, local_parameters, models, devices, instances }
            });
            Netlist { title, includes, parameters, globals, models, subcircuits: subcircuits.collect(), devices, instances, directives }
        },
    )
}

/// Leave out what a dialect does not have.
fn restrict(netlist: &mut Netlist, dialect: Dialect) {
    let circuits = netlist.subcircuits.iter_mut().map(|circuit| (&mut circuit.models, &mut circuit.devices));
    match dialect {
        Dialect::Ngspice => {}
        Dialect::Spice3 => {
            netlist.globals.clear();
            netlist.directives.retain(|directive| !matches!(directive, Directive::Temperature(_)));
            // SPICE3 takes no parameter without braces, no phase of a sine, and no repetition.
            for device in circuits.flat_map(|(_, devices)| devices).chain(&mut netlist.devices) {
                let Some(stimulus) = &mut device.stimulus else { continue };
                device.parameters.clear();
                stimulus.texts_mut().into_iter().filter(|text| *text == "vdd").for_each(|text| *text = "{vdd}".into());
                match &mut stimulus.function {
                    Some(TimeFunction::Sine { phase, .. }) => *phase = None,
                    Some(TimeFunction::PiecewiseLinear { repeat_from, delay, .. }) => (*repeat_from, *delay) = (None, None),
                    _ => {}
                }
            }
        }
        Dialect::Cdl => {
            netlist.title.clear();
            for (models, devices) in circuits.chain([(&mut netlist.models, &mut netlist.devices)]) {
                models.clear();
                devices.retain(|device| device.stimulus.is_none());
            }
            netlist.globals.clear();
            netlist.directives.clear();
        }
    }
}

proptest! {
    /// What `write` accepts reads back equal, whatever the names hold.
    #[test]
    fn written_text_reads_back_as_the_same_netlist(mut netlist in netlists(8), dialect in select(DIALECTS.to_vec()), restricted: bool) {
        if restricted {
            restrict(&mut netlist, dialect);
        }
        match write(&netlist, dialect) {
            Ok(text) => {
                prop_assert_eq!(&parse(&text, dialect)?, &netlist, "{}", text);
                prop_assert_eq!(write(&netlist, dialect)?, text);
            }
            Err(Refusal::Invalid { what, .. } | Refusal::Unsupported { what, .. }) => prop_assert_eq!(what, "netlist::write"),
            Err(refusal) => prop_assert!(false, "{refusal}"),
        }
    }

    /// Ordinary netlists are written, so the property above is not empty.
    #[test]
    fn ordinary_netlists_are_accepted(mut netlist in netlists(0), dialect in select(DIALECTS.to_vec())) {
        restrict(&mut netlist, dialect);
        let text = write(&netlist, dialect)?;
        prop_assert_eq!(parse(&text, dialect)?, netlist, "{}", text);
    }
}
