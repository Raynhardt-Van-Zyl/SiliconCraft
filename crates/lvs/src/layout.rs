//! Comparing an extracted layout with a netlist.

use crate::compare::{Compared, EFFORT, Effort, compare_and};
use crate::{CompareOptions, DesignRevision, Extraction, LvsReport, PortSource, Refusal, Result, Source, Verdict};

const WHAT: &str = "lvs::compare_layout";

/// Decide whether a layout has the transistors of a netlist, connected in the same way.
///
/// This is [`compare`](crate::compare) with the extracted netlist as the layout side, and four additions:
///
/// - If the extraction has findings, the verdict is [`Verdict::Incomplete`] with the result of the comparison
///   inside, so it is never a match. A mismatch is not proven then either: a device that the layout seems to
///   lack may be the one that extraction could not recognise.
/// - Transistors that the technology declares as subcircuits of its model library are compared as
///   transistors ([`CompareOptions::device_subcircuits`]), whether the schematic writes them as `X` lines or not
///   at all.
/// - A transistor whose model counts its fingers is compared finger by finger ([`CompareOptions::finger_counts`]).
/// - If the labels are the ports of the layout, they do not say whether the ground is a port. So a net labelled `gnd` or
///   `0` corresponds to the ground of the netlist whether or not that has a port for it. A layout view with ports
///   has to have one for the ground exactly if the netlist does.
///
/// The report names the revision and PDK lock of the extraction, and [`LvsReport::layout`] says what the layout
/// side does not cover. The refusals are those of [`compare`](crate::compare). Naming another design in
/// [`CompareOptions::design`] is refused as well.
pub fn compare_layout(layout: &Extraction, schematic: Source<'_>, options: &CompareOptions) -> Result<LvsReport> {
    compare_extracted(layout, schematic, options, EFFORT, |_| ()).map(|(report, ())| report)
}

/// [`compare_layout`], and what `read` takes from the comparison of the two netlists.
pub(crate) fn compare_extracted<T>(
    layout: &Extraction,
    schematic: Source<'_>,
    options: &CompareOptions,
    effort: Effort,
    read: impl FnOnce(&Compared<'_, '_>) -> T,
) -> Result<(LvsReport, T)> {
    let provenance = layout.provenance();
    let design = DesignRevision { revision: provenance.revision, pdk: provenance.pdk.clone() };
    if let Some(given) = options.design.as_ref().filter(|given| **given != design) {
        let reason = format!(
            "the options name revision {} with PDK {} {}, but the layout was extracted from revision {} with PDK {} {}",
            given.revision.0, given.pdk.name, given.pdk.version, design.revision.0, design.pdk.name, design.pdk.version
        );
        return Err(Refusal::invalid(WHAT, reason));
    }
    let mut options = CompareOptions { design: Some(design), ..options.clone() };
    for model in layout.device_subcircuits() {
        if !options.device_subcircuits.iter().any(|listed| listed.eq_ignore_ascii_case(model)) {
            options.device_subcircuits.push(model.clone());
        }
    }
    for count in layout.finger_counts() {
        if !options.finger_counts.contains(count) {
            options.finger_counts.push(count.clone());
        }
    }
    let extracted = Source { netlist: layout.partial_netlist(), top: layout.top() };
    let labelled = match layout.scope().ports {
        PortSource::Labels => Some(layout.net("0").is_some()),
        PortSource::ViewPorts => None,
    };
    let (mut report, more) = compare_and(extracted, schematic, &options, labelled, effort, read)?;
    report.layout = Some(layout.scope().clone());
    if !layout.is_complete() {
        let found = report.verdict;
        report.verdict = Verdict::Incomplete { findings: layout.findings().len(), found: Box::new(found) };
    }
    Ok((report, more))
}
