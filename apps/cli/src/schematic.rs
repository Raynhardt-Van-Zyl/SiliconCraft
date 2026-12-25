//! Drawing, checking and netlisting a schematic, one edit for each command.
//!
//! The arguments and the names in them are read here. The engine makes the edits, and
//! `siliconcraft-schematic` says what they may connect.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::PathBuf;

use siliconcraft_engine::{
    Anchor, CellId, InstanceId, Origin, PinRef, PinTouch, Placement, Point, PortDirection, PortId, Refusal, Result, Rotation, SchematicObject,
    Session, ShapeId, Transform, ViewId,
};

use crate::nets::{listing, quoted};
use crate::{VERSION, option_value, pdk_required, shapes};

pub(crate) mod report;

const WHAT: &str = "cli::schematic";

const HELP: &str = "\
Usage
  siliconcraft-cli schematic <action> <dir> <cell> ... --library <name> [--pdk <dir>] [--json]
    create    <dir> <cell>
    device    <dir> <cell> <name> <device> --at <x>,<y> [--orient <o>] [--set <n>=<v>]... [--connect] --pdk <dir>
    place     <dir> <cell> <name> <master> --at <x>,<y> [--orient <o>] [--master-library <name>] [--connect]
    move      <dir> <cell> <name> [--at <x>,<y>] [--orient <o>] [--connect]
    set       <dir> <cell> <name> <n>=<v>... --pdk <dir>
    wire      <dir> <cell> <anchor> <anchor>
    label     <dir> <cell> <name> <anchor>
    junction  <dir> <cell> <anchor>
    port      <dir> <cell> <name> <input|output|in_out|supply|ground> <anchor>
    remove    <dir> <cell> [--instance <name>]... [--port <name>]... [--shape <id>]...
    symbol    <dir> <cell> [--replace]
    list      <dir> <cell>
    erc       <dir> <cell> --pdk <dir>
    netlist   <dir> <cell> <file> --pdk <dir>
  siliconcraft-cli schematic --help

Each action opens the project, makes one edit and saves. An edit that is refused changes nothing.
An anchor is a pin as INSTANCE.PIN, such as MN.d, or a point as X,Y, such as -200,300. PowerShell needs
quotes around a point. Coordinates are whole schematic units. They have no physical length, and the
pins of generated symbols are on multiples of 200. An orientation is R0, R90, R180, R270, MX, MXR90,
MXR180 or MXR270: MX turns the part upside down, and the turn after it is counter-clockwise.
create needs --pdk in a project that is bound to a PDK, to keep the name of a device free.
device places a device of the PDK. Its cell is made in a library named after the PDK at the first use.
device, place and move refuse to touch other wires and pins unless --connect is given.
move leaves wires where they are and keeps what is not given: the place or the orientation.
wire draws one bend at most and never connects anything besides its two ends. To go around something,
draw a wire to a free point and another one from there.
label names a net, and two nets with one name are one. port also labels the net. Ports are in the order
they were added, which is their order in the netlist.
remove takes the IDs of wires, dots and labels from list.
symbol draws the symbol of the cell from its ports. --replace is needed to change an existing one,
and is refused if a placed instance would lose or gain a connection.
list, erc and netlist print up to 20 entries of each kind. --json gives them all, up to 64 MiB.
list exits with 2 when the schematic holds something that cannot be read, and says what.
erc checks the cell and the schematics of the cells in it. It exits with 0 when all passed the rules, 2
when one failed or a schematic is empty or missing, and 1 when the check could not run.
netlist writes the cell and the cells in it to a new file for ngspice, and runs erc. It exits with 0
when the file is written and erc passed, 2 when the file is written and erc did not pass, and 1 when
no file is written. The file has no models and no sources.
";

/// What an action takes. The project folder and the cell come first in all of them.
struct Form {
    name: &'static str,
    /// The arguments after the cell.
    rest: &'static str,
    /// The options besides those that every action takes.
    options: &'static [&'static str],
    needs_pdk: bool,
}

