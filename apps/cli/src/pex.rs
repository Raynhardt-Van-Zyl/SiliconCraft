//! The capacitance of the wires of a layout cell, by net.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use serde_json::json;
use siliconcraft_engine::{
    Blocker, CompareOptions, LayerId, LayerWire, LayoutWires, NOT_IN_WIRE_CAPACITANCE, NetWires, Point, Session, WIRE_CAPACITANCE, alike_text,
    junctions_text, net_key, not_compared_text,
};
use siliconcraft_lvs::{ParallelTransistors, Reduction, Verdict};
use siliconcraft_pdk::Technology;

use crate::lvs::{cut, ignore_rules, ignored_text, merge_name, parse_ignored, parse_merge, rules_json, status, verdict_text};
use crate::nets::{JSON_LISTS, LISTED, Lists, layers_json, listing, object, plain, quoted, section};
use crate::schematic::report::bounded_refusal;
use crate::{CliCommand, Refusal, Result, option_value, pdk_required, text_option};

const WHAT: &str = "cli::pex";
/// The decimal places of a value in text.
const PLACES: usize = 3;

/// The arguments of the `pex` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PexArgs {
    pub dir: PathBuf,
    pub cell: String,
    pub library: String,
    pub pdk: PathBuf,
    /// Which parallel transistors to merge on both sides before the comparison.
    pub merge: ParallelTransistors,
    /// Parameters of MOS transistors that are not compared.
    pub ignore: Vec<String>,
    /// A new SPEF file.
    pub into: Option<PathBuf>,
    pub json: bool,
}

/// Parse the arguments after `pex`.
pub(crate) fn parse<'a>(mut args: impl Iterator<Item = &'a OsStr>) -> Result<CliCommand> {
    let invalid = |reason: String| Refusal::invalid("cli::parse_args", reason);
    let mut positional: Vec<&OsStr> = Vec::new();
    let (mut library, mut pdk, mut merge, mut into) = (None, None, None, None);
    let (mut ignore, mut json, mut positional_only) = (Vec::new(), false, false);
    while let Some(arg) = args.next() {
        match if positional_only { None } else { arg.to_str() } {
            Some("--") => positional_only = true,
            Some("--help" | "-h") => return Ok(CliCommand::Help),
            Some("--version") => return Ok(CliCommand::Version),
            Some("--json") => json = true,
            Some("--library") if library.is_none() => library = Some(text_option(&mut args, "--library")?.to_owned()),
            Some(value) if library.is_none() && value.starts_with("--library=") => library = Some(value["--library=".len()..].to_owned()),
            Some("--pdk") if pdk.is_none() => pdk = Some(PathBuf::from(option_value(&mut args, "--pdk")?)),
            Some("--into") if into.is_none() => into = Some(PathBuf::from(option_value(&mut args, "--into")?)),
            Some("--merge") if merge.is_none() => merge = Some(parse_merge(text_option(&mut args, "--merge")?)?),
            Some("--ignore") => ignore.push(parse_ignored(text_option(&mut args, "--ignore")?, &ignore)?),
            _ if !positional_only && arg.as_encoded_bytes().starts_with(b"-") => {
                return Err(invalid(format!("unexpected option {arg:?}. Use --help for usage.")));
            }
            _ => positional.push(arg),
        }
    }
    let [dir, cell] = positional[..] else { return Err(invalid("pex takes a project folder and a cell. Use --help for usage.".into())) };
    Ok(CliCommand::Pex(PexArgs {
        dir: PathBuf::from(dir),
        cell: cell.to_str().ok_or_else(|| invalid("the cell name must be valid UTF-8".into()))?.to_owned(),
        library: library.ok_or_else(|| invalid("--library is required to select a cell's library".into()))?,
        pdk: pdk.ok_or_else(|| pdk_required("cli::parse_args", "to load the capacitances that the project's package declares"))?,
        merge: merge.unwrap_or_default(),
        ignore,
        into,
        json,
    }))
}

