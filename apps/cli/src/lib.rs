//! The command line: every workflow headless and scriptable (MVP step 11)
//!
//! - Design: DESIGN_SPEC.md §19
//! - Milestone: M0
//!
//! Create, inspect, edit or check a native project folder using the shared engine, and add a PDK package to one that
//! was made without. Combine the designs of two Git branches. Draw a schematic, check it and write its netlist, one
//! edit for each command, and simulate it with ngspice. Generate and place the layout of its transistors. Ask where an
//! instance or a net of the schematic is in the layout, and what a point of the layout belongs to. List the capacitance
//! of the wires of a layout, and add it to a simulation. Import and export layouts as GDSII or OASIS, and cell abstracts
//! as LEF. Build a PDK package from a downloaded copy of a public PDK.

use siliconcraft_engine::{
    Command, DrcReport, DrcStatus, GdsLayer, GdsLimits, LayerId, LayoutImport, Origin, ProjectSummary, Session, Transaction, UnsupportedRecord,
};
pub use siliconcraft_refusal::{Refusal, Result};
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

mod build_pdk;
mod lef;
mod lvs;
mod merge;
mod nets;
mod oasis;
mod package;
mod pex;
mod place;
mod probe;
mod schematic;
mod shapes;
mod simulate;

pub use build_pdk::BuildPdkArgs;
pub use lef::LefCommand;
pub use lvs::LvsArgs;
pub use merge::MergeCommand;
pub use oasis::OasisCommand;
pub use pex::PexArgs;
pub use place::{PlaceArgs, PlaceCommand};
pub use probe::{ProbeArgs, ProbeTarget};
pub use schematic::{NamedAnchor, SchematicAction, SchematicCommand, SchematicRequest};
pub use simulate::{AskedMeasurement, SimulateCommand, SimulateRequest, Wires};

/// The name and version, for a report about the program.
const VERSION: &str = concat!("siliconcraft-cli ", env!("CARGO_PKG_VERSION"));

const HELP: &str = "\
Usage
  siliconcraft-cli new <dir> [--name <name>] [--pdk <dir>] [--json]
  siliconcraft-cli info <dir> [--pdk <dir>] [--json]
  siliconcraft-cli add-package <dir> --pdk <dir> [--dry-run] [--json]
  siliconcraft-cli add-library <dir> <name> [--json]
  siliconcraft-cli import-gds <dir> <file> --library <name>
      [--pdk <dir> | --layer-map <native-id>=<layer>/<datatype>...] [--json]
  siliconcraft-cli export-gds <dir> <cell> <file> --library <name>
      [--gds-library <name>] [--gds-limits <release-6|current|long-records>]
      [--pdk <dir> | --layer-map <native-id>=<layer>/<datatype>...] [--json]
  siliconcraft-cli import-oasis <dir> <file> --library <name>
      [--pdk <dir> | --layer-map <native-id>=<layer>/<datatype>...] [--json]
  siliconcraft-cli export-oasis <dir> <cell> <file> --library <name>
      [--pdk <dir> | --layer-map <native-id>=<layer>/<datatype>...] [--json]
  siliconcraft-cli import-lef <dir> <file> --library <name>
      [--layer-map <native-id>=<lef-layer>]... [--skip-layer <lef-layer>]... [--json]
  siliconcraft-cli export-lef <dir> <file> --library <name> [--cell <name>]...
      [--layer-map <native-id>=<lef-layer>]... [--json]
  siliconcraft-cli drc <dir> <cell> --library <name> --pdk <dir> [--json]
  siliconcraft-cli nets <dir> <cell> --library <name> --pdk <dir> [--json]
  siliconcraft-cli lvs <dir> <cell> --library <name> --pdk <dir> --netlist <file> --top <name>
      [--merge <multipliers|widths>] [--ignore <parameter>]... [--json]
  siliconcraft-cli probe <dir> <cell> --library <name> --pdk <dir>
      (--instance <A/B/M1> | --net <A/B/net> | --at <x>,<y>)
      [--merge <multipliers|widths>] [--ignore <parameter>]... [--json]
  siliconcraft-cli place-layout <dir> <cell> --library <name> --pdk <dir>
      (--missing | --instance <name>...) [--dry-run] [--json], and more options in place-layout --help
  siliconcraft-cli pex <dir> <cell> --library <name> --pdk <dir>
      [--merge <multipliers|widths>] [--ignore <parameter>]... [--into <file>] [--json]
  siliconcraft-cli shapes <dir> <cell> --library <name> [--layer <native-id>] [--json]
  siliconcraft-cli off-grid <dir> <cell> --library <name> --pdk <dir> [--json]
  siliconcraft-cli snap <dir> <cell> --library <name> --pdk <dir> [--shape <id>]... [--json]
  siliconcraft-cli build-pdk ihp-sg13g2 <pdk-dir> --into <packages-dir> [--revision <commit>] [--json]
  siliconcraft-cli schematic --help
  siliconcraft-cli simulate --help
  siliconcraft-cli merge --help
  siliconcraft-cli --help
  siliconcraft-cli --version

