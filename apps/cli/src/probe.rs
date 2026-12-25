//! Leading from an instance or net of a schematic to its place in the layout, and from a point of the layout back.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{Value, json};
use siliconcraft_engine::{
    Basis, CompareOptions, Contradiction, CrossProbe, DeviceLink, DrawnDevice, InstanceAnswer, InstanceId, LayerId, LinkCheck, MeantPlace,
    NetCounterpart, NetPlace, NoLink, PathStep, PlaceAnswer, PlacedDevice, PlacedNet, Point, SchematicNetPlace, Session, ViewId, ViewKind,
};
use siliconcraft_geometry::Rect;
use siliconcraft_lvs::{ParallelTransistors, Reduction};

use crate::lvs::{cut, ignore_rules, ignored_text, linked_names_json, linked_names_text, merge_name, rules_json, status, verdict_text};
use crate::nets::{JSON_LISTS, LISTED, Lists, Names, listing, object, quoted, section};
use crate::{Refusal, Result};

const WHAT: &str = "cli::parse_args";
const SCOPE: &str = "The links come from a comparison of the transistors and nets, made for this call. The record of place-layout which instance a \
                     cell was placed for is no part of them. It is shown apart, with what the comparison says about it. Boxes are around channels \
                     and not around whole devices, but that of a placed cell is around everything in it.";

/// What `probe` looks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeTarget {
    /// The names of the instances from the schematic of the cell down.
    Instance(Vec<String>),
    /// The same down to a cell, and the name of a net in it.
    Net(Vec<String>, String),
    /// A point of the layout, in nanometres.
    At(Point),
}

/// The arguments of the `probe` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeArgs {
    pub dir: PathBuf,
    pub cell: String,
    pub library: String,
    pub pdk: PathBuf,
    pub target: ProbeTarget,
    /// Which parallel transistors to merge on both sides first.
    pub merge: ParallelTransistors,
    /// Parameters of MOS transistors that are not compared, as for `lvs`.
    pub ignore: Vec<String>,
    pub json: bool,
}

/// The names between slashes. No name in a schematic is empty or has one.
fn steps(option: &str, value: &str) -> Result<Vec<String>> {
    let steps: Vec<_> = value.split('/').map(str::to_owned).collect();
    if steps.iter().any(String::is_empty) {
        return Err(Refusal::invalid(WHAT, format!("{option} {value:?} must be names with a slash between them, such as X1/M2")));
    }
    Ok(steps)
}

/// Read the value of `--instance`, `--net` or `--at`.
pub(crate) fn parse_target(option: &str, value: &str) -> Result<ProbeTarget> {
    if option == "--at" {
        let point = value.split_once(',').and_then(|(x, y)| Some(Point { x: x.parse().ok()?, y: y.parse().ok()? }));
        return point.map(ProbeTarget::At).ok_or_else(|| Refusal::invalid(WHAT, format!("--at {value:?} must be <x>,<y> in whole nanometres")));
    }
    let mut steps = steps(option, value)?;
    if option == "--instance" {
        return Ok(ProbeTarget::Instance(steps));
    }
    let net = steps.pop().ok_or_else(|| Refusal::invalid(WHAT, "--net needs the name of a net"))?;
    Ok(ProbeTarget::Net(steps, net))
}

/// What was asked, as objects of the schematic instead of names.
enum Question {
    Instance(Vec<InstanceId>),
    Net(SchematicNetPlace),
    At(Point),
}

enum Answer {
    Instance(InstanceAnswer),
    Net(SchematicNetPlace, NetCounterpart),
    Place(PlaceAnswer),
}

impl Answer {
    fn is_certain(&self) -> bool {
        match self {
            Self::Instance(answer) => answer.is_certain(),
            Self::Net(_, counterpart) => counterpart.is_certain(),
            Self::Place(answer) => answer.is_certain(),
        }
    }

    /// Whether the asked instance has a placed cell that is drawn as something else.
    fn is_contradicted(&self) -> bool {
        let Self::Instance(InstanceAnswer { meant: Some(meant), .. }) = self else { return false };
        matches!(meant.check, LinkCheck::Contradicted { .. })
    }
}

