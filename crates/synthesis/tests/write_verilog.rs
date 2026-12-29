use siliconcraft_synthesis::{GateInstance, GateNetlist, Refusal, write_verilog};

fn example() -> GateNetlist {
    GateNetlist {
        top: "top".into(),
        nets: vec!["in".into(), "mid".into(), "out".into()],
        cells: vec![
            GateInstance { name: "u2".into(), cell: "INV".into(), pins: vec![("Y".into(), "mid".into()), ("A".into(), "in".into())] },
            GateInstance { name: "u1".into(), cell: "INV".into(), pins: vec![("A".into(), "mid".into()), ("Y".into(), "out".into())] },
        ],
    }
}

#[test]
fn preserves_the_order_of_nets_instances_and_named_pins() -> Result<(), Refusal> {
    let netlist = example();
    let text = write_verilog(&netlist)?;
    assert_eq!(text, write_verilog(&netlist)?);
    assert_eq!(
        text,
        r"module \top ();
  wire \in ;
  wire \mid ;
  wire \out ;
  \INV \u2 (.\Y (\mid ), .\A (\in ));
  \INV \u1 (.\A (\mid ), .\Y (\out ));
endmodule
"
    );
    Ok(())
}

#[test]
fn escapes_raw_names_in_every_position() -> Result<(), Refusal> {
    let netlist = GateNetlist {
        top: "module".into(),
        nets: vec!["data[3]".into()],
        cells: vec![GateInstance { name: "1.2".into(), cell: "my-cell".into(), pins: vec![("input".into(), "data[3]".into())] }],
    };
    assert_eq!(write_verilog(&netlist)?, "module \\module ();\n  wire \\data[3] ;\n  \\my-cell \\1.2 (.\\input (\\data[3] ));\nendmodule\n");
    Ok(())
}

#[test]
fn writes_an_empty_module_and_a_cell_without_pins() -> Result<(), Refusal> {
    let mut netlist = GateNetlist { top: "Top".into(), ..GateNetlist::default() };
    assert_eq!(write_verilog(&netlist)?, "module \\Top ();\nendmodule\n");
    netlist.cells.push(GateInstance { name: "F0".into(), cell: "FILL".into(), pins: vec![] });
    assert_eq!(write_verilog(&netlist)?, "module \\Top ();\n  \\FILL \\F0 ();\nendmodule\n");
    Ok(())
}

#[test]
fn refuses_names_that_cannot_be_escaped() {
    for name in ["", "a b", "a\tb", "x\nendmodule", "x\0", "\u{7f}", "µ"] {
        let mut netlist = example();
        netlist.top = name.into();
        assert!(matches!(write_verilog(&netlist), Err(Refusal::Unsupported { .. })));
    }
    let mut netlist = example();
    netlist.cells[0].pins[0].0 = "bad pin".into();
    assert!(matches!(write_verilog(&netlist), Err(Refusal::Unsupported { .. })));
}

#[test]
fn refuses_broken_connectivity() {
    let invalid = |netlist: GateNetlist| assert!(matches!(write_verilog(&netlist), Err(Refusal::Invalid { .. })));
    let mut missing = example();
    missing.cells[0].pins[0].1 = "MID".into();
    invalid(missing);

    let mut nets = example();
    nets.nets.push("in".into());
    invalid(nets);

    let mut instances = example();
    instances.cells[1].name = "u2".into();
    invalid(instances);

    let mut shared = example();
    shared.cells[1].name = "out".into();
    invalid(shared);

    let mut pins = example();
    pins.cells[1].pins[1].0 = "A".into();
    invalid(pins);

    let mut recursive = example();
    recursive.cells[0].cell = "top".into();
    invalid(recursive);
}
