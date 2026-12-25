//! Simulating a drawn cell with ngspice (DESIGN_SPEC.md §10.2 and §15).
//!
//! This is in the engine because it needs four things that no crate below it has together: the design at its
//! current revision, the verified package, a testbench and an external tool. Every interface gets the same
//! checks this way. The browser build leaves this file out: it cannot start another program.
//!
//! The testbench is read into a netlist and joined with the netlist of the schematic, and what ngspice gets is
//! written from the joined one. So the text that runs is the text that was checked, and every name in it is known
//! here. What two readers could understand in different ways is refused instead of passed on.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use siliconcraft_adapters::{self as adapters, Analysis, FileRecord, ModelFile, NgspiceJob, RunOptions, ToolRun, ToolVersion};
use siliconcraft_database::Provenance;
use siliconcraft_netlist::{
    self as netlist, Dialect, Directive, FrequencySpacing, Netlist, Subcircuit, SubcircuitInstance, is_ground, parse_spice_number,
};
use siliconcraft_pdk::{self as pdk, Corner};
use siliconcraft_storage as storage;
use siliconcraft_waveform::{Derivation, Quantity, WaveformSet, check_derivations, check_for_analysis, write_csv};

use crate::parasitics::{SimulatedWires, WiredCell};
use crate::{CompareOptions, Refusal, Result, SchematicErc, Session, ViewId, quoted};

const WHAT: &str = "engine::Session::simulate";
/// The longest testbench that is read, in bytes. Its cards take many times that in memory.
const MOST_TESTBENCH_BYTES: u64 = 4 << 20;
/// The most names that a refusal lists.
const LISTED: usize = 20;

/// What to simulate.
#[derive(Debug, Clone, Copy)]
pub struct SimulationJob<'a> {
    /// The schematic of the cell.
    pub view: ViewId,
    /// A file with the circuit around the cell, as [`Session::prepare_simulation`] describes it.
    pub testbench: &'a Path,
    /// A process corner of the verified package, by its name in any case. It can be left out if there is one.
    pub corner: Option<&'a str>,
    /// Add the capacitance that the wires of the cell's layout have to the substrate, as [`Session::extract_wires`] calculates
    /// it. These are the options of its comparison with the schematic. With `None` all wires are ideal.
    pub parasitics: Option<&'a CompareOptions>,
}

/// The result of a simulation, with what it came from.
#[derive(Debug, Clone, PartialEq)]
pub struct Simulation {
    /// ngspice names signals in lower case, such as `v(out)` and `i(vdd)`. The title is that of the testbench.
    pub waveforms: WaveformSet,
    /// The record of the run. Its inputs are the circuit as ngspice read it, its copy of the model library, and the
    /// library itself.
    pub run: ToolRun,
    pub corner: Corner,
    /// The analysis, with numbers in the place of the testbench's parameters.
    pub analysis: Analysis,
    pub testbench: FileRecord,
    /// The electrical rule check of the schematic. A violation does not stop a simulation, so look at the status.
    pub erc: SchematicErc,
    /// What the wires of the layout added to the circuit. `None` if no wire has a capacitance here.
    pub parasitics: Option<SimulatedWires>,
    /// The revision of the design, the PDK lock, and ngspice with its version.
    pub provenance: Provenance,
}

/// A simulation that has passed every check that needs no ngspice. [`Self::run`] can be called in another thread, so
/// that an interface can go on with the session meanwhile.
#[derive(Debug, Clone, PartialEq)]
pub struct PreparedSimulation {
    circuit: Netlist,
    analysis: Analysis,
    corner: Corner,
    model: ModelFile,
    testbench: FileRecord,
    erc: SchematicErc,
    parasitics: Option<SimulatedWires>,
}

fn invalid(reason: impl Into<String>) -> Refusal {
    Refusal::invalid(WHAT, reason)
}

fn unsupported(reason: impl Into<String>) -> Refusal {
    Refusal::unsupported(WHAT, reason)
}

fn folded(name: &str) -> String {
    name.to_ascii_lowercase()
}

fn listing<'a>(names: impl ExactSizeIterator<Item = &'a str>) -> String {
    let more = names.len().saturating_sub(LISTED);
    let shown = names.take(LISTED).map(quoted).collect::<Vec<_>>().join(", ");
    if more > 0 { format!("{shown} and {more} more") } else { shown }
}

