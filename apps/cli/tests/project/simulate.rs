//! The `simulate` command with a stand-in for ngspice (crates/adapters/tests/support/fake_tool.rs), and with the
//! real one if it is asked for.

use siliconcraft_adapters::{RunOptions, Tool, detect, read_input};
use siliconcraft_engine::{Origin, Session, SimulationJob};

use super::readme::{follow, shown_values};
use super::schematic::{PDK, act, draw_inverter, project};
use super::*;

pub(super) const TESTBENCH: &str =
    "a testbench\nVDD vdd 0 1.8\nVIN in 0 0\nX1 in out vdd 0 INV\n.dc VIN 0 1.8 0.1m\n.save v(in) v(out) i(VDD)\n.end\n";
const BANNER: &str = "say ******\nsay ** ngspice-42 : Circuit level simulation program\nsay ******\n";
/// The input, the output and the current out of the supply: a drawn inverter in outline.
const CURVE: [[f64; 3]; 6] =
    [[0.0, 1.8, -1e-12], [0.5, 1.8, -2e-12], [0.8777, 1.5, -5.4e-5], [0.8778, 0.3, -5.5e-5], [1.3, 0.1, -3e-12], [1.8, 1e-9, -1e-12]];

/// The words of a command line. Those in double quotes stay together.
pub(super) fn words(line: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut inside = false;
    for c in line.chars() {
        match c {
            '"' => inside = !inside,
            ' ' if !inside => words.push(String::new()),
            _ => words.last_mut().unwrap().push(c),
        }
    }
    words.retain(|word| !word.is_empty());
    words
}

/// An ngspice raw file with this title line.
fn raw(plot: &str, names: &[(&str, &str)], points: &[Vec<f64>]) -> String {
    let mut text = format!(
        "Title: a title\nDate: Tue Dec 22 10:00:00  2026\nPlotname: {plot}\nFlags: real\nNo. Variables: {}\nNo. Points: {}\nVariables:\n",
        names.len(),
        points.len()
    );
    for (index, (name, kind)) in names.iter().enumerate() {
        text.push_str(&format!("\t{index}\t{name}\t{kind}\n"));
    }
    text.push_str("Values:\n");
    for (index, point) in points.iter().enumerate() {
        text.push_str(&format!(" {index}"));
        point.iter().for_each(|value| text.push_str(&format!("\t{value:e}\n")));
        text.push('\n');
    }
    text
}

fn curve() -> String {
    let names = [("v(v-sweep)", "voltage"), ("v(in)", "voltage"), ("v(out)", "voltage"), ("i(vdd)", "current")];
    raw("DC transfer characteristic", &names, &CURVE.map(|[input, output, supply]| vec![input, input, output, supply]))
}

/// What ngspice could answer for `amp_step.cir` of the README.
pub(super) fn step() -> String {
    let names = [("time", "time"), ("v(in)", "voltage"), ("v(out)", "voltage"), ("i(vdd)", "current")];
    let points = [[0.0, 0.0, 1.8, 0.0], [1e-12, 0.0, 1.8, 0.0], [1.001e-12, 1.8, 1.8, 0.0], [2.4e-12, 1.8, 0.9, 0.0], [5e-12, 1.8, 0.0, 0.0]];
    raw("Transient Analysis", &names, &points.map(Vec::from))
}

/// A project with an inverter, a testbench, and a stand-in for ngspice that does what a script says.
pub(super) struct Lab(pub(super) Sandbox);

impl Lab {
    fn new(script: &str) -> Self {
        let sandbox = project();
        draw_inverter(&sandbox);
        let lab = Self(sandbox);
        lab.write("tb.cir", TESTBENCH);
        lab.install(script);
        lab
    }

    pub(super) fn install(&self, script: &str) {
        let tool = self.path("tool 回路");
        fs::create_dir(&tool).unwrap();
        fs::create_dir(self.path("temporary")).unwrap();
        // A link, not a copy: Linux does not start a file that some process still has open for writing.
        fs::hard_link(env!("CARGO_BIN_EXE_siliconcraft-fake-ngspice"), self.ngspice()).unwrap();
        self.write("tool 回路/ngspice.version", BANNER);
        self.write("tool 回路/ngspice.run", script);
        self.write("tool 回路/result.raw", &curve());
    }

    pub(super) fn path(&self, name: &str) -> PathBuf {
        self.0.0.join(name)
    }

    pub(super) fn write(&self, name: &str, text: &str) {
        fs::write(self.path(name), text).unwrap();
    }

    pub(super) fn read(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).unwrap()
    }

    pub(super) fn ngspice(&self) -> PathBuf {
        self.path("tool 回路/ngspice").with_extension(std::env::consts::EXE_EXTENSION)
    }

    /// The program with nothing of this computer that could lead to another ngspice, and a temporary folder that
    /// only this test uses.
    pub(super) fn cli(&self) -> Command {
        let mut command = self.0.cli();
        let temporary = self.path("temporary");
        command.env("TMP", &temporary).env("TEMP", &temporary).env("TMPDIR", &temporary);
        command.env("PATH", "").env_remove("SILICONCRAFT_NGSPICE");
        command
    }

    /// Run a whole command line and expect this exit code.
    pub(super) fn run(&self, command: &mut Command, line: &str, code: i32) -> String {
        let output = command.args(words(line)).output().unwrap();
        let (report, refusal) = (String::from_utf8(output.stdout).unwrap(), String::from_utf8(output.stderr).unwrap());
        assert_eq!(output.status.code(), Some(code), "{line}\n{report}{refusal}");
        assert_eq!((report.is_empty(), refusal.is_empty()), (code == 1, code != 1), "{line}");
        report + &refusal
    }

    /// Simulate the inverter with the stand-in.
    pub(super) fn simulate(&self, more: &str, code: i32) -> String {
        let line = format!("simulate chip INV --library work --pdk {PDK} --testbench tb.cir --corner typical --ngspice {{}} {more}");
        let line = line.replace("{}", &format!("\"{}\"", self.ngspice().display()));
        self.run(&mut self.cli(), line.trim_end(), code)
    }

    pub(super) fn json(&self, more: &str, code: i32) -> Value {
        serde_json::from_str(&self.simulate(&format!("{more} --json"), code)).unwrap()
    }

    /// What is left in the temporary folder.
    fn left(&self) -> Vec<PathBuf> {
        fs::read_dir(self.path("temporary")).unwrap().map(|entry| entry.unwrap().path()).collect()
    }
}