/// The options of the comparison that `--merge` and `--ignore` ask for.
pub(crate) fn compare_options(what: &'static str, merge: ParallelTransistors, ignore: &[String], technology: &Technology) -> Result<CompareOptions> {
    Ok(CompareOptions {
        parameters: ignore_rules(what, ignore, technology)?,
        reduction: Reduction { parallel_transistors: merge, ..Reduction::default() },
        ..CompareOptions::default()
    })
}

/// Refuse a file that cannot be written later on. Writing it checks this again.
pub(crate) fn check_new_file(what: &'static str, option: &str, file: &Path) -> Result<()> {
    let invalid = |reason: String| Err(Refusal::invalid(what, reason));
    if file.symlink_metadata().is_ok() {
        return invalid(format!("{} already exists. Choose a new file for {option}.", file.display()));
    }
    let folder = file.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or(Path::new("."));
    if folder.is_dir() { Ok(()) } else { invalid(format!("{} is not a folder. {option} needs one that exists.", folder.display())) }
}

/// A report of the values, and whether every net of the schematic has one and the file, if one was asked for, is written.
pub(crate) fn run(args: &PexArgs) -> Result<(String, bool)> {
    if let Some(file) = &args.into {
        check_new_file(WHAT, "--into", file)?;
    }
    let session = Session::open_with_pdk(&args.dir, &args.pdk)?;
    let technology = session.technology()?;
    let options = compare_options(WHAT, args.merge, &args.ignore, technology)?;
    let layout = session.find_layout(&args.library, &args.cell)?;
    let database = session.database()?;
    let schematic = database.find_view(database.view(layout)?.cell, siliconcraft_engine::ViewKind::Schematic)?;
    let found = session.extract_wires(layout, schematic, &options).map_err(bounded_refusal)?;
    let written = match &args.into {
        None => None,
        Some(file) => Some(match session.export_spef_file(&found, file) {
            Ok(_) => Ok(()),
            // The values are still worth to see.
            Err(Refusal::Unsupported { reason, .. }) if found.annotation.is_err() => Err(reason),
            Err(refusal) => return Err(bounded_refusal(refusal)),
        }),
    };
    let layers = technology.layers.iter().map(|layer| (layer.id, layer.name.as_str())).collect();
    let report = Report::new(args, &found, &options, layers, written);
    let passed = match &found.annotation {
        Ok(_) => true,
        Err(Blocker::NoWire) => args.into.is_none(),
        Err(_) => false,
    };
    Ok((if args.json { report.json(passed, JSON_LISTS)? } else { report.text()? }, passed))
}

/// One net of the layout in a report.
struct Net<'a> {
    /// Its name in the schematic if the layout matches, or else what its labels say. Empty without either.
    names: Vec<&'a str>,
    wires: &'a NetWires,
    /// Whether the substrate is on it. The layout says so, with a match or without.
    is_substrate: bool,
}

/// The wires on a layer without a declared value.
#[derive(Default)]
struct Uncovered {
    area: i128,
    edge: i128,
    nets: usize,
}

struct Report<'a> {
    args: &'a PexArgs,
    found: &'a LayoutWires,
    options: &'a CompareOptions,
    layers: BTreeMap<LayerId, &'a str>,
    /// Whether the file that was asked for is written, or why not.
    written: Option<std::result::Result<(), String>>,
    /// With wire: those without a sum, then the largest first.
    nets: Vec<Net<'a>>,
    /// With wire, on no net of the schematic. Empty without a match, where that is not known.
    loose: Vec<Net<'a>>,
    /// Without any wire, so only diffusion or contacts. A net without a name is only counted.
    bare: Vec<&'a str>,
    unnamed_bare: usize,
}

/// A canonical decimal above or equal to 0 in an order by size.
fn size(value: &str) -> (usize, &str, &str) {
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    (whole.len(), whole, fraction)
}