/// Read what to calculate from the result of a simulation, such as `gain = v(out)/v(in)`, and check what can be checked
/// without the result. [`siliconcraft_waveform::add_derived`] then does it.
///
/// [`Derivation::parse`] says how each is written. ngspice writes all names in lower case, so they are read in that case
/// here, the new ones too. The voltage of the ground is refused, because it is 0 V and ngspice has no signal for it.
/// [`PreparedSimulation::check_derivations`] checks what depends on the analysis.
pub fn read_derivations<'a>(texts: impl IntoIterator<Item = &'a str>) -> Result<Vec<Derivation>> {
    const WHAT: &str = "engine::read_derivations";
    let mut derivations = Vec::new();
    for text in texts {
        let derivation = Derivation::parse(text).map_err(|refusal| match refusal {
            Refusal::Unsupported { reason, .. } => Refusal::unsupported(WHAT, format!("{}: {reason}", quoted(text))),
            Refusal::Invalid { reason, .. } => Refusal::invalid(WHAT, format!("{}: {reason}", quoted(text))),
            other => other,
        })?;
        let derivation = derivation.in_lower_case();
        let is_the_ground = |name: &&String| name.strip_prefix("v(").and_then(|name| name.strip_suffix(')')).is_some_and(is_ground);
        if let Some(ground) = derivation.expression().names().iter().find(is_the_ground) {
            let reason = format!("{} uses {}, which is the ground: it is 0 V and has no signal", quoted(derivation.name()), quoted(ground));
            return Err(Refusal::invalid(WHAT, reason));
        }
        derivations.push(derivation);
    }
    check_derivations(&derivations)?;
    Ok(derivations)
}

/// Simulating the drawn circuit.
impl Session {
    /// Simulate a schematic cell in a testbench with ngspice, including unsaved edits, and return the waveforms with
    /// what they came from. The design does not change.
    ///
    /// [`Self::prepare_simulation`] says what the testbench may hold. `workdir` is created, or must be empty, and keeps
    /// the files of the run. [`siliconcraft_adapters::run_ngspice`] says when a run counts as a result, and which
    /// programs and folders are trusted. This starts another program, so an agent needs permission for it.
    pub fn simulate(&self, job: &SimulationJob, tool: &ToolVersion, workdir: &Path, options: &RunOptions) -> Result<Simulation> {
        self.prepare_simulation(job)?.run(tool, workdir, options)
    }

    /// Check a simulation without running it: the schematic, the corner, the installed package and the testbench.
    ///
    /// # The testbench
    ///
    /// It is a whole ngspice netlist, title line included, of at most 4 MiB. It places the drawn cell by name with an
    /// `X` line, with a net for each port in the order of the ports, and has the sources and exactly one analysis:
    /// `.op`, `.dc` over a source, `.ac dec` or `.tran` from 0. It can also have `.save`, `.ic`, `.nodeset`,
    /// `.param`, `.options`, `.temp`, models and subcircuits of its own. The values of the analysis can be parameters.
    ///
    /// The drawn cell and the models of the corner are added to it, so it reads no other file.
    /// [`siliconcraft_adapters::check_ngspice`] refuses whatever could start a program or touch a file.
    ///
    /// # What is refused because the result would not be that of the drawn circuit
    ///
    /// - No `X` line in the main circuit leads to the cell, or one has another number of nets than the cell has ports.
    /// - The testbench defines a subcircuit of the design, or a model or subcircuit that a device of the package is.
    ///   ngspice would use one of the two. The adapter refuses the other names that the testbench and the corner share,
    ///   such as a parameter of a circuit around the cell that is one of the model library too.
    /// - An `X` line gives a drawn cell a parameter, which it does not have, or gives `m` to a circuit with a drawn
    ///   cell in it. ngspice 42 would use that `m` in the place of the `m` of a drawn device, and not multiply the two.
    /// - `.options` has `scale`, `defl` or another option that changes the size of a device, or `.param` has the name
    ///   of a drawn cell, or of the model or subcircuit of a drawn device, which some cards read as a value. The same
    ///   goes for the name of a subcircuit in a parameter of a circuit around the cell.
    /// - `.global` names a net of a drawn cell, or of a subcircuit of the model library, which would connect it to every
    ///   other net of that name.
    /// - The first line looks like a card. SPICE takes the first line for the title, so the element would be lost.
    /// - An AC analysis has no source with an AC magnitude, so that every signal would be zero.
    ///
    /// # The wires of the layout
    ///
    /// With [`SimulationJob::parasitics`], the cell is replaced by its flat circuit with one capacitor for each net, from the
    /// layout of the same cell at the same revision. The capacitors go to the net that the substrate is on. Waveforms cannot
    /// carry a warning, so this is refused if the layout does not match the schematic, or if a net of the schematic has wire on a
    /// layer without a declared value. [`crate::LayoutWires`] says why there is a value for a net or none.
    ///
    /// All nets, and the devices directly in the cell, keep their names. A device below it has a longer one in ngspice:
    /// `@m.x1.x1.mn[id]` becomes `@m.x1.m.x1.mn[id]`. A `.save` card with the old one is refused, because ngspice would write
    /// zeros for it.
    ///
    /// # The corner
    ///
    /// Its model library must be the file that the PDK lock of the project covers. The package is hashed again for
    /// this, and the run refuses a library that changed after that.
    pub fn prepare_simulation(&self, job: &SimulationJob) -> Result<PreparedSimulation> {
        let technology = self.technology()?;
        let corner = pick_corner(&technology.corners, job.corner)?.clone();
        let (bytes, testbench) = adapters::read_input(job.testbench, MOST_TESTBENCH_BYTES)?;
        let mut drawn = self.schematic_netlist(job.view)?;
        let mut wired = job.parasitics.map(|options| self.wired_cell(WHAT, job.view, options)).transpose()?;
        if let (Some(wired), Some(cell)) = (&mut wired, drawn.netlist.subcircuits.last_mut()) {
            *cell = std::mem::take(&mut wired.circuit);
        }
        let joined = join(&bytes, drawn.netlist, wired.as_mut()).map_err(|refusal| about_testbench(&testbench.path, refusal));
        let (circuit, analysis) = joined?;
        let package = self.package.as_deref().ok_or_else(|| unsupported("the project is not open with its installed PDK"))?;
        let library = pdk::locked_file(&technology.lock, package, &corner.model_library)?;
        let model = ModelFile { path: library.path, sha256: Some(library.sha256), section: Some(corner.section.clone()) };
        let prepared = PreparedSimulation { circuit, analysis, corner, model, testbench, erc: drawn.erc, parasitics: wired.map(|cell| cell.wires) };
        adapters::check_ngspice(&prepared.job())?;
        Ok(prepared)
    }