const FORMS: [Form; 14] = [
    Form { name: "create", rest: "", options: &[], needs_pdk: false },
    Form { name: "device", rest: " <name> <device>", options: &["--at", "--orient", "--set", "--connect"], needs_pdk: true },
    Form { name: "place", rest: " <name> <master>", options: &["--at", "--orient", "--master-library", "--connect"], needs_pdk: false },
    Form { name: "move", rest: " <name>", options: &["--at", "--orient", "--connect"], needs_pdk: false },
    Form { name: "set", rest: " <name> <n>=<v>...", options: &[], needs_pdk: true },
    Form { name: "wire", rest: " <anchor> <anchor>", options: &[], needs_pdk: false },
    Form { name: "label", rest: " <name> <anchor>", options: &[], needs_pdk: false },
    Form { name: "junction", rest: " <anchor>", options: &[], needs_pdk: false },
    Form { name: "port", rest: " <name> <direction> <anchor>", options: &[], needs_pdk: false },
    Form { name: "remove", rest: "", options: &["--instance", "--port", "--shape"], needs_pdk: false },
    Form { name: "symbol", rest: "", options: &["--replace"], needs_pdk: false },
    Form { name: "list", rest: "", options: &[], needs_pdk: false },
    Form { name: "erc", rest: "", options: &[], needs_pdk: true },
    Form { name: "netlist", rest: " <file>", options: &[], needs_pdk: true },
];
const COMMON: [&str; 3] = ["--library", "--pdk", "--json"];
const FLAGS: [&str; 3] = ["--json", "--connect", "--replace"];
const REPEATED: [&str; 4] = ["--set", "--instance", "--port", "--shape"];

/// A `schematic` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchematicCommand {
    Help,
    Version,
    Run(Box<SchematicRequest>),
}

/// An action on the schematic of one cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchematicRequest {
    pub dir: PathBuf,
    pub cell: String,
    pub library: String,
    pub pdk: Option<PathBuf>,
    pub json: bool,
    pub action: SchematicAction,
}

/// What to do with a schematic. Objects are named as the user named them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchematicAction {
    Create,
    Device { name: String, device: String, transform: Transform, parameters: Vec<(String, String)>, connect: bool },
    Place { name: String, master: String, master_library: Option<String>, transform: Transform, connect: bool },
    Move { name: String, at: Option<Point>, orientation: Option<(bool, Rotation)>, connect: bool },
    Set { name: String, parameters: Vec<(String, String)> },
    Wire { from: NamedAnchor, to: NamedAnchor },
    Label { name: String, at: NamedAnchor },
    Junction { at: NamedAnchor },
    Port { name: String, direction: PortDirection, at: NamedAnchor },
    Remove { instances: Vec<String>, ports: Vec<String>, shapes: Vec<ShapeId> },
    Symbol { replace: bool },
    List,
    Erc,
    Netlist { file: PathBuf },
}

/// A point, or a pin by the names of its instance and itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NamedAnchor {
    At(Point),
    Pin { instance: String, pin: String },
}

/// The orientations by name: whether the part is mirrored in the x axis first, and then turned.
const ORIENTATIONS: [(&str, bool, Rotation); 8] = [
    ("R0", false, Rotation::R0),
    ("R90", false, Rotation::R90),
    ("R180", false, Rotation::R180),
    ("R270", false, Rotation::R270),
    ("MX", true, Rotation::R0),
    ("MXR90", true, Rotation::R90),
    ("MXR180", true, Rotation::R180),
    ("MXR270", true, Rotation::R270),
];

fn invalid(reason: impl Into<String>) -> Refusal {
    Refusal::invalid(WHAT, reason)
}

/// Whether the text is two decimal integers with a comma between them, and nothing else.
fn is_point(text: &str) -> bool {
    let is_integer = |text: &str| {
        let digits = text.strip_prefix('-').unwrap_or(text);
        !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
    };
    text.split_once(',').is_some_and(|(x, y)| is_integer(x) && is_integer(y))
}

fn parse_point(text: &str) -> Result<Point> {
    let refuse = |reason: &str| invalid(format!("{} {reason}", quoted(text)));
    let (x, y) = text.split_once(',').filter(|_| is_point(text)).ok_or_else(|| refuse("is not a point: write X,Y in whole schematic units"))?;
    let parse = |text: &str| text.parse().map_err(|_| refuse("is outside the coordinate range"));
    Ok(Point { x: parse(x)?, y: parse(y)? })
}