The directory name is used as the project name unless --name is supplied.
The commands with --pdk need a project with an installed PDK package. new --pdk makes one, and
add-package adds a package to a project that was made without. info --pdk verifies that a package is
the one of the project.
add-package first compares the design with the package. It refuses a package that does not have every
layer that the design uses, or with devices whose names the design has for other cells. Otherwise it
lists the layers with the names that the package gives them, and the layouts with shapes off its grid.
Check the names: a layer with the same number and another meaning looks the same to it. --dry-run
lists all this and adds nothing. A package cannot be taken away again or replaced by another version.
GDSII import requires an existing destination library and a mapping for every GDSII pair in use.
GDSII export requires a new output file and a mapping for every native layer in use.
With --pdk both take the mapping of every layer that the project's package declares.
A label's text type takes the place of the datatype in a mapping.
GDSII import lists every kind of record in the file that the design could not keep, except the
library name and the dates, which every file has.
The GDSII library name defaults to the selected native library name.
--gds-limits release-6 keeps to the manual's names, layers up to 63 and 200 points. The default
allows current names and layers up to 65535. long-records also allows 8191 points per shape.
import-oasis and export-oasis do the same with OASIS files. That format has no library name and no such
limits. Shapes that a file repeats become copies, and only evenly spaced placements stay an array.
import-lef adds the outline, pins and blocked areas of each MACRO to the cell of that name, or creates
the cell. Import layouts first. Every LEF layer that the cells use needs --layer-map or --skip-layer.
The technology part of a LEF file is counted and not used. It lists every kind of statement that the
design could not keep, and warns about pins with no layout shape under them.
export-lef writes the abstracts of the given cells, or of every cell that has one, to a new file.
Use --library=<name> for a native library name that starts with --.
DRC checks width, spacing, enclosure, extension and area rules, and names every declared rule it
could not check, with the reason. A rule of the package can allow its two layers to overlap or to
lie apart. DRC then doesn't judge that, and says so.
DRC exits with 0 when all checked rules pass, 2 when a rule is broken or no rule could be checked,
and 1 when the check could not run.
nets finds which drawn conductors connect, in the cell and the cells placed in it, and lists shorts,
opens and loose ends: labels on no net, cuts that join nothing or leave a conductor apart, shapes
without area, and pins that are not wholly on their conductor. Only the cell's own labels name nets,
on the conductor's layer or on a pin or label layer that the PDK gives that conductor. Names that differ
only in the case of the letters A to Z are one name, and so are gnd and 0, the ground. This is not LVS:
diffusion stays connected under a gate, so a chain of shapes through a transistor counts as a short.
nets prints up to 20 entries of each kind. --json lists every net and finding, up to 64 MiB, and
counts what it left out.
nets exits with 0 when it found none of these, 2 when it found one, or when labels name a net in fewer
than two places and no short or open could have shown, and 1 when it could not run. A short shows
between two names and an open for a name in two places. The report says which of them it could check.
lvs finds the MOS transistors of the cell and the cells placed in it, and compares them and their nets
with the subcircuit --top of an ngspice netlist file. The devices of the PDK say what is a transistor.
Its first line is the title. Each finger is a transistor of its own. --merge combines parallel ones on both
sides, by adding their multipliers if they are equal or by adding their widths. A netlist transistor that has
the width of several fingers needs it, and a PDK that names the parameter for their number.
--ignore leaves a parameter of the netlist's transistors out, such as ad, which covers as too. The layout gives
only w and l, so a netlist that sets another parameter differs without it. The report names what was left out.
lvs exits with 0 only for a match, 2 when the two differ, when it cannot decide, or when a part of the
layout is not understood, such as a bent gate or a well without a tap, and 1 when it could not run.
The report lists what the verdict depends on and what the layout does not say. It is not a sign-off result.
probe compares the schematic of a cell with its layout and leads from one to the other. --instance A/M1 and
--net A/n take the names of the instances from the cell's schematic down, and --at a point of its layout in nm.
It lists the transistors and nets on both sides, with the box of each channel and the shapes that form it. Where
the comparison cannot tell several apart, it lists all of them and picks none. A layout that is not finished
has answers where its labels support them. Each answer says what it rests on.
For an instance with a cell from place-layout, it also gives that cell and whether the drawing agrees that it
is this instance. If the drawing contradicts it, the cell is not followed and probe exits with 2.
--merge and --ignore are those of lvs. An instance with several fingers, or with an m above 1, is certain only
with --merge.
probe exits with 0 when the answer is certain: the layout matches, and only one counterpart is possible. It exits
with 2 for every other answer, also when nothing is there, and with 1 when it could not run or the cell has
no layout, instance or net of that name.
pex calculates the capacitance to the substrate of every wire of a layout, from the values for area and edge
that the PDK package declares for each layer. It lists the nets with the most first. It compares the layout with
the schematic of the same cell, because only that says which net of the circuit a wire is.
A value is that of the wire alone above the substrate. It shows which nets have the most wire and roughly what
the wires cost, and it is neither an upper nor a lower bound: wires near each other add coupling and take away
capacitance to the substrate, and pex counts neither. It does not count contacts, vias, junctions and wells
either, and there is no resistance. For each wire it says how much of it is under or over another layer.
--into writes the values to a new SPEF file, one capacitor for each net. simulate --parasitics simulates with
them. --merge and --ignore are those of lvs. A schematic that gives the sizes of junctions, which a simulation
needs for their capacitance, matches with --ignore ad and --ignore pd.
pex exits with 0 when the layout matches and every layer with wire on its nets has a value. It exits with 2 when
one of these is not so, or when --into finds no wire to write. Then it still lists the values, says whose names
they have, and writes no file. It exits with 1 when it could not run, or when the package declares no values.
shapes, off-grid and snap cover the cell's own shapes, not the cells placed in it.
off-grid exits with 0 when no shape is off the manufacturing grid, 2 when one is, and 1 when the
check could not run. It does not check labels.
snap moves the given shapes, or every shape off the grid, to the grid and saves the project.
It changes nothing when one of the shapes cannot be snapped.
build-pdk makes a package for --pdk from a copy of the public IHP Open PDK that you downloaded. It names the
revision, the rules that nothing checks and the layers left out. A copy without .git needs --revision.
schematic draws, checks and netlists the schematic of a cell. Its own help lists the actions.
place-layout generates and places the layout of instances of the schematic, and records which instance each
placed cell is for. Its own help has all the options.
simulate runs the schematic of a cell in ngspice with a testbench of yours. Its own help says how.
merge combines the designs of two Git branches. Run it after a Git merge of two branches that both changed the
project, also when Git reports no conflict. Its own help has the commands.
";