    /// Write waveforms to a new file as comma-separated values, with every value as exact as ngspice gave it.
    /// [`write_csv`] describes the text. An existing file is refused and left as it is. Returns the number of bytes.
    pub fn export_waveforms_file(&self, waveforms: &WaveformSet, destination: &Path) -> Result<usize> {
        let text = write_csv(waveforms)?;
        storage::publish_export(&self.dir, destination, text.as_bytes())?;
        Ok(text.len())
    }
}

impl PreparedSimulation {
    pub fn corner(&self) -> &Corner {
        &self.corner
    }

    pub fn analysis(&self) -> &Analysis {
        &self.analysis
    }

    /// The testbench with the drawn cell in it, without the analysis and the models.
    pub fn circuit(&self) -> &Netlist {
        &self.circuit
    }

    /// What the wires of the layout added to the circuit, if the job asked for it.
    pub fn parasitics(&self) -> Option<&SimulatedWires> {
        self.parasitics.as_ref()
    }

    /// Refuse a signal that this analysis cannot give, such as the phase of a signal of a transient or a voltage added to a
    /// current. [`check_for_analysis`] says what is checked. A signal that does not exist is only found after the run.
    pub fn check_derivations(&self, derivations: &[Derivation]) -> Result<()> {
        let (sweep, complex) = match self.analysis {
            Analysis::OperatingPoint => (None, false),
            // A source is swept, and it can be a voltage or a current. ngspice has names such as v(v-sweep) for it.
            Analysis::DcSweep { .. } => (Some(("", Quantity::Other("notype".into()))), false),
            Analysis::Ac { .. } => (Some(("frequency", Quantity::Frequency)), true),
            Analysis::Transient { .. } => (Some(("time", Quantity::Time)), false),
        };
        check_for_analysis(derivations, sweep, complex)
    }

    fn job(&self) -> NgspiceJob<'_> {
        NgspiceJob { netlist: &self.circuit, testbench: "", models: std::slice::from_ref(&self.model), analysis: &self.analysis }
    }

    /// Run ngspice, as [`Session::simulate`] does. The result is that of the design as it was when it was checked.
    pub fn run(self, tool: &ToolVersion, workdir: &Path, options: &RunOptions) -> Result<Simulation> {
        let (waveforms, run) = adapters::run_ngspice(tool, &self.job(), workdir, options)?;
        let Self { analysis, corner, testbench, erc, parasitics, .. } = self;
        let provenance = Provenance {
            revision: erc.provenance.revision,
            pdk: erc.provenance.pdk.clone(),
            tool: run.tool.tool.name().to_owned(),
            tool_version: run.tool.version.clone(),
        };
        Ok(Simulation { waveforms, run, corner, analysis, testbench, erc, parasitics, provenance })
    }
}