fn parse_anchor(text: &str) -> Result<NamedAnchor> {
    if text.contains(',') {
        return parse_point(text).map(NamedAnchor::At);
    }
    match text.split_once('.') {
        Some((instance, pin)) if !instance.is_empty() && !pin.is_empty() && !pin.contains('.') => {
            Ok(NamedAnchor::Pin { instance: instance.to_owned(), pin: pin.to_owned() })
        }
        _ => Err(invalid(format!("{} is not an anchor: write a pin as INSTANCE.PIN or a point as X,Y", quoted(text)))),
    }
}

pub(crate) fn parse_orientation(text: &str) -> Result<(bool, Rotation)> {
    let found = ORIENTATIONS.iter().find(|(name, ..)| name.eq_ignore_ascii_case(text));
    let names = || ORIENTATIONS.map(|(name, ..)| name).join(", ");
    found.map(|&(_, mirror_x, rotation)| (mirror_x, rotation)).ok_or_else(|| invalid(format!("--orient {} must be one of {}", quoted(text), names())))
}

fn parse_parameter(text: &str) -> Result<(String, String)> {
    let pair = text.split_once('=').filter(|(name, value)| !name.is_empty() && !value.is_empty());
    pair.map(|(name, value)| (name.to_owned(), value.to_owned())).ok_or_else(|| invalid(format!("parameter {} must be NAME=VALUE", quoted(text))))
}

fn parse_direction(text: &str) -> Result<PortDirection> {
    let directions = [PortDirection::Input, PortDirection::Output, PortDirection::InOut, PortDirection::Supply, PortDirection::Ground];
    let found = directions.into_iter().find(|&direction| report::direction_name(direction) == text);
    found.ok_or_else(|| invalid(format!("the direction {} must be input, output, in_out, supply or ground", quoted(text))))
}

fn text_of<'a>(argument: &'a OsStr, what: &str) -> Result<&'a str> {
    argument.to_str().ok_or_else(|| invalid(format!("{what} must be valid UTF-8")))
}

/// The options of one command, each with its values.
struct Options<'a>(BTreeMap<&'static str, Vec<&'a OsStr>>);

impl<'a> Options<'a> {
    fn has(&self, option: &str) -> bool {
        self.0.contains_key(option)
    }

    fn one(&self, option: &str) -> Option<&'a OsStr> {
        self.0.get(option).and_then(|values| values.first().copied())
    }

    fn text(&self, option: &str) -> Result<Option<&'a str>> {
        self.one(option).map(|value| text_of(value, option)).transpose()
    }

    /// The values of an option that may be repeated.
    fn all<T>(&self, option: &str, parse: impl Fn(&str) -> Result<T>) -> Result<Vec<T>> {
        self.0.get(option).into_iter().flatten().map(|value| parse(text_of(value, option)?)).collect()
    }

    fn at(&self) -> Result<Option<Point>> {
        self.text("--at")?.map(parse_point).transpose()
    }

    fn orientation(&self) -> Result<Option<(bool, Rotation)>> {
        self.text("--orient")?.map(parse_orientation).transpose()
    }

    /// Where to put a new part. The orientation may be left out.
    fn transform(&self) -> Result<Transform> {
        let offset = self.at()?.ok_or_else(|| invalid("--at X,Y is required to place the part"))?;
        let (mirror_x, rotation) = self.orientation()?.unwrap_or_default();
        Ok(Transform { mirror_x, rotation, offset })
    }
}

/// The names given to one repeated option, each once.
fn distinct(names: Vec<String>, option: &str) -> Result<Vec<String>> {
    for (index, name) in names.iter().enumerate() {
        if names[..index].contains(name) {
            return Err(invalid(format!("{option} {} is given more than once", quoted(name))));
        }
    }
    Ok(names)
}