/// Every file under a folder with what is in it.
fn contents(folder: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut files = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() { files.extend(contents(&path)) } else { files.push((path.clone(), fs::read(&path).unwrap())) }
    }
    files.sort();
    files
}

#[test]
fn a_simulation_reports_its_result_and_what_it_came_from() {
    let lab = Lab::new("copy result.raw\nsay Warning: a model was \u{1b}[31mchanged\nsay Note: done");
    let before = contents(&lab.path("chip"));
    let measured = "--measure \"max v(out)\" --measure \"value I(VDD) at 0.8778\" --measure \"cross v(out) falling 0.9\"";
    let report = lab.simulate(&format!("{measured} --waveforms out.csv"), 0);
    for expected in [
        "Simulated cell \"INV\" of library \"work\" at revision ",
        "with ngspice 42\nTestbench tb.cir: \"a testbench\"\nCorner \"typical\": section \"tt\" of \"models/core.lib\"\nAnalysis .dc VIN 0 1.8 0.1m\n",
        "6 point(s) of \"v(v-sweep)\" from 0.0 V to 1.8 V\n3 signal(s): \"v(in)\", \"v(out)\", \"i(vdd)\"\n",
        "Measured\n  max v(out) = 1.8 V\n  value I(VDD) at 0.8778 = -5.5e-5 A\n  cross v(out) falling 0.9 = 0.87775",
        "Warnings of ngspice\n  \"Warning: a model was ",
        "ERC passed the checked rules in 1 schematic(s)",
        "\nWrote the waveforms to out.csv\nTechnology example 1.0.0 (SHA-256 ",
        "\nTool ngspice 42, ",
        "\nTestbench SHA-256 ",
        "\nCircuit file SHA-256 ",
        "\nModel library SHA-256 ",
    ] {
        assert!(report.contains(expected), "{report}\nlacks: {expected}");
    }
    assert!(!report.contains('\u{1b}') && !report.contains("tried with"), "{report}");
    let lines: Vec<_> = CURVE.iter().map(|[input, output, supply]| format!("{input:?},{input:?},{output:?},{supply:?}\n")).collect();
    assert_eq!(lab.read("out.csv"), format!("v(v-sweep),v(in),v(out),i(vdd)\n{}", lines.concat()));
    assert_eq!(contents(&lab.path("chip")), before, "the project does not change");
    assert_eq!(lab.left(), Vec::<PathBuf>::new(), "the files of the run are gone");

    let report = lab.json(&format!("{measured} --run-folder run"), 0);
    assert_eq!(report["measurements"][0], json!({ "measure": "max v(out)", "value": 1.8, "unit": "V" }));
    assert_eq!(report["signals"][2], json!({ "name": "i(vdd)", "unit": "A" }));
    assert_eq!(report["sweep"], json!({ "name": "v(v-sweep)", "unit": "V", "points": 6, "first": 0.0, "last": 1.8 }));
    assert_eq!(report["corner"], json!({ "name": "typical", "model_library": "models/core.lib", "section": "tt" }));
    assert_eq!((&report["analysis"], &report["erc"]["status"]), (&json!(".dc VIN 0 1.8 0.1m"), &json!("passed_checked_rules")));
    assert_eq!((&report["tool"]["name"], &report["tool"]["version"]), (&json!("ngspice"), &json!("42")));
    assert_eq!((&report["technology"]["name"], &report["waveforms"], &report["left_out"]), (&json!("example"), &Value::Null, &json!({})));
    // What ngspice read is still there: the drawn cell in the testbench, with the models of the corner.
    let circuit = "\
.lib models-1.spice tt
.subckt INV A Y VDD VSS
MN Y A VSS VSS nmos_core_model w=1u l=130n
MP Y A VDD VDD pmos_core_model w=2u l=130n
.ends INV
VDD vdd 0 DC 1.8
VIN in 0 DC 0
X1 in out vdd 0 INV
.save v(in) v(out) i(VDD)
";
    assert!(lab.read("run/circuit.cir").contains(circuit), "{}", lab.read("run/circuit.cir"));
    assert_eq!(lab.read("run/models-1.spice"), lab.read(&format!("{PDK}/models/core.lib")));
    let record = |path: &str| {
        let (_, record) = read_input(&lab.path(path), u64::MAX).unwrap();
        json!({ "path": record.path, "sha256": record.sha256 })
    };
    let library = format!("{PDK}/models/core.lib");
    let inputs = report["inputs"].as_array().unwrap();
    assert_eq!(inputs[..2], [record("run/circuit.cir"), record("run/models-1.spice")]);
    assert_eq!((inputs.len(), &inputs[2]["sha256"]), (3, &record(&library)["sha256"]));
    assert_eq!(report["outputs"], json!([record("run/result.raw")]));
    assert_eq!(report["testbench"]["sha256"], record("tb.cir")["sha256"]);
    let text = lab.simulate("--run-folder again", 0);
    for (name, path) in [("Testbench", "tb.cir"), ("Circuit file", "again/circuit.cir"), ("Model library", &library)] {
        assert!(text.contains(&format!("\n{name} SHA-256 {}", record(path)["sha256"].as_str().unwrap())), "{name}: {text}");
    }
    assert!(text.contains(&format!("\nThe files of the run are in {}\n", lab.path("again").display())), "{text}");
}

