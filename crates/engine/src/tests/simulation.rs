//! Joining a testbench with a drawn cell, without a simulator. Whole runs with a stand-in for ngspice are in
//! apps/cli/tests, because Cargo builds that program for the tests of one package only.

use siliconcraft_adapters::{Analysis, RunOptions, Tool, ToolVersion};
use siliconcraft_netlist::{Dialect, write};
use siliconcraft_waveform::{Quantity, derive};

use super::schematics::{inverter, project, reason_of};
use super::*;
use crate::{PreparedSimulation, SimulationJob, add_derived, parse_spice_number, read_derivations};

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

const TESTBENCH: &str = "\
Inverter transfer curve
VDD vdd 0 1.8
VA a 0 0
X1 a y vdd 0 INV
.dc VA 0 1.8 1m
.save v(y)
.end
";

/// A project with the inverter of the README, and a place for testbenches.
struct Lab {
    session: Session,
    scratch: Scratch,
    package: PathBuf,
}

impl Lab {
    fn new() -> std::result::Result<Self, Box<dyn std::error::Error>> {
        let scratch = Scratch::new()?;
        let (mut session, package) = project(&scratch)?;
        inverter(&mut session)?;
        Ok(Self { session, scratch, package })
    }

    fn job<'a>(&self, testbench: &'a Path, corner: Option<&'a str>) -> Result<SimulationJob<'a>> {
        Ok(SimulationJob { view: self.session.find_schematic("work", "INV")?, testbench, corner, parasitics: None })
    }

    fn file(&self, text: impl AsRef<[u8]>) -> PathBuf {
        let path = self.scratch.0.join("tb.cir");
        fs::write(&path, text).unwrap();
        path
    }

    fn prepare(&self, text: &str) -> Result<PreparedSimulation> {
        let path = self.file(text);
        self.session.prepare_simulation(&self.job(&path, Some("typical"))?)
    }

    fn refused(&self, text: &str) -> String {
        let reason = reason_of(self.prepare(text));
        assert!(reason.starts_with(&format!("the testbench {}: ", self.scratch.0.join("tb.cir").display())), "{reason}");
        reason
    }
}

#[test]
fn a_testbench_is_joined_with_the_drawn_cell() -> TestResult {
    let lab = Lab::new()?;
    let before = lab.session.database()?.clone();
    let prepared = lab.prepare(TESTBENCH)?;
    let expected = "\
Inverter transfer curve
.subckt INV A Y VDD VSS
MN Y A VSS VSS nmos_core_model w=1u l=130n
MP Y A VDD VDD pmos_core_model w=2u l=130n
.ends INV
VDD vdd 0 DC 1.8
VA a 0 DC 0
X1 a y vdd 0 INV
.save v(y)
.end
";
    // Without the analysis, which goes to the adapter by itself.
    assert_eq!(write(prepared.circuit(), Dialect::Ngspice)?, expected);
    let sweep = Analysis::DcSweep { source: "VA".into(), start: "0".into(), stop: "1.8".into(), step: "1m".into() };
    assert_eq!(prepared.analysis(), &sweep);
    assert_eq!((prepared.corner().name.as_str(), prepared.corner().section.as_str()), ("typical", "tt"));
    assert_eq!(lab.session.database()?, &before, "a simulation does not change the design");
    Ok(())
}

#[test]
fn a_corner_is_chosen_by_name_unless_there_is_one() -> TestResult {
    let mut lab = Lab::new()?;
    let path = lab.file(TESTBENCH);
    let prepare = |session: &Session, corner| {
        let job = SimulationJob { view: session.find_schematic("work", "INV")?, testbench: &path, corner, parasitics: None };
        session.prepare_simulation(&job).map(|prepared| prepared.corner().section.clone())
    };
    assert_eq!(prepare(&lab.session, Some("Slow"))?, "ss");
    assert!(reason_of(prepare(&lab.session, None)).contains("has the corners \"typical\", \"slow\"; choose one"));
    assert!(reason_of(prepare(&lab.session, Some("ff"))).contains("has no corner \"ff\", only \"typical\", \"slow\""));

    let corners = &mut lab.session.technology.as_mut().ok_or("no technology")?.corners;
    corners.pop();
    assert_eq!(prepare(&lab.session, None)?, "tt");
    assert!(reason_of(prepare(&lab.session, Some("slow"))).contains("has no corner \"slow\", only \"typical\""));
    lab.session.technology.as_mut().ok_or("no technology")?.corners.clear();
    assert!(reason_of(prepare(&lab.session, None)).contains("declares no process corner"));
    Ok(())
}