/// A CLI command.
#[derive(Debug, Clone, PartialEq)]
pub enum CliCommand {
    New {
        dir: PathBuf,
        name: Option<String>,
        pdk: Option<PathBuf>,
        json: bool,
    },
    Info {
        dir: PathBuf,
        json: bool,
    },
    InfoWithPdk {
        dir: PathBuf,
        pdk: PathBuf,
        json: bool,
    },
    /// Add a PDK package to a project that has none, or with `dry_run` only say whether it fits the design.
    AddPackage {
        dir: PathBuf,
        pdk: PathBuf,
        dry_run: bool,
        json: bool,
    },
    AddLibrary {
        dir: PathBuf,
        name: String,
        json: bool,
    },
    Help,
    Version,
    ImportGds {
        dir: PathBuf,
        file: PathBuf,
        library: String,
        /// The package whose layers are the mapping. `layer_map` is empty then.
        pdk: Option<PathBuf>,
        layer_map: BTreeMap<GdsLayer, LayerId>,
        json: bool,
    },
    ExportGds {
        dir: PathBuf,
        cell: String,
        file: PathBuf,
        library: String,
        gds_library: Option<String>,
        /// The package whose layers are the mapping. `layer_map` is empty then.
        pdk: Option<PathBuf>,
        layer_map: BTreeMap<LayerId, GdsLayer>,
        limits: GdsLimits,
        json: bool,
    },
    Drc {
        dir: PathBuf,
        cell: String,
        library: String,
        pdk: PathBuf,
        json: bool,
    },
    Nets {
        dir: PathBuf,
        cell: String,
        library: String,
        pdk: PathBuf,
        json: bool,
    },
    Shapes {
        dir: PathBuf,
        cell: String,
        library: String,
        layer: Option<LayerId>,
        json: bool,
    },
    OffGrid {
        dir: PathBuf,
        cell: String,
        library: String,
        pdk: PathBuf,
        json: bool,
    },
    /// Without selected shapes, snaps every shape off the grid.
    Snap {
        dir: PathBuf,
        cell: String,
        library: String,
        pdk: PathBuf,
        selected: Vec<siliconcraft_engine::ShapeId>,
        json: bool,
    },
    BuildPdk(BuildPdkArgs),
    Lef(LefCommand),
    Oasis(OasisCommand),
    Schematic(SchematicCommand),
    Lvs(LvsArgs),
    Probe(ProbeArgs),
    PlaceLayout(PlaceCommand),
    Pex(PexArgs),
    Simulate(SimulateCommand),
    Merge(MergeCommand),
    Tools,
}

#[derive(PartialEq, Eq)]
enum Subcommand {
    New,
    Info,
    AddPackage,
    AddLibrary,
    ImportGds,
    ExportGds,
    Drc,
    Nets,
    Lvs,
    Probe,
    Shapes,
    OffGrid,
    Snap,
}

/// Parse arguments, excluding the executable name.
pub fn parse_args(args: &[String]) -> Result<CliCommand> {
    parse(args.iter().map(OsStr::new))
}

