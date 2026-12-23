use proptest::prelude::*;
use proptest::sample::{Index as Pick, select};

use super::*;
use crate::read::tests::{everything, spef};
use crate::{Capacitor, Connection, NetParasitics, Port, Resistor, read_spef};

#[test]
fn a_file_has_one_exact_form() -> Result<()> {
    let text = r#"
*NAME_MAP
*1 VDD
*2 vcc
*3 vss
*4 gnd2
*5 top/in
*6 bus[3]
*7 u1/M\-1
*8 u2
*POWER_NETS *1 *2
*GROUND_NETS *3 *4
*PORTS
*5 I
*6 B *C 1.5 -2 *L 0.002 *S 0.1 0.2 0.25 0.75 *D BUFX2

*D_NET *5 0.0105 *V 90
*CONN
*P *5 I *D pad
*I *7:G I *C 3 4 *L 0.0000123434
*I *8:VDD O *S 0 1
*N *5:2 *C 5 6
*CAP
1 *5:2 0.01
12 *7:G *6:7 0.001
*RES
1 *5 *5:2 0.0125
2 *5:2 *7:G 0.001
*END

*D_NET *6 1
*CONN
*P *6 B
*CAP
9 *6:7 *7:G 0.001
*END
"#;
    assert_eq!(write_spef(&everything())?, spef(text));
    assert_eq!(read_spef(&spef(text))?, everything());
    Ok(())
}

/// One change to a file that can be written, and what the refusal must say.
#[test]
fn what_would_not_read_back_is_refused_by_name() {
    type Change = fn(&mut Parasitics);
    let changes: [(Change, &str); 34] = [
        (|p| p.nets.clear(), "there are no nets"),
        (|p| p.header.design = "a\"b".into(), "header: \"a\\\"b\" has a double quote"),
        (|p| p.header.date = "a\nb".into(), "header: \"a\\nb\" has a double quote or a control character"),
        (|p| p.header.design_flow.clear(), "header: the design flow has no text"),
        (|p| p.header.divider = '-', "header: '-' is not a divider"),
        (|p| p.header.bus_delimiters = ":".into(), "read in two ways"),
        (|p| p.header.capacitance.unit = Unit::Ohm, "header: OHM is not a unit for *C_UNIT"),
        (|p| p.header.time.multiplier = "0".into(), "header: the unit multiplier \"0\" is not positive"),
        (|p| p.header.inductance.multiplier = "1.0".into(), "header: \"1.0\" is not a canonical decimal"),
        (|p| p.header.capacitance.multiplier = "3".into(), "port \"bus[3]\": \"2\" has no exact decimal in units of 3 PF"),
        (|p| p.header.divider = '.', "the name \"top/in\" would read back as \"top\\\\/in\""),
        (|p| p.power_nets[0] = "a b".into(), "header: the name \"a b\" is not printable ASCII"),
        (|p| p.ports[0].name = "a:b".into(), "the pin delimiter in it"),
        (|p| p.ports[0].attributes.load = Some("x".into()), "port \"top/in\": \"x\" is not a canonical decimal"),
        (|p| p.ports[1].attributes.cell = Some("".into()), "port \"bus[3]\": a name is empty"),
        (|p| p.nets[0].net = "a-b".into(), "net \"a-b\": the name \"a-b\" would read back as \"a\\\\-b\""),
        (|p| p.nets[1].net = "top/in".into(), "net \"top/in\": the net has two *D_NET sections"),
        (|p| p.nets[0].total_capacitance = "1e3".into(), "net \"top/in\": \"1e3\" is not a canonical decimal"),
        (|p| p.nets[0].connections[0].node = Node::Internal { net: "top/in".into(), index: 1 }, "neither a port nor a pin"),
        (|p| p.nets[0].connections[2].node = Node::Pin { instance: "u".into(), pin: "a:b".into() }, "the pin delimiter in it"),
        (|p| p.nets[0].connections[1].node = Node::Pin { instance: "top/in".into(), pin: "2".into() }, "also a node of the net"),
        (|p| p.nets[1].connections[0] = p.nets[0].connections[1].clone(), "net \"bus[3]\", connection u1/M\\-1:G: the port or pin is in *CONN twice"),
        (|p| p.nets[0].connections[1].attributes.coordinates = Some(Coordinates { x: "1".into(), y: "+1".into() }), "connection u1/M\\-1:G: \"+1\""),
        (|p| p.nets[0].locations[0].1.x = "".into(), "net \"top/in\": \"\" is not a canonical decimal"),
        (|p| p.nets[0].capacitors[0].value = "1:2:3".into(), "net \"top/in\", capacitor 1: \"1:2:3\" is not a canonical decimal"),
        (|p| p.nets[0].capacitors[0].node = Node::Port("bus[3]".into()), "capacitor 1: \"bus[3]\" is neither a node of this net"),
        (|p| p.nets[0].capacitors[1].to = Some(Node::Pin { instance: "q".into(), pin: "1".into() }), "\"q:1\" reads as an internal node"),
        (|p| p.nets[0].resistors[0].b = Node::Internal { net: "bus[3]".into(), index: 7 }, "resistor 1: \"bus[3]:7\" is neither a node of this net"),
        (|p| p.nets[0].resistors[1].value = "-0".into(), "net \"top/in\", resistor 2: \"-0\" is not a canonical decimal"),
        (|p| p.nets[0].resistors[1].a = Node::Port("\u{e9}".into()), "is not printable ASCII"),
        (
            |p| {
                p.nets[1].connections[0].node = Node::Pin { instance: "r1".into(), pin: "1".into() };
                p.nets[0].capacitors[1].to = Some(Node::Internal { net: "r1".into(), index: 1 });
            },
            "\"r1:1\" reads as a pin",
        ),
        (|p| p.nets[0].connections[1].attributes.slew = Some(Slew { rise: "a".into(), fall: "1".into(), thresholds: None }), "\"a\" is not"),
        (|p| p.nets[0].net = "n".repeat(4097).into(), "a name of 4097 bytes; the limit is 4096"),
        (|p| p.nets[0].net = "a//b".into(), "two dividers in a row"),
    ];
    for (change, place) in changes {
        let mut parasitics = everything();
        change(&mut parasitics);
        let refusal = write_spef(&parasitics).expect_err(place).to_string();
        assert!(refusal.starts_with("pex::write_spef ") && refusal.contains(place), "{place:?} gave {refusal}");
    }
}