#[test]
fn the_models_come_from_the_locked_package_only() -> TestResult {
    let mut lab = Lab::new()?;
    lab.prepare(TESTBENCH)?;
    // A file that has nothing to do with the models still makes it another package.
    let notes = lab.package.join("notes.txt");
    fs::write(&notes, "new")?;
    assert!(matches!(lab.prepare(TESTBENCH), Err(Refusal::Conflict { reason, .. }) if reason.contains("no longer holds the package example 1.0.0")));
    fs::remove_file(&notes)?;
    let prepared = lab.prepare(TESTBENCH)?;

    // After the check, the run itself notices.
    let library = lab.package.join("models/core.lib");
    fs::write(&library, fs::read_to_string(&library)?.replace("vto=0.5", "vto=0.4"))?;
    let program = std::env::current_exe()?;
    let (_, record) = siliconcraft_adapters::read_input(&program, u64::MAX)?;
    let tool = ToolVersion { tool: Tool::Ngspice, version: "42".into(), executable: record.path, sha256: record.sha256 };
    let workdir = lab.scratch.0.join("run");
    let refused = prepared.run(&tool, &workdir, &RunOptions::default());
    assert!(matches!(&refused, Err(Refusal::Conflict { reason, .. }) if reason.contains("core.lib has changed since it was checked")), "{refused:?}");
    assert!(!workdir.exists(), "nothing ran");

    lab.session.save()?;
    let closed = Session::open(&lab.session.dir)?;
    let path = lab.file(TESTBENCH);
    let job = SimulationJob { view: closed.find_schematic("work", "INV")?, testbench: &path, corner: None, parasitics: None };
    assert!(reason_of(closed.prepare_simulation(&job)).contains("open the project with its installed PDK"));
    Ok(())
}