/// What a comparison says about a cell that was placed for an instance. `name` gives the names on a path of the schematic.
pub(crate) fn check_text(check: &LinkCheck, name: impl Fn(&[InstanceId]) -> Result<String>) -> Result<String> {
    let (basis, why, instead, count) = match check {
        LinkCheck::Agrees(basis) => return Ok(format!("The drawing agrees that it is this instance: {}", basis_text(*basis))),
        LinkCheck::Undecided(reason) => return Ok(format!("The drawing does not decide whether it is this instance: {}", cut(reason))),
        LinkCheck::Contradicted { basis, why, instead, count } => (*basis, *why, instead, *count),
    };
    let what = match why {
        Contradiction::OtherCell => "it is another cell than the one that the instance places".to_owned(),
        Contradiction::OtherTransistors => format!("a transistor of the instance is drawn outside of it. This rests on: {}", basis_text(basis)),
        Contradiction::OtherInstance => {
            let names = instead.iter().map(|path| name(path)).collect::<Result<Vec<_>>>()?;
            let more = if count > names.len() { format!(" and {} more", count - names.len()) } else { String::new() };
            format!("a transistor in it is connected as {}{more}. This rests on: {}", names.join(", "), basis_text(basis))
        }
    };
    Ok(format!("The drawing contradicts the record, so it is not followed: {what}"))
}

/// The same for `--json`.
pub(crate) fn check_json(check: &LinkCheck, path: impl Fn(&[InstanceId]) -> Result<Value>) -> Result<Value> {
    Ok(match check {
        LinkCheck::Agrees(basis) => json!({ "check": "agrees", "basis": basis_name(*basis) }),
        LinkCheck::Undecided(reason) => json!({ "check": "undecided", "reason": reason }),
        LinkCheck::Contradicted { basis, why, instead, count } => {
            let why = match why {
                Contradiction::OtherInstance => "other_instance",
                Contradiction::OtherTransistors => "other_transistors",
                Contradiction::OtherCell => "other_cell",
            };
            let instead = instead.iter().map(|instance| path(instance)).collect::<Result<Vec<_>>>()?;
            json!({ "check": "contradicted", "basis": basis_name(*basis), "why": why, "drawn_as": instead, "drawn_as_count": count })
        }
    })
}

/// A report of what was found, and whether it is certain and nothing contradicts a record.
pub(crate) fn run(args: &ProbeArgs) -> Result<(String, bool)> {
    let session = Session::open_with_pdk(&args.dir, &args.pdk)?;
    let schematic = session.find_schematic(&args.library, &args.cell)?;
    let database = session.database()?;
    let layout = database.find_view(database.view(schematic)?.cell, ViewKind::Layout)?;
    let layout = layout.ok_or_else(|| Refusal::invalid("cli::probe", format!("nothing is drawn yet: cell {:?} has no layout", args.cell)))?;
    // A name that is not there is told before the comparison, which can take long.
    let question = match &args.target {
        ProbeTarget::Instance(names) => Question::Instance(session.find_schematic_path(schematic, &borrowed(names))?),
        ProbeTarget::Net(names, net) => Question::Net(session.find_schematic_net(schematic, &borrowed(names), net)?),
        ProbeTarget::At(at) => Question::At(*at),
    };
    let options = CompareOptions {
        parameters: ignore_rules("cli::probe", &args.ignore, session.technology()?)?,
        reduction: Reduction { parallel_transistors: args.merge, ..Reduction::default() },
        ..CompareOptions::default()
    };
    let probe = session.cross_probe(layout, schematic, &options)?;
    let answer = match question {
        Question::Instance(path) => Answer::Instance(session.probe_instance(&probe, &path)?),
        Question::Net(net) => {
            let (outermost, counterpart) = session.probe_net(&probe, &net)?;
            Answer::Net(outermost, counterpart)
        }
        Question::At(at) => Answer::Place(session.probe_point(&probe, at)?),
    };
    let layers = session.technology()?.layers.iter().map(|layer| (layer.id, layer.name.as_str())).collect();
    let names = Names { session: &session, view: layout, layers, library: &args.library, cell: &args.cell };
    let printer = Printer { args, session: &session, schematic, probe: &probe, names, answer: &answer };
    let output = if args.json { printer.json(JSON_LISTS)? } else { printer.text()? };
    Ok((output, answer.is_certain() && !answer.is_contradicted()))
}

fn borrowed(names: &[String]) -> Vec<&str> {
    names.iter().map(String::as_str).collect()
}

struct Printer<'a> {
    args: &'a ProbeArgs,
    session: &'a Session,
    schematic: ViewId,
    probe: &'a CrossProbe,
    names: Names<'a>,
    answer: &'a Answer,
}

pub(crate) fn box_text(Rect { min, max }: &Rect) -> String {
    format!("({}, {}) to ({}, {}) nm", min.x, min.y, max.x, max.y)
}

pub(crate) fn box_json(Rect { min, max }: &Rect) -> Value {
    json!([[min.x, min.y], [max.x, max.y]])
}

fn basis_name(basis: Basis) -> &'static str {
    match basis {
        Basis::Match => "match",
        Basis::ExceptPorts => "except_ports",
        Basis::Connections => "connections",
        Basis::NamedNets => "named_nets",
    }
}