/// A design with a cell in a cell, and with a device that is a subcircuit of the PDK.
#[test]
fn a_cell_with_cells_in_it_is_simulated_as_a_whole() {
    let lab = Lab::new("copy result.raw");
    let pdk = format!("--library work --pdk {PDK}");
    act(&lab.0, "create", "BUF", &pdk, 0);
    act(&lab.0, "device", "BUF", &format!("X3 pmos_low_vt --at 2000,0 --set w=1u --set l=1u {pdk}"), 0);
    for (name, x) in [("X1", 0), ("X2", 1000)] {
        act(&lab.0, "place", "BUF", &format!("{name} INV --at {x},0 --library work"), 0);
    }
    for wire in ["X1.Y X2.A", "X1.VDD X2.VDD", "X1.VSS X2.VSS"] {
        act(&lab.0, "wire", "BUF", &format!("{wire} --library work"), 0);
    }
    for port in ["IN input X1.A", "OUT output X2.Y", "VCC supply X1.VDD", "GROUND ground X1.VSS"] {
        act(&lab.0, "port", "BUF", &format!("{port} --library work"), 0);
    }
    let simulate = |testbench: &str, code: i32| {
        lab.write("tb.cir", testbench);
        let line = format!("simulate chip BUF {pdk} --testbench tb.cir --corner typical --ngspice \"{}\" --run-folder run", lab.ngspice().display());
        lab.run(&mut lab.cli(), &line, code)
    };
    let good = TESTBENCH.replace("X1 in out vdd 0 INV", "X1 in out vdd 0 BUF");
    let line = |line: &str| good.replace(".save", &format!("{line}\n.save"));
    for (testbench, expected) in [
        // The cell inside is not the one to simulate.
        (TESTBENCH.to_owned(), "does not place the drawn cell \"BUF\". Add a line such as X1 <IN> <OUT> <VCC> <GROUND> BUF"),
        // Its names count as well.
        (line(".subckt inv a\nR1 a 0 1\n.ends"), "defines the subcircuit \"inv\", which is a drawn cell"),
        (line(".param inv=1"), "the parameter \"inv\", which is also the name of a drawn cell"),
        (line(".global vss"), ".global makes \"vss\" one net in every subcircuit, but the drawn cell \"INV\" has a net of its own"),
        (line("X2 in out3 0 INV"), "\"X2\" has 3 net(s) for the drawn cell \"INV\""),
        (line("X2 in out3 vdd 0 INV m=2"), "\"X2\" has m= for a circuit with a drawn cell in it"),
        (line(".subckt PMOS_low_vt a b\nR1 a b 1\n.ends"), "defines the subcircuit \"PMOS_low_vt\", which the drawn devices take from the corner"),
        (line(".param pmos_low_vt=1"), "the parameter \"pmos_low_vt\", which is also the subcircuit of a drawn device"),
        (
            good.replace("vdd 0 BUF", "vdd 0 around").replace(".save", ".subckt around a y d s pmos_LOW_vt=1\nX1 a y d s BUF\n.ends\n.save"),
            "the subcircuit \"around\" has the parameter \"pmos_LOW_vt\", which is also the name of a drawn cell or of a device of the PDK in one",
        ),
    ] {
        let refusal = simulate(&testbench, 1);
        assert!(refusal.contains(expected), "{testbench}\n{refusal}\nlacks: {expected}");
    }
    assert!(!lab.path("run").exists());
    // The gate of the third transistor is open, which the check says.
    let report = simulate(&line("X2 in out3 vdd 0 INV"), 2);
    assert!(report.contains("Simulated cell \"BUF\"") && report.contains("ERC failed"), "{report}");
    let circuit = lab.read("run/circuit.cir");
    let places: Vec<_> =
        [".subckt INV A Y VDD VSS\n", ".subckt BUF IN OUT VCC GROUND\n", "X1 in out vdd 0 BUF\n"].map(|line| circuit.find(line)).into();
    assert!(places[0].is_some() && places.is_sorted(), "{circuit}");
}

#[test]
fn waveforms_that_cannot_be_written_are_kept_with_the_run() {
    // Somebody else makes the file while ngspice runs.
    let lab = Lab::new("copy result.raw\nwrite ../../out.csv");
    let refusal = lab.simulate("--waveforms out.csv", 1);
    let [folder] = &lab.left()[..] else { panic!("{:?}", lab.left()) };
    assert!(refusal.contains("out.csv already exists"), "{refusal}");
    assert!(refusal.contains(&format!("its waveforms are not written. Its files are kept in {}", folder.display())), "{refusal}");
    assert_eq!((lab.read("out.csv").as_str(), folder.join("result.raw").exists()), ("from the tool", true));
}