/// The corner with a name, or the only one.
fn pick_corner<'a>(corners: &'a [Corner], name: Option<&str>) -> Result<&'a Corner> {
    let names = || listing(corners.iter().map(|corner| corner.name.as_str()));
    match (name, corners) {
        (_, []) => Err(unsupported("the PDK package declares no process corner, so there are no models to simulate with")),
        (None, [only]) => Ok(only),
        (None, _) => Err(invalid(format!("the PDK package has the corners {}; choose one", names()))),
        // A package does not have two names that differ only in case.
        (Some(name), _) => corners
            .iter()
            .find(|corner| corner.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| invalid(format!("the PDK package has no corner {}, only {}", quoted(name), names()))),
    }
}

/// Say that a refusal is about the testbench, and which file that is.
fn about_testbench(path: &Path, refusal: Refusal) -> Refusal {
    let place = |reason: String| format!("the testbench {}: {reason}", path.display());
    match refusal {
        Refusal::Unsupported { reason, .. } => unsupported(place(reason)),
        Refusal::Invalid { reason, .. } => invalid(place(reason)),
        other => other,
    }
}

/// Read a testbench and put the drawn subcircuits, of which the last is the cell, into it. Returns the whole circuit
/// without the analysis, and the analysis. If the cell has the capacitance of its wires, `wired` learns which other drawn cells
/// have none.
fn join(testbench: &[u8], drawn: Netlist, wired: Option<&mut WiredCell>) -> Result<(Netlist, Analysis)> {
    let text = std::str::from_utf8(testbench).map_err(|error| {
        let line = testbench[..error.valid_up_to()].iter().filter(|&&byte| byte == b'\n').count() + 1;
        invalid(format!("line {line} is not valid UTF-8"))
    })?;
    refuse_cards_with_advice(text)?;
    let mut circuit = netlist::parse(text, Dialect::Ngspice)?;
    check_title(&circuit, &drawn)?;
    check_names(&circuit, &drawn)?;
    let others = check_instances(&circuit, &drawn)?;
    if let (Some(wired), Some(cell)) = (wired, drawn.subcircuits.last()) {
        refuse_moved_devices(&circuit, &cell.name, &wired.moved)?;
        wired.wires.ideal_cells = others;
    }
    let analysis = take_analysis(&mut circuit)?;
    circuit.subcircuits.splice(0..0, drawn.subcircuits);
    Ok((circuit, analysis))
}

/// Refuse the cards that people put into testbenches out of habit, and say what to do instead. The other cards that
/// have no place in one are refused where they are read.
fn refuse_cards_with_advice(text: &str) -> Result<()> {
    for (number, line) in (1..).zip(text.lines()).skip(1) {
        let card = folded(line.split_ascii_whitespace().next().unwrap_or_default());
        let advice = match card.as_str() {
            ".include" | ".inc" | ".lib" => {
                "it reads another file. Take it out: the drawn cell comes from the design, and the models from the corner of the PDK"
            }
            ".meas" | ".measure" | ".print" | ".plot" | ".four" => "take it out, and measure on the waveforms instead",
            _ => continue,
        };
        return Err(unsupported(format!("line {number} has the card {card:?}: {advice}")));
    }
    Ok(())
}

