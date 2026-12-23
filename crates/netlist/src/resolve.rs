//! Values that are the same for every instance, worked out in place.

use std::collections::HashMap;
use std::rc::Rc;

use crate::directive::refuse_options;
use crate::scope::{Circuit, Found, Meaning, Source, Symbol, Target, Value, dependencies_first, find, refuse_captured, texts_mut};
use crate::{DeviceInstance, Directive, Model, Netlist, Refusal, Result, Subcircuit, SubcircuitInstance, folded};

const WHAT: &str = "netlist::resolve_parameters";

/// Replace every expression that has one value by that value, as a canonical decimal, and keep the
/// hierarchy.
///
/// The crate documentation has the rules for expressions and for the parameters each circuit sees.
///
/// # What is replaced
///
/// - An expression, or the name of a parameter, that comes to the same number in every instance and
///   with the default parameters. It may stand on a device, a source, an instance, a model or a directive.
///
/// These stay as they are written:
///
/// - Plain numbers, such as `1u`, and words, such as the name of a model. So does the name of a
///   parameter that is a word, or a number outside the limits of
///   [`parse_spice_number`](crate::parse_spice_number).
/// - An expression in a subcircuit that depends on a parameter for which some instance in the
///   netlist gives another value than the default, even if all of them give the same one: the
///   subcircuit has its defaults when it is flattened by itself. A copy of the subcircuit for each
///   value would need names that no other file knows, and there could be exponentially many.
///   [`flatten`](crate::flatten()) works out such values for each instance.
///
/// Flattening any subcircuit of the result gives what flattening it in `netlist` gives. The parameters
/// keep their definitions, so what is left can still be resolved. The result holds for this netlist as
/// it is: where `{wn}` was replaced because no instance sets `wn`, an instance added later that sets it
/// changes nothing. Keep the original for a library that other netlists include.
///
/// # Refusals
///
/// Unlike `flatten`, this looks at the whole netlist, and refuses a fault in any value in it, used or
/// not: an undefined name, parameters that depend on each other in a circle, a division by zero, a
/// result without an exact decimal. A fault in a value that differs between instances, such as
/// `1/(n-2)`, is left for `flatten` to refuse. A subcircuit that contains itself is refused, and so is the option
/// `parhier` with another value than `local`, because then an outer parameter hides an inner one.
pub fn resolve_parameters(netlist: &Netlist) -> Result<Netlist> {
    refuse_options(netlist, false, WHAT)?;
    // Written out in full, so that a field added to a netlist breaks this line instead of being ignored.
    let Netlist { title: _, includes: _, parameters, globals: _, models, subcircuits, devices, instances, directives } = netlist;
    let main = Circuit::read(Source { name: None, defaults: &[], definitions: parameters, models, devices, instances, directives }, None)?;
    let circuits = subcircuits.iter().map(|circuit| Circuit::read(circuit.into(), Some(&main))).collect::<Result<Vec<_>>>()?;

    let mut by_name = HashMap::new();
    for (at, circuit) in subcircuits.iter().enumerate() {
        if by_name.insert(folded(&circuit.name), at).is_some() {
            return Err(Refusal::invalid(WHAT, format!("subcircuit {:?} is defined twice", circuit.name)));
        }
    }
    // A subcircuit from an included file is not here, and the parameters of its instances are only resolved.
    let children = |instances: &[SubcircuitInstance]| -> Vec<Option<usize>> {
        instances.iter().map(|instance| by_name.get(&folded(&instance.subcircuit)).copied()).collect()
    };
    let uses: Vec<Vec<usize>> = subcircuits.iter().map(|circuit| children(&circuit.instances).into_iter().flatten().collect()).collect();
    let mut looped = None;
    let mut order = dependencies_first(&uses, |cycle| looped = looped.or(cycle.first().copied()));
    if let Some(looped) = looped {
        return Err(Refusal::invalid(WHAT, format!("subcircuit {:?} contains itself", subcircuits[looped].name)));
    }
    order.reverse();
    refuse_captured(&main, &circuits.iter().collect::<Vec<_>>(), &uses, &order)?;

    let mut resolved = netlist.clone();
    // What the instances seen so far give each parameter: nothing, one meaning, or several.
    let mut given: Vec<Vec<Option<Meaning<'_>>>> = subcircuits.iter().map(|circuit| vec![None; circuit.parameters.len()]).collect();
    let give = |given: &mut [Vec<Option<_>>], circuit: &Circuit<'_>, instances: &[SubcircuitInstance], meanings: Vec<Vec<_>>| {
        for ((child, values), meanings) in children(instances).into_iter().zip(&circuit.instances).zip(meanings) {
            let Some(child) = child else { continue };
            for (value, meaning) in values.iter().zip(meanings) {
                match circuits[child].target(value, meaning)? {
                    Target::Copies if meaning == Meaning::Varies => {}
                    Target::Copies => _ = value.copies(meaning)?,
                    Target::Parameter(at) => {
                        let same = given[child][at].is_none_or(|seen| seen == meaning);
                        given[child][at] = Some(if same { meaning } else { Meaning::Varies });
                    }
                }
            }
        }
        Ok::<_, Refusal>(())
    };

    let globals = main.evaluate(&[], |_, defined| defined);
    let Netlist { parameters, models, devices, instances: outer, directives, .. } = &mut resolved;
    let meanings = rewrite(&main, &find(&globals, &[]), parameters, Cards { models, devices, instances: outer, directives })?;
    give(&mut given, &main, instances, meanings)?;
    // Every circuit comes after those that contain it, so all its instances have been seen.
    for at in order {
        let own = circuits[at].evaluate(&globals, |parameter, defined| match (given[at].get(parameter), defined) {
            (Some(&Some(given)), Ok(defined)) if given != defined => Ok(Meaning::Varies),
            (_, defined) => defined,
        });
        let Subcircuit { parameters, local_parameters, models, devices, instances, .. } = &mut resolved.subcircuits[at];
        let definitions = parameters.iter_mut().chain(local_parameters);
        let cards = Cards { models, devices, instances, directives: &mut [] };
        let meanings = rewrite(&circuits[at], &find(&own, &globals), definitions, cards)?;
        give(&mut given, &circuits[at], &subcircuits[at].instances, meanings)?;
    }
    Ok(resolved)
}

