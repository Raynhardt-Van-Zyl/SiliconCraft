//! Placing the layout of schematic instances, and saying what is known about it.

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsStr;
use std::path::PathBuf;

use serde_json::json;
use siliconcraft_engine::{
    CellFrom, CellName, InstanceId, LayerId, Origin, PathStep, PinMetal, PlaceReport, PlaceRequest, PlacedLayout, Point, PresentLayout, PresentState,
    Rotation, Session, Transform, ViewId, Which,
};
use siliconcraft_geometry::Coord;

use crate::lvs::cut;
use crate::nets::{JSON_LISTS, LISTED, Lists, listing, object, quoted, section};
use crate::probe::{box_json, box_text, check_json, check_text};
use crate::schematic::parse_orientation;
use crate::schematic::report::{bounded_refusal, orientation};
use crate::{Refusal, Result, VERSION, option_value, pdk_required, text_option};

const WHAT: &str = "cli::place_layout";

const HELP: &str = "\
Usage
  siliconcraft-cli place-layout <dir> <cell> --library <name> --pdk <dir>
      (--missing | --instance <name> [--instance <name>]...)
      [--at \"<x>,<y>\" [--orient <o>]] [--distance <nm>] [--no-tap] [--ignore <parameter>]...
      [--replace] [--dry-run] [--json]
  siliconcraft-cli place-layout --help

Places the layout of instances of the cell's schematic in the layout of the cell, and saves the project. A cell
without a layout gets one. Each placed cell has the name of its instance, and the project records which
instance it was placed for. The cells are not connected: draw the wires at the pins that the report lists.

A transistor of the PDK gets a generated cell with all of its fingers and copies, in the library with the name of
the PDK. Equal transistors share one cell. If somebody edited that cell, it is left alone and a new one is made.
An instance of a cell of the design gets the layout of that cell, which must have one. Nothing draws a
resistor, a capacitor or another device yet: draw it by hand.
The size comes from w, l, m and the number of fingers of the instance, exactly. w and l have to be set, and be
whole nanometres on the grid. Any other parameter that is set, such as ad, is refused, because the layout would
not show it. --ignore <parameter> places the transistor anyway, and the report names what was ignored.
A transistor has a contact to its well or to the substrate, without which lvs cannot tell the net of the bulk.
--no-tap leaves it out, for a PDK that does not say how to draw one.

--missing places every instance that has no placed cell yet. If one of them cannot be placed, none is.
It refuses a layout with transistors that are in no cell placed for an instance, because one of them can be
what is missing. The same goes for a cell that was placed for one instance and is connected as another one that
has none. Name the instances then.
--instance places the named ones. --at gives the position of one, in nm: the lower left corner of its first
channel, or the origin of a cell of the design. Quote it in PowerShell. --orient turns it, with the names that
schematic uses. Nothing checks what is around that position. Run drc.
Without --at the cells go in a row right of the layout, as far apart as the spacing rules of the PDK
ask for. --distance makes that larger. The report names the layers without a spacing rule, and the rules that
nothing checks.

An instance that has its cell already is not placed again. The report says whether the cell still has the
transistors that the instance asks for, and whether the drawing connects it as this instance.
--replace takes away the placed cell with the name of a named instance, and places the right one where it was.
That is also the way to add the contact of the bulk later, or with --no-tap to take it away.
Wires stay where they are, so look at the new pins. Moving a cell or editing its shapes keeps the record.
lvs does not use the record, and probe shows it apart from what the comparison finds.

--dry-run says what would be placed and changes nothing. No command takes back what is saved: use Git for that.
place-layout exits with 0 when every asked instance has its layout. It exits with 2 when that is so and something
that was there needs a look: a cell that is not what its instance asks for, a drawing that contradicts a
record, or a record of an instance that is gone. It exits with 1 when it refused, and nothing changed.
The report prints up to 20 entries of each kind. --json lists them all, up to 64 MiB.
";

/// A `place-layout` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaceCommand {
    Help,
    Version,
    Run(Box<PlaceArgs>),
}