/// SPICE takes the first line for the title, even if it is an element, which would be missing from the circuit without
/// a word. The parser refuses a card with a dot there. Most titles that read as an element, such as `Inverter transfer
/// curve`, have no number for a name, as `R1` has, and no value: a number, or the name of a parameter or model.
fn check_title(circuit: &Netlist, drawn: &Netlist) -> Result<()> {
    let title = circuit.title.trim();
    let mut words = title.split(|c: char| c.is_ascii_whitespace() || "=(,".contains(c)).filter(|word| !word.is_empty());
    let name = words.next().unwrap_or_default();
    let number = name.trim_start_matches(|c: char| c.is_ascii_alphabetic());
    let is_numbered = name.len() == number.len() + 1 && !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit());
    let drawn_models = drawn.subcircuits.iter().flat_map(|cell| &cell.devices).filter_map(|device| device.model.as_deref());
    let own = circuit.parameters.iter().map(|(name, _)| name.as_str()).chain(circuit.models.iter().map(|model| without_bin(&model.name)));
    let named: BTreeSet<String> = own.chain(drawn_models).map(folded).collect();
    let is_value = |word: &str| word.starts_with(['{', '\'']) || parse_spice_number(word).is_ok() || named.contains(&folded(word));
    // An element has at least two nets before its value.
    let has_value = words.skip(2).any(is_value);
    let is_defined = |instance: &SubcircuitInstance| {
        circuit.subcircuits.iter().chain(&drawn.subcircuits).any(|defined| defined.name.eq_ignore_ascii_case(&instance.subcircuit))
    };
    let is_element = match netlist::parse(&format!("title\n{title}\n"), Dialect::Ngspice) {
        Ok(card) if card.devices.is_empty() => card.instances.iter().any(|instance| is_numbered || is_defined(instance)),
        Ok(_) => is_numbered || has_value,
        // Such as a controlled source, which is refused in every other line.
        Err(_) => is_numbered && has_value,
    };
    if is_element {
        let reason = format!(
            "the first line, {}, looks like an element, but SPICE takes the first line for the title and leaves it out of the circuit. \
             Put a title above it, or a * in front of it if it is the title",
            quoted(title)
        );
        return Err(invalid(reason));
    }
    Ok(())
}

/// Options that change the size of a device whose card says nothing about them. The size that is drawn is the size
/// that has to be simulated.
const SIZES: [&str; 7] = ["scale", "defl", "defw", "defad", "defas", "defnrd", "defnrs"];

/// The name of a model without the number of its bin: `nch.1` is one of the cards that `nch` stands for.
fn without_bin(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((base, bin)) if !base.is_empty() && !bin.is_empty() && bin.bytes().all(|byte| byte.is_ascii_digit()) => base,
        _ => name,
    }
}

/// Refuse names of the testbench that would change what a drawn cell means.
fn check_names(circuit: &Netlist, drawn: &Netlist) -> Result<()> {
    let cells: BTreeSet<String> = drawn.subcircuits.iter().map(|cell| folded(&cell.name)).collect();
    if let Some(both) = circuit.subcircuits.iter().find(|own| cells.contains(&folded(&own.name))) {
        let reason = format!("it defines the subcircuit {}, which is a drawn cell. Take the definition out: the cell is added", quoted(&both.name));
        return Err(invalid(reason));
    }
    // What the drawn cells use without defining it comes from the package.
    let models: BTreeSet<String> = drawn
        .subcircuits
        .iter()
        .flat_map(|cell| &cell.devices)
        .filter_map(|device| device.model.as_deref())
        .map(|name| folded(without_bin(name)))
        .collect();
    let used = drawn.subcircuits.iter().flat_map(|cell| &cell.instances).map(|instance| folded(&instance.subcircuit));
    let subcircuits: BTreeSet<String> = used.filter(|name| !cells.contains(name)).collect();
    let model = circuit.models.iter().find(|own| models.contains(&folded(without_bin(&own.name)))).map(|own| ("model", &own.name));
    let subcircuit = circuit.subcircuits.iter().find(|own| subcircuits.contains(&folded(&own.name))).map(|own| ("subcircuit", &own.name));
    if let Some((kind, name)) = model.or(subcircuit) {
        let reason =
            format!("it defines the {kind} {}, which the drawn devices take from the corner of the PDK. Give yours another name", quoted(name));
        return Err(invalid(reason));
    }
    // ngspice 42 reads the name of a subcircuit on an X line as a parameter first.
    let meanings = [(&models, "model of a drawn device"), (&cells, "name of a drawn cell"), (&subcircuits, "subcircuit of a drawn device")];
    for (name, _) in &circuit.parameters {
        if let Some((_, meaning)) = meanings.iter().find(|(names, _)| names.contains(&folded(name))) {
            let reason = format!("it defines the parameter {}, which is also the {meaning}. Give it another name", quoted(name));
            return Err(invalid(reason));
        }
    }
    let options = circuit.directives.iter().filter_map(|card| if let Directive::Options(options) = card { Some(options) } else { None }).flatten();
    if let Some((option, _)) = options.into_iter().find(|(option, _)| SIZES.contains(&folded(option).as_str())) {
        let reason = format!("the option {option} would change the size of the drawn devices. If the models need it, it belongs in their library");
        return Err(unsupported(reason));
    }
    for global in &circuit.globals {
        if let Some(cell) = drawn.subcircuits.iter().find(|cell| nets(cell).any(|net| net.eq_ignore_ascii_case(global))) {
            let reason = format!(
                ".global makes {} one net in every subcircuit, but the drawn cell {} has a net of its own with that name. \
                 Leave it out of .global, and connect the port of the cell",
                quoted(global),
                quoted(&cell.name)
            );
            return Err(invalid(reason));
        }
    }
    Ok(())
}