fn parse<'a>(mut args: impl Iterator<Item = &'a OsStr>) -> Result<CliCommand> {
    const WHAT: &str = "cli::parse_args";

    let Some(command) = args.next() else {
        return Ok(CliCommand::Help);
    };
    let subcommand = match command.to_str() {
        Some("new") => Subcommand::New,
        Some("info") => Subcommand::Info,
        Some("add-package") => Subcommand::AddPackage,
        Some("add-library") => Subcommand::AddLibrary,
        Some("import-gds") => Subcommand::ImportGds,
        Some("export-gds") => Subcommand::ExportGds,
        Some("drc") => Subcommand::Drc,
        Some("nets") => Subcommand::Nets,
        Some("lvs") => Subcommand::Lvs,
        Some("probe") => Subcommand::Probe,
        Some("shapes") => Subcommand::Shapes,
        Some("off-grid") => Subcommand::OffGrid,
        Some("snap") => Subcommand::Snap,
        Some("build-pdk") => return build_pdk::parse(args),
        Some("pex") => return pex::parse(args),
        Some(name @ ("import-lef" | "export-lef")) => return lef::parse(name, args),
        Some(name @ ("import-oasis" | "export-oasis")) => return oasis::parse(name, args),
        Some("schematic") => return schematic::parse(args).map(CliCommand::Schematic),
        Some("help" | "--help" | "-h") => return Ok(CliCommand::Help),
        Some("--version") => return Ok(CliCommand::Version),
        Some("simulate") => return simulate::parse(args).map(CliCommand::Simulate),
        Some("merge") => return merge::parse(args).map(CliCommand::Merge),
        Some("place-layout") => return place::parse(args).map(CliCommand::PlaceLayout),
        Some("tools") => {
            return Err(Refusal::unsupported(WHAT, format!("{command:?} is planned")));
        }
        _ => return Err(Refusal::invalid(WHAT, format!("unknown command {command:?}. Use --help for usage."))),
    };

    let is_gds = matches!(subcommand, Subcommand::ImportGds | Subcommand::ExportGds);
    let takes_pdk = !matches!(subcommand, Subcommand::AddLibrary | Subcommand::Shapes);
    let takes_cell = matches!(
        subcommand,
        Subcommand::ExportGds
            | Subcommand::Drc
            | Subcommand::Nets
            | Subcommand::Lvs
            | Subcommand::Probe
            | Subcommand::Shapes
            | Subcommand::OffGrid
            | Subcommand::Snap
    );
    let takes_library = takes_cell || subcommand == Subcommand::ImportGds;
    let mut dir = None;
    let mut name = None;
    let mut pdk = None;
    let mut file = None;
    let mut library = None;
    let mut gds_library = None;
    let mut gds_limits = None;
    let mut layer_map = BTreeMap::new();
    let mut netlist = None;
    let mut top = None;
    let mut merge = None;
    let mut target = None;
    let mut ignore = Vec::new();
    let mut layer = None;
    let mut selected = Vec::new();
    let mut dry_run = false;
    let mut json = false;
    let mut positional_only = false;

    while let Some(arg) = args.next() {
        let option = if positional_only { None } else { arg.to_str() };
        match option {
            Some("--") => positional_only = true,
            Some("--help" | "-h") => return Ok(CliCommand::Help),
            Some("--version") => return Ok(CliCommand::Version),
            Some("--json") => json = true,
            Some("--dry-run") if subcommand == Subcommand::AddPackage => dry_run = true,
            Some("--name") if subcommand == Subcommand::New && name.is_none() => name = Some(text_option(&mut args, "--name")?.to_owned()),
            Some("--pdk") if takes_pdk && pdk.is_none() => {
                pdk = Some(PathBuf::from(option_value(&mut args, "--pdk")?));
            }
            Some("--library") if takes_library && library.is_none() => {
                library = Some(text_option(&mut args, "--library")?.to_owned());
            }
            Some(value) if takes_library && library.is_none() && value.starts_with("--library=") => {
                library = Some(value["--library=".len()..].to_owned());
            }
            Some("--gds-library") if subcommand == Subcommand::ExportGds && gds_library.is_none() => {
                gds_library = Some(text_option(&mut args, "--gds-library")?.to_owned());
            }
            Some("--gds-limits") if subcommand == Subcommand::ExportGds && gds_limits.is_none() => {
                gds_limits = Some(parse_gds_limits(text_option(&mut args, "--gds-limits")?)?);
            }
            Some("--layer-map") if is_gds => {
                let (native, target) = parse_layer_map(text_option(&mut args, "--layer-map")?)?;
                if layer_map.insert(native, target).is_some() {
                    return Err(Refusal::invalid(WHAT, format!("native layer {} is mapped more than once", native.0)));
                }
            }
            Some("--netlist") if subcommand == Subcommand::Lvs && netlist.is_none() => {
                netlist = Some(PathBuf::from(option_value(&mut args, "--netlist")?));
            }
            Some("--top") if subcommand == Subcommand::Lvs && top.is_none() => top = Some(text_option(&mut args, "--top")?.to_owned()),
            Some("--merge") if matches!(subcommand, Subcommand::Lvs | Subcommand::Probe) && merge.is_none() => {
                merge = Some(lvs::parse_merge(text_option(&mut args, "--merge")?)?);
            }
            Some(option @ ("--instance" | "--net" | "--at")) if subcommand == Subcommand::Probe => {
                let value = probe::parse_target(option, text_option(&mut args, option)?)?;
                if target.replace(value).is_some() {
                    return Err(Refusal::invalid(WHAT, "only one of --instance, --net and --at can be given, and only once"));
                }
            }
            Some("--ignore") if matches!(subcommand, Subcommand::Lvs | Subcommand::Probe) => {
                ignore.push(lvs::parse_ignored(text_option(&mut args, "--ignore")?, &ignore)?);
            }
            Some("--layer") if subcommand == Subcommand::Shapes && layer.is_none() => {
                layer = Some(shapes::parse_layer(text_option(&mut args, "--layer")?)?);
            }
            Some("--shape") if subcommand == Subcommand::Snap => {
                let shape = shapes::parse_shape(text_option(&mut args, "--shape")?)?;
                if selected.contains(&shape) {
                    return Err(Refusal::invalid(WHAT, format!("shape {} is selected more than once", shape.0)));
                }
                selected.push(shape);
            }
            _ if !positional_only && arg.as_encoded_bytes().starts_with(b"-") => {
                return Err(Refusal::invalid(WHAT, format!("unexpected option {arg:?}. Use --help for usage.")));
            }
            _ if dir.is_none() => dir = Some(PathBuf::from(arg)),
            _ if subcommand == Subcommand::AddLibrary && name.is_none() => {
                name = Some(arg.to_str().ok_or_else(|| Refusal::invalid(WHAT, "the library name must be valid UTF-8"))?.to_owned());
            }
            _ if takes_cell && name.is_none() => {
                name = Some(arg.to_str().ok_or_else(|| Refusal::invalid(WHAT, "the cell name must be valid UTF-8"))?.to_owned());
            }
            _ if is_gds && file.is_none() => file = Some(PathBuf::from(arg)),
            _ => return Err(Refusal::invalid(WHAT, format!("unexpected argument {arg:?}. Use --help for usage."))),
        }
    }

    let dir = dir.ok_or_else(|| Refusal::invalid(WHAT, "a project folder is required. Use --help for usage."))?;
    if pdk.is_some() && !layer_map.is_empty() {
        return Err(Refusal::invalid(WHAT, "--pdk already maps the layers that its package declares, so it cannot be given with --layer-map"));
    }
    match subcommand {
        Subcommand::New => Ok(CliCommand::New { dir, name, pdk, json }),
        Subcommand::Info => match pdk {
            Some(pdk) => Ok(CliCommand::InfoWithPdk { dir, pdk, json }),
            None => Ok(CliCommand::Info { dir, json }),
        },
        Subcommand::AddPackage => {
            let pdk = pdk.ok_or_else(|| Refusal::invalid(WHAT, "--pdk is required to select the PDK package to add"))?;
            Ok(CliCommand::AddPackage { dir, pdk, dry_run, json })
        }
        Subcommand::AddLibrary => {
            let name = name.ok_or_else(|| Refusal::invalid(WHAT, "a library name is required. Use --help for usage."))?;
            Ok(CliCommand::AddLibrary { dir, name, json })
        }
        Subcommand::ImportGds => {
            let file = file.ok_or_else(|| Refusal::invalid(WHAT, "an input file is required. Use --help for usage."))?;
            let library = library.ok_or_else(|| Refusal::invalid(WHAT, "--library is required to select the destination library"))?;
            let mut input_layers = BTreeMap::new();
            for (native, gds) in layer_map {
                if input_layers.insert(gds, native).is_some() {
                    return Err(Refusal::invalid(WHAT, format!("GDSII pair {}/{} is mapped more than once", gds.layer, gds.datatype)));
                }
            }
            Ok(CliCommand::ImportGds { dir, file, library, pdk, layer_map: input_layers, json })
        }
        Subcommand::ExportGds => {
            let cell = name.ok_or_else(|| Refusal::invalid(WHAT, "a cell name is required. Use --help for usage."))?;
            let file = file.ok_or_else(|| Refusal::invalid(WHAT, "an output file is required. Use --help for usage."))?;
            let library = library.ok_or_else(|| Refusal::invalid(WHAT, "--library is required to select a cell's library"))?;
            Ok(CliCommand::ExportGds { dir, cell, file, library, gds_library, pdk, layer_map, limits: gds_limits.unwrap_or_default(), json })
        }
        Subcommand::Drc => {
            let cell = name.ok_or_else(|| Refusal::invalid(WHAT, "a cell name is required. Use --help for usage."))?;
            let library = library.ok_or_else(|| Refusal::invalid(WHAT, "--library is required to select a cell's library"))?;
            let pdk = pdk.ok_or_else(|| pdk_required(WHAT, "to load the project's design rules"))?;
            Ok(CliCommand::Drc { dir, cell, library, pdk, json })
        }
        Subcommand::Nets => {
            let cell = name.ok_or_else(|| Refusal::invalid(WHAT, "a cell name is required. Use --help for usage."))?;
            let library = library.ok_or_else(|| Refusal::invalid(WHAT, "--library is required to select a cell's library"))?;
            let pdk = pdk.ok_or_else(|| pdk_required(WHAT, "to load the project's layers and vias"))?;
            Ok(CliCommand::Nets { dir, cell, library, pdk, json })
        }
        Subcommand::Lvs => {
            let cell = name.ok_or_else(|| Refusal::invalid(WHAT, "a cell name is required. Use --help for usage."))?;
            let library = library.ok_or_else(|| Refusal::invalid(WHAT, "--library is required to select a cell's library"))?;
            let pdk = pdk.ok_or_else(|| pdk_required(WHAT, "to load the project's devices"))?;
            let netlist = netlist.ok_or_else(|| Refusal::invalid(WHAT, "--netlist is required to select the netlist file"))?;
            let top = top.ok_or_else(|| Refusal::invalid(WHAT, "--top is required to select a subcircuit of the netlist"))?;
            Ok(CliCommand::Lvs(LvsArgs { dir, cell, library, pdk, netlist, top, merge: merge.unwrap_or_default(), ignore, json }))
        }
        Subcommand::Probe => {
            let cell = name.ok_or_else(|| Refusal::invalid(WHAT, "a cell name is required. Use --help for usage."))?;
            let library = library.ok_or_else(|| Refusal::invalid(WHAT, "--library is required to select a cell's library"))?;
            let pdk = pdk.ok_or_else(|| pdk_required(WHAT, "to load the project's devices"))?;
            let target = target.ok_or_else(|| Refusal::invalid(WHAT, "one of --instance, --net and --at is required to say what to look for"))?;
            Ok(CliCommand::Probe(ProbeArgs { dir, cell, library, pdk, target, merge: merge.unwrap_or_default(), ignore, json }))
        }
        Subcommand::Shapes | Subcommand::OffGrid | Subcommand::Snap => {
            let cell = name.ok_or_else(|| Refusal::invalid(WHAT, "a cell name is required. Use --help for usage."))?;
            let library = library.ok_or_else(|| Refusal::invalid(WHAT, "--library is required to select a cell's library"))?;
            if subcommand == Subcommand::Shapes {
                return Ok(CliCommand::Shapes { dir, cell, library, layer, json });
            }
            let pdk = pdk.ok_or_else(|| pdk_required(WHAT, "to load the project's manufacturing grid"))?;
            Ok(match subcommand {
                Subcommand::OffGrid => CliCommand::OffGrid { dir, cell, library, pdk, json },
                _ => CliCommand::Snap { dir, cell, library, pdk, selected, json },
            })
        }
    }
}