/// The cards of a circuit whose values are written over.
struct Cards<'n> {
    models: &'n mut [Model],
    devices: &'n mut [DeviceInstance],
    instances: &'n mut [SubcircuitInstance],
    directives: &'n mut [Directive],
}

/// Write the values of a circuit over the text of its cards. Returns what the parameters of each
/// instance mean.
fn rewrite<'a, 'n>(
    circuit: &Circuit<'a>,
    find: &impl Fn(Symbol) -> Found<'a>,
    definitions: impl IntoIterator<Item = &'n mut (String, String)>,
    cards: Cards<'_>,
) -> Result<Vec<Vec<Meaning<'a>>>> {
    let settle = |value: &Value<'a>, text: &mut String| {
        let meaning = value.meaning(find).map_err(Rc::unwrap_or_clone)?;
        if let Some(decimal) = value.decimal(meaning)? {
            *text = decimal;
        }
        Ok(meaning)
    };
    for (value, (_, text)) in circuit.definitions().zip(definitions) {
        settle(value.map_err(Rc::unwrap_or_clone)?, text)?;
    }
    for (values, model) in circuit.models.iter().zip(cards.models) {
        values.iter().zip(&mut model.parameters).try_for_each(|(value, (_, text))| settle(value, text).map(drop))?;
    }
    for (values, device) in circuit.devices.iter().zip(cards.devices) {
        values.iter().zip(texts_mut(device)).try_for_each(|(value, (_, text))| settle(value, text).map(drop))?;
    }
    for (values, directive) in circuit.directives.iter().zip(cards.directives) {
        values.iter().zip(directive.texts_mut()).try_for_each(|(value, text)| settle(value, text).map(drop))?;
    }
    let instances = circuit.instances.iter().zip(cards.instances);
    instances.map(|(values, instance)| values.iter().zip(&mut instance.parameters).map(|(value, (_, text))| settle(value, text)).collect()).collect()
}

#[cfg(test)]
mod tests;
