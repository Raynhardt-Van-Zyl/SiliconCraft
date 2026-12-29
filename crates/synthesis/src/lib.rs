//! Digital front end: Verilog reading, elaboration, logic synthesis, Liberty and technology mapping
//!
//! - Design: DESIGN_SPEC.md §4.5
//! - Milestone: M6
//! - Reuse: Yosys (ISC) is the reference, run through `siliconcraft-adapters`.
//!
//! [`write_verilog`] writes a flat gate netlist. The other operations are still stubs.
#![allow(unused_variables)] // Stub parameters. Remove once this crate's functions are implemented.

use std::collections::BTreeSet;

pub use siliconcraft_refusal::{Refusal, Result};

/// A parsed and elaborated RTL design. Representation is open.
#[derive(Debug, Clone, Default)]
pub struct RtlDesign {
    _todo: (),
}

/// A gate-level netlist of standard cells.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GateNetlist {
    pub top: String,
    pub cells: Vec<GateInstance>,
    pub nets: Vec<String>,
}

/// One standard-cell instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateInstance {
    pub name: String,
    pub cell: String,
    /// Pairs of (cell pin name, net name).
    pub pins: Vec<(String, String)>,
}

/// A Liberty library: timing and power of standard cells. Representation is open.
#[derive(Debug, Clone, Default)]
pub struct Liberty {
    _todo: (),
}

/// TODO(M6): Parse Verilog (and the SystemVerilog subset that is supported, refusing the rest).
pub fn read_verilog(text: &str) -> Result<RtlDesign> {
    Err(Refusal::not_implemented("synthesis::read_verilog", "§4.5"))
}

/// TODO(M6): Elaborate the hierarchy under `top`.
pub fn elaborate(design: &RtlDesign, top: &str) -> Result<RtlDesign> {
    Err(Refusal::not_implemented("synthesis::elaborate", "§4.5"))
}

/// TODO(M6): Technology-independent logic synthesis.
pub fn synthesize(design: &RtlDesign) -> Result<GateNetlist> {
    Err(Refusal::not_implemented("synthesis::synthesize", "§4.5"))
}

/// TODO(M6): Map onto a standard-cell library.
pub fn map(netlist: &GateNetlist, library: &Liberty) -> Result<GateNetlist> {
    Err(Refusal::not_implemented("synthesis::map", "§4.5"))
}

/// TODO(M6): Read a Liberty file.
pub fn read_liberty(text: &str) -> Result<Liberty> {
    Err(Refusal::not_implemented("synthesis::read_liberty", "§4.5"))
}

const WRITE: &str = "synthesis::write_verilog";

// Verilog-2005 §3.7. Use the escaped form even for keywords. The space terminates the
// identifier and is required even before punctuation such as ')' or ','.
fn identifier(out: &mut String, kind: &str, name: &str) -> Result<()> {
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(Refusal::unsupported(WRITE, format!("{kind} name {name:?} must be nonempty printable ASCII without spaces")));
    }
    out.push('\\');
    out.push_str(name);
    out.push(' ');
    Ok(())
}

/// Write one structural Verilog module, preserving net, instance and pin order.
///
/// [`GateNetlist`] carries no port directions, so the module has no ports. Its nets are scalar
/// wires. Names are literal, including brackets in a name like `data[3]`. Every connection
/// must name a declared net. Cell definitions and their pin directions come from the library.
pub fn write_verilog(netlist: &GateNetlist) -> Result<String> {
    let mut out = String::from("module ");
    identifier(&mut out, "module", &netlist.top)?;
    out.push_str("();\n");
    let mut nets = BTreeSet::new();
    for net in &netlist.nets {
        if !nets.insert(net) {
            return Err(Refusal::invalid(WRITE, format!("duplicate net {net:?}")));
        }
        out.push_str("  wire ");
        identifier(&mut out, "net", net)?;
        out.push_str(";\n");
    }
    let mut instances = BTreeSet::new();
    for gate in &netlist.cells {
        if gate.cell == netlist.top {
            return Err(Refusal::invalid(WRITE, format!("instance {:?} instantiates its own module", gate.name)));
        }
        if nets.contains(&gate.name) || !instances.insert(&gate.name) {
            return Err(Refusal::invalid(WRITE, format!("instance name {:?} is already in use", gate.name)));
        }
        out.push_str("  ");
        identifier(&mut out, "cell", &gate.cell)?;
        identifier(&mut out, "instance", &gate.name)?;
        out.push('(');
        let mut pins = BTreeSet::new();
        for (index, (pin, net)) in gate.pins.iter().enumerate() {
            if !pins.insert(pin) {
                return Err(Refusal::invalid(WRITE, format!("instance {:?} connects pin {pin:?} twice", gate.name)));
            }
            if !nets.contains(net) {
                return Err(Refusal::invalid(WRITE, format!("instance {:?} pin {pin:?} refers to undeclared net {net:?}", gate.name)));
            }
            if index != 0 {
                out.push_str(", ");
            }
            out.push('.');
            identifier(&mut out, "pin", pin)?;
            out.push('(');
            identifier(&mut out, "net", net)?;
            out.push(')');
        }
        out.push_str(");\n");
    }
    out.push_str("endmodule\n");
    Ok(out)
}

/// TODO(M6): Formal equivalence of two netlists.
pub fn equivalent(a: &GateNetlist, b: &GateNetlist) -> Result<bool> {
    Err(Refusal::not_implemented("synthesis::equivalent", "§4.5"))
}