/// A command without the package that it needs, and why it needs that. The project is not open yet, so this cannot
/// say which package it is, or whether there is one.
fn pdk_required(what: &'static str, why: &str) -> Refusal {
    let advice = "Give the folder of the project's PDK package, which siliconcraft-cli info <dir> names. If the project has none, first add one \
                  with siliconcraft-cli add-package <dir> --pdk <package folder>";
    Refusal::invalid(what, format!("--pdk is required {why}. {advice}"))
}

fn option_value<'a>(args: &mut impl Iterator<Item = &'a OsStr>, option: &str) -> Result<&'a OsStr> {
    args.next()
        .filter(|value| !value.as_encoded_bytes().starts_with(b"--"))
        .ok_or_else(|| Refusal::invalid("cli::parse_args", format!("{option} requires a value")))
}

fn text_option<'a>(args: &mut impl Iterator<Item = &'a OsStr>, option: &str) -> Result<&'a str> {
    option_value(args, option)?.to_str().ok_or_else(|| Refusal::invalid("cli::parse_args", format!("{option} must be valid UTF-8")))
}

fn parse_gds_limits(value: &str) -> Result<GdsLimits> {
    match value {
        "release-6" => Ok(GdsLimits::Release6),
        "current" => Ok(GdsLimits::Current),
        "long-records" => Ok(GdsLimits::LongRecords),
        _ => Err(Refusal::invalid("cli::parse_args", format!("--gds-limits {value:?} must be release-6, current or long-records"))),
    }
}