/// Parse the arguments after `schematic`.
pub(crate) fn parse<'a>(mut args: impl Iterator<Item = &'a OsStr>) -> Result<SchematicCommand> {
    let Some(name) = args.next().filter(|name| !["help", "--help", "-h"].iter().any(|help| name == help)) else {
        return Ok(SchematicCommand::Help);
    };
    if name == "--version" {
        return Ok(SchematicCommand::Version);
    }
    let Some(form) = FORMS.iter().find(|form| name == form.name) else {
        let names = FORMS.map(|form| form.name).join(", ");
        return Err(invalid(format!("unknown schematic action {name:?}, use one of {names}")));
    };
    let mut options = Options(BTreeMap::new());
    let mut positional: Vec<&OsStr> = Vec::new();
    let mut positional_only = false;
    while let Some(arg) = args.next() {
        let text = if positional_only { None } else { arg.to_str() };
        match text {
            Some("--") => positional_only = true,
            Some("--help" | "-h") => return Ok(SchematicCommand::Help),
            Some("--version") => return Ok(SchematicCommand::Version),
            Some(text) if text.starts_with("--library=") => {
                options.0.entry("--library").or_default().push(OsStr::new(&text["--library=".len()..]));
            }
            // A point with a negative x is not an option.
            Some(text) if is_point(text) => positional.push(arg),
            _ if !positional_only && arg.as_encoded_bytes().starts_with(b"-") => {
                let option = COMMON.iter().chain(form.options).find(|option| arg == **option);
                let option =
                    *option.ok_or_else(|| invalid(format!("unexpected option {arg:?} of schematic {}. Use --help for usage.", form.name)))?;
                let value = if FLAGS.contains(&option) { arg } else { option_value(&mut args, option)? };
                options.0.entry(option).or_default().push(value);
            }
            _ => positional.push(arg),
        }
    }
    if let Some((option, _)) = options.0.iter().find(|(option, values)| values.len() > 1 && !REPEATED.contains(option)) {
        return Err(invalid(format!("{option} is given more than once")));
    }

    let usage = || invalid(format!("schematic {} takes <dir> <cell>{}. Use --help for usage.", form.name, form.rest));
    let [dir, cell, rest @ ..] = positional.as_slice() else { return Err(usage()) };
    let action = match form.name {
        "netlist" => {
            let [file] = rest else { return Err(usage()) };
            SchematicAction::Netlist { file: PathBuf::from(file) }
        }
        action => {
            let rest: Vec<&str> = rest.iter().map(|argument| text_of(argument, "an argument")).collect::<Result<_>>()?;
            parse_action(action, &rest, &options)?.ok_or_else(usage)?
        }
    };
    let library = options.text("--library")?.ok_or_else(|| invalid("--library is required to select the cell's library"))?;
    if form.needs_pdk && !options.has("--pdk") {
        return Err(pdk_required(WHAT, &format!("for schematic {}, which needs the devices of the project's PDK", form.name)));
    }
    Ok(SchematicCommand::Run(Box::new(SchematicRequest {
        dir: PathBuf::from(dir),
        cell: text_of(cell, "the cell name")?.to_owned(),
        library: library.to_owned(),
        pdk: options.one("--pdk").map(PathBuf::from),
        json: options.has("--json"),
        action,
    })))
}

/// The action, or nothing if it does not take these arguments.
fn parse_action(name: &str, rest: &[&str], options: &Options<'_>) -> Result<Option<SchematicAction>> {
    let connect = options.has("--connect");
    Ok(Some(match (name, rest) {
        ("create", []) => SchematicAction::Create,
        ("device", [name, device]) => SchematicAction::Device {
            name: (*name).to_owned(),
            device: (*device).to_owned(),
            transform: options.transform()?,
            parameters: options.all("--set", parse_parameter)?,
            connect,
        },
        ("place", [name, master]) => SchematicAction::Place {
            name: (*name).to_owned(),
            master: (*master).to_owned(),
            master_library: options.text("--master-library")?.map(str::to_owned),
            transform: options.transform()?,
            connect,
        },
        ("move", [name]) => {
            let (at, orientation) = (options.at()?, options.orientation()?);
            if at.is_none() && orientation.is_none() {
                return Err(invalid("schematic move needs --at, --orient or both"));
            }
            SchematicAction::Move { name: (*name).to_owned(), at, orientation, connect }
        }
        ("set", [name, values @ ..]) if !values.is_empty() => {
            SchematicAction::Set { name: (*name).to_owned(), parameters: values.iter().map(|value| parse_parameter(value)).collect::<Result<_>>()? }
        }
        ("wire", [from, to]) => SchematicAction::Wire { from: parse_anchor(from)?, to: parse_anchor(to)? },
        ("label", [name, at]) => SchematicAction::Label { name: (*name).to_owned(), at: parse_anchor(at)? },
        ("junction", [at]) => SchematicAction::Junction { at: parse_anchor(at)? },
        ("port", [name, direction, at]) => {
            SchematicAction::Port { name: (*name).to_owned(), direction: parse_direction(direction)?, at: parse_anchor(at)? }
        }
        ("remove", []) => {
            let names = |option| options.all(option, |name| Ok(name.to_owned())).and_then(|names| distinct(names, option));
            let (instances, ports) = (names("--instance")?, names("--port")?);
            let shapes = options.all("--shape", shapes::parse_shape)?;
            if instances.is_empty() && ports.is_empty() && shapes.is_empty() {
                return Err(invalid("schematic remove needs --instance, --port or --shape"));
            }
            SchematicAction::Remove { instances, ports, shapes }
        }
        ("symbol", []) => SchematicAction::Symbol { replace: options.has("--replace") },
        ("list", []) => SchematicAction::List,
        ("erc", []) => SchematicAction::Erc,
        _ => return Ok(None),
    }))
}