/// The arguments of `place-layout`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaceArgs {
    pub dir: PathBuf,
    pub cell: String,
    pub library: String,
    pub pdk: PathBuf,
    /// By name. Nothing for every instance without a placed cell.
    pub instances: Option<Vec<String>>,
    pub at: Option<Transform>,
    pub distance: Option<Coord>,
    pub bulk_contact: bool,
    pub ignore: Vec<String>,
    pub replace: bool,
    pub dry_run: bool,
    pub json: bool,
}

fn invalid(reason: impl Into<String>) -> Refusal {
    Refusal::invalid(WHAT, reason)
}

fn parse_point(text: &str) -> Result<Point> {
    let point = text.split_once(',').and_then(|(x, y)| Some(Point { x: x.parse().ok()?, y: y.parse().ok()? }));
    point.ok_or_else(|| invalid(format!("--at {} must be <x>,<y> in whole nanometres", quoted(text))))
}

/// Parse the arguments after `place-layout`.
pub(crate) fn parse<'a>(mut args: impl Iterator<Item = &'a OsStr>) -> Result<PlaceCommand> {
    let once = |is_new: bool, option: &str| if is_new { Ok(()) } else { Err(invalid(format!("{option} is given more than once"))) };
    let (mut dir, mut cell, mut library, mut pdk) = (None, None, None, None);
    let (mut at, mut turned, mut distance): (Option<Point>, Option<(bool, Rotation)>, Option<Coord>) = (None, None, None);
    let (mut instances, mut ignore): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    let (mut missing, mut no_tap, mut replace, mut dry_run, mut json, mut positional_only) = (false, false, false, false, false, false);
    while let Some(arg) = args.next() {
        match if positional_only { None } else { arg.to_str() } {
            Some("--") => positional_only = true,
            Some("--help" | "-h") => return Ok(PlaceCommand::Help),
            Some("help") if dir.is_none() => return Ok(PlaceCommand::Help),
            Some("--version") => return Ok(PlaceCommand::Version),
            Some("--missing") => missing = true,
            Some("--no-tap") => no_tap = true,
            Some("--replace") => replace = true,
            Some("--dry-run") => dry_run = true,
            Some("--json") => json = true,
            Some("--library") => once(library.replace(text_option(&mut args, "--library")?.to_owned()).is_none(), "--library")?,
            Some(text) if text.starts_with("--library=") => {
                once(library.replace(text["--library=".len()..].to_owned()).is_none(), "--library")?;
            }
            Some("--pdk") => once(pdk.replace(PathBuf::from(option_value(&mut args, "--pdk")?)).is_none(), "--pdk")?,
            Some("--instance") => {
                let name = text_option(&mut args, "--instance")?.to_owned();
                once(!instances.contains(&name), &format!("--instance {}", quoted(&name)))?;
                instances.push(name);
            }
            Some("--at") => once(at.replace(parse_point(text_option(&mut args, "--at")?)?).is_none(), "--at")?,
            Some("--orient") => once(turned.replace(parse_orientation(text_option(&mut args, "--orient")?)?).is_none(), "--orient")?,
            Some("--distance") => {
                let text = text_option(&mut args, "--distance")?;
                let refuse = || invalid(format!("--distance {} must be a whole number of nanometres, not below 0", quoted(text)));
                let value: Coord = text.parse().ok().filter(|&value| value >= 0).ok_or_else(refuse)?;
                once(distance.replace(value).is_none(), "--distance")?;
            }
            Some("--ignore") => {
                let name = text_option(&mut args, "--ignore")?.to_owned();
                if name.is_empty() || name.contains(|letter: char| letter.is_whitespace() || letter == '=') {
                    return Err(invalid(format!("--ignore {} must be the name of a parameter", quoted(&name))));
                }
                once(!ignore.iter().any(|before| before.eq_ignore_ascii_case(&name)), &format!("--ignore {}", quoted(&name)))?;
                ignore.push(name);
            }
            _ if !positional_only && arg.as_encoded_bytes().starts_with(b"-") => {
                return Err(invalid(format!("unexpected option {arg:?}. Use place-layout --help for usage.")));
            }
            _ if dir.is_none() => dir = Some(PathBuf::from(arg)),
            _ if cell.is_none() => cell = Some(arg.to_str().ok_or_else(|| invalid("the cell name must be valid UTF-8"))?.to_owned()),
            _ => return Err(invalid(format!("unexpected argument {arg:?}. Use place-layout --help for usage."))),
        }
    }

    let (Some(dir), Some(cell)) = (dir, cell) else { return Err(invalid("place-layout takes <dir> <cell>. Use place-layout --help for usage.")) };
    let library = library.ok_or_else(|| invalid("--library is required to select the cell's library"))?;
    let pdk = pdk.ok_or_else(|| pdk_required(WHAT, "to load the project's devices and rules"))?;
    if missing != instances.is_empty() {
        return Err(invalid("one of --missing and --instance is required to say what to place, and not both"));
    }
    if missing && replace {
        return Err(invalid("--replace is about a cell that is there already, so it needs --instance and not --missing"));
    }
    if at.is_none() && turned.is_some() {
        return Err(invalid("--orient needs --at, because the cells of a row are not turned"));
    }
    if at.is_some() {
        let refuse = |other: &str| Err(invalid(format!("--at is the position of one new cell, so it cannot be given with {other}")));
        match instances.len() {
            0 => return refuse("--missing"),
            1 if replace => return refuse("--replace, which keeps the position"),
            1 if distance.is_some() => return refuse("--distance, which is for a row"),
            1 => {}
            _ => return refuse("several instances"),
        }
    }
    let at = at.map(|offset| {
        let (mirror_x, rotation) = turned.unwrap_or_default();
        Transform { mirror_x, rotation, offset }
    });
    let instances = (!missing).then_some(instances);
    let bulk_contact = !no_tap;
    Ok(PlaceCommand::Run(Box::new(PlaceArgs { dir, cell, library, pdk, instances, at, distance, bulk_contact, ignore, replace, dry_run, json })))
}