fn parse_layer_map(value: &str) -> Result<(LayerId, GdsLayer)> {
    let invalid = || Refusal::invalid("cli::parse_args", format!("layer mapping {value:?} must use decimal <native-id>=<layer>/<datatype>"));
    let (native, pair) = value.split_once('=').ok_or_else(invalid)?;
    let (layer, datatype) = pair.split_once('/').ok_or_else(invalid)?;
    Ok((
        LayerId(native.parse().map_err(|_| invalid())?),
        GdsLayer { layer: layer.parse().map_err(|_| invalid())?, datatype: datatype.parse().map_err(|_| invalid())? },
    ))
}

fn project_name(dir: &Path) -> Result<String> {
    const WHAT: &str = "cli::project_name";
    let path = std::path::absolute(dir).map_err(|error| Refusal::io(WHAT, format!("{}: {error}", dir.display())))?;
    path.file_name()
        .and_then(OsStr::to_str)
        .map(str::to_owned)
        .ok_or_else(|| Refusal::invalid(WHAT, "this folder has no UTF-8 name. Supply --name to name the project."))
}

fn summary_json(summary: &ProjectSummary) -> String {
    serde_json::json!({
        "name": summary.name,
        "revision": summary.revision.0,
        "technology": summary.technology,
        "libraries": summary.libraries,
    })
    .to_string()
}

fn summary_text(summary: &ProjectSummary) -> String {
    let technology = match &summary.technology {
        Some(lock) => format!("{} {} (SHA-256 {})", lock.name, lock.version, lock.sha256),
        None => "none. Add a PDK package with siliconcraft-cli add-package <dir> --pdk <package folder>".to_owned(),
    };
    let libraries = if summary.libraries.is_empty() { "none".to_owned() } else { summary.libraries.join(", ") };
    format!("Project {}\nRevision {}\nTechnology {technology}\nLibraries {libraries}", summary.name, summary.revision.0)
}

fn drc_status(status: DrcStatus) -> &'static str {
    match status {
        DrcStatus::NotVerified => "not_verified",
        DrcStatus::Failed => "failed",
        DrcStatus::PassedCoveredRules => "passed_covered_rules",
    }
}

fn drc_json(library: &str, cell: &str, report: &DrcReport) -> String {
    let violations: Vec<_> = report
        .violations
        .iter()
        .map(|violation| {
            let markers: Vec<Vec<_>> =
                violation.markers.iter().map(|marker| marker.points.iter().map(|point| [point.x, point.y]).collect()).collect();
            serde_json::json!({ "rule": violation.rule_id, "message": violation.message, "markers_nm": markers })
        })
        .collect();
    let unsupported = &report.coverage.unsupported;
    let reasons: BTreeMap<_, _> = unsupported.iter().map(|rule| (&rule.rule_id, &rule.reason)).collect();
    let exemptions: BTreeMap<_, _> = report.coverage.exempt.iter().map(|exemption| (&exemption.rule_id, &exemption.what)).collect();
    serde_json::json!({
        "library": library,
        "cell": cell,
        "status": drc_status(report.status()),
        "checked_rules": report.coverage.checked,
        "exemptions": exemptions,
        "unsupported_rules": unsupported.iter().map(|rule| &rule.rule_id).collect::<Vec<_>>(),
        "unsupported_reasons": reasons,
        "truncated_rules": report.truncated,
        "violations": violations,
        "revision": report.provenance.revision.0,
        "technology": report.provenance.pdk,
        "tool": { "name": report.provenance.tool, "version": report.provenance.tool_version },
    })
    .to_string()
}

fn drc_text(library: &str, cell: &str, report: &DrcReport) -> String {
    let rules = |ids: Vec<&str>| if ids.is_empty() { "none".to_owned() } else { ids.join(", ") };
    let (provenance, coverage) = (&report.provenance, &report.coverage);
    let verdict = match report.status() {
        DrcStatus::NotVerified => "Not verified: no declared rule could be checked".to_owned(),
        DrcStatus::Failed => {
            // Not "at least": markers that are missing from the list may join listed violations into one.
            let more = if report.truncated.is_empty() { "" } else { " listed, and the list is not complete" };
            format!("Failed: {} violation(s) of the checked rules{more}", report.violations.len())
        }
        DrcStatus::PassedCoveredRules => "Passed the checked rules only".to_owned(),
    };
    let mut lines = vec![
        format!("DRC of cell {cell:?} in library {library:?} at revision {}", provenance.revision.0),
        verdict,
        format!("{} rule(s) checked, {} not checked", coverage.checked.len(), coverage.unsupported.len()),
        format!("Checked rules {}", rules(coverage.checked.iter().map(String::as_str).collect())),
    ];
    // What the package allows, so a pass says nothing about it.
    lines.extend(coverage.exempt.iter().map(|exemption| format!("  {}: {}", exemption.rule_id, exemption.what)));
    lines.push(format!("Unsupported rules {}", rules(coverage.unsupported.iter().map(|rule| rule.rule_id.as_str()).collect())));
    // A reason can be a description from the package, with line breaks or terminal commands of its own.
    let plain = |text: &str| text.replace(char::is_control, " ");
    let line = |text: &str| plain(text).split_whitespace().collect::<Vec<_>>().join(" ");
    lines.extend(coverage.unsupported.iter().map(|rule| format!("  {}: {}", rule.rule_id, line(&rule.reason))));
    if !report.truncated.is_empty() {
        lines.push(format!("Not all violations are listed for {}", report.truncated.join(", ")));
    }
    lines.extend([
        format!("Technology {} {} (SHA-256 {})", provenance.pdk.name, provenance.pdk.version, provenance.pdk.sha256),
        format!("Tool {} {}", provenance.tool, provenance.tool_version),
    ]);
    for violation in &report.violations {
        lines.push(format!("{}: {}", violation.rule_id, violation.message));
        for marker in &violation.markers {
            let points: Vec<_> = marker.points.iter().map(|point| format!("({}, {})", point.x, point.y)).collect();
            lines.push(format!("  marker {} nm", points.join(" ")));
        }
    }
    lines.join("\n")
}