fn basis_text(basis: Basis) -> &'static str {
    match basis {
        Basis::Match => "the layout matches the schematic",
        Basis::ExceptPorts => "everything matches but ports or global nets that one side does not have, such as a net without its label",
        Basis::Connections => "the connections are the same, but values or models differ. They do not tell members of one group apart",
        Basis::NamedNets => {
            "the comparison found no match as a whole. Only transistors on nets that both sides give the same name, with nothing against it, are linked"
        }
    }
}

fn reason_name(reason: NoLink) -> &'static str {
    match reason {
        NoLink::NoneOfModel => "none_of_model",
        NoLink::NoneConnectedAlike { .. } => "none_connected_alike",
        NoLink::NotExtracted => "not_extracted",
        NoLink::NotCompared => "not_compared",
        NoLink::Undetermined => "undetermined",
    }
}

impl Printer<'_> {
    /// Why a transistor has no counterpart, seen from the layout or from the schematic.
    fn device_reason(&self, reason: NoLink, is_drawn: bool) -> String {
        let unnamed = "not every net it is on has a name on both sides that nothing contradicts";
        match (reason, is_drawn) {
            (NoLink::NoneOfModel, false) => "not drawn: the layout has no transistor of its model".to_owned(),
            (NoLink::NoneOfModel, true) => "extra: the schematic has no transistor of its model".to_owned(),
            (NoLink::NoneConnectedAlike { same_model }, false) => {
                format!("no transistor of the layout has these connections. {same_model} of its model are drawn")
            }
            (NoLink::NoneConnectedAlike { same_model }, true) => {
                format!("no transistor of the schematic has these connections. It has {same_model} of the model")
            }
            (NoLink::NotExtracted, _) => "not recognised: the PDK does not say how this device looks in a layout".to_owned(),
            (NoLink::NotCompared, _) => "it took no part in the comparison".to_owned(),
            (NoLink::Undetermined, false) if self.findings() > 0 => {
                format!("undetermined: {unnamed}, or one of the places that were not understood may be this transistor")
            }
            (NoLink::Undetermined, _) => format!("undetermined: {unnamed}"),
        }
    }

    fn net_reason(reason: NoLink) -> &'static str {
        match reason {
            NoLink::NotCompared => "it took no part in the comparison, because no transistor and no port is on it",
            _ => "undetermined: the comparison does not decide it, and no name on both sides that nothing contradicts leads to it",
        }
    }

    fn findings(&self) -> usize {
        self.probe.extraction().findings().len()
    }

    /// The names of the instances on a path of the schematic.
    fn path_names(&self, path: &[InstanceId]) -> Result<Vec<&str>> {
        let steps: Vec<_> = path.iter().map(|&instance| PathStep { instance, column: 0, row: 0 }).collect();
        Ok(self.session.instances_on_path(self.schematic, &steps)?.into_iter().map(|instance| instance.name.as_str()).collect())
    }

    fn path_text(&self, path: &[InstanceId]) -> Result<String> {
        Ok(cut(&self.path_names(path)?.join("/")))
    }

    fn net_place_text(&self, SchematicNetPlace { path, net }: &SchematicNetPlace) -> Result<String> {
        let mut names = self.path_names(path)?;
        names.push(net);
        Ok(cut(&names.join("/")))
    }

    /// An instance, with the number of its channels if that is known and not 1.
    fn drawn_text(&self, device: &DrawnDevice) -> Result<String> {
        let channels = device.channels.filter(|&channels| channels != 1).map(|channels| format!(", {channels} channels"));
        Ok(format!("{} ({}){}", self.path_text(&device.path)?, quoted(&device.device), channels.unwrap_or_default()))
    }

    fn placed_text(&self, device: &PlacedDevice) -> String {
        format!("{} ({}), channel {}", device.name, quoted(&device.device), box_text(&device.channel))
    }

    /// What was asked, as a title.
    fn title(&self) -> String {
        let what = match &self.args.target {
            ProbeTarget::Instance(names) => format!("Instance {}", quoted(&names.join("/"))),
            ProbeTarget::Net(names, net) => {
                format!("Net {}", quoted(&names.iter().chain([net]).map(String::as_str).collect::<Vec<_>>().join("/")))
            }
            ProbeTarget::At(at) => format!("Point ({}, {}) nm", at.x, at.y),
        };
        let revision = self.probe.provenance().revision.0;
        format!("{what} of cell {:?} in library {:?} at revision {revision}", self.args.cell, self.args.library)
    }

    fn verdict(&self) -> String {
        let is_certain = self.answer.is_certain();
        match self.answer {
            Answer::Instance(answer) if is_certain => {
                let count: usize = answer.links.iter().flat_map(|link| &link.layout).map(Vec::len).sum();
                format!("Certain: {count} transistor(s) of the layout are this instance and nothing else")
            }
            Answer::Net(..) if is_certain => "Certain: this is the only net that it can be".to_owned(),
            Answer::Place(_) if is_certain => "Certain: everything here has one counterpart".to_owned(),
            Answer::Place(answer) if answer.here.is_empty() && answer.nets.is_empty() => {
                "Nothing: no conductor and no channel is at this point".to_owned()
            }
            Answer::Instance(answer) if answer.links.is_empty() => "No counterpart".to_owned(),
            Answer::Net(_, NetCounterpart::None(_)) => "No counterpart".to_owned(),
            _ => "Not certain. What follows is as much as is known".to_owned(),
        }
    }

    fn text(&self) -> Result<String> {
        let mut lines = vec![self.title(), self.verdict()];
        match self.answer {
            Answer::Instance(InstanceAnswer { links, unlinked, bounds, complete, meant }) => {
                match bounds {
                    Some(bounds) if *complete => lines.push(format!("Its channels are within {}", box_text(bounds))),
                    Some(bounds) => lines
                        .push(format!("The channels that belong to it alone are within {}. It is not known that these are all", box_text(bounds))),
                    None if links.is_empty() => {}
                    None => lines.push("None of these places belongs to it alone, so there is no box around it".to_owned()),
                }
                if let Some(meant) = meant {
                    self.meant_text(&mut lines, meant, links)?;
                }
                self.links_text(&mut lines, links)?;
                section(&mut lines, "Without a counterpart", unlinked, |(device, reason)| {
                    Ok(format!("{}: {}", self.drawn_text(device)?, self.device_reason(*reason, false)))
                })?;
            }
            Answer::Net(outermost, counterpart) => {
                lines.push(format!("In the schematic it is {}", self.net_place_text(outermost)?));
                self.counterpart_text(&mut lines, counterpart, true)?;
            }
            Answer::Place(PlaceAnswer { here, links, unlinked, nets }) => {
                section(&mut lines, "Channels here", here, |device| Ok(self.placed_text(device)))?;
                self.links_text(&mut lines, links)?;
                section(&mut lines, "Without a counterpart", unlinked, |(device, reason)| {
                    Ok(format!("{}: {}", self.placed_text(device), self.device_reason(*reason, true)))
                })?;
                for (layers, net, counterpart) in nets {
                    let layers = listing(layers.iter().map(|&layer| self.names.layer(layer)));
                    lines.push(format!("Net here on {layers}: {}", self.placed_net_text(net)));
                    self.counterpart_text(&mut lines, counterpart, false)?;
                }
            }
        }

        lines.push("This depends on".to_owned());
        let mut item = |text: String| lines.push(format!("  {text}"));
        item(format!("The comparison: {}", verdict_text(&self.probe.report().verdict)));
        item(format!("The links: {}", basis_text(self.probe.basis())));
        if self.findings() > 0 {
            item(format!(
                "{} place(s) of the layout that were not understood. lvs lists them. Nothing is certain until there are none",
                self.findings()
            ));
        }
        let several = self.probe.report().fingers.len();
        item(match self.args.merge {
            ParallelTransistors::Keep if several > 0 => {
                format!("Merged: nothing, so the {several} instance(s) with several fingers cannot match. --merge combines the fingers")
            }
            ParallelTransistors::Keep => "Merged: nothing. --merge combines parallel transistors".to_owned(),
            ParallelTransistors::AddMultipliers => "Merged: parallel transistors that are equal, by their multipliers".to_owned(),
            ParallelTransistors::AddWidths => {
                "Merged: parallel transistors by their widths, so nothing is said about the number of fingers or the width of one of them".to_owned()
            }
        });
        if several > 0 {
            let how = if self.args.merge == ParallelTransistors::AddWidths { "by that width" } else { "finger by finger" };
            item(format!("{several} instance(s) have the width of several fingers together, and were compared {how}"));
        }
        item(ignored_text(&self.probe.report().options.parameters));
        linked_names_text(&self.probe.extraction().scope().linked_names, |layer| self.names.layer(layer)).for_each(&mut item);
        let provenance = self.probe.provenance();
        lines.push(SCOPE.to_owned());
        lines.push(format!("Technology {} {} (SHA-256 {})", provenance.pdk.name, provenance.pdk.version, provenance.pdk.sha256));
        if let Some(provenance) = &self.probe.report().provenance {
            lines.push(format!("Tool {} {}", provenance.tool, provenance.tool_version));
        }
        Ok(lines.join("\n"))
    }

    /// The cell that was placed for the asked instance, and what that is worth.
    fn meant_text(&self, lines: &mut Vec<String>, MeantPlace { path, bounds, check }: &MeantPlace, links: &[DeviceLink]) -> Result<()> {
        let names = cut(&self.layout_names(path)?.join("/"));
        let within = bounds.as_ref().map_or_else(|| "with nothing in it".to_owned(), |bounds| format!("within {}", box_text(bounds)));
        lines.push(format!("The cell that was placed for it is {}, {within}", quoted(&names)));
        lines.push(format!("  {}", check_text(check, |path| self.path_text(path))?));
        let is_one_of_several = links.iter().any(|link| link.layout.len() > 1 || link.schematic.len() > 1);
        if matches!(check, LinkCheck::Agrees(_)) && is_one_of_several {
            lines.push("  The comparison alone does not tell it apart from the others of its group below".to_owned());
        }
        Ok(())
    }

    /// The names of the placed cells on a path of the layout.
    fn layout_names(&self, path: &[InstanceId]) -> Result<Vec<&str>> {
        let steps: Vec<_> = path.iter().map(|&instance| PathStep { instance, column: 0, row: 0 }).collect();
        let instances = self.session.instances_on_path(self.names.view, &steps)?;
        Ok(instances.into_iter().map(|instance| instance.name.as_str()).collect())
    }

    fn links_text(&self, lines: &mut Vec<String>, links: &[DeviceLink]) -> Result<()> {
        for link in links.iter().take(LISTED) {
            lines.push(match (link.layout.len(), link.schematic.len()) {
                (1, 1) => "Transistor".to_owned(),
                (layout, schematic) => {
                    format!("Group of {layout} in the layout and {schematic} in the schematic, which the comparison cannot tell apart")
                }
            });
            if link.bulk_open {
                lines.push("  The bulk was not compared, because the taps in the layout do not say which net it is on".to_owned());
            }
            if link.other_type {
                lines.push("  The two sides can be different devices of the PDK. The comparison does not tell them apart".to_owned());
            }
            if !link.is_whole() {
                lines.push(match link.channels() {
                    (drawn, Some(asked)) if drawn == asked => {
                        format!("  Both sides have {drawn} channels here, and not each member as many. So some can be missing and others extra")
                    }
                    (drawn, Some(asked)) => format!("  The layout has {drawn} channel(s) here, and the schematic asks for {asked}"),
                    (_, None) => "  How many channels the schematic asks for here is not known, so some can be missing or extra".to_owned(),
                });
            }
            // One list for each side, with all that was merged on the same line as the first of it.
            for (side, count) in [("layout", link.layout.len()), ("schematic", link.schematic.len())] {
                for index in 0..count.min(LISTED) {
                    let (names, merged) = if side == "layout" {
                        let merged = &link.layout[index];
                        (merged.iter().take(LISTED).map(|device| self.layout_member_text(device)).collect::<Result<Vec<_>>>()?, merged.len())
                    } else {
                        let merged = &link.schematic[index];
                        (merged.iter().take(LISTED).map(|device| self.drawn_text(device)).collect::<Result<Vec<_>>>()?, merged.len())
                    };
                    if merged > 1 {
                        lines.push(format!("  {side}: {merged} merged into one"));
                        lines.extend(names.into_iter().map(|name| format!("    {name}")));
                        lines.extend(more(merged).map(|more| format!("    {more}")));
                    } else {
                        lines.extend(names.into_iter().map(|name| format!("  {side}: {name}")));
                    }
                }
                lines.extend(more(count).map(|more| format!("  {side}: {more}")));
            }
        }
        lines.extend(more(links.len()));
        Ok(())
    }

    /// A transistor with the shapes that form its channel.
    fn layout_member_text(&self, device: &PlacedDevice) -> Result<String> {
        let shapes = self.session.channel_shapes(self.probe, &device.name)?;
        let names = shapes.iter().take(LISTED).map(|shape| self.names.name(shape)).collect::<Result<Vec<_>>>()?;
        let more = if shapes.len() > LISTED { format!(" and {} more", shapes.len() - LISTED) } else { String::new() };
        Ok(format!("{}, formed by {}{more}", self.placed_text(device), names.join(", ")))
    }

    fn placed_net_text(&self, net: &PlacedNet) -> String {
        match (&net.bounds, net.place) {
            (Some(bounds), Some(NetPlace::Conductors(number))) => {
                format!("{} (net {number}), within {}", quoted(&net.name), box_text(bounds))
            }
            (_, None) => format!("{}, a port of the layout that is on no net of its own", quoted(&net.name)),
            _ => format!("{}, a well or the substrate whose taps do not say which net it is on", quoted(&net.name)),
        }
    }

    /// The other side of a net, or both sides if it is not the only one of its own.
    fn counterpart_text(&self, lines: &mut Vec<String>, counterpart: &NetCounterpart, from_schematic: bool) -> Result<()> {
        let link = match counterpart {
            NetCounterpart::Link(link) => link,
            NetCounterpart::None(reason) => {
                lines.push(format!("  No counterpart: {}", Self::net_reason(*reason)));
                return Ok(());
            }
        };
        let (layout, schematic) = (link.layout.len(), link.schematic.len());
        if layout != 1 || schematic != 1 {
            lines.push(format!("  Group of {layout} in the layout and {schematic} in the schematic, which the comparison cannot tell apart"));
        }
        if from_schematic || layout > 1 {
            lines.extend(link.layout.iter().take(LISTED).map(|net| format!("  layout: {}", self.placed_net_text(net))));
            lines.extend(more(layout).map(|more| format!("  layout: {more}")));
        }
        if !from_schematic || schematic > 1 {
            for net in link.schematic.iter().take(LISTED) {
                lines.push(format!("  schematic: {}", self.net_place_text(net)?));
            }
            lines.extend(more(schematic).map(|more| format!("  schematic: {more}")));
        }
        Ok(())
    }

    fn layer_json(&self, layer: LayerId) -> Value {
        json!({ "layer": layer.0, "layer_name": self.names.layers.get(&layer) })
    }

    fn placed_json(&self, lists: &mut Lists, device: &PlacedDevice) -> Result<String> {
        let shapes = self.session.channel_shapes(self.probe, &device.name)?;
        let shapes = lists.array("channel_shapes", &shapes, |_, shape| Ok(self.names.name_json(shape)?.to_string()))?;
        let members = json!({
            "name": device.name,
            "device": device.device,
            "active": self.layer_json(device.active),
            "gate": self.layer_json(device.gate),
            "channel_nm": box_json(&device.channel),
        });
        Ok(object(&members, &[("channel_shapes", shapes)]))
    }

    fn drawn_json(&self, device: &DrawnDevice) -> Result<Value> {
        Ok(json!({ "path": self.path_names(&device.path)?, "device": device.device, "channels": device.channels }))
    }

    fn link_json(&self, lists: &mut Lists, link: &DeviceLink) -> Result<String> {
        let (drawn, asked) = link.channels();
        let members = json!({
            "certain": link.is_certain(),
            "bulk_compared": !link.bulk_open,
            "same_device": !link.other_type,
            "counts": { "layout": link.layout.len(), "schematic": link.schematic.len() },
            "channels": { "layout": drawn, "schematic": asked },
        });
        let layout = lists.array("link_layout", &link.layout, |lists, merged| {
            lists.array("merged_layout", merged, |lists, device| self.placed_json(lists, device))
        })?;
        let schematic = lists.array("link_schematic", &link.schematic, |lists, merged| {
            lists.array("merged_schematic", merged, |_, device| Ok(self.drawn_json(device)?.to_string()))
        })?;
        Ok(object(&members, &[("layout", layout), ("schematic", schematic)]))
    }

    fn placed_net_json(&self, net: &PlacedNet) -> Value {
        let (number, no_place) = match net.place {
            Some(NetPlace::Conductors(number)) => (Some(number), None),
            Some(NetPlace::Body(_)) => (None, Some("undecided_bulk")),
            None => (None, Some("port_without_net")),
        };
        let mut members = json!({ "name": net.name, "net": number, "bounds_nm": net.bounds.as_ref().map(box_json) });
        if let Some(reason) = no_place {
            members["no_place"] = json!(reason);
        }
        members
    }

    fn net_place_json(&self, SchematicNetPlace { path, net }: &SchematicNetPlace) -> Result<Value> {
        Ok(json!({ "path": self.path_names(path)?, "net": net }))
    }

    /// A net with these members and its counterpart.
    fn counterpart_json(&self, lists: &mut Lists, mut members: Value, counterpart: &NetCounterpart) -> Result<String> {
        members["certain"] = json!(counterpart.is_certain());
        let link = match counterpart {
            NetCounterpart::Link(link) => link,
            NetCounterpart::None(reason) => {
                members["no_counterpart"] = json!(reason_name(*reason));
                return Ok(members.to_string());
            }
        };
        members["counts"] = json!({ "layout": link.layout.len(), "schematic": link.schematic.len() });
        let layout = lists.array("link_layout", &link.layout, |_, net| Ok(self.placed_net_json(net).to_string()))?;
        let schematic = lists.array("link_schematic", &link.schematic, |_, net| Ok(self.net_place_json(net)?.to_string()))?;
        Ok(object(&members, &[("layout", layout), ("schematic", schematic)]))
    }

    /// The lists stop once they hold `limit` bytes together, and `left_out` counts the rest.
    fn json(&self, limit: usize) -> Result<String> {
        let mut lists = Lists { room: limit, left_out: BTreeMap::new() };
        let links = |lists: &mut Lists, links: &[DeviceLink]| lists.array("links", links, |lists, link| self.link_json(lists, link));
        let same_model = |reason: &NoLink| if let NoLink::NoneConnectedAlike { same_model } = reason { Some(*same_model) } else { None };
        let unlinked = |device: String, reason: &NoLink| {
            let members = json!({ "no_counterpart": reason_name(*reason), "others_of_model": same_model(reason) });
            object(&members, &[("transistor", device)])
        };
        let (mut asked, mut arrays) = (json!({}), Vec::new());
        match (&self.args.target, self.answer) {
            (ProbeTarget::Instance(names), Answer::Instance(answer)) => {
                asked = json!({ "instance": names });
                asked["bounds_nm"] = json!(answer.bounds.as_ref().map(box_json));
                asked["complete"] = json!(answer.complete);
                if let Some(MeantPlace { path, bounds, check }) = &answer.meant {
                    asked["placed_cell"] = json!({
                        "path": self.layout_names(path)?,
                        "bounds_nm": bounds.as_ref().map(box_json),
                        "drawing": check_json(check, |path| Ok(json!(self.path_names(path)?)))?,
                    });
                }
                arrays.push(("links", links(&mut lists, &answer.links)?));
                let entry = |_: &mut Lists, (device, reason): &(DrawnDevice, NoLink)| Ok(unlinked(self.drawn_json(device)?.to_string(), reason));
                arrays.push(("unlinked", lists.array("unlinked", &answer.unlinked, entry)?));
            }
            (ProbeTarget::Net(names, net), Answer::Net(outermost, counterpart)) => {
                asked = json!({ "net": { "path": names, "net": net } });
                let members = json!({ "outermost": self.net_place_json(outermost)? });
                arrays.push(("link", self.counterpart_json(&mut lists, members, counterpart)?));
            }
            (ProbeTarget::At(at), Answer::Place(answer)) => {
                asked = json!({ "at_nm": [at.x, at.y] });
                arrays.push(("channels_here", lists.array("channels_here", &answer.here, |_, device| Ok(json!(device.name).to_string()))?));
                arrays.push(("links", links(&mut lists, &answer.links)?));
                let entry = |lists: &mut Lists, (device, reason): &(PlacedDevice, NoLink)| Ok(unlinked(self.placed_json(lists, device)?, reason));
                arrays.push(("unlinked", lists.array("unlinked", &answer.unlinked, entry)?));
                let entry = |lists: &mut Lists, (layers, net, counterpart): &(Vec<LayerId>, PlacedNet, NetCounterpart)| {
                    let mut members = self.placed_net_json(net);
                    members["layers"] = layers.iter().map(|&layer| self.layer_json(layer)).collect();
                    self.counterpart_json(lists, members, counterpart)
                };
                arrays.push(("nets_here", lists.array("nets_here", &answer.nets, entry)?));
            }
            _ => {}
        }
        arrays.extend(linked_names_json(&mut lists, &self.probe.extraction().scope().linked_names, &self.names.layers)?);
        let provenance = self.probe.provenance();
        let members = json!({
            "library": self.args.library,
            "cell": self.args.cell,
            "asked": asked,
            "certain": self.answer.is_certain(),
            "basis": basis_name(self.probe.basis()),
            "comparison": status(&self.probe.report().verdict),
            "findings": self.findings(),
            "merge": merge_name(self.args.merge),
            "parameter_rules": rules_json(&self.probe.report().options.parameters),
            "left_out": lists.left_out,
            "scope": SCOPE,
            "revision": provenance.revision.0,
            "technology": provenance.pdk,
            "tool": self.probe.report().provenance.as_ref().map(|made| json!({ "name": made.tool, "version": made.tool_version })),
        });
        Ok(object(&members, &arrays))
    }
}