/// Run a `place-layout` command. Gives the report, and whether nothing that was there before needs a look.
pub(crate) fn run(command: &PlaceCommand) -> Result<(String, bool)> {
    let args = match command {
        PlaceCommand::Help => return Ok((HELP.trim_end().to_owned(), true)),
        PlaceCommand::Version => return Ok((VERSION.to_owned(), true)),
        PlaceCommand::Run(args) => args,
    };
    let mut session = Session::open_with_pdk(&args.dir, &args.pdk)?;
    let schematic = session.find_schematic(&args.library, &args.cell)?;
    let which = match &args.instances {
        None => Which::Missing { distance: args.distance },
        Some(names) => {
            Which::Named { instances: find_instances(&session, schematic, names)?, at: args.at, distance: args.distance, replace: args.replace }
        }
    };
    let request = PlaceRequest { schematic, which, bulk_contact: args.bulk_contact, ignore: args.ignore.clone() };
    let base = session.database()?.revision()?;
    let report = if args.dry_run {
        session.preview_layouts(&request, base).map_err(bounded_refusal)?
    } else {
        let origin = Origin::Script { name: "siliconcraft-cli".to_owned() };
        let report = session.place_layouts(&request, base, origin).map_err(bounded_refusal)?;
        if report.changes.is_some() {
            session.save()?;
        }
        report
    };
    let layers = session.technology()?.layers.iter().map(|layer| (layer.id, layer.name.as_str())).collect();
    let printer = Printer { args, session: &session, schematic, report: &report, layers };
    let output = if args.json { printer.json(JSON_LISTS)? } else { printer.text()? };
    Ok((output, !report.needs_attention()))
}