/// A file name does not have to be Unicode text, except on macOS.
#[cfg(any(windows, target_os = "linux"))]
#[test]
fn a_file_name_that_is_not_text_is_no_reason_to_stop() {
    #[cfg(windows)]
    let name: std::ffi::OsString = std::os::windows::ffi::OsStringExt::from_wide(&[0x61, 0xd800, 0x62]);
    #[cfg(not(windows))]
    let name: std::ffi::OsString = std::os::unix::ffi::OsStringExt::from_vec(b"a\xffb".to_vec());
    let lab = Lab::new("copy result.raw");
    let line =
        format!("simulate chip INV --library work --pdk {PDK} --testbench tb.cir --corner typical --json --ngspice \"{}\"", lab.ngspice().display());
    let report = lab.run(lab.cli().args(words(&line)).arg("--waveforms").arg(&name), "", 0);
    assert!(lab.path("").join(&name).exists());
    assert_eq!(serde_json::from_str::<Value>(&report).unwrap()["waveforms"], json!("a\u{fffd}b"));
}

/// A run by the shared session, which has a revision of its own that nobody saved.
#[test]
fn a_session_simulates_unsaved_edits_and_does_not_change() {
    let lab = Lab::new("copy result.raw");
    let mut session = Session::open_with_pdk(&lab.path("chip"), &lab.path(PDK)).unwrap();
    let view = session.find_schematic("work", "INV").unwrap();
    let database = session.database().unwrap();
    let transistor = database.view(view).unwrap().instances.values().find(|instance| instance.name == "MN").unwrap().id;
    let revision = database.revision().unwrap();
    session.set_device_parameters(view, transistor, &[("w".into(), "3u".into())], revision, Origin::Person).unwrap();
    let before = session.database().unwrap().clone();

    let tool = detect(Tool::Ngspice, Some(&lab.ngspice()), &RunOptions::default()).unwrap();
    let testbench = lab.path("tb.cir");
    let job = SimulationJob { view, testbench: &testbench, corner: Some("slow"), parasitics: None };
    let result = session.simulate(&job, &tool, &lab.path("run"), &RunOptions::default()).unwrap();
    assert_eq!(session.database().unwrap(), &before);
    assert!(result.provenance.revision > revision && result.provenance.revision == before.revision().unwrap());
    assert_eq!(result.provenance.pdk, session.technology().unwrap().lock);
    assert_eq!((result.provenance.tool.as_str(), result.provenance.tool_version.as_str()), ("ngspice", "42"));
    assert_eq!((result.corner.section.as_str(), result.waveforms.title.as_str(), result.waveforms.signals.len()), ("ss", "a testbench", 3));
    assert_eq!(result.erc.provenance.revision, result.provenance.revision);
    let circuit = lab.read("run/circuit.cir");
    assert!(circuit.contains(".lib models-1.spice ss\n") && circuit.contains("nmos_core_model w=3u l=130n\n"), "{circuit}");
    let names: Vec<_> = result.run.inputs.iter().map(|input| input.path.file_name().unwrap().to_str().unwrap()).collect();
    assert_eq!(names, ["circuit.cir", "models-1.spice", "core.lib"]);
    assert_eq!(result.run.inputs[1].sha256, result.run.inputs[2].sha256);
}

#[test]
fn an_operating_point_prints_its_values() {
    let lab = Lab::new("copy result.raw");
    lab.write("tb.cir", &TESTBENCH.replace(".dc VIN 0 1.8 0.1m", ".op"));
    lab.write(
        "tool 回路/result.raw",
        &raw("Operating Point", &[("v(in)", "voltage"), ("v(out)", "voltage"), ("i(vdd)", "current")], &[vec![0.0, 1.8, -1e-12]]),
    );
    let report = lab.simulate("--derive \"drop = v(out)-v(in)\" --measure \"value v(out)\" --waveforms op.csv", 0);
    assert!(
        report.contains(
            "Analysis .op\nOperating point\n  \"v(in)\" = 0.0 V\n  \"v(out)\" = 1.8 V\n  \"i(vdd)\" = -1e-12 A\nDerived signals\n  drop = v(out)-v(in) = 1.8 V\nMeasured\n  value v(out) = 1.8 V\n"
        ),
        "{report}"
    );
    assert_eq!(lab.read("op.csv"), "v(in),v(out),i(vdd),drop\n0.0,1.8,-1e-12,1.8\n");
    let report = lab.json("--derive \"power = v(out)*i(vdd)\"", 0);
    assert_eq!((&report["derived"][0]["value"], &report["derived"][0]["unit"]), (&json!(1.8 * -1e-12), &json!("W")));
    assert_eq!((&report["sweep"], &report["signals"][1]), (&Value::Null, &json!({ "name": "v(out)", "unit": "V", "value": 1.8 })));
}

/// An ngspice raw file of an AC analysis with these signals behind the frequency.
fn raw_response(names: &[(&str, &str)], points: &[(f64, Vec<[f64; 2]>)]) -> String {
    let mut text = format!(
        "Title: a title\nDate: Tue Dec 22 10:00:00  2026\nPlotname: AC Analysis\nFlags: complex\nNo. Variables: {}\nNo. Points: {}\nVariables:\n\t0\tfrequency\tfrequency\tgrid=3\n",
        names.len() + 1,
        points.len()
    );
    for (index, (name, kind)) in names.iter().enumerate() {
        text.push_str(&format!("\t{}\t{name}\t{kind}\n", index + 1));
    }
    text.push_str("Values:\n");
    for (index, (frequency, values)) in points.iter().enumerate() {
        text.push_str(&format!(" {index}\t{frequency:e},0.0\n"));
        values.iter().for_each(|[re, im]| text.push_str(&format!("\t{re:e},{im:e}\n")));
        text.push('\n');
    }
    text
}