#[test]
fn a_testbench_that_would_not_simulate_the_drawn_circuit_is_refused() -> TestResult {
    let lab = Lab::new()?;
    let changed = |from: &str, to: &str| {
        assert!(TESTBENCH.contains(from), "{from}");
        TESTBENCH.replace(from, to)
    };
    let instance = "X1 a y vdd 0 INV\n";
    let cases = [
        // The cell is not there, or only where the main circuit does not lead.
        (changed(instance, ""), "does not place the drawn cell \"INV\". Add a line such as X1 <A> <Y> <VDD> <VSS> INV"),
        (changed(instance, ".subckt load a\nX1 a a a a INV\n.ends\n"), "does not place the drawn cell \"INV\""),
        // Two readings of a name.
        (changed(instance, "X1 a y vdd 0 INV\n.subckt Inv a b c d\nR1 a b 1\n.ends\n"), "defines the subcircuit \"Inv\", which is a drawn cell"),
        (changed(instance, "X1 a y vdd 0 INV\n.model NMOS_core_model nmos\n"), "defines the model \"NMOS_core_model\", which the drawn devices take"),
        (changed(instance, "X1 a y vdd 0 INV\n.model nmos_core_model.3 nmos\n"), "defines the model \"nmos_core_model.3\""),
        (
            changed(instance, "X1 a y vdd 0 INV\n.param PMOS_core_model=1\n"),
            "the parameter \"PMOS_core_model\", which is also the model of a drawn device",
        ),
        // ngspice 42 would look for a subcircuit with the value of the parameter for its name.
        (changed(instance, "X1 a y vdd 0 INV\n.param inv=1\n"), "the parameter \"inv\", which is also the name of a drawn cell"),
        (changed(instance, "X1 a y vdd 0 INV\n.global VDD\n"), ".global makes \"VDD\" one net in every subcircuit, but the drawn cell \"INV\""),
        // Another circuit than the drawn one.
        (changed(" INV", " INV m=2"), "\"X1\" has m= for a circuit with a drawn cell in it"),
        (changed(" INV", " INV M=1"), "\"X1\" has M= for a circuit"),
        (changed(" INV", " INV w=2u"), "\"X1\" sets \"w\", but a drawn cell has no parameters"),
        (
            changed("a y vdd 0 INV", "a y vdd INV"),
            "\"X1\" has 3 net(s) for the drawn cell \"INV\", which has 4 port(s), in this order: \"A\", \"Y\", \"VDD\", \"VSS\"",
        ),
        (
            changed(
                instance,
                "X1 a y vdd 0 two m=2\n.subckt two a y d s\nXa a b d s one\nXb b y d s one\n.ends\n.subckt one a y d s\nX1 a y d s INV\n.ends\n",
            ),
            "\"X1\" has m= for a circuit with a drawn cell in it",
        ),
        (
            changed(instance, "X1 a y vdd 0 two\n.subckt two a y d s\nXa a b d s INV\nXb b y d INV\n.ends\n"),
            "\"Xb\" in the subcircuit \"two\" has 3 net(s)",
        ),
        // A circuit around the cell shows its parameters to everything in it.
        (
            changed(instance, "X1 a y vdd 0 two\n.subckt two a y d s Inv=1\nXa a y d s INV\n.ends\n"),
            "the subcircuit \"two\" has the parameter \"Inv\", which is also the name of a drawn cell or of a device of the PDK in one",
        ),
        (
            changed(
                instance,
                "X1 a y vdd 0 two\n.subckt two a y d s\n.param inv=1\nXa a y d s one\n.ends\n.subckt one a y d s\nX1 a y d s INV\n.ends\n",
            ),
            "the subcircuit \"two\" has the parameter \"inv\"",
        ),
        (changed(".save", ".options scale=1u\n.save"), "the option scale would change the size of the drawn devices"),
        (changed(".save", ".options reltol=1e-4 DEFL=1u\n.save"), "the option DEFL would change the size"),
        // The first line is lost.
        (changed("Inverter transfer curve\n", ""), "the first line, \"VDD vdd 0 1.8\", looks like an element"),
        (changed("Inverter transfer curve\n", "Vb b 0 DC {vb}\n"), "the first line, \"Vb b 0 DC {vb}\", looks like an element"),
        (changed("Inverter transfer curve\nVDD vdd 0 1.8\n", "xother a y2 vdd 0 inv\nVDD vdd 0 1.8\n"), "looks like an element"),
        (changed("Inverter transfer curve\n", ".temp 85\n"), "would lose \".temp 85\"; put a title line before it"),
        (changed("Inverter transfer curve\n", "Rload y 0 RL\n.param rl=1k\n"), "the first line, \"Rload y 0 RL\", looks like an element"),
        (changed("Inverter transfer curve\nVDD vdd 0 1.8\n", "Vdd vdd 0 Vsup\n.param vsup=1.8\n"), "looks like an element"),
        (changed("Inverter transfer curve\n", "R1 y 0 rl\n"), "the first line, \"R1 y 0 rl\", looks like an element"),
        (changed("Inverter transfer curve\n", "Mload y a 0 0 NMOS_core_model\n"), "looks like an element"),
        (changed("Inverter transfer curve\n", "Dclamp y vdd dd\n.model dd d\n"), "looks like an element"),
        (changed("Inverter transfer curve\n", "X9 a y vdd 0 INVX\n"), "looks like an element"),
        // A controlled source is refused in any other line.
        (changed("Inverter transfer curve\n", "E1 y2 0 y 0 10\n"), "the first line, \"E1 y2 0 y 0 10\", looks like an element"),
        // The analysis.
        (changed(".dc VA 0 1.8 1m\n", ""), "it has no analysis. Add one card"),
        (changed(".save", ".tran 1n 10n\n.op\n.save"), "it has 3 analyses (.dc, .tran, .op), and a run has one"),
        (changed("1m\n", "1m VDD 1 2 0.1\n"), ".dc sweeps two sources"),
        (changed(".dc VA", ".dc VB"), ".dc sweeps \"VB\", which is not a source of the main circuit, only \"VDD\", \"VA\""),
        (changed(".dc VA 0 1.8", ".dc temp 0 85"), ".dc sweeps \"temp\", which is not a source"),
        (changed(".dc VA 0 1.8 1m", ".dc VA 0 {vmax} 1m"), "the values of .dc: "),
        (changed(".dc VA 0 1.8 1m", ".ac lin 10 1 1meg"), "write .ac dec"),
        (changed(".dc VA 0 1.8 1m", ".ac dec 10 1 1meg"), "needs a source with an AC magnitude"),
        (
            changed("VA a 0 0", "VA a 0 0 AC 1").replace(".dc VA 0 1.8 1m", ".ac dec 2.5 1 1meg"),
            "\"2.5\" points per decade, which is not a whole number",
        ),
        (changed(".dc VA 0 1.8 1m", ".tran 1n 10n uic"), ".tran has uic"),
        (changed(".dc VA 0 1.8 1m", ".tran 1n 10n 5n"), ".tran starts its output after 0"),
        // Files, habits and commands.
        (changed(instance, "X1 a y vdd 0 INV\n .INCLUDE inverter.cir\n"), "line 5 has the card \".include\": it reads another file"),
        (changed(instance, "X1 a y vdd 0 INV\n.lib core.lib tt\n"), "line 5 has the card \".lib\": it reads another file"),
        (changed(".save", ".meas dc vm when v(y)=0.9\n.save"), "line 6 has the card \".meas\": take it out, and measure"),
        (changed(".save", ".control\nshell calc\n.endc\n.save"), "line 6: a .control block, whose commands can run any program"),
        (changed(".save", "*#shell calc\n.save"), "line 6: \"*#shell calc\" is a simulator command"),
        (changed(".save", ".step param x 1 2 1\n.save"), "line 6: the control card \".step\""),
    ];
    for option in ["scale", "defl", "defw", "defad", "defas", "defnrd", "defnrs"] {
        let reason = lab.refused(&changed(".save", &format!(".options {option}=1\n.save")));
        assert!(reason.contains(&format!("the option {option} would change the size")), "{reason}");
    }
    for (text, expected) in cases {
        let reason = lab.refused(&text);
        assert!(reason.contains(expected), "{text}\n{reason}\nand not: {expected}");
    }
    let path = lab.file(b"title\n* \xff\n");
    assert!(reason_of(lab.session.prepare_simulation(&lab.job(&path, Some("slow"))?)).contains("line 2 is not valid UTF-8"));
    let missing = lab.scratch.0.join("none.cir");
    assert!(
        matches!(lab.session.prepare_simulation(&lab.job(&missing, Some("slow"))?), Err(Refusal::Io { reason, .. }) if reason.contains("none.cir"))
    );
    let long = lab.file(vec![b'*'; (4 << 20) + 1]);
    let reason = reason_of(lab.session.prepare_simulation(&lab.job(&long, Some("slow"))?));
    assert!(reason.contains("more than the 4194304 bytes"), "{reason}");
    Ok(())
}

