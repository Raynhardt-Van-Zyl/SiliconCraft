use proptest::prelude::*;
use proptest::sample::select;

use super::*;
use crate::parse;

const DIALECTS: [Dialect; 3] = [Dialect::Spice3, Dialect::Ngspice, Dialect::Cdl];

fn words(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_owned).collect()
}

fn resistor(name: &str, nets: &str, value: &str) -> DeviceInstance {
    DeviceInstance { name: name.into(), element: 'R', terminals: words(nets), value: Some(value.into()), model: None, parameters: Vec::new() }
}

fn example() -> Netlist {
    let mos = DeviceInstance {
        name: "M1".into(),
        element: 'M',
        terminals: words("y a vss vss"),
        value: None,
        model: Some("nch".into()),
        parameters: vec![("w".into(), "1u".into()), ("l".into(), "{2 * lmin}".into())],
    };
    let diode =
        DeviceInstance { name: "D1".into(), element: 'D', terminals: words("vss a"), value: None, model: Some("dio".into()), parameters: Vec::new() };
    let half = Subcircuit {
        name: "half".into(),
        ports: words("a y vss"),
        parameters: vec![("n".into(), "2".into())],
        local_parameters: vec![("lmin".into(), "0.13u".into()), ("w".into(), "'n * lmin'".into())],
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
    }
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

/// One change to a netlist that can be written, and what the refusal must name.
#[test]
fn what_would_not_read_back_is_refused_by_name() {
    type Change = fn(&mut Netlist);
    let changes: [(Change, &str); 25] = [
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
        (|n| n.devices[0].name = "V1".into(), "\"V1\" in the main circuit: \"V1\" is not an M"),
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
        let mut netlist = example();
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
            DeviceInstance { name: String::new(), element, terminals, value: given(value), model: given(model), parameters }
        })
    })
}

type Elements = (Vec<DeviceInstance>, Vec<SubcircuitInstance>);

fn elements(nasty: u32) -> impl Strategy<Value = Elements> {
    let instance = (list(text(NETS, nasty), 0..4), text(&["s0", "s1", "other"], nasty), parameters(nasty))
        .prop_map(|(connections, subcircuit, parameters)| SubcircuitInstance { name: String::new(), subcircuit, connections, parameters });
    let suffixes = list(text(&[""], nasty), 6);
    (prop::collection::vec(device(nasty), 0..4), prop::collection::vec(instance, 0..3), suffixes).prop_map(
        |(mut devices, mut instances, suffixes)| {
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
        },
    )
}

fn netlists(nasty: u32) -> impl Strategy<Value = Netlist> {
    let subcircuit = (0..=NETS.len(), parameters(nasty), definitions(nasty), elements(nasty), text(&[""], nasty));
    let title = text(&["", "Title", "* a ; b", "+ 1", "  M1 d g"], nasty);
    let includes = list(text(&["a.sp", "a b.sp", "$X/a,b.sp", "it's", "\"q\"", "é"], nasty), 0..3);
    let circuit = (definitions(nasty), elements(nasty));
    (title, includes, prop::collection::vec(subcircuit, 0..3), circuit).prop_map(
        |(title, includes, subcircuits, (parameters, (devices, instances)))| {
            let subcircuits = (0..).zip(subcircuits).map(|(index, (ports, defaults, local_parameters, (devices, instances), suffix))| {
                let ports = NETS.iter().filter(|net| **net != "0").take(ports).map(|net| (*net).to_owned()).collect();
                Subcircuit { name: format!("s{index}{suffix}"), ports, parameters: defaults, local_parameters, devices, instances }
            });
            Netlist { title, includes, parameters, subcircuits: subcircuits.collect(), devices, instances }
        },
    )
}

proptest! {
    /// What `write` accepts reads back equal, whatever the names hold.
    #[test]
    fn written_text_reads_back_as_the_same_netlist(netlist in netlists(25), dialect in select(DIALECTS.to_vec())) {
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
        if dialect == Dialect::Cdl {
            netlist.title.clear();
        }
        let text = write(&netlist, dialect)?;
        prop_assert_eq!(parse(&text, dialect)?, netlist, "{}", text);
    }
}