/// Every net that a subcircuit names, some of them more than once.
fn nets(circuit: &Subcircuit) -> impl Iterator<Item = &String> {
    let devices = circuit.devices.iter().flat_map(|device| &device.terminals);
    circuit.ports.iter().chain(devices).chain(circuit.instances.iter().flat_map(|instance| &instance.connections))
}

/// Refuse to save a value of a device below the cell by the name that it has without the capacitance of wires. ngspice 42 warns
/// about a device that is not there, and writes zeros for it.
fn refuse_moved_devices(circuit: &Netlist, cell: &str, moved: &BTreeMap<String, String>) -> Result<()> {
    let main = std::iter::once((String::new(), &circuit.instances));
    let own = circuit.subcircuits.iter().map(|own| (folded(&own.name), &own.instances));
    let masters: BTreeMap<(String, String), String> = main
        .chain(own)
        .flat_map(|(own, instances)| instances.iter().map(move |instance| ((own.clone(), folded(&instance.name)), folded(&instance.subcircuit))))
        .collect();
    let cell = folded(cell);
    let saved = circuit.directives.iter().filter_map(|card| if let Directive::Save(names) = card { Some(names) } else { None }).flatten();
    for signal in saved.filter(|signal| signal.starts_with('@')) {
        // Such as @m.x1.x1.mn[id]: the kind of the device, the instances from the main circuit down, and the device.
        let device = signal[1..].split('[').next().unwrap_or_default();
        let Some((kind, mut path)) = device.split_once('.') else { continue };
        let mut own = String::new();
        while own != cell {
            let Some((instance, rest)) = path.split_once('.') else { break };
            let Some(master) = masters.get(&(own.clone(), folded(instance))) else { break };
            (own, path) = (master.clone(), rest);
        }
        if own != cell {
            continue;
        }
        let path = folded(path);
        let ends = path.match_indices('.').map(|(at, _)| at).chain([path.len()]);
        if let Some((end, name)) = ends.filter_map(|end| Some((end, moved.get(&path[..end])?))).next() {
            let (above, below) = signal.split_at(1 + device.len() - path.len());
            let rest = &below[end..];
            let reason = format!(
                "it saves {}, but with the capacitance of wires the cell is one flat circuit, in which this {kind} device is {}",
                quoted(signal),
                quoted(&format!("{above}{}{rest}", folded(name)))
            );
            return Err(invalid(reason));
        }
    }
    Ok(())
}