/// A canonical decimal above or equal to 0 in steps of 0.001, with a half rounded up. Something smaller is not shown as 0.
pub(crate) fn rounded(value: &str) -> String {
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    let digits: String = fraction.chars().chain(std::iter::repeat('0')).take(PLACES).collect();
    let is_up = fraction.as_bytes().get(PLACES).is_some_and(|digit| *digit >= b'5');
    let steps = format!("{whole}{digits}").parse::<u128>().ok().and_then(|steps| steps.checked_add(is_up.into()));
    match steps {
        Some(0) if value == "0" => "0".to_owned(),
        Some(0) => "< 0.001".to_owned(),
        Some(steps) => format!("{}.{:03}", steps / 1000, steps % 1000),
        None => value.to_owned(),
    }
}

/// What part of an area is under or over another layer, in words.
fn share(LayerWire { area_nm2, overlapped_nm2, .. }: &LayerWire) -> String {
    let Some(overlapped) = overlapped_nm2 else { return "not measured how much of it is under or over another layer".to_owned() };
    // Only an area above 2^119 has not enough room for the factor, and a 200th of that is exact enough.
    let halves = overlapped.checked_mul(200).map_or_else(|| overlapped.checked_div(area_nm2 / 200), |part| part.checked_div(*area_nm2)).unwrap_or(0);
    let percent = match (overlapped, (halves + 1) / 2) {
        (0, _) => return "nothing under or over it".to_owned(),
        (_, 0) => "less than 1 %".to_owned(),
        (part, 100) if part < area_nm2 => "more than 99 %".to_owned(),
        (_, percent) => format!("{percent} %"),
    };
    format!("{percent} of it under or over another layer")
}

impl<'a> Report<'a> {
    fn new(
        args: &'a PexArgs,
        found: &'a LayoutWires,
        options: &'a CompareOptions,
        layers: BTreeMap<LayerId, &'a str>,
        written: Option<std::result::Result<(), String>>,
    ) -> Self {
        let is_match = found.comparison.as_ref().is_some_and(siliconcraft_engine::LvsReport::matched);
        let substrate = net_key(&found.layout_substrate);
        let labels = found.extraction.connectivity().nets();
        let (mut nets, mut loose, mut bare, mut unnamed_bare) = (Vec::new(), Vec::new(), Vec::new(), 0);
        for (number, wires) in found.wires.nets.iter().enumerate() {
            let name = found.names.get(&number).map(String::as_str);
            let names = match name {
                Some(name) => vec![name],
                None => labels.get(number).map(|net| net.names.iter().map(String::as_str).collect()).unwrap_or_default(),
            };
            if wires.place.is_none() {
                unnamed_bare += usize::from(names.is_empty());
                bare.extend(names);
                continue;
            }
            let is_substrate = found.extraction.net_name(number).is_some_and(|name| net_key(name) == substrate);
            let list = if is_match && name.is_none() { &mut loose } else { &mut nets };
            list.push(Net { names, wires, is_substrate });
        }
        for list in [&mut nets, &mut loose] {
            list.sort_by(|a: &Net<'_>, b: &Net<'_>| {
                let key = |net: &Net<'a>| (net.wires.femtofarads.is_some(), Reverse(net.wires.femtofarads.as_deref().map(size)));
                let place = |net: &Net<'a>| net.wires.place.map(|(layer, at)| (layer, at.y, at.x));
                key(a).cmp(&key(b)).then_with(|| a.names.cmp(&b.names)).then_with(|| place(a).cmp(&place(b)))
            });
        }
        bare.sort_unstable();
        Self { args, found, options, layers, written, nets, loose, bare, unnamed_bare }
    }

    fn layer(&self, layer: LayerId) -> String {
        self.layers.get(&layer).map_or_else(|| format!("layer {}", layer.0), |name| plain(name))
    }