/// Run a command. The report, and whether what it was asked to check passed.
pub(crate) fn run(command: &SchematicCommand) -> Result<(String, bool)> {
    run_unbounded(command).map_err(report::bounded_refusal)
}

fn run_unbounded(command: &SchematicCommand) -> Result<(String, bool)> {
    let request = match command {
        SchematicCommand::Help => return Ok((HELP.trim_end().to_owned(), true)),
        SchematicCommand::Version => return Ok((VERSION.to_owned(), true)),
        SchematicCommand::Run(request) => request,
    };
    let session = match &request.pdk {
        Some(pdk) => Session::open_with_pdk(&request.dir, pdk)?,
        None => Session::open(&request.dir)?,
    };
    match &request.action {
        SchematicAction::List => report::list(&session, request),
        SchematicAction::Erc => report::erc(&session, request),
        SchematicAction::Netlist { file } => report::netlist(&session, request, file),
        _ => edit(session, request).map(|report| (report, true)),
    }
}

/// The names in one schematic.
struct Names<'a> {
    session: &'a Session,
    view: ViewId,
}

impl Names<'_> {
    fn find<'n, T>(&self, what: &str, name: &str, all: impl ExactSizeIterator<Item = (&'n str, T)> + Clone) -> Result<T> {
        let found = all.clone().find(|(found, _)| *found == name).map(|(_, id)| id);
        found.ok_or_else(|| {
            let names = if all.len() == 0 { "it has none".to_owned() } else { format!("only {}", listing(all.map(|(name, _)| quoted(name)))) };
            invalid(format!("the schematic has no {what} {}, {names}", quoted(name)))
        })
    }

    fn instance(&self, name: &str) -> Result<InstanceId> {
        let view = self.session.database()?.view(self.view)?;
        self.find("instance", name, view.instances.values().map(|instance| (instance.name.as_str(), instance.id)))
    }

    fn port(&self, name: &str) -> Result<PortId> {
        let view = self.session.database()?.view(self.view)?;
        self.find("port", name, view.ports.values().map(|port| (port.name.as_str(), port.id)))
    }

    fn anchor(&self, named: &NamedAnchor) -> Result<Anchor> {
        Ok(match named {
            NamedAnchor::At(at) => Anchor::At(*at),
            NamedAnchor::Pin { instance, pin } => Anchor::Pin(PinRef { instance: self.instance(instance)?, pin: pin.clone() }),
        })
    }

    /// The cell to place. Names are unique only within a library.
    fn master(&self, name: &str, library: Option<&str>) -> Result<CellId> {
        let database = self.session.database()?;
        if let Some(library) = library
            && !database.libraries().any(|found| found.name == library)
        {
            return Err(invalid(format!("the project has no library {}", quoted(library))));
        }
        let libraries = database.libraries().filter(|found| library.is_none_or(|library| found.name == library));
        let found: Vec<(&str, CellId)> =
            libraries.filter_map(|found| Some((found.name.as_str(), database.find_cell(found.id, name).ok()?))).collect();
        match found[..] {
            [(_, cell)] => Ok(cell),
            [] => Err(invalid(format!("no cell {} to place", quoted(name)))),
            _ => {
                let libraries = listing(found.iter().map(|(library, _)| quoted(library)));
                Err(invalid(format!("cell {} is in the libraries {libraries}; choose one with --master-library", quoted(name))))
            }
        }
    }
}