/// The import result, with a member for what was not kept and one for warnings when there are any.
fn import_json(library: &str, file: &Path, cells: &[(u64, String)], revision: u64, import: &LayoutImport) -> String {
    let cells: Vec<_> = cells.iter().map(|(id, name)| serde_json::json!({ "id": id, "name": name })).collect();
    let mut output = serde_json::json!({ "library": library, "cells": cells, "file": file.to_str(), "revision": revision });
    add_remarks(&mut output, &import.not_kept, &import.warnings);
    output.to_string()
}

/// Add what an import did not keep and its warnings, when there are any.
fn add_remarks(output: &mut serde_json::Value, not_kept: &[UnsupportedRecord], warnings: &[String]) {
    if !not_kept.is_empty() {
        let records = not_kept.iter().map(|item| serde_json::json!({ "record": item.record, "count": item.count, "first": item.location }));
        output["not_kept"] = records.collect();
    }
    if !warnings.is_empty() {
        output["warnings"] = serde_json::json!(warnings);
    }
}

/// The same as lines of text. `records` is what the format calls what it consists of.
fn remark_lines(records: &str, not_kept: &[UnsupportedRecord], warnings: &[String]) -> Vec<String> {
    let mut lines = Vec::new();
    if !not_kept.is_empty() {
        lines.push(format!("The file has {records} that the design could not keep:"));
        lines.extend(not_kept.iter().map(|item| format!("  {}: {}, first {}", item.record, item.count, item.location)));
    }
    lines.extend(warnings.iter().map(|warning| format!("Warning: {warning}")));
    lines
}

fn import_text(library: &str, file: &Path, cells: &[(u64, String)], revision: u64, import: &LayoutImport) -> String {
    let cells = cells.iter().map(|(id, name)| format!("{name:?} (ID {id})")).collect::<Vec<_>>().join(", ");
    let mut lines = vec![format!("Imported {cells} into library {library:?} at revision {revision} from {}", file.display())];
    lines.extend(remark_lines("records", &import.not_kept, &import.warnings));
    lines.join("\n")
}

/// Open a project, with the GDSII pair of every layer that its package declares if that is given.
fn open_with_layers(dir: &Path, pdk: Option<&Path>) -> Result<(Session, Option<BTreeMap<LayerId, GdsLayer>>)> {
    let Some(pdk) = pdk else { return Ok((Session::open(dir)?, None)) };
    let session = Session::open_with_pdk(dir, pdk)?;
    let layers = session.technology()?.layers.iter().map(|layer| (layer.id, layer.gds)).collect();
    Ok((session, Some(layers)))
}

/// A layout file to import, and the layers of its shapes: those of the package if there is one, or those of the map.
struct LayoutFile<'a> {
    dir: &'a Path,
    library: &'a str,
    file: &'a Path,
    pdk: Option<&'a Path>,
    layer_map: &'a BTreeMap<GdsLayer, LayerId>,
}

/// Add the layouts of a file to a project with `read`, save it and describe the result.
fn import_layouts(
    what: &'static str,
    LayoutFile { dir, library, file, pdk, layer_map }: LayoutFile,
    json: bool,
    read: impl FnOnce(&mut Session, BufReader<File>, &BTreeMap<GdsLayer, LayerId>, Origin) -> Result<LayoutImport>,
) -> Result<String> {
    let (mut session, declared) = open_with_layers(dir, pdk)?;
    let layer_map = &declared.map_or_else(|| layer_map.clone(), |layers| layers.into_iter().map(|(native, gds)| (gds, native)).collect());
    let source = File::open(file).map_err(|error| Refusal::io(what, format!("{}: {error}", file.display())))?;
    let origin = Origin::Script { name: "siliconcraft-cli".to_owned() };
    let import = read(&mut session, BufReader::new(source), layer_map, origin)?;
    let database = session.database()?;
    let cells = import.changes.cells.iter().map(|&id| database.cell(id).map(|cell| (cell.id.0, cell.name.clone()))).collect::<Result<Vec<_>>>()?;
    let revision = session.save()?;
    let render = if json { import_json } else { import_text };
    Ok(render(library, file, &cells, revision.0, &import))
}