/// How many entries the text leaves out, if there are any.
fn more(count: usize) -> Option<String> {
    (count > LISTED).then(|| format!("and {} more. Use --json to list them", count - LISTED))
}

#[cfg(test)]
mod tests {
    use siliconcraft_engine::{Origin, PinTouch, Placement};
    use siliconcraft_geometry::Transform;

    use super::*;

    /// An NMOS without labels, beside a schematic with one PMOS. They are connected alike and of another type.
    #[test]
    fn json_lists_stop_at_the_limit_and_count_what_is_missing() -> Result<()> {
        let failed = |error: std::io::Error| Refusal::io("test", error.to_string());
        let dir = std::env::temp_dir().join(format!("siliconcraft-cli-probe-{}", std::process::id()));
        let (package, project) = (dir.join("package"), dir.join("chip"));
        std::fs::create_dir_all(package.join("models")).map_err(failed)?;
        for (fence, comment) in [("```toml\n", "# "), ("```spice\n", "* ")] {
            for block in include_str!("../../../docs/pdk-package-format.md").split(fence).skip(1) {
                let text = block.split("```").next().unwrap_or_default();
                let name = text.lines().next().and_then(|line| line.strip_prefix(comment)).unwrap_or("unnamed");
                std::fs::write(package.join(name), text).map_err(failed)?;
            }
        }
        Session::create(&project, "chip", Some(&package))?;
        let mut database = siliconcraft_database::Database::new()?;
        let library = database.create_library("work")?;
        let cell = database.create_cell(library, "FET")?;
        let layout = database.add_view(cell, ViewKind::Layout)?;
        for (layer, corners) in [(1, [0, 0, 300, 240]), (2, [100, -20, 200, 260]), (3, [-30, -30, 330, 270])] {
            let [x0, y0, x1, y1] = corners;
            let area = Rect { min: Point { x: x0, y: y0 }, max: Point { x: x1, y: y1 } };
            database.insert_shape(layout, LayerId(layer), siliconcraft_database::Geometry::Rect(area))?;
        }
        siliconcraft_storage::save(&project, &database)?;
        let mut session = Session::open_with_pdk(&project, &package)?;
        std::fs::remove_dir_all(&dir).map_err(failed)?;
        session.create_schematic("work", "FET", session.database()?.revision()?, Origin::Person)?;
        let schematic = session.find_schematic("work", "FET")?;
        let placement = Placement { name: "MP".into(), transform: Transform::default(), touch: PinTouch::Refuse };
        let size = [("w", "1u"), ("l", "130n")].map(|(name, value)| (name.to_owned(), value.to_owned()));
        session.add_device(schematic, "pmos_core", &size, placement, session.database()?.revision()?, Origin::Person)?;

        let at = Point { x: 150, y: 100 };
        let args = ProbeArgs {
            dir: project,
            cell: "FET".into(),
            library: "work".into(),
            pdk: package,
            target: ProbeTarget::At(at),
            merge: ParallelTransistors::Keep,
            ignore: Vec::new(),
            json: true,
        };
        let probe = session.cross_probe(layout, schematic, &CompareOptions::default())?;
        let answer = Answer::Place(session.probe_point(&probe, at)?);
        let names = Names { session: &session, view: layout, layers: BTreeMap::new(), library: "work", cell: "FET" };
        let printer = Printer { args: &args, session: &session, schematic, probe: &probe, names, answer: &answer };
        let report = |limit| Ok::<Value, Refusal>(serde_json::from_str(&printer.json(limit)?).unwrap_or_default());
        let lengths = |report: &Value| ["channels_here", "links", "unlinked", "nets_here"].map(|list| report[list].as_array().map(Vec::len));
        let (full, cut) = (report(JSON_LISTS)?, report(1)?);
        assert_eq!((lengths(&full), &full["left_out"]), ([Some(1), Some(1), Some(0), Some(1)], &json!({})));
        assert_eq!((lengths(&cut), &cut["left_out"]), ([Some(1), Some(0), Some(0), Some(0)], &json!({ "links": 1, "nets_here": 1 })));
        assert_eq!((&full["basis"], &full["links"][0]["same_device"]), (&json!("connections"), &json!(false)));
        assert_eq!((&full["certain"], &cut["certain"]), (&json!(false), &json!(false)));
        Ok(())
    }