/// Check how the testbench places the drawn cells, and that its main circuit leads to the last of them. Returns the others that
/// the main circuit leads to without going through a drawn cell.
fn check_instances(circuit: &Netlist, drawn: &Netlist) -> Result<Vec<String>> {
    let cells: BTreeMap<String, &Subcircuit> = drawn.subcircuits.iter().map(|cell| (folded(&cell.name), cell)).collect();
    let top = drawn.subcircuits.last().ok_or_else(|| invalid("the schematic gives no circuit"))?;
    let circuits = || std::iter::once((None, &circuit.instances)).chain(circuit.subcircuits.iter().map(|own| (Some(&own.name), &own.instances)));

    // The subcircuits of the testbench that have a drawn cell in them, at any depth: those that place one, then those
    // that place these, and so on.
    let mut users: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (own, instances) in circuits() {
        for (own, instance) in own.iter().flat_map(|own| instances.iter().map(move |instance| (own, instance))) {
            users.entry(folded(&instance.subcircuit)).or_default().push(folded(own));
        }
    }
    let mut leading: BTreeSet<String> = BTreeSet::new();
    let mut next: Vec<String> = cells.keys().cloned().collect();
    while let Some(name) = next.pop() {
        next.extend(users.get(&name).into_iter().flatten().filter(|user| leading.insert((*user).clone())).cloned());
    }
    // ngspice 42 shows the parameters of these to the drawn cells, and reads the name of a subcircuit on an X line as a
    // parameter first.
    let placed = drawn.subcircuits.iter().flat_map(|cell| &cell.instances).map(|instance| folded(&instance.subcircuit));
    let placed: BTreeSet<String> = placed.chain(cells.keys().cloned()).collect();
    for own in circuit.subcircuits.iter().filter(|own| leading.contains(&folded(&own.name))) {
        if let Some((name, _)) = own.parameters.iter().chain(&own.local_parameters).find(|(name, _)| placed.contains(&folded(name))) {
            let reason = format!(
                "the subcircuit {} has the parameter {}, which is also the name of a drawn cell or of a device of the PDK in one. \
                 Give it another name",
                quoted(&own.name),
                quoted(name)
            );
            return Err(invalid(reason));
        }
    }

    for (own, instances) in circuits() {
        for instance in instances {
            let place = own.map(|own| format!(" in the subcircuit {}", quoted(own))).unwrap_or_default();
            let name = format!("{}{place}", quoted(&instance.name));
            let master = folded(&instance.subcircuit);
            if let Some((parameter, _)) = instance.parameters.iter().find(|(parameter, _)| parameter.eq_ignore_ascii_case("m"))
                && (cells.contains_key(&master) || leading.contains(&master))
            {
                let reason = format!(
                    "{name} has {parameter}= for a circuit with a drawn cell in it. ngspice would use it in the place of the m of a \
                     drawn device, so place the circuit several times instead"
                );
                return Err(unsupported(reason));
            }
            let Some(cell) = cells.get(&master) else { continue };
            if let Some((parameter, _)) = instance.parameters.first() {
                return Err(invalid(format!("{name} sets {}, but a drawn cell has no parameters", quoted(parameter))));
            }
            if instance.connections.len() != cell.ports.len() {
                let reason = format!(
                    "{name} has {} net(s) for the drawn cell {}, which has {} port(s), in this order: {}",
                    instance.connections.len(),
                    quoted(&cell.name),
                    cell.ports.len(),
                    listing(cell.ports.iter().map(String::as_str))
                );
                return Err(invalid(reason));
            }
        }
    }

    // From the main circuit down.
    let own: BTreeMap<String, &Subcircuit> = circuit.subcircuits.iter().map(|own| (folded(&own.name), own)).collect();
    let mut seen: BTreeSet<String> = circuit.instances.iter().map(|instance| folded(&instance.subcircuit)).collect();
    let mut next: Vec<String> = seen.iter().cloned().collect();
    while let Some(name) = next.pop() {
        let inside = own.get(&name).into_iter().flat_map(|own| &own.instances).map(|instance| folded(&instance.subcircuit));
        next.extend(inside.filter(|name| seen.insert(name.clone())));
    }
    if !seen.contains(&folded(&top.name)) {
        let ports = top.ports.iter().map(|port| format!("<{port}>")).take(LISTED).collect::<Vec<_>>().join(" ");
        let more = if top.ports.len() > LISTED { " ..." } else { "" };
        let reason = format!(
            "its main circuit does not place the drawn cell {}. Add a line such as X1 {ports}{more} {}, with a net for each port",
            quoted(&top.name),
            top.name
        );
        return Err(invalid(reason));
    }
    let others = drawn.subcircuits.iter().filter(|cell| !cell.name.eq_ignore_ascii_case(&top.name) && seen.contains(&folded(&cell.name)));
    Ok(others.map(|cell| cell.name.clone()).collect())
}

fn card_name(directive: &Directive) -> Option<&'static str> {
    match directive {
        Directive::OperatingPoint => Some(".op"),
        Directive::DcSweep { .. } => Some(".dc"),
        Directive::Ac { .. } => Some(".ac"),
        Directive::Transient { .. } => Some(".tran"),
        Directive::Save(_) | Directive::InitialConditions(_) | Directive::NodeSet(_) | Directive::Temperature(_) | Directive::Options(_) => None,
    }
}