/// What needs no ngspice is checked before there has to be one. The adapter checks these.
#[test]
fn a_prepared_simulation_has_passed_every_check_of_its_text_and_models() -> TestResult {
    let lab = Lab::new()?;
    for (from, to, expected) in [
        ("0 1.8 1m", "1.8 0 -1m", "the analysis \".dc VA 1.8 0 -1m\": it needs a start below its stop"),
        (".dc VA 0 1.8 1m", ".tran 2n 1n", "the analysis \".tran 2n 1n\": it needs a positive step"),
        (".save", ".options list\n.save", "the option \"list\" is not one"),
        (".save", ".model gate_resistor_model r\n.save", "both define the model \"gate_resistor_model\""),
    ] {
        assert!(TESTBENCH.contains(from), "{from}");
        let reason = reason_of(lab.prepare(&TESTBENCH.replace(from, to)));
        assert!(reason.contains(expected), "{reason}\nand not: {expected}");
    }
    Ok(())
}

#[test]
fn what_a_testbench_may_hold_besides_the_cell() -> TestResult {
    let lab = Lab::new()?;
    for (from, to) in [
        // Most titles read as the start of an element.
        ("Inverter transfer curve", "Voltage divider test circuit"),
        ("Inverter transfer curve", "Ring oscillator 5 stages"),
        ("Inverter transfer curve", "* V1 a 0 1.8"),
        ("Inverter transfer curve", ""),
        ("Inverter transfer curve", "V2 amplifier"),
        ("Inverter transfer curve", "Example circuit version 2"),
        // An inverter in a circuit of the testbench, an instance number of its own, and what the cell does not know about.
        ("X1 a y vdd 0 INV", "X1 a y vdd 0 two m=1\nX2 a y2 vdd 0 inv\n.subckt two a y d s\nR1 a y 1k\n.ends"),
        ("X1 a y vdd 0 INV", "X1 a y vdd 0 two\n.subckt two a y d s\nXa a b d s INV\nXb b y d s inv\n.ends"),
        (".save v(y)", ".save v(y) i(VDD)\n.ic v(y)=0\n.nodeset v(a)=0\n.temp 85\n.options reltol=1e-4 savecurrents\n.param cl=1f\nC1 y 0 {cl}"),
        (".save v(y)", ".model dclamp d\nD1 y vdd dclamp\n.global vref"),
        // The cell is not in this one.
        (".save v(y)", ".subckt load a inv=1k\nR1 a 0 {inv}\n.ends\nX2 y load"),
        ("X1 a y vdd 0 INV", "X1 a y vdd 0 INV\nM1 y a 0 0 nmos_core_model w=1u l=1u"),
    ] {
        let text = TESTBENCH.replace(from, to);
        assert_ne!(text, TESTBENCH);
        assert!(lab.prepare(&text).is_ok(), "{text}: {:?}", lab.prepare(&text));
    }
    Ok(())
}

