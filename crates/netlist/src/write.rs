//! A netlist to text.

use crate::card::Card;
use crate::ground::refuse_second_ground;
use crate::parse::Builder;
use crate::{DeviceInstance, Dialect, Model, Netlist, Refusal, Result, Subcircuit, SubcircuitInstance, locate};

const WHAT: &str = "netlist::write";

/// Write a netlist: equal netlists give identical text, and [`parse`](crate::parse) in the same
/// dialect reads it back as an equal netlist.
///
/// Anything that would not read back is refused with the item it is in: a name with a blank in it,
/// an element letter that does not match its name, a title in CDL. Each card is read back as it is
/// written, under the rules `parse` applies.
///
/// Every net keeps its name, so a netlist that calls the ground both `0` and `gnd` still does. For ngspice that is one net.
/// For SPICE3 and CDL such a name can mean another net, and the write is refused as [`parse`](crate::parse) would refuse it.
///
/// The text holds the title, the includes, the parameters, the global nets, the models, the subcircuits, the
/// main circuit and then the directives, with one card on each line however long it is. Each `.param` card
/// defines one parameter and each `.global` card names one net. The parameters and models of a subcircuit
/// follow its `.subckt` card. SPICE text ends with `.end`.
///
/// **ngspice 42 can give another result for this text than for the one that was read**, because one thing depends on the
/// order of its cards: whether the `m` of an instance reaches an instance without an `m` inside it. It did if the outer
/// instance was before the subcircuits, and here it comes after them. [`flatten`](crate::flatten()) refuses a circuit in
/// which that matters. With `m=1` on the inner instance the order makes no difference.
pub fn write(netlist: &Netlist, dialect: Dialect) -> Result<String> {
    let mut writer = Writer { text: String::new(), builder: Builder::new(dialect), dialect };
    if dialect != Dialect::Cdl {
        writer.builder.title(&netlist.title).map_err(|refusal| locate(refusal, WHAT, "title"))?;
        writer.line(&netlist.title);
    } else if !netlist.title.is_empty() {
        return Err(Refusal::unsupported(WHAT, format!("CDL has no title line for {:?}", netlist.title)));
    }
    // Written out in full, so that a field added to a netlist breaks this line instead of being left out.
    let Netlist { title: _, includes, parameters, globals, models, subcircuits, devices, instances, directives } = netlist;
    let main = "the main circuit";
    for path in includes {
        writer.card(&Card::Include(path.clone()), || format!("include {path:?}"))?;
    }
    writer.definitions(parameters, main)?;
    for net in globals {
        writer.card(&Card::Global(vec![net.clone()]), || format!("global net {net:?}"))?;
    }
    writer.models(models, main)?;
    for Subcircuit { name, ports, parameters, local_parameters, models, devices, instances } in subcircuits {
        let place = format!("subcircuit {name:?}");
        let header = Subcircuit { name: name.clone(), ports: ports.clone(), parameters: parameters.clone(), ..Subcircuit::default() };
        writer.card(&Card::Subckt(header), || place.clone())?;
        writer.definitions(local_parameters, &place)?;
        writer.models(models, &place)?;
        writer.elements(devices, instances, &place)?;
        writer.card(&Card::Ends(Some(name.clone())), || place.clone())?;
    }
    writer.elements(devices, instances, main)?;
    for directive in directives {
        writer.card(&Card::Directive(directive.clone()), || directive.head().to_owned())?;
    }
    refuse_second_ground(subcircuits, dialect).map_err(|refusal| locate(refusal, WHAT, ""))?;
    if dialect != Dialect::Cdl {
        writer.line(".end");
    }
    Ok(writer.text)
}

struct Writer {
    text: String,
    builder: Builder,
    dialect: Dialect,
}

impl Writer {
    fn line(&mut self, line: &str) {
        self.text.push_str(line);
        self.text.push('\n');
    }

    fn definitions(&mut self, parameters: &[(String, String)], place: &str) -> Result<()> {
        parameters
            .iter()
            .try_for_each(|parameter| self.card(&Card::Param(vec![parameter.clone()]), || format!("parameter {:?} in {place}", parameter.0)))
    }

    fn models(&mut self, models: &[Model], place: &str) -> Result<()> {
        models.iter().try_for_each(|model| self.card(&Card::Model(model.clone()), || format!("model {:?} in {place}", model.name)))
    }

    fn elements(&mut self, devices: &[DeviceInstance], instances: &[SubcircuitInstance], place: &str) -> Result<()> {
        for device in devices {
            self.card(&Card::Device(device.clone()), || format!("{:?} in {place}", device.name))?;
        }
        for instance in instances {
            self.card(&Card::Instance(instance.clone()), || format!("{:?} in {place}", instance.name))?;
        }
        Ok(())
    }

    fn card(&mut self, card: &Card, place: impl Fn() -> String) -> Result<()> {
        let line = card.render(self.dialect);
        let read = Card::read(&line, self.dialect).map_err(|refusal| locate(refusal, WHAT, &place()))?;
        if read != *card {
            return Err(Refusal::invalid(WHAT, format!("{}: {line:?} would not read back as the same card", place())));
        }
        self.builder.add(read).map_err(|refusal| locate(refusal, WHAT, &place()))?;
        self.line(&line);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