/// The instances with these names. All that are missing are named at once.
fn find_instances(session: &Session, schematic: ViewId, names: &[String]) -> Result<Vec<InstanceId>> {
    let instances = &session.database()?.view(schematic)?.instances;
    let by_name: HashMap<&str, InstanceId> = instances.values().map(|instance| (instance.name.as_str(), instance.id)).collect();
    let missing: Vec<_> = names.iter().filter(|name| !by_name.contains_key(name.as_str())).map(|name| quoted(name)).collect();
    if !missing.is_empty() {
        return Err(invalid(format!("the schematic has no instance {}", listing(missing.iter()))));
    }
    Ok(names.iter().filter_map(|name| by_name.get(name.as_str()).copied()).collect())
}

struct Printer<'a> {
    args: &'a PlaceArgs,
    session: &'a Session,
    schematic: ViewId,
    report: &'a PlaceReport,
    layers: BTreeMap<LayerId, &'a str>,
}

/// How many channels a layout has for a transistor.
fn channels(placed: &PlacedLayout) -> u64 {
    placed.params.as_ref().map_or(0, |params| u64::from(params.fingers) * u64::from(params.multiplier))
}

fn source_name(source: &CellFrom) -> &'static str {
    match source {
        CellFrom::DesignCell => "design",
        CellFrom::Generated => "generated",
        CellFrom::Reused => "reused",
        CellFrom::BesideEdited { .. } => "beside_edited",
    }
}

fn state_name(state: &PresentState) -> &'static str {
    match state {
        PresentState::Current => "current",
        PresentState::SameTransistors => "same_transistors",
        PresentState::Changed { .. } => "changed",
        PresentState::Unknown { .. } => "unknown",
    }
}