#[test]
fn the_values_of_an_analysis_can_be_parameters() -> TestResult {
    let lab = Lab::new()?;
    let analysis = |card: &str, parameters: &str| {
        let text = TESTBENCH.replace(".dc VA 0 1.8 1m", &format!("{card}\n{parameters}")).replace("VA a 0 0", "VA a 0 0.9 AC 1");
        lab.prepare(&text).map(|prepared| prepared.analysis().clone())
    };
    assert_eq!(analysis(".op", "")?, Analysis::OperatingPoint);
    let dc = Analysis::DcSweep { source: "va".into(), start: "0".into(), stop: "3.6".into(), step: "0.001".into() };
    assert_eq!(analysis(".dc va 0 {2*vmax} {step}", ".param vmax=1.8 step=1m")?, dc);
    // Only the values of the analysis have to be understood here.
    let unused = analysis(".tran 1n 10n 0 0.5n", ".param odd='sqrt(2)'")?;
    assert_eq!(unused, Analysis::Transient { step: "1n".into(), stop: "10n".into(), max_step: Some("0.5n".into()) });
    let ac = Analysis::Ac { points_per_decade: 20, start_hz: "1".into(), stop_hz: "1meg".into() };
    assert_eq!(analysis(".ac dec 20 1 1meg", "")?, ac);
    let whole = analysis(".tran {tstop/100} {tstop}", ".param tstop=1u")?;
    assert_eq!(whole, Analysis::Transient { step: "0.00000001".into(), stop: "0.000001".into(), max_step: None });
    Ok(())
}