/// With one character as divider and delimiter, `*1/a/b` would be pin `b` of `*1/a`.
#[test]
fn a_pin_cannot_hold_the_delimiter_even_as_a_divider() -> Result<()> {
    let mut parasitics = everything();
    parasitics.header.delimiter = '/';
    assert_eq!(read_spef(&write_spef(&parasitics)?)?, parasitics);
    parasitics.nets[0].connections[2].node = Node::Pin { instance: "u2".into(), pin: "a/b".into() };
    assert!(write_spef(&parasitics).is_err_and(|refusal| refusal.to_string().contains("has the pin delimiter in it")));
    Ok(())
}

#[test]
fn the_text_has_a_limit() -> Result<()> {
    let length = write_spef(&everything())?.len();
    assert_eq!(write_within(&everything(), length)?.len(), length);
    let limited = write_within(&everything(), length - 1);
    assert!(matches!(&limited, Err(Refusal::Unsupported { reason, .. }) if reason.contains("1 GiB")), "{limited:?}");
    Ok(())
}

fn direction() -> impl Strategy<Value = Direction> {
    select(vec![Direction::Input, Direction::Output, Direction::Bidirectional])
}

fn value() -> impl Strategy<Value = String> + Clone {
    select(vec!["0", "1", "0.5", "-1.25", "0.0123434", "12345678901234567890", "0.000000000000000001"]).prop_map(str::to_owned)
}

fn attributes(cells: Vec<Name>) -> impl Strategy<Value = Attributes> {
    let coordinates = (value(), value()).prop_map(|(x, y)| Coordinates { x, y });
    let slew = (value(), value(), prop::option::of((value(), value()))).prop_map(|(rise, fall, thresholds)| Slew { rise, fall, thresholds });
    (prop::option::of(coordinates), prop::option::of(value()), prop::option::of(slew), prop::option::of(select(cells)))
        .prop_map(|(coordinates, load, slew, cell)| Attributes { coordinates, load, slew, cell })
}