/// A low pass with its corner at 1 MHz, behind an input of 0.5j V.
#[test]
fn a_gain_is_derived_measured_and_written() {
    let lab = Lab::new("copy result.raw");
    let bench = TESTBENCH.replace("VIN in 0 0", "VIN in 0 0 AC 0.5 90").replace(".dc VIN 0 1.8 0.1m", ".ac dec 50 1k 100meg");
    lab.write("tb.cir", &bench);
    let points = (0..=250).map(|index| 1e3 * 10_f64.powf(f64::from(index) / 50.0)).map(|frequency| {
        let ratio = frequency / 1e6;
        let square = 1.0 + ratio * ratio;
        // 0.5j / (1 + j ratio)
        (frequency, vec![[0.0, 0.5], [0.5 * ratio / square, 0.5 / square], [1e-6, 0.0]])
    });
    let names = [("v(in)", "voltage"), ("v(out)", "voltage"), ("i(vdd)", "current")];
    lab.write("tool 回路/result.raw", &raw_response(&names, &points.collect::<Vec<_>>()));
    let derived = "--derive \"Gain = V(out)/v(in)\" --derive \"level = db20(gain)\" --derive \"ph = phase_deg(gain)\"";
    let measured = "--measure \"bandwidth GAIN\" --measure \"cross level falling -3.0103\" --measure \"value ph at 1meg\" --measure \"max level\"";
    let report = lab.simulate(&format!("{derived} {measured} --waveforms out.csv"), 0);
    let lines = "Derived signals\n  gain = V(out)/v(in), complex, a number without a unit\n  level = db20(gain), in dB\n  ph = phase_deg(gain), in deg\nMeasured\n";
    assert!(report.contains("3 signal(s): \"v(in)\", \"v(out)\", \"i(vdd)\"\n") && report.contains(lines), "{report}");
    let measured = values(&report);
    let value = |name: &str| measured.iter().find(|(found, _)| found.starts_with(name)).unwrap().1;
    assert!((value("bandwidth") / 1e6 - 1.0).abs() < 1e-3 && (value("cross level") / 1e6 - 1.0).abs() < 1e-3, "{report}");
    assert!((value("value ph") + 45.0).abs() < 1e-9 && value("max level").abs() < 1e-5, "{report}");
    for unit in ["Hz\n", " deg\n", " dB\n"] {
        assert!(report.contains(unit), "{report}");
    }
    let csv = lab.read("out.csv");
    assert!(csv.starts_with("frequency,re(v(in)),im(v(in)),re(v(out)),im(v(out)),re(i(vdd)),im(i(vdd)),re(gain),im(gain),level,ph\n1000.0,0.0,0.5,"));

    // What is wrong with one signal is no reason to lose the others.
    let some = "--derive \"pole = 1/im(v(in)/v(in))\" --derive \"z = v(in)/i(vdd)\" --derive \"half = z/2\" --derive \"none = v(x)\" --derive \"more = none+1\"";
    let report = lab.simulate(&format!("{some} --measure \"max more\" --measure \"max z\" --waveforms some.csv"), 2);
    for expected in [
        "  pole = 1/im(v(in)/v(in)): not derived, at character 2 of the expression, \"/im(v(in)/v(in))\": 1.0 / 0.0 is not a finite number at point 0",
        "  z = v(in)/i(vdd), complex, in ohm\n  half = z/2, complex, in a unit that the expression does not say\n",
        "  none = v(x): not derived, there is no signal \"v(x)\", only \"frequency\", \"v(in)\", \"v(out)\", \"i(vdd)\", \"z\", \"half\"\n",
        "  more = none+1: not derived, it uses \"none\", which could not be derived\n",
        "  max more: not measured, \"more\" could not be derived\n",
        "  max z: not measured, the signal \"z\" is complex",
        "ERC passed",
    ] {
        assert!(report.contains(expected), "{report}\nlacks: {expected}");
    }
    assert!(lab.read("some.csv").lines().next().unwrap().ends_with(",re(z),im(z),re(half),im(half)"));

    let report = lab.json(&format!("{derived} --derive \"none = v(x)\" --derive \"half = gain/2\""), 2);
    assert_eq!(report["derived"][0], json!({ "name": "gain", "expression": "V(out)/v(in)", "unit": null, "unit_is_known": true, "complex": true }));
    assert_eq!(report["derived"][1], json!({ "name": "level", "expression": "db20(gain)", "unit": "dB", "unit_is_known": true, "complex": false }));
    assert!(report["derived"][3]["reason"].as_str().unwrap().contains("no signal \"v(x)\"") && report["derived"][3]["unit"].is_null());
    assert_eq!(report["derived"][4]["unit_is_known"], json!(false));
    assert_eq!(report["signals"].as_array().unwrap().len(), 3, "only those of ngspice");

    // What this analysis can never give is said before ngspice runs.
    lab.write("tool 回路/ngspice.run", "write ran");
    let refusal = lab.simulate("--derive \"power = v(in)*i(vdd)\"", 1);
    assert!(
        refusal.contains("--derive \"power\" cannot come from this analysis: at character 6 of the expression, \"*i(vdd)\": the product"),
        "{refusal}"
    );
}