/// Run a command and write its result to standard output. The exit code is a failure when a check
/// ran to completion without passing. A command that could not run returns its refusal.
pub fn execute(command: &CliCommand) -> Result<ExitCode> {
    let mut exit = ExitCode::SUCCESS;
    let output = match command {
        CliCommand::New { dir, name, pdk, json } => {
            let name = match name {
                Some(name) => name.clone(),
                None => project_name(dir)?,
            };
            let session = Session::create(dir, &name, pdk.as_deref())?;
            if *json { summary_json(&session.summary()?) } else { format!("Created project {name:?} in {}", dir.display()) }
        }
        CliCommand::Info { dir, json } => {
            let summary = Session::open(dir)?.summary()?;
            if *json { summary_json(&summary) } else { summary_text(&summary) }
        }
        CliCommand::InfoWithPdk { dir, pdk, json } => {
            let summary = Session::open_with_pdk(dir, pdk)?.summary()?;
            if *json { summary_json(&summary) } else { summary_text(&summary) }
        }
        CliCommand::AddPackage { dir, pdk, dry_run, json } => package::add(dir, pdk, *dry_run, *json)?,
        CliCommand::AddLibrary { dir, name, json } => {
            let mut session = Session::open(dir)?;
            let base = session.database()?.revision()?;
            session.execute(Transaction {
                label: format!("Add library {name:?}"),
                origin: Origin::Script { name: "siliconcraft-cli".to_owned() },
                base,
                commands: vec![Command::CreateLibrary { name: name.clone() }],
            })?;
            let revision = session.save()?;
            if *json { summary_json(&session.summary()?) } else { format!("Added library {name:?} at revision {}", revision.0) }
        }
        CliCommand::ImportGds { dir, file, library, pdk, layer_map, json } => {
            let file = LayoutFile { dir, library, file, pdk: pdk.as_deref(), layer_map };
            import_layouts("cli::import_gds", file, *json, |session, source, layer_map, origin| {
                let base = session.database()?.revision()?;
                session.import_gds(library, source, layer_map, base, origin)
            })?
        }
        CliCommand::ExportGds { dir, cell, file, library, gds_library, pdk, layer_map, limits, json } => {
            let (session, declared) = open_with_layers(dir, pdk.as_deref())?;
            let revision = session.database()?.revision()?;
            let gds_library = gds_library.as_deref().unwrap_or(library);
            let layer_map = declared.unwrap_or_else(|| layer_map.clone());
            let bytes = session.export_gds_file(library, cell, gds_library, layer_map, *limits, file)?;
            if *json {
                serde_json::json!({
                    "library": library,
                    "gds_library": gds_library,
                    "cell": cell,
                    "file": file.to_str(),
                    "revision": revision.0,
                    "bytes": bytes,
                })
                .to_string()
            } else {
                format!("Exported cell {cell:?} from library {library:?} at revision {} to {}", revision.0, file.display())
            }
        }
        CliCommand::Drc { dir, cell, library, pdk, json } => {
            let session = Session::open_with_pdk(dir, pdk)?;
            let report = session.run_drc(session.find_layout(library, cell)?)?;
            if report.status() != DrcStatus::PassedCoveredRules {
                exit = ExitCode::from(2);
            }
            if *json { drc_json(library, cell, &report) } else { drc_text(library, cell, &report) }
        }
        CliCommand::Nets { dir, cell, library, pdk, json } => {
            let (report, passed) = nets::list(dir, library, cell, pdk, *json)?;
            if !passed {
                exit = ExitCode::from(2);
            }
            report
        }
        CliCommand::Lvs(args) => {
            let (report, matched) = lvs::check(args)?;
            if !matched {
                exit = ExitCode::from(2);
            }
            report
        }
        CliCommand::Probe(args) => {
            let (report, is_certain) = probe::run(args)?;
            if !is_certain {
                exit = ExitCode::from(2);
            }
            report
        }
        CliCommand::PlaceLayout(command) => {
            let (report, is_settled) = place::run(command)?;
            if !is_settled {
                exit = ExitCode::from(2);
            }
            report
        }
        CliCommand::Pex(args) => {
            let (report, is_complete) = pex::run(args)?;
            if !is_complete {
                exit = ExitCode::from(2);
            }
            report
        }
        CliCommand::Shapes { dir, cell, library, layer, json } => shapes::list(dir, library, cell, *layer, *json)?,
        CliCommand::OffGrid { dir, cell, library, pdk, json } => {
            let (report, any_off_grid) = shapes::off_grid(dir, library, cell, pdk, *json)?;
            if any_off_grid {
                exit = ExitCode::from(2);
            }
            report
        }
        CliCommand::Snap { dir, cell, library, pdk, selected, json } => shapes::snap(dir, library, cell, pdk, selected, *json)?,
        CliCommand::BuildPdk(args) => build_pdk::run(args)?,
        CliCommand::Lef(command) => lef::run(command)?,
        CliCommand::Oasis(command) => oasis::run(command)?,
        CliCommand::Schematic(command) => {
            let (report, passed) = schematic::run(command)?;
            if !passed {
                exit = ExitCode::from(2);
            }
            report
        }
        CliCommand::Simulate(command) => {
            let (report, passed) = simulate::run(command)?;
            if !passed {
                exit = ExitCode::from(2);
            }
            report
        }
        CliCommand::Merge(command) => {
            let (report, is_saved) = merge::run(command)?;
            if !is_saved {
                exit = ExitCode::from(2);
            }
            report
        }
        CliCommand::Help => HELP.trim_end().to_owned(),
        CliCommand::Version => VERSION.to_owned(),
        _ => return Err(Refusal::unsupported("cli::execute", "this workflow is planned")),
    };
    writeln!(io::stdout().lock(), "{output}").map_err(|error| Refusal::io("cli::execute", format!("standard output: {error}")))?;
    Ok(exit)
}

/// Parse and run a command, excluding the executable name.
pub fn run(args: &[String]) -> Result<ExitCode> {
    execute(&parse_args(args)?)
}

/// Parse and run native arguments so a project path can contain non-UTF-8 bytes.
pub fn run_os(args: &[OsString]) -> Result<ExitCode> {
    execute(&parse(args.iter().map(OsString::as_os_str))?)
}