    #[test]
    fn a_target_is_names_between_slashes_or_a_point() -> Result<()> {
        let names = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect::<Vec<_>>();
        assert_eq!(parse_target("--instance", "X1/MN")?, ProbeTarget::Instance(names(&["X1", "MN"])));
        assert_eq!(parse_target("--net", "OUT")?, ProbeTarget::Net(vec![], "OUT".into()));
        assert_eq!(parse_target("--net", "X1/X2/n")?, ProbeTarget::Net(names(&["X1", "X2"]), "n".into()));
        let point = |x, y| ProbeTarget::At(Point { x, y });
        assert_eq!(
            (parse_target("--at", "-100,50")?, parse_target("--at", "9223372036854775807,-9223372036854775808")?),
            (point(-100, 50), point(i64::MAX, i64::MIN))
        );
        for (option, value) in [
            ("--instance", ""),
            ("--instance", "/M1"),
            ("--instance", "X1//M1"),
            ("--net", "X1/"),
            ("--at", "5"),
            ("--at", "1,2,3"),
            ("--at", "1.5,2"),
            ("--at", "1, 2"),
            ("--at", "9223372036854775808,0"),
        ] {
            assert!(matches!(parse_target(option, value), Err(Refusal::Invalid { reason, .. }) if reason.contains(option)), "{option} {value}");
        }
        Ok(())
    }
}