#[test]
fn what_could_not_be_measured_or_failed_the_check_exits_with_2() {
    let lab = Lab::new("copy result.raw");
    let report = lab.simulate("--measure \"max v(y)\" --measure \"cross v(out) rising 0.9\" --measure \"min v(out)\" --waveforms out.csv", 2);
    assert!(report.contains("  max v(y): not measured, the result has no signal \"v(y)\", only \"v(in)\", \"v(out)\", \"i(vdd)\"\n"), "{report}");
    assert!(report.contains("  cross v(out) rising 0.9: not measured, ") && report.contains("  min v(out) = 1e-9 V\n"), "{report}");
    assert!(report.contains("ERC passed") && lab.path("out.csv").exists());
    let report = lab.json("--measure \"max v(y)\"", 2);
    assert_eq!((&report["measurements"][0]["value"], report["measurements"][0]["reason"].is_string()), (&Value::Null, true));

    // An open gate is no reason not to simulate, but the check has to pass.
    act(&lab.0, "device", "INV", &format!("M3 nmos_core --at 3000,0 --set w=1u --set l=1u --library work --pdk {PDK}"), 0);
    let report = lab.simulate("--measure \"max v(out)\"", 2);
    assert!(report.contains("max v(out) = 1.8 V") && report.contains("ERC failed"), "{report}");
    assert_eq!(lab.json("", 2)["erc"]["status"], json!("failed"));
    assert_eq!(lab.left(), Vec::<PathBuf>::new());
}

#[test]
fn a_run_without_a_result_keeps_its_log_and_writes_nothing() {
    let lab = Lab::new("");
    let kept = "The folder of this run is kept so that you can look at it. Remove it when you are done.";
    for (script, expected) in [
        ("say Error: no such subcircuit\nexit 1", "exited with code 1"),
        ("copy result.raw\ncomplain Error: a model is odd", "Error: a model is odd"),
        ("say done", "result.raw"),
        ("write result.raw", "cannot be used"),
        // One byte more than a result may have.
        ("size 134217729 result.raw", "134217728 bytes"),
        ("size 134217729 result.raw", "Name the signals that you need in a .save card"),
        ("abort", "tool.log"),
    ] {
        lab.write("tool 回路/ngspice.run", script);
        let refusal = lab.simulate("--waveforms out.csv", 1);
        assert!(refusal.contains(expected) && refusal.contains("tool.log") && refusal.trim_end().ends_with(kept), "{script}: {refusal}");
        let [folder] = &lab.left()[..] else { panic!("{script}: {:?}", lab.left()) };
        assert!(refusal.contains(&folder.join("tool.log").display().to_string()), "{refusal}");
        assert!(folder.join("tool.log").exists() && !lab.path("out.csv").exists());
        fs::remove_dir_all(folder).unwrap();
    }
    // A signal that .save asks for and the result does not have.
    lab.write("tool 回路/ngspice.run", "copy result.raw");
    lab.write("tb.cir", &TESTBENCH.replace("v(out)", "v(x1.n1)"));
    assert!(lab.simulate("--run-folder run", 1).contains("lacks \"v(x1.n1)\", which a .save card asks for"));
    assert!(lab.path("run/tool.log").exists() && lab.left().is_empty());
    // It is not used a second time.
    assert!(lab.simulate("--run-folder run", 1).contains("is not empty"));
}

#[test]
fn a_run_that_takes_too_long_is_stopped() {
    let lab = Lab::new("say working\nhang");
    let refusal = lab.simulate("--timeout 1", 1);
    assert!(refusal.contains("timed out") && refusal.contains("Raise --timeout, which is 1 seconds, or simulate less"), "{refusal}");
    assert_eq!(lab.left().len(), 1);
}

#[test]
fn ngspice_that_is_missing_or_something_else_is_explained() {
    let lab = Lab::new("copy result.raw");
    let line = format!("simulate chip INV --library work --pdk {PDK} --testbench tb.cir --corner typical");
    let missing = lab.run(&mut lab.cli(), &line, 1);
    assert!(missing.contains("ngspice was not found: PATH has no "), "{missing}");
    assert!(missing.contains("Install ngspice") && missing.contains("--ngspice"), "{missing}");
    assert_eq!(missing.contains("ngspice_con.exe: "), cfg!(windows), "{missing}");

    // A path is taken from the current folder, as for every other file.
    let relative = Path::new("tool 回路").join(lab.ngspice().file_name().unwrap());
    lab.run(&mut lab.cli(), &format!("{line} --ngspice \"{}\"", relative.display()), 0);
    assert!(lab.run(&mut lab.cli(), &format!("{line} --ngspice nowhere"), 1).contains("Install ngspice"));

    lab.write("tool 回路/ngspice.version", "say Windows Subsystem for something");
    let other = lab.simulate("", 1);
    assert!(other.contains("printed no version that this adapter knows") && other.contains("Install ngspice"), "{other}");
    lab.write("tool 回路/ngspice.version", &BANNER.replace("42", "45.2"));
    let newer = lab.simulate("", 0);
    assert!(newer.contains("with ngspice 45.2\n") && newer.contains("tried with ngspice 42 only"), "{newer}");
    assert_eq!(lab.left(), Vec::<PathBuf>::new());
}