fn headers() -> impl Strategy<Value = Header> {
    let text = || select(vec!["", "a b", "// x", "/* x", "*END", "\u{e9}", "\\", "\t"]).prop_map(str::to_owned);
    let mark = || select(crate::names::DIVIDERS.to_vec());
    let bus = select(vec!["[]", "<>", "{", "(", "()"]);
    let multiplier = || select(vec!["1", "2", "0.5", "10", "1000"]).prop_map(str::to_owned);
    let texts = (text(), text(), text(), text(), text(), text(), prop::collection::vec(text(), 1..3));
    (texts, mark(), mark(), bus, [multiplier(), multiplier(), multiplier(), multiplier()], any::<[bool; 3]>()).prop_map(
        |((standard, design, date, vendor, program, program_version, design_flow), divider, delimiter, bus, multipliers, large)| {
            let [time, capacitance, resistance, inductance] = multipliers;
            let scale = |multiplier, large, one, other| Scale { multiplier, unit: if large { one } else { other } };
            Header {
                standard,
                design,
                date,
                vendor,
                program,
                program_version,
                design_flow,
                divider,
                delimiter,
                bus_delimiters: bus.into(),
                time: scale(time, large[0], Unit::Nanosecond, Unit::Picosecond),
                capacitance: scale(capacitance, large[1], Unit::Picofarad, Unit::Femtofarad),
                resistance: scale(resistance, large[2], Unit::Kiloohm, Unit::Ohm),
                inductance: scale(inductance, false, Unit::Henry, Unit::Microhenry),
            }
        },
    )
}

/// The names to choose from, where `%` stands for the divider.
fn names(header: &Header, texts: &[&str]) -> Vec<Name> {
    texts.iter().map(|text| canonical(&text.replace('%', &header.divider.to_string()), header).unwrap().into()).collect()
}

/// Files that keep every rule: each port and pin is on one net, and elements stay on their nets.
fn parasitics() -> impl Strategy<Value = Parasitics> {
    headers().prop_flat_map(|header| {
        let nets = names(&header, &["n1", "top%n2", "a-b", "bus[3]", "5"]);
        let instances = names(&header, &["u1", "%u1%M1", "i$2"]);
        let ports: Vec<_> = names(&header, &["n1", "in%x", "7"]).into_iter().map(Node::Port).collect();
        let pins = names(&header, &["A", "2", "02", "Z[0]"]);
        let pins = instances.iter().flat_map(|instance| pins.iter().map(|pin| Node::Pin { instance: instance.clone(), pin: pin.clone() }));
        let terminals: Vec<Node> = ports.into_iter().chain(pins).collect();
        let cells = names(&header, &["BUF", "lib-1"]);
        let away =
            [Node::Internal { net: "z9".into(), index: u64::MAX }, Node::Port("z9".into()), Node::Pin { instance: "z9".into(), pin: "A".into() }];

        let placed = prop::collection::vec(prop::option::of((any::<Pick>(), direction(), attributes(cells.clone()))), terminals.len());
        let element = (any::<u64>(), any::<Pick>(), any::<Pick>(), value());
        let capacitor = (element.clone(), 0_u8..4, any::<bool>());
        let location = (any::<u64>(), value(), value()).prop_map(|(index, x, y)| (index, Coordinates { x, y }));
        let net = (
            value(),
            prop::option::of(any::<u64>()),
            prop::collection::vec(location, 0..2),
            prop::collection::vec(capacitor, 0..5),
            prop::collection::vec(element, 0..5),
        );
        let port =
            (select(nets.clone()), direction(), attributes(cells)).prop_map(|(name, direction, attributes)| Port { name, direction, attributes });
        let some = || prop::collection::vec(select(nets.clone()), 0..3);
        let order = Just(nets.clone()).prop_shuffle();
        let lists = (some(), some(), prop::collection::vec(port, 0..3));
        (Just(header), lists, order, placed, prop::collection::vec(net, 1..=nets.len())).prop_map(
            move |(header, (power_nets, ground_nets, ports), order, placed, contents)| {
                let mut connections = vec![Vec::new(); contents.len()];
                for (node, placed) in terminals.iter().zip(placed) {
                    if let Some((net, direction, attributes)) = placed {
                        connections[net.index(contents.len())].push(Connection { node: node.clone(), direction, attributes });
                    }
                }
                let nodes: Vec<Vec<Node>> = connections
                    .iter()
                    .zip(&order)
                    .map(|(connections, net)| {
                        let internal = [0, 1, 12].map(|index| Node::Internal { net: net.clone(), index });
                        connections.iter().map(|connection| connection.node.clone()).chain(internal).collect()
                    })
                    .collect();
                let nets = contents.into_iter().zip(connections).enumerate().map(|(at, (content, connections))| {
                    let (total_capacitance, routing_confidence, locations, capacitors, resistors) = content;
                    let own = |pick: Pick| pick.get(&nodes[at]).clone();
                    let capacitors = capacitors.into_iter().map(|((id, node, to, value), kind, swap)| {
                        let to = match kind {
                            0 => None,
                            1 => Some(own(to)),
                            2 => Some(to.get(&nodes[id as usize % nodes.len()]).clone()),
                            _ => Some(to.get(&away).clone()),
                        };
                        match to {
                            Some(to) if swap => Capacitor { id, node: to, to: Some(own(node)), value },
                            to => Capacitor { id, node: own(node), to, value },
                        }
                    });
                    let resistors = resistors.into_iter().map(|(id, a, b, value)| Resistor { id, a: own(a), b: own(b), value });
                    NetParasitics {
                        net: order[at].clone(),
                        total_capacitance,
                        routing_confidence,
                        connections,
                        locations,
                        capacitors: capacitors.collect(),
                        resistors: resistors.collect(),
                    }
                });
                Parasitics { header, power_nets, ground_nets, ports, nets: nets.collect() }
            },
        )
    })
}