    /// The layers with wire and without a value, over all nets.
    fn uncovered(&self) -> Result<BTreeMap<LayerId, Uncovered>> {
        let mut layers: BTreeMap<LayerId, Uncovered> = BTreeMap::new();
        for wire in self.found.wires.nets.iter().flat_map(|net| &net.layers).filter(|wire| wire.femtofarads.is_none()) {
            let sum = layers.entry(wire.layer).or_default();
            let add = |sum: i128, value: i128| sum.checked_add(value).ok_or(Refusal::overflow(WHAT));
            *sum = Uncovered { area: add(sum.area, wire.area_nm2)?, edge: add(sum.edge, wire.edge_nm)?, nets: sum.nets + 1 };
        }
        Ok(layers)
    }

    /// What is missing for a result that can be used, for the first line of the report.
    fn missing(&self) -> Option<String> {
        let of_layout = "so the names are those of the layout, and nothing can be simulated with these values";
        match &self.found.annotation {
            Ok(_) | Err(Blocker::NoWire) => None,
            Err(Blocker::NoSchematic) => Some(format!("The cell has no schematic, {of_layout}")),
            Err(Blocker::NotMatched) => {
                let why = match self.found.comparison.as_ref().map(|report| &report.verdict) {
                    Some(Verdict::Incomplete { findings, .. }) => {
                        format!("{findings} part(s) of the layout were not understood, such as a transistor, and their wires can be counted wrongly")
                    }
                    Some(verdict) => cut(&verdict_text(verdict)),
                    None => String::new(),
                };
                let how = "To see why, write the schematic to a file with schematic netlist, and give it to lvs with --netlist and --top";
                Some(format!("The layout does not match its schematic, {of_layout}. {why}. {how} {}", plain(&self.args.cell)))
            }
            Err(Blocker::NotCovered(layers)) => {
                let layers = listing(layers.iter().map(|&layer| self.layer(layer)));
                Some(format!("The package declares no value for {layers}, so nets are without a sum, and nothing can be simulated with these values"))
            }
        }
    }

    fn name_text(&self, net: &Net<'_>) -> String {
        if !net.names.is_empty() {
            return listing(net.names.iter().map(|name| quoted(name)));
        }
        let Some((layer, Point { x, y })) = net.wires.place else { return String::new() };
        format!("{} at ({x}, {y}) nm", self.layer(layer))
    }

    fn net_text(&self, net: &Net<'_>) -> String {
        let sum = match &net.wires.femtofarads {
            None => "no sum, because a layer has no value".to_owned(),
            Some(sum) if net.is_substrate => format!("{} fF, which adds nothing, because the substrate is on this net", rounded(sum)),
            Some(sum) => format!("{} fF", rounded(sum)),
        };
        let layers = net.wires.layers.iter().map(|wire| {
            let value = wire.femtofarads.as_deref().map_or_else(|| "no value declared".to_owned(), |value| format!("{} fF", rounded(value)));
            format!("\n    {}: {value}, {} nm2, {} nm of edge, {}", self.layer(wire.layer), wire.area_nm2, wire.edge_nm, share(wire))
        });
        format!("{}: {sum}{}", self.name_text(net), layers.collect::<String>())
    }