/// Mistakes in the request are found even if there is no ngspice, and so before anything runs.
#[test]
fn mistakes_are_reported_before_anything_runs() {
    let lab = Lab::new("write ran");
    let line = |rest: &str| format!("simulate chip INV --library work --pdk {PDK} --ngspice nowhere {rest}");
    let refused = |rest: &str| lab.run(&mut lab.cli(), &line(rest), 1);
    let corners = refused("--testbench tb.cir");
    assert!(corners.contains("several process corners. Name one with --corner: \"typical\", \"slow\""), "{corners}");
    assert!(refused("--testbench tb.cir --corner fast").contains("has no corner \"fast\", only \"typical\", \"slow\""));
    assert!(refused("--testbench none.cir --corner slow").contains("none.cir"));
    lab.write("own.cir", &TESTBENCH.replace(".save", ".include inverter.cir\n.save"));
    let include = refused("--testbench own.cir --corner slow");
    assert!(include.contains("own.cir: line 6 has the card \".include\": it reads another file"), "{include}");
    // What the adapter refuses, it refuses without ngspice too.
    for (from, to, expected) in [
        (".dc VIN 0 1.8 0.1m", ".dc VIN 1.8 0 -10m", "the analysis \".dc VIN 1.8 0 -10m\": it needs a start below its stop, and a positive step"),
        (".save", ".options list\n.save", "\".options list\": the option \"list\" is not one"),
        (".save", ".subckt pmos_low_vt a b\nR1 a b 1\n.ends\n.save", "both define the subcircuit \"pmos_low_vt\""),
    ] {
        lab.write("own.cir", &TESTBENCH.replace(from, to));
        let refusal = refused("--testbench own.cir --corner slow");
        assert!(refusal.contains(expected) && !refusal.contains("Install ngspice"), "{refusal}");
    }
    let started = refused("--testbench own.cir --corner slow --measure \"peak v(out)\"");
    assert!(started.contains("is none of these forms"), "{started}");
    let twice = refused("--testbench own.cir --corner slow --derive \"a = v(in)\" --derive \"a = v(out)\"");
    assert!(twice.contains("two derived signals have the name \"a\"") && !twice.contains("Install ngspice"), "{twice}");
    assert!(refused("--testbench own.cir --corner slow --derive \"a = -2^2\"").contains("Write -(a^b) or (-a)^b"));
    for (derivation, expected) in [
        (
            "ph = phase_deg(v(out))",
            "\"ph\" cannot come from this analysis: at character 1 of the expression, \"phase_deg(v(out))\": phase_deg needs complex",
        ),
        ("sum = v(out)+i(vdd)", "this puts V and A together"),
        ("out = 2*v(out)", "the result has \"v(out)\", so the name \"out\" could mean that. Choose another name"),
    ] {
        let refusal = refused(&format!("--testbench tb.cir --corner slow --derive \"{derivation}\""));
        assert!(refusal.contains(expected) && !refusal.contains("Install ngspice"), "{refusal}");
    }

    lab.write("out.csv", "mine");
    assert!(refused("--testbench tb.cir --corner slow --waveforms out.csv").contains("out.csv already exists"));
    assert!(refused("--testbench tb.cir --corner slow --waveforms missing/out.csv").contains("missing is not a folder"));
    assert_eq!(lab.read("out.csv"), "mine");
    assert!(refused("--testbench tb.cir --corner slow --run-folder chip").contains("chip is not empty"));
    let cell = lab.run(&mut lab.cli(), &line("--testbench tb.cir --corner slow").replace(" INV ", " NAND "), 1);
    assert!(cell.contains("NAND"), "{cell}");
    assert_eq!(lab.left(), Vec::<PathBuf>::new());
}

/// Names of a design or a testbench can hold anything, and so can what a tool prints.
#[test]
fn long_and_odd_text_is_cut_and_escaped() {
    let long = "x".repeat(100_000);
    let lab = Lab::new(&format!("copy result.raw\n{}", "say Warning: \u{1b}]0;title\u{7} is ignored\n".repeat(50)));
    lab.write("tb.cir", &TESTBENCH.replace("a testbench", &format!("a \u{1b}[2J {long}")));
    let refusal = lab.simulate("", 1);
    assert!(refusal.len() < 6_000 && refusal.contains("line 1: the title has a control character"), "{refusal}");
    lab.write("tb.cir", &TESTBENCH.replace("a testbench", &format!("a \u{202e} {long}")));
    let report = lab.simulate(&format!("--measure \"max v({})\"", "y".repeat(5000)), 2);
    assert!(report.len() < 12_000 && !report.chars().any(|c| c.is_control() && c != '\n'), "{}: {report}", report.len());
    assert!(report.contains("Warnings of ngspice\n") && report.contains("30 more") && report.contains("a \\u{202e} xxx"), "{report}");
    // The name of the source that is swept, and a number, as long as somebody likes.
    let name = format!("V{long}");
    for (from, to) in [("VIN", name.as_str()), ("0.1m", &format!("0.0001{}", "0".repeat(100_000)))] {
        lab.write("tb.cir", &TESTBENCH.replace(from, to));
        let report = lab.simulate("", 0);
        assert!(report.contains("\nAnalysis .dc V") && report.contains("...\n") && report.len() < 12_000, "{}", report.len());
    }
    lab.write("tb.cir", &TESTBENCH.replace("0.1m", &format!("-0.1{}", "0".repeat(100_000))));
    let refusal = lab.simulate("", 1);
    assert!(refusal.len() < 6_000 && refusal.contains("it needs a start below its stop"), "{}: {refusal}", refusal.len());
    lab.write("tb.cir", &format!("title\nX1 {} INV\n.op\n", "\u{1b}n ".repeat(50_000)));
    let refusal = lab.simulate("", 1);
    assert!(refusal.len() < 6_000 && !refusal.contains('\u{1b}'), "{}: {refusal}", refusal.len());
}

/// The measured values that a report or the README shows, by the measurement.
fn values(text: &str) -> Vec<(String, f64)> {
    let line = |line: &str| {
        let (name, value) = line.trim().split_once(" = ")?;
        Some((name.to_owned(), value.split(' ').next()?.parse().ok()?))
    };
    text.lines().filter_map(line).collect()
}