/// Long names, long lists and a deep chain of subcircuits, from somebody else's testbench.
#[test]
fn a_large_testbench_is_checked_without_deep_recursion_or_long_refusals() -> TestResult {
    let lab = Lab::new()?;
    let mut text = String::from("deep\nVDD vdd 0 1.8\nXtop vdd c0\n.op\n");
    for level in 0..20_000 {
        text.push_str(&format!(".subckt c{level} a\nX1 a c{}\n.ends\n", level + 1));
    }
    text.push_str(".subckt c20000 a\nX1 a a a a INV\n.ends\n");
    assert!(lab.prepare(&text).is_ok());
    let looped = text.replace("X1 a a a a INV", "X1 a c0");
    assert!(lab.refused(&looped).contains("does not place the drawn cell"));
    let marked = text.replace("Xtop vdd c0", "Xtop vdd c0 m=2");
    assert!(lab.refused(&marked).contains("\"Xtop\" has m="));

    let name = "v".repeat(2000);
    let reason = lab.refused(&format!("title\n{name} vdd 0 1.8\nX1 a y vdd 0 INV\n.dc VX 0 1 0.1\n"));
    assert!(reason.contains("...") && reason.len() < 1000, "{}", reason.len());
    let sources: String = (0..1000).map(|index| format!("V{index} n{index} 0 1\n")).collect();
    let reason = lab.refused(&format!("title\n{sources}X1 a y vdd 0 INV\n.dc VX 0 1 0.1\n"));
    assert!(reason.contains("\"V19\" and 980 more") && reason.len() < 1000, "{reason}");
    let analyses = ".op\n".repeat(1000);
    let reason = lab.refused(&format!("title\nX1 a y vdd 0 INV\n{analyses}"));
    assert!(reason.contains("1000 analyses") && reason.len() < 1000, "{reason}");
    Ok(())
}

/// An expression and a testbench never disagree on what a number means.
#[test]
fn a_number_in_an_expression_is_the_number_of_spice() {
    let one = WaveformSet::default();
    let mut read = 0;
    for digits in ["1", "0.9", "4.70", ".5", "3.", "0", "123456789.123456789"] {
        for suffix in
            ["", "e3", "e-9", "E+2", "t", "g", "G", "meg", "MEG", "k", "K", "m", "u", "U", "n", "p", "f", "M", "F", "mil", "a", "V", "Hz", "pF", "x"]
        {
            let text = format!("{digits}{suffix}");
            // What is refused here can be read there, because units and capitals are left to those who know SPICE.
            let Ok(signal) = derive(&one, &text) else { continue };
            read += 1;
            let expected: f64 = parse_spice_number(&text).unwrap().parse().unwrap();
            assert_eq!(signal.values, Values::Real(vec![expected]), "{text}");
        }
    }
    assert_eq!(read, 7 * 17, "digits and suffixes that both read");
}

#[test]
fn derivations_have_the_names_of_ngspice() -> TestResult {
    let signal = |name: &str| Signal { name: name.into(), quantity: Quantity::Voltage, attributes: Vec::new(), values: Values::Real(vec![2.0, 4.0]) };
    let sweep = Sweep { name: "time".into(), quantity: Quantity::Time, attributes: Vec::new(), values: vec![0.0, 1.0] };
    let mut set = WaveformSet { sweep: Some(sweep), signals: vec![signal("v(out)"), signal("v(net-1)")], ..WaveformSet::default() };
    let derivations = read_derivations(["Sum = V(OUT) + 'V(Net-1)'", "Half = SUM / 2"])?;
    assert!(add_derived(&mut set, &derivations).iter().all(Result::is_ok));
    assert_eq!((set.signals[3].name.as_str(), &set.signals[3].values), ("half", &Values::Real(vec![2.0, 4.0])));

    let refused = |texts: &[&str]| reason_of(read_derivations(texts.iter().copied()));
    assert!(refused(&["a = 1", "b = v(x)+"]).starts_with("\"b = v(x)+\": at the end of the expression"));
    assert!(refused(&["a = 1", "A = 2"]).contains("two derived signals have the name \"a\""));
    assert!(refused(&["a = v(0)*2"]).contains("\"v(0)\", which is the ground"));
    assert!(refused(&["a = 'V(gnd)'"]).contains("the ground"));
    assert!(read_derivations(["a = i(0)", "b = 'v(gnd!)'"]).is_ok());
    let long = refused(&[&format!("a = {}", "1+".repeat(5000))]);
    assert!(long.contains("at most 4096 are read") && long.len() < 300, "{long}");
    Ok(())
}