fn touch(connect: bool) -> PinTouch {
    if connect { PinTouch::Connect } else { PinTouch::Refuse }
}

/// Make one edit, save the project and say what is different.
fn edit(mut session: Session, request: &SchematicRequest) -> Result<String> {
    let SchematicRequest { cell, library, action, .. } = request;
    let origin = Origin::Script { name: "siliconcraft-cli".to_owned() };
    // The copy shares everything that the edit does not change.
    let mut before = report::Before { database: session.database()?.clone(), nets: None };
    let base = before.database.revision()?;
    if matches!(action, SchematicAction::Create) {
        session.create_schematic(library, cell, base, origin)?;
        session.save()?;
        return report::edit(&session, &before, request, None);
    }
    let view = session.find_schematic(library, cell)?;
    before.nets = session.schematic_nets(view).ok();
    let names = Names { session: &session, view };
    // The part whose pins the report is about.
    let mut part: Option<InstanceId> = None;
    match action {
        SchematicAction::Device { name, device, transform, parameters, connect } => {
            let placement = Placement { name: name.clone(), transform: *transform, touch: touch(*connect) };
            session.add_device(view, device, parameters, placement, base, origin)?;
        }
        SchematicAction::Place { name, master, master_library, transform, connect } => {
            let master = names.master(master, master_library.as_deref())?;
            let placement = Placement { name: name.clone(), transform: *transform, touch: touch(*connect) };
            session.add_instance(view, master, placement, base, origin)?;
        }
        SchematicAction::Move { name, at, orientation, connect } => {
            let instance = names.instance(name)?;
            let mut transform = before.database.view(view)?.instances.get(&instance).map(|placed| placed.transform).unwrap_or_default();
            transform.offset = at.unwrap_or(transform.offset);
            (transform.mirror_x, transform.rotation) = orientation.unwrap_or((transform.mirror_x, transform.rotation));
            session.move_schematic_instance(view, instance, transform, touch(*connect), base, origin)?;
            part = Some(instance);
        }
        SchematicAction::Set { name, parameters } => {
            let instance = names.instance(name)?;
            session.set_device_parameters(view, instance, parameters, base, origin)?;
            part = Some(instance);
        }
        SchematicAction::Wire { from, to } => {
            let (from, to) = (names.anchor(from)?, names.anchor(to)?);
            session.draw_wire(view, &from, &to, base, origin)?;
        }
        SchematicAction::Label { name, at } => {
            let at = names.anchor(at)?;
            session.add_net_label(view, name, &at, base, origin)?;
        }
        SchematicAction::Junction { at } => {
            let at = names.anchor(at)?;
            session.add_junction(view, &at, base, origin)?;
        }
        SchematicAction::Port { name, direction, at } => {
            let at = names.anchor(at)?;
            session.add_port(view, name, *direction, &at, base, origin)?;
        }
        SchematicAction::Remove { instances, ports, shapes } => {
            let mut objects = Vec::with_capacity(instances.len() + ports.len() + shapes.len());
            for name in instances {
                objects.push(SchematicObject::Instance(names.instance(name)?));
            }
            for name in ports {
                objects.push(SchematicObject::Port(names.port(name)?));
            }
            objects.extend(shapes.iter().copied().map(SchematicObject::Shape));
            session.remove_from_schematic(view, &objects, base, origin)?;
        }
        SchematicAction::Symbol { replace } => {
            let cell = before.database.view(view)?.cell;
            session.generate_symbol(cell, *replace, base, origin)?;
        }
        SchematicAction::Create | SchematicAction::List | SchematicAction::Erc | SchematicAction::Netlist { .. } => {}
    }
    session.save()?;
    report::edit(&session, &before, request, part)
}

#[cfg(test)]
mod tests;