/// The README with the ngspice of this computer. Run it with
/// `cargo test -p siliconcraft-cli --test project -- --ignored installed_ngspice`.
#[test]
#[ignore = "needs an installed ngspice"]
fn the_installed_ngspice_gives_the_values_of_the_readme_and_of_a_calculation_by_hand() {
    let lab = Lab(Sandbox::new());
    let commands = follow(&lab, |_| lab.0.cli()).into_iter();
    let reports: Vec<_> = commands.filter(|(command, _)| command.starts_with("simulate ")).map(|(_, report)| report).collect();
    println!("{}", reports.join("\n\n"));
    assert_eq!(reports.len(), 4);

    let [shown, shown_with_wires] = shown_values().map(values);
    let mut shown = shown.into_iter();
    // The parameters of the level 1 models of each corner: the threshold, and the gain of both transistors.
    for (report, (threshold, kp_n, kp_p)) in reports.iter().zip([(0.5, 100e-6, 40e-6), (0.6, 80e-6, 30e-6)]) {
        let (supply, wide_n, wide_p, long) = (1.8, 1e-6, 2e-6, 130e-9);
        let ratio = f64::sqrt(kp_p * wide_p / (kp_n * wide_n));
        let switching = (ratio * (supply - threshold) + threshold) / (1.0 + ratio);
        let current = kp_n / 2.0 * (wide_n / long) * f64::powi(switching - threshold, 2);
        let measured = values(report);
        let value = |name: &str| measured.iter().find(|(found, _)| found.starts_with(name)).unwrap().1;
        // ngspice iterates until the voltages change by less than about a microvolt.
        assert!((value("max v(out)") - supply).abs() < 1e-5, "{report}");
        assert!(value("min v(out)").abs() < 1e-5, "{report}");
        // Both transistors are saturated there and the output has no value of its own, so the crossing is between
        // the two points of the sweep on either side.
        assert!((value("cross v(out)") - switching).abs() < 1.1e-4, "{switching}: {report}");
        assert!((value("min i(vdd)") + current).abs() < current * 1e-3, "{current}: {report}");
        for (name, value) in &measured {
            let (shown_name, shown) = shown.next().unwrap();
            assert!(*name == shown_name && (value - shown).abs() <= shown.abs() * 1e-3 + 1e-9, "the README shows {shown_name} = {shown}: {report}");
        }
    }
    assert_eq!(shown.next(), None);

    // The input steps far above the threshold, so the output falls through the NMOS alone: with a constant current until it is as
    // low as the input less the threshold, and below that as the integral of 1 / (2 a v - v^2) says.
    let (gain, above, supply, middle) = (100e-6 * 1e-6 / 130e-9, 1.8 - 0.5, 1.8, 0.9);
    let falls = 2.0 * (supply - above) / (gain * above * above) + f64::ln((2.0 * above - middle) / middle) / (gain * above);
    let delay = |report: &str| values(report).iter().find(|(name, _)| name.starts_with("delay ")).unwrap().1;
    assert_eq!(shown_with_wires.len(), 2);
    for ((report, load), (_, shown)) in reports[2..].iter().zip([1e-15, 1.1712e-15]).zip(&shown_with_wires) {
        let delay = delay(report);
        assert!((delay / (load * falls) - 1.0).abs() < 1e-2, "{} by hand: {report}", load * falls);
        assert!((delay / shown - 1.0).abs() < 1e-3, "the README shows {shown}: {report}");
    }
    let ratio = delay(&reports[3]) / delay(&reports[2]);
    assert!((ratio / 1.1712 - 1.0).abs() < 5e-3, "{ratio}");
}

/// The layout `Amp` of the README, with 0.1048024 fF at its input.
#[test]
#[ignore = "needs an installed ngspice"]
fn the_installed_ngspice_charges_the_wires_against_the_net_of_the_substrate() {
    let lab = Lab(Sandbox::new());
    follow(&lab, |_| lab.0.cli());
    let simulate = |testbench: &str, more: &str, measure: &str| {
        lab.write("wires.cir", testbench);
        let line = format!("simulate inverter Amp --library work --pdk {PDK} --testbench wires.cir --corner typical");
        let report = lab.run(&mut lab.0.cli(), &format!("{line} --measure \"{measure}\" {more}"), 0);
        println!("{report}\n");
        values(&report).iter().find(|(name, _)| name == measure).unwrap().1
    };
    // The voltage behind 1 megohm reaches half of a step after ln(2) R C.
    let slow_input = "Slow input\nVDD vdd 0 1.8\nVA a 0 PULSE(0 1 1p 1f 1f 1n 2n)\nRA a in 1meg\nX1 in out vdd 0 Amp\n.tran 0.1p 400p\n.end\n";
    let measure = "delay v(a) rising 0.5 to v(in) rising 0.5";
    let delay = simulate(slow_input, "--parasitics", measure);
    assert!((delay / (f64::ln(2.0) * 1e6 * 0.1048024e-15) - 1.0).abs() < 1e-2, "{delay}");
    assert!(simulate(slow_input, "", measure).abs() < 1e-14);

    // The input hangs on 1 gigaohm, so it moves with whatever its wire is against. A second cell has its input on that net.
    let bounce = "Bounce of the substrate\nVDD vdd 0 1.8\nVSS vss 0 PULSE(0 0.1 1p 1f 1f 1n 2n)\nRA in 0 1g\nX1 in out vdd vss Amp\n\
                  X2 vss out2 vdd vss Amp\n.tran 1f 5p\n.end\n";
    let moved = simulate(bounce, "--parasitics", "value v(in) at 4p");
    assert!((moved / 0.1 - 1.0).abs() < 1e-2, "{moved}");
    assert!(simulate(bounce, "", "value v(in) at 4p").abs() < 1e-6);
}