/// A mistake that no result can mend is found before a simulation that may take hours.
#[test]
fn derivations_are_checked_against_the_analysis() -> TestResult {
    let lab = Lab::new()?;
    let check = |analysis: &str, texts: &[&str]| {
        let bench = TESTBENCH.replace(".dc VA 0 1.8 1m", analysis).replace("VA a 0 0", "VA a 0 0 AC 1");
        lab.prepare(&bench)?.check_derivations(&read_derivations(texts.iter().copied())?)
    };
    let refused = |analysis: &str, text: &str, expected: &str| {
        let reason = reason_of(check(analysis, &["first = v(y)", text]));
        assert!(reason.contains(" cannot come from this analysis: ") && reason.contains(expected), "{analysis}, {text}: {reason}");
    };
    let (op, dc, ac, tran) = (".op", ".dc VA 0 1.8 1m", ".ac dec 10 1 1meg", ".tran 1n 1u");
    for analysis in [op, dc, tran] {
        refused(analysis, "ph = phase_deg(first)", "at character 1 of the expression, \"phase_deg(first)\": phase_deg needs complex values");
        check(analysis, &["power = v(y)*i(vdd)", "level = db10(power/1m)", "r = v(y)/i(vdd)", "first = v(y)^2"])?;
    }
    for analysis in [op, dc, ac, tran] {
        refused(analysis, "sum = v(a)-i(vdd)", "this puts V and A together");
        refused(analysis, "y = v(y)*2", "the result has \"v(y)\", so the name \"y\" could mean that");
        // The unit of these is not known before the run, and a signal may not be there.
        check(analysis, &["sum = v(a)+@m1[vth]", "gain = i(vdd)+'v(@m1[gm])'", "x = v(none)+none", "z = 1/(v(a)-v(a))"])?;
    }
    refused(op, "slope = deriv(v(y))", "deriv needs a sweep, and this result has none");
    refused(ac, "power = v(y)*i(vdd)", "the product of a complex voltage and a complex current is not their power");
    refused(ac, "low = min(v(y), 1)", "min needs real values, and these are complex");
    refused(ac, "twice = 2*phase_deg(first)", "phase_deg jumps by 360 where it passes 180");
    refused(tran, "sum = time+v(y)", "this puts s and V together");
    check(ac, &["ph = phase_deg(v(y)/v(a))", "delay = 0-deriv(unwrapped_phase_deg(v(y)))/360", "level = db20(v(y))+db20(frequency)"])?;
    // The voltage that is swept has a name of ngspice, and its slope against the sweep can have any unit.
    check(dc, &["off = v(y)-'v(v-sweep)'", "slope = deriv(v(y))+1", "gm = deriv(i(vdd))+@m1[gm]"])?;
    check(tran, &["edge = deriv(v(y))*time+v(a)", "charge = integ(i(vdd))"])?;
    Ok(())
}

#[test]
fn waveforms_go_to_a_new_file_only() -> TestResult {
    let lab = Lab::new()?;
    let signal = Signal { name: "v(y)".into(), quantity: Quantity::Voltage, attributes: Vec::new(), values: Values::Real(vec![1.8, 0.1 + 0.2]) };
    let sweep = Sweep { name: "time".into(), quantity: Quantity::Time, attributes: Vec::new(), values: vec![0.0, 1e-9] };
    let waveforms = WaveformSet { sweep: Some(sweep), signals: vec![signal], ..WaveformSet::default() };
    let path = lab.scratch.0.join("out.csv");
    assert_eq!(lab.session.export_waveforms_file(&waveforms, &path)?, 43);
    assert_eq!(fs::read_to_string(&path)?, "time,v(y)\n0.0,1.8\n1e-9,0.30000000000000004\n");
    assert!(reason_of(lab.session.export_waveforms_file(&waveforms, &path)).contains("already exists"));
    let nothing = WaveformSet::default();
    assert!(lab.session.export_waveforms_file(&nothing, &lab.scratch.0.join("none.csv")).is_err());
    assert!(!lab.scratch.0.join("none.csv").exists());
    Ok(())
}