    fn text(&self) -> Result<String> {
        let Self { args, found, options, .. } = self;
        let LayoutWires { wires, extraction, substrate, without_junctions: (without, transistors), .. } = found;
        let provenance = &wires.provenance;
        let mut lines: Vec<String> = self.missing().into_iter().collect();
        lines.push(format!(
            "Wire capacitance of cell {} in library {} at revision {}",
            quoted(&args.cell),
            quoted(&args.library),
            provenance.revision.0
        ));
        if let Some(verdict) = found.comparison.as_ref().map(|report| &report.verdict).filter(|verdict| matches!(verdict, Verdict::Matched(_))) {
            lines.push(format!("{}. The names are those of the schematic", verdict_text(verdict)));
        }
        lines.push(WIRE_CAPACITANCE.to_owned());
        lines.push(format!("Values of the package from: {}", wires.declared.source));
        section(&mut lines, "Nets with wire, the largest first, rounded to 0.001 fF", &self.nets, |net| Ok(self.net_text(net)))?;
        if let Ok(annotation) = &found.annotation {
            let to = match substrate {
                Some(net) => format!("each to {}, on which the substrate is", quoted(net)),
                None => "each to node 0, because no net of the schematic is that of the substrate".to_owned(),
            };
            let (count, total) = (annotation.parasitics.nets.len(), rounded(&annotation.total_femtofarads()?));
            lines.push(format!("Added to the circuit: {count} capacitor(s) with {total} fF together, {to}"));
        }
        let total = self.bare.len() + self.unnamed_bare;
        if total > 0 {
            let names = listing(self.bare.iter().map(|name| quoted(name)));
            let names = if names.is_empty() { names } else { format!(": {names}") };
            lines.push(format!("Nets without wire, only diffusion or contacts: {total}{names}"));
        }
        let title = "Wires on no net of the schematic, which are in no file and no simulation";
        section(&mut lines, title, &self.loose, |net| Ok(self.net_text(net)))?;
        let uncovered: Vec<_> = self.uncovered()?.into_iter().collect();
        section(&mut lines, "Layers with wire for which the package declares no value", &uncovered, |(layer, Uncovered { area, edge, nets })| {
            Ok(format!("{}: {area} nm2 and {edge} nm of edge on {nets} net(s)", self.layer(*layer)))
        })?;
        let unread = &extraction.scope().unread_layers;
        if !unread.is_empty() {
            lines.push(format!("Layers with shapes that took no part: {}", listing(unread.iter().map(|&layer| self.layer(layer)))));
        }
        lines.extend(found.alike.iter().take(LISTED).map(|group| alike_text(group)));
        if found.alike.len() > LISTED {
            lines.push(format!("{} more groups of nets are not told apart. Use --json to list them", found.alike.len() - LISTED));
        }
        if found.comparison.is_some() {
            lines.push(ignored_text(&options.parameters));
            lines.push(format!("Parallel transistors merged by: {}", merge_name(options.reduction.parallel_transistors)));
            lines.extend(not_compared_text(options));
            lines.push(match without {
                0 => format!("All of the {transistors} transistors give ad, as, pd and ps"),
                _ => junctions_text(*without, *transistors),
            });
        }
        lines.push(NOT_IN_WIRE_CAPACITANCE.to_owned());
        if let Some(file) = &args.into {
            lines.push(match &self.written {
                Some(Err(reason)) => format!("Not written to {}: {reason}", file.display()),
                _ => format!("Wrote the capacitors to {}", file.display()),
            });
        }
        lines.push(format!("Technology {} {} (SHA-256 {})", provenance.pdk.name, provenance.pdk.version, provenance.pdk.sha256));
        lines.push(format!("Tool {} {}", provenance.tool, provenance.tool_version));
        Ok(lines.join("\n"))
    }

    /// A number of nm2 can be too large for the numbers of `serde_json`, so it goes into the text as it is.
    fn layer_json(&self, wire: &LayerWire) -> String {
        let members = json!({ "layer": wire.layer.0, "layer_name": self.layers.get(&wire.layer), "femtofarads": wire.femtofarads });
        let overlapped = wire.overlapped_nm2.map_or_else(|| "null".to_owned(), |area| area.to_string());
        object(&members, &[("area_nm2", wire.area_nm2.to_string()), ("edge_nm", wire.edge_nm.to_string()), ("overlapped_nm2", overlapped)])
    }

    fn net_json(&self, lists: &mut Lists, net: &Net<'_>) -> Result<String> {
        let layers = lists.array("net_layers", &net.wires.layers, |_, wire| Ok(self.layer_json(wire)))?;
        let place =
            net.wires.place.map(|(layer, Point { x, y })| json!({ "layer": layer.0, "layer_name": self.layers.get(&layer), "at_nm": [x, y] }));
        let members = json!({
            "names": net.names,
            "place": place,
            "femtofarads": net.wires.femtofarads,
            "is_substrate": net.is_substrate,
        });
        Ok(object(&members, &[("layers", layers)]))
    }