/// Put `text` in the place that `at` chooses.
fn damage(parasitics: &mut Parasitics, at: usize, text: &str) {
    let net = at / 16 % parasitics.nets.len();
    let mark = text.chars().next().unwrap_or(' ');
    let Parasitics { header, power_nets, ports, nets, .. } = parasitics;
    let NetParasitics { net: name, total_capacitance, connections, capacitors, resistors, .. } = &mut nets[net];
    match at % 16 {
        0 => header.vendor = text.into(),
        1 => header.divider = mark,
        2 => header.delimiter = mark,
        3 => header.bus_delimiters = text.into(),
        4 => header.capacitance.multiplier = text.into(),
        5 => power_nets.push(text.into()),
        6 => ports.iter_mut().for_each(|port| port.name = text.into()),
        7 => *name = text.into(),
        8 => *total_capacitance = text.into(),
        9 => connections.iter_mut().take(1).for_each(|connection| connection.node = Node::Port(text.into())),
        10 => connections.iter_mut().take(1).for_each(|connection| connection.node = Node::Pin { instance: "u1".into(), pin: text.into() }),
        11 => connections.iter_mut().for_each(|connection| connection.attributes.cell = Some(text.into())),
        12 => capacitors.iter_mut().for_each(|capacitor| capacitor.to = Some(Node::Pin { instance: "u1".into(), pin: text.into() })),
        13 => capacitors.iter_mut().for_each(|capacitor| capacitor.to = Some(Node::Internal { net: text.into(), index: 2 })),
        14 => resistors.iter_mut().for_each(|resistor| resistor.value = text.into()),
        _ => resistors.iter_mut().take(1).for_each(|resistor| resistor.a = Node::Internal { net: text.into(), index: 1 }),
    }
}

proptest! {
    #[test]
    fn every_consistent_file_is_written_and_reads_back(parasitics in parasitics()) {
        let text = write_spef(&parasitics)?;
        prop_assert_eq!(&read_spef(&text)?, &parasitics, "{}", text);
        prop_assert_eq!(write_spef(&read_spef(&text)?)?, text);
    }

    /// What `write_spef` accepts reads back equal, whatever the names and values hold.
    #[test]
    fn a_damaged_file_is_refused_or_reads_back(
        parasitics in parasitics(),
        at in any::<usize>(),
        odd in prop_oneof![
            select(vec!["", "u1", "n1", "5", "2", "02", "A", ".", "/", ":", "|", "//", "/*", "*1", "\\", "\\/", "a:b", "a/b", "a.b", "[]", "<", "1.0", "1e3", "3", "\u{e9}"])
                .prop_map(str::to_owned),
            "[ -~]{0,3}",
        ],
    ) {
        let mut parasitics = parasitics;
        damage(&mut parasitics, at, &odd);
        match write_spef(&parasitics) {
            Ok(text) => prop_assert_eq!(&read_spef(&text)?, &parasitics, "{}", text),
            Err(Refusal::Invalid { what, .. } | Refusal::Unsupported { what, .. }) => prop_assert_eq!(what, "pex::write_spef"),
            Err(refusal) => prop_assert!(false, "{refusal}"),
        }
    }
}