impl Printer<'_> {
    /// Whether every new cell is in the row, which keeps a distance to everything else.
    fn are_neighbours_checked(&self) -> bool {
        self.args.at.is_none() && self.report.placed.iter().all(|placed| placed.replaced.is_none())
    }

    fn layer(&self, layer: LayerId) -> String {
        self.layers.get(&layer).map_or_else(|| format!("layer {}", layer.0), |name| (*name).to_owned())
    }

    /// The names of the instances on a path of the schematic.
    fn path_names(&self, path: &[InstanceId]) -> Result<Vec<&str>> {
        let steps: Vec<_> = path.iter().map(|&instance| PathStep { instance, column: 0, row: 0 }).collect();
        Ok(self.session.instances_on_path(self.schematic, &steps)?.into_iter().map(|instance| instance.name.as_str()).collect())
    }

    fn text(&self) -> Result<String> {
        let (report, args) = (self.report, self.args);
        let place = format!("cell {} in library {}", quoted(&args.cell), quoted(&args.library));
        let revision = self.session.database()?.revision()?.0;
        let count = report.placed.len();
        let mut lines = vec![match (&report.changes, count) {
            (Some(_), _) => format!("Placed the layout of {count} instance(s) of {place}, now at revision {revision}"),
            (None, 0) => format!("Nothing to place in the layout of {place} at revision {revision}"),
            (None, _) => format!("Would place the layout of {count} instance(s) of {place}. --dry-run changed nothing"),
        }];
        section(&mut lines, "Placed", &report.placed, |placed| Ok(self.placed_text(placed)))?;
        if count > 0 {
            lines.push("These cells are not connected yet. Draw wires to the pins above".to_owned());
            if report.placed.iter().any(|placed| channels(placed) > 1) {
                lines.push("lvs and probe compare a transistor of several channels as one only with --merge multipliers".to_owned());
            }
        }
        section(&mut lines, "Placed before", &report.present, |present| self.present_text(present))?;
        section(
            &mut lines,
            "Cells whose instance is gone from the schematic. Remove them, or replace them if one has the name now",
            &report.gone,
            |name| Ok(quoted(name)),
        )?;
        if count > 0 {
            if let Some(distance) = report.distance {
                lines.push(format!("The cells of the row are {distance} nm apart or a little more, which keeps the spacing rules of the PDK"));
            }
            lines.push("Not checked".to_owned());
            if !self.are_neighbours_checked() {
                lines.push("  What is around a cell with a given position, or with that of the cell it replaces. Run drc".to_owned());
            }
            if !report.without_spacing.is_empty() {
                let layers = listing(report.without_spacing.iter().map(|layer| cut(layer)));
                lines.push(format!("  The PDK has no spacing rule between shapes on {layers}"));
            }
            for rule in report.unchecked.iter().take(LISTED) {
                lines.push(format!("  Rule {}: {}", quoted(&rule.rule_id), cut(&one_line(&rule.reason))));
            }
            let more = report.unchecked.len().saturating_sub(LISTED);
            lines.extend((more > 0).then(|| format!("  and {more} more rules. Use --json to list them")));
        }
        Ok(lines.join("\n"))
    }

    fn placed_text(&self, placed: &PlacedLayout) -> String {
        let CellName { library, cell } = &placed.master;
        let source = match &placed.source {
            CellFrom::DesignCell => "of the design".to_owned(),
            CellFrom::Generated => "generated now".to_owned(),
            CellFrom::Reused => "generated earlier".to_owned(),
            CellFrom::BesideEdited { edited } => format!("because {} was edited and is left as it is", quoted(edited)),
        };
        let mut lines = vec![format!("{}: cell {} in library {}, {source}", quoted(&placed.name), quoted(cell), quoted(library))];
        if let Some(params) = &placed.params {
            let tap = if params.bulk_contact { "a bulk contact" } else { "no bulk contact, so nothing connects its bulk" };
            let count = channels(placed);
            lines.push(format!(
                "{}, {count} channel(s) of {} x {} nm (fingers {}, m {}), with {tap}",
                quoted(&params.device),
                params.finger_width,
                params.length,
                params.fingers,
                params.multiplier
            ));
        }
        let Point { x, y } = placed.transform.offset;
        let turned = orientation(&placed.transform);
        lines.push(format!("at ({x}, {y}) {turned}, within {}", box_text(&placed.bounds)));
        lines.extend(placed.pins.iter().map(|pin| self.pin_text(pin)));
        if !placed.ignored.is_empty() {
            let values: Vec<_> = placed.ignored.iter().map(|(name, value)| format!("{name}={}", cut(value))).collect();
            lines.push(format!("not shown in the layout, because of --ignore: {}", listing(values.iter())));
        }
        if placed.replaced.is_some() {
            lines.push("in place of the cell that had this name. The wires are as they were".to_owned());
        }
        lines.join("\n    ")
    }

    fn pin_text(&self, PinMetal { terminal, islands }: &PinMetal) -> String {
        if islands.is_empty() {
            return format!("pin {}: no metal", quoted(terminal));
        }
        let islands: Vec<_> = islands.iter().map(|(layer, area)| format!("{} {}", self.layer(*layer), box_text(area))).collect();
        format!("pin {}: {}", quoted(terminal), listing(islands.iter()))
    }

    fn present_text(&self, present: &PresentLayout) -> Result<String> {
        let state = match &present.state {
            PresentState::Current => "the cell is what the instance asks for".to_owned(),
            PresentState::SameTransistors => {
                "the cell has the transistors that the instance asks for, and its other shapes were drawn or edited".into()
            }
            PresentState::Changed { asked, drawn } => {
                format!("the instance asks for {}, and the cell has {}. --replace places the right one", cut(asked), cut(drawn))
            }
            PresentState::Unknown { reason } => format!("the cell could not be compared: {}", cut(reason)),
        };
        let check = check_text(&present.check, |path| Ok(cut(&self.path_names(path)?.join("/"))))?;
        Ok(format!("{}: {state}\n    {check}", quoted(&present.name)))
    }

    /// The lists stop once they hold `limit` bytes together, and `left_out` counts the rest.
    fn json(&self, limit: usize) -> Result<String> {
        let report = self.report;
        let mut lists = Lists { room: limit, left_out: BTreeMap::new() };
        let layer = |layer: LayerId| json!({ "layer": layer.0, "layer_name": self.layers.get(&layer) });
        let placed = |lists: &mut Lists, placed: &PlacedLayout| {
            let Transform { offset, .. } = placed.transform;
            let edited = if let CellFrom::BesideEdited { edited } = &placed.source { Some(edited) } else { None };
            let params = placed.params.as_ref().map(|params| {
                json!({
                    "device": params.device,
                    "finger_width_nm": params.finger_width,
                    "length_nm": params.length,
                    "fingers": params.fingers,
                    "multiplier": params.multiplier,
                    "bulk_contact": params.bulk_contact,
                })
            });
            let members = json!({
                "instance": placed.name,
                "instance_id": placed.instance.0,
                "library": &*placed.master.library,
                "cell": &*placed.master.cell,
                "source": source_name(&placed.source),
                "edited_cell": edited,
                "transistor": params,
                "at_nm": [offset.x, offset.y],
                "orientation": orientation(&placed.transform),
                "bounds_nm": box_json(&placed.bounds),
                "ignored": placed.ignored.iter().map(|(name, value)| json!({ "name": name, "value": value })).collect::<Vec<_>>(),
                "replaced_id": placed.replaced.map(|replaced| replaced.0),
            });
            let pin = |lists: &mut Lists, pin: &PinMetal| {
                let islands = lists.array("islands", &pin.islands, |_, (on, area)| {
                    let mut members = layer(*on);
                    members["area_nm"] = box_json(area);
                    Ok(members.to_string())
                })?;
                Ok(object(&json!({ "terminal": pin.terminal }), &[("islands", islands)]))
            };
            let pins = lists.array("pins", &placed.pins, pin)?;
            Ok(object(&members, &[("pins", pins)]))
        };
        let present = |_: &mut Lists, present: &PresentLayout| {
            let mut members = json!({
                "instance": present.name,
                "instance_id": present.instance.0,
                "placed_id": present.placed.0,
                "state": state_name(&present.state),
            });
            match &present.state {
                PresentState::Changed { asked, drawn } => {
                    members["asked"] = json!(asked);
                    members["drawn"] = json!(drawn);
                }
                PresentState::Unknown { reason } => members["reason"] = json!(reason),
                PresentState::Current | PresentState::SameTransistors => {}
            }
            members["drawing"] = check_json(&present.check, |path| Ok(json!(self.path_names(path)?)))?;
            Ok(members.to_string())
        };
        let text = |_: &mut Lists, name: &String| Ok(json!(name).to_string());
        let arrays =
            [
                ("placed", lists.array("placed", &report.placed, placed)?),
                ("present", lists.array("present", &report.present, present)?),
                ("gone", lists.array("gone", &report.gone, text)?),
                ("layers_without_spacing", lists.array("layers_without_spacing", &report.without_spacing, text)?),
                (
                    "unchecked_rules",
                    lists.array("unchecked_rules", &report.unchecked, |_, rule| {
                        Ok(json!({ "rule": rule.rule_id, "reason": rule.reason }).to_string())
                    })?,
                ),
            ];
        let status = match (&report.changes, report.placed.is_empty()) {
            (Some(_), _) => "placed",
            (None, true) => "nothing_to_place",
            (None, false) => "would_place",
        };
        let members = json!({
            "library": self.args.library,
            "cell": self.args.cell,
            "status": status,
            "needs_attention": report.needs_attention(),
            "distance_nm": report.distance,
            "neighbours_checked": self.are_neighbours_checked(),
            "revision": self.session.database()?.revision()?.0,
            "technology": self.session.technology()?.lock,
            "left_out": lists.left_out,
        });
        Ok(object(&members, &arrays))
    }
}

/// A reason can be a description from the package, with line breaks of its own.
fn one_line(text: &str) -> String {
    text.replace(char::is_control, " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests;