    /// The lists stop once they hold `limit` bytes together, and `left_out` counts the rest.
    fn json(&self, passed: bool, limit: usize) -> Result<String> {
        let Self { args, found, options, .. } = self;
        let LayoutWires { wires, extraction, substrate, without_junctions: (without, transistors), .. } = found;
        let provenance = &wires.provenance;
        let mut lists = Lists { room: limit, left_out: BTreeMap::new() };
        let uncovered = self.uncovered()?;
        let arrays = [
            (
                "layers_without_value",
                lists.array("layers_without_value", &uncovered, |_, (layer, Uncovered { area, edge, nets })| {
                    let members = json!({ "layer": layer.0, "layer_name": self.layers.get(layer), "nets": nets });
                    Ok(object(&members, &[("area_nm2", area.to_string()), ("edge_nm", edge.to_string())]))
                })?,
            ),
            ("nets", lists.array("nets", &self.nets, |lists, net| self.net_json(lists, net))?),
            (
                "wires_on_no_net_of_the_schematic",
                lists.array("wires_on_no_net_of_the_schematic", &self.loose, |lists, net| self.net_json(lists, net))?,
            ),
            ("nets_without_wire", lists.array("nets_without_wire", &self.bare, |_, name| Ok(json!(name).to_string()))?),
            ("nets_not_told_apart", lists.array("nets_not_told_apart", &found.alike, |_, group| Ok(json!(group).to_string()))?),
        ];
        let annotation = found.annotation.as_ref().ok();
        let total = annotation.map(|annotation| annotation.total_femtofarads()).transpose()?;
        let members = json!({
            "library": args.library,
            "cell": args.cell,
            "complete": passed,
            "comparison": found.comparison.as_ref().map_or("no_schematic", |report| status(&report.verdict)),
            "missing": match &found.annotation {
                Ok(_) => None,
                Err(Blocker::NoSchematic) => Some("schematic"),
                Err(Blocker::NotMatched) => Some("match"),
                Err(Blocker::NotCovered(_)) => Some("values"),
                Err(Blocker::NoWire) => Some("wires"),
            },
            "names_from": if found.comparison.as_ref().is_some_and(siliconcraft_engine::LvsReport::matched) { "schematic" } else { "layout" },
            "meaning": WIRE_CAPACITANCE,
            "not_counted": NOT_IN_WIRE_CAPACITANCE,
            "values_from": wires.declared.source,
            "capacitors": annotation.map(|annotation| json!({
                "count": annotation.parasitics.nets.len(),
                "total_femtofarads": total,
                "other_end": substrate.as_deref().unwrap_or("0"),
            })),
            "unnamed_nets_without_wire": self.unnamed_bare,
            "unread_layers": layers_json(&self.layers, extraction.scope().unread_layers.iter()),
            "merge": merge_name(options.reduction.parallel_transistors),
            "parameter_rules": rules_json(&options.parameters),
            "not_compared": not_compared_text(options),
            "transistors": { "count": transistors, "without_all_of_ad_as_pd_ps": without },
            "file": args.into.as_ref().filter(|_| matches!(self.written, Some(Ok(())))).map(|file| file.display().to_string()),
            "not_written": self.written.as_ref().and_then(|written| written.as_ref().err()),
            "left_out": lists.left_out,
            "revision": provenance.revision.0,
            "technology": provenance.pdk,
            "tool": { "name": provenance.tool, "version": provenance.tool_version },
        });
        Ok(object(&members, &arrays))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;
    use siliconcraft_database::{Database, Geometry, ViewKind};
    use siliconcraft_engine::LvsSource;
    use siliconcraft_geometry::Rect;

    use super::*;

    fn parsed(line: &str) -> Result<CliCommand> {
        parse(line.split(' ').map(OsStr::new))
    }

    #[test]
    fn reads_every_option_and_refuses_the_rest() {
        let least = PexArgs {
            dir: "chip".into(),
            cell: "INV".into(),
            library: "work".into(),
            pdk: "pdk".into(),
            merge: ParallelTransistors::Keep,
            ignore: Vec::new(),
            into: None,
            json: false,
        };
        assert_eq!(parsed("chip INV --library work --pdk pdk"), Ok(CliCommand::Pex(least.clone())));
        let all = PexArgs {
            merge: ParallelTransistors::AddWidths,
            ignore: vec!["ad".into(), "pd".into()],
            into: Some("a.spef".into()),
            json: true,
            ..least
        };
        let line = "--json --into a.spef --merge widths --ignore ad --ignore pd --library=work --pdk pdk -- chip INV";
        assert_eq!(parsed(line), Ok(CliCommand::Pex(all)));
        assert_eq!((parsed("--help"), parsed("chip --version")), (Ok(CliCommand::Help), Ok(CliCommand::Version)));
        for (line, reason) in [
            ("chip --library work --pdk pdk", "pex takes a project folder and a cell"),
            ("chip INV more --library work --pdk pdk", "pex takes a project folder and a cell"),
            ("chip INV --pdk pdk", "--library is required"),
            ("chip INV --library work", "--pdk"),
            ("chip INV --library work --pdk pdk --into a --into b", "unexpected option \"--into\""),
            ("chip INV --library work --pdk pdk --corner slow", "unexpected option \"--corner\""),
            ("chip INV --library work --pdk pdk --ignore as --ignore AS", "more than once"),
            ("chip INV --library work --pdk pdk --merge", "--merge"),
        ] {
            assert!(parsed(line).is_err_and(|refusal| refusal.to_string().contains(reason)), "{line}: {:?}", parsed(line));
        }
    }

    /// No small layout is known that the search gives up on, so the verdict is exchanged for that one.
    #[test]
    fn an_undecided_comparison_and_an_area_that_was_not_measured_are_said() -> Result<()> {
        let package = crate::lvs::tests::documented_package("pex-package")?;
        let dir = package.with_extension("project");
        Session::create(&dir, "Chip", Some(&package))?;
        let mut database = Database::new()?;
        let library = database.create_library("work")?;
        let cell = database.create_cell(library, "FET")?;
        let view = database.add_view(cell, ViewKind::Layout)?;
        // A transistor and a line of metal.
        for (layer, [x0, y0, x1, y1]) in [(1, [0, 0, 300, 240]), (2, [100, -20, 200, 260]), (3, [-30, -30, 330, 270]), (11, [5000, 0, 6000, 100])] {
            let area = Rect { min: Point { x: x0, y: y0 }, max: Point { x: x1, y: y1 } };
            database.insert_shape(view, LayerId(layer), Geometry::Rect(area))?;
        }
        database.insert_shape(view, LayerId(11), Geometry::Label { at: Point { x: 5500, y: 50 }, text: "out".into() })?;
        siliconcraft_storage::save(&dir, &database)?;
        let session = Session::open_with_pdk(&dir, &package)?;
        for folder in [&package, &dir] {
            std::fs::remove_dir_all(folder).map_err(|error| Refusal::io("test", error.to_string()))?;
        }

        let options = CompareOptions::default();
        let mut found = session.extract_wires(view, None, &options)?;
        let netlist = found.extraction.partial_netlist();
        let mut report = siliconcraft_lvs::compare_layout(&found.extraction, LvsSource { netlist, top: "FET" }, &options)?;
        report.verdict = Verdict::Undecided { reason: "the search reached its limit".into() };
        (found.comparison, found.annotation) = (Some(report), Err(Blocker::NotMatched));
        let wire =
            found.wires.nets.iter_mut().find(|net| net.layers.iter().any(|wire| wire.layer == LayerId(11))).ok_or(Refusal::overflow("test"))?;
        wire.layers[0].overlapped_nm2 = None;
        // Areas above what a number of JSON usually holds.
        wire.layers[0].area_nm2 = i128::MAX;
        let args = PexArgs {
            dir: "chip".into(),
            cell: "FET".into(),
            library: "work".into(),
            pdk: package,
            merge: ParallelTransistors::Keep,
            ignore: Vec::new(),
            into: None,
            json: false,
        };
        let report = Report::new(&args, &found, &options, BTreeMap::from([(LayerId(11), "metal1")]), None);
        let text = report.text()?;
        let first = text.lines().next().unwrap_or_default();
        assert!(first.starts_with("The layout does not match its schematic, so the names are those of the layout"), "{first}");
        assert!(first.contains(". Undecided, which is not a match: the search reached its limit. To see why,"), "{first}");
        let line = format!("metal1: 0.092 fF, {} nm2, 2200 nm of edge, not measured how much of it is under or over another layer", i128::MAX);
        assert!(text.contains(&line) && text.contains("\n  \"out\": 0.092 fF\n"), "{text}");
        let text = report.json(false, JSON_LISTS)?;
        assert!(text.contains(&format!("\"area_nm2\":{}", i128::MAX)), "{text}");
        let json: Value = serde_json::from_str(&text).map_err(|error| Refusal::invalid("test", error.to_string()))?;
        assert_eq!((&json["comparison"], &json["nets"][0]["layers"][0]["overlapped_nm2"]), (&json!("undecided"), &Value::Null));
        // Without room for a single entry, the lists are empty and counted.
        let json: Value = serde_json::from_str(&report.json(false, 0)?).map_err(|error| Refusal::invalid("test", error.to_string()))?;
        assert_eq!((&json["nets"], &json["left_out"]), (&json!([]), &json!({ "nets": 2 })));
        Ok(())
    }

    #[test]
    fn a_value_is_rounded_to_the_nearest_step_and_never_to_nothing() {
        for (exact, shown) in [
            ("0", "0"),
            ("0.0005", "0.001"),
            ("0.0004999", "< 0.001"),
            ("0.000000000000001", "< 0.001"),
            ("0.0015", "0.002"),
            ("0.0014999999999", "0.001"),
            ("0.9995", "1.000"),
            ("0.1048024", "0.105"),
            ("0.1712", "0.171"),
            ("2", "2.000"),
            ("19.99949", "19.999"),
            ("36911934891492812783.615", "36911934891492812783.615"),
            ("170141183460469231731.6875", "170141183460469231731.688"),
        ] {
            assert_eq!(rounded(exact), shown, "{exact}");
        }
        let mut values = ["10", "9.5", "0.25", "0.3", "0.05", "100", "0", "9.49"];
        values.sort_by_key(|value| Reverse(size(value)));
        assert_eq!(values, ["100", "10", "9.5", "9.49", "0.3", "0.25", "0.05", "0"]);
    }

    #[test]
    fn a_share_is_not_shown_as_nothing_or_all_unless_it_is() {
        let of = |overlapped, area_nm2| {
            let text = share(&LayerWire { layer: LayerId(1), area_nm2, edge_nm: 4, overlapped_nm2: overlapped, femtofarads: None });
            text.strip_suffix(" of it under or over another layer").map_or_else(|| text.clone(), str::to_owned)
        };
        for (part, all, shown) in [
            (0, 0, "nothing under or over it"),
            (0, 7, "nothing under or over it"),
            (1, 1_000_000, "less than 1 %"),
            (4, 1000, "less than 1 %"),
            (5, 1000, "1 %"),
            (1, 3, "33 %"),
            (119_000, 140_000, "85 %"),
            (995, 1000, "more than 99 %"),
            (999_999, 1_000_000, "more than 99 %"),
            (7, 7, "100 %"),
            (1 << 122, 1 << 122, "100 %"),
            (1 << 121, 1 << 122, "50 %"),
            (1, 1 << 122, "less than 1 %"),
            (i128::MAX - 1, i128::MAX, "more than 99 %"),
        ] {
            assert_eq!(of(Some(part), all), shown, "{part} of {all}");
        }
        assert_eq!(of(None, 7), "not measured how much of it is under or over another layer");
    }
}