/// Take the one analysis out of a testbench. The adapter writes its card, so that it can tell a whole result from one
/// that ended early.
fn take_analysis(circuit: &mut Netlist) -> Result<Analysis> {
    let (mut analyses, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut circuit.directives).into_iter().partition(|card| card_name(card).is_some());
    circuit.directives = rest;
    let analysis = match (analyses.pop(), analyses.len()) {
        (Some(analysis), 0) => analysis,
        (None, _) => return Err(invalid("it has no analysis. Add one card: .op, .dc, .ac or .tran")),
        (Some(last), others) => {
            let cards = analyses.iter().chain([&last]).filter_map(card_name).take(LISTED).collect::<Vec<_>>().join(", ");
            let reason =
                format!("it has {} analyses ({cards}), and a run has one. Keep one, and put each other one into a testbench of its own", others + 1);
            return Err(unsupported(reason));
        }
    };
    let head = card_name(&analysis).unwrap_or_default();
    let analysis = resolved(circuit, analysis).map_err(|refusal| match refusal {
        Refusal::Unsupported { reason, .. } => unsupported(format!("the values of {head}: {reason}")),
        Refusal::Invalid { reason, .. } => invalid(format!("the values of {head}: {reason}")),
        other => other,
    })?;
    match analysis {
        Directive::OperatingPoint => Ok(Analysis::OperatingPoint),
        Directive::DcSweep { outer: Some(_), .. } => {
            Err(unsupported(".dc sweeps two sources. A run has one sweep, so take the second one out and give its source a fixed value"))
        }
        Directive::DcSweep { inner: netlist::Sweep { source, start, stop, step }, outer: None } => {
            let known = |name: &str| circuit.devices.iter().any(|device| device.stimulus.is_some() && device.name.eq_ignore_ascii_case(name));
            if !known(&source) {
                let sources = circuit.devices.iter().filter(|device| device.stimulus.is_some()).map(|device| device.name.as_str());
                let sources = sources.collect::<Vec<_>>();
                let known = if sources.is_empty() { "it has none".to_owned() } else { format!("only {}", listing(sources.into_iter())) };
                return Err(invalid(format!(".dc sweeps {}, which is not a source of the main circuit, {known}", quoted(&source))));
            }
            Ok(Analysis::DcSweep { source, start, stop, step })
        }
        Directive::Ac { spacing: FrequencySpacing::Decade, points, start, stop } => {
            let points_per_decade = parse_spice_number(&points).ok().and_then(|points| points.parse().ok());
            let points_per_decade =
                points_per_decade.ok_or_else(|| invalid(format!(".ac has {} points per decade, which is not a whole number", quoted(&points))))?;
            let all = circuit.subcircuits.iter().flat_map(|own| &own.devices).chain(&circuit.devices);
            if !all.filter_map(|device| device.stimulus.as_ref()).any(|stimulus| stimulus.ac.is_some()) {
                return Err(invalid(".ac needs a source with an AC magnitude, such as VIN in 0 0.9 AC 1. Without one every signal is zero"));
            }
            Ok(Analysis::Ac { points_per_decade, start_hz: start, stop_hz: stop })
        }
        Directive::Ac { .. } => Err(unsupported(".ac is only run with points per decade: write .ac dec")),
        Directive::Transient { use_initial_conditions: true, .. } => Err(unsupported(
            ".tran has uic. A transient is only run from its operating point, so take uic out; .ic still sets the voltages it starts from",
        )),
        Directive::Transient { step, stop, start, max_step, .. } => {
            let from_zero = |start: &String| parse_spice_number(start).is_ok_and(|start| start.parse() == Ok(0.0));
            if start.as_ref().is_some_and(|start| !from_zero(start)) {
                return Err(unsupported(".tran starts its output after 0. Only a whole transient is run, so write 0 there or nothing"));
            }
            Ok(Analysis::Transient { step, stop, max_step })
        }
        Directive::Save(_) | Directive::InitialConditions(_) | Directive::NodeSet(_) | Directive::Temperature(_) | Directive::Options(_) => {
            Err(invalid("it has no analysis"))
        }
    }
}

/// The analysis with a number for each parameter and expression in it. Only then does this need the parameters of
/// the testbench, some of which ngspice may understand and this program not.
fn resolved(circuit: &Netlist, analysis: Directive) -> Result<Directive> {
    let values: Vec<&String> = match &analysis {
        Directive::DcSweep { inner, .. } => vec![&inner.start, &inner.stop, &inner.step],
        Directive::Ac { points, start, stop, .. } => vec![points, start, stop],
        Directive::Transient { step, stop, start, max_step, .. } => [step, stop].into_iter().chain(start).chain(max_step).collect(),
        _ => Vec::new(),
    };
    if values.into_iter().all(|value| parse_spice_number(value).is_ok()) {
        return Ok(analysis);
    }
    let cards =
        Netlist { title: "parameters".to_owned(), parameters: circuit.parameters.clone(), directives: vec![analysis.clone()], ..Netlist::default() };
    Ok(netlist::resolve_parameters(&cards)?.directives.pop().unwrap_or(analysis))
}
