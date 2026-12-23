//! Runs of a stand-in program (`support/fake_tool.rs`) in place of ngspice and KLayout.
#![allow(clippy::expect_used, clippy::panic)] // The helpers are test code, but Clippy only sees that in a #[test].

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use siliconcraft_adapters::{
    Analysis, Cancel, DrcJob, Exit, ModelFile, NgspiceJob, Refusal, Result, RunOptions, Tool, ToolRun, ToolVersion, detect, run_klayout_drc,
    run_ngspice,
};
use siliconcraft_netlist::{Dialect, Netlist, parse};
use siliconcraft_waveform::{Quantity, WaveformSet};

const BANNER: &str = "say ******\nsay ** ngspice-42 : Circuit level simulation program\nsay ******\n";
/// The SHA-256 of "layout" and "deck", from `sha256sum`.
const LAYOUT_SHA256: &str = "1dc5ae5b68174891b6aa9850aa05ee0d9ae8a20468d9517259951a2dd9e9c0f0";
const DECK_SHA256: &str = "d830325906c3d540ae219e6aba0f243d52cd708feea68355a3f63f76aff8da33";

/// Far more than a run takes that nothing holds up, and far less than the stand-in hangs. On a busy
/// computer it can take many seconds before a new program starts.
const SOON: Duration = Duration::from_secs(60);

/// A folder of its own for each test, with blanks and other letters in its path.
struct Bench {
    folder: PathBuf,
    /// The path of the program without an extension.
    program: PathBuf,
}

impl Bench {
    fn new(program: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("bench {} {number} µ 回路", std::process::id()));
        fs::create_dir(&folder).expect("a folder for the test");
        let bench = Self { program: folder.join(program), folder };
        // A link, not a copy: Linux does not start a file that some process still has open for writing.
        let fake = env!("CARGO_BIN_EXE_siliconcraft-fake-tool");
        fs::hard_link(fake, bench.executable()).expect("a link to the stand-in");
        bench
    }

    fn ngspice(script: &str) -> Self {
        let bench = Self::new("ngspice");
        bench.beside("ngspice.version", BANNER);
        bench.beside("ngspice.run", script);
        bench.beside("result.raw", &raw(&[0.0, 5e-9, 1e-8]));
        bench
    }

    fn klayout(script: &str) -> Self {
        let bench = Self::new("klayout");
        bench.beside("klayout.version", "say KLayout 0.29.7");
        bench.beside("klayout.run", script);
        bench.beside("inverter 1.gds", "layout");
        bench.beside("rules.drc", "deck");
        bench
    }

    fn executable(&self) -> PathBuf {
        self.program.with_extension(std::env::consts::EXE_EXTENSION)
    }

    fn beside(&self, name: &str, text: &str) -> PathBuf {
        let path = self.folder.join(name);
        fs::write(&path, text).expect("a file");
        path
    }

    fn detect(&self, tool: Tool) -> Result<ToolVersion> {
        detect(tool, Some(&self.executable()), &RunOptions::default())
    }

    fn workdir(&self) -> PathBuf {
        self.folder.join("run")
    }

    fn simulate(&self, options: &RunOptions) -> Result<(WaveformSet, ToolRun)> {
        let netlist = divider();
        let job = NgspiceJob { netlist: &netlist, testbench: "V1 in 0 1", models: &[], analysis: &transient() };
        run_ngspice(&self.detect(Tool::Ngspice)?, &job, &self.workdir(), options)
    }

    /// The refusal of a run that must not give a result.
    fn refusal(&self, options: &RunOptions) -> String {
        match self.simulate(options) {
            Err(Refusal::Tool { reason, .. }) => reason,
            other => panic!("expected a refused run, not {other:?}"),
        }
    }

    fn check(&self, options: &RunOptions) -> Result<(PathBuf, ToolRun)> {
        let variables = [("threads".to_owned(), "2".to_owned())];
        let job = DrcJob {
            gds: &self.folder.join("inverter 1.gds"),
            deck: &self.folder.join("rules.drc"),
            gds_variable: "input",
            report_variable: "report",
            variables: &variables,
            deck_files: &[],
        };
        run_klayout_drc(&self.detect(Tool::KLayout)?, &job, &self.workdir(), options)
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        // Windows keeps the files of a process for a moment after it was ended.
        for _ in 0..40 {
            if fs::remove_dir_all(&self.folder).is_ok() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
}

fn divider() -> Netlist {
    parse("a divider\nR1 in out 1k\nR2 out 0 1k\n", Dialect::Ngspice).expect("a netlist")
}

fn transient() -> Analysis {
    Analysis::Transient { step: "1n".into(), stop: "10n".into(), max_step: None }
}

fn raw(times: &[f64]) -> String {
    let mut text = format!(
        "Title: siliconcraft\nDate: Tue Dec 22 10:00:00  2026\nPlotname: Transient Analysis\nFlags: real\nNo. Variables: 2\nNo. Points: {}\n\
         Variables:\n\t0\ttime\ttime\n\t1\tv(out)\tvoltage\nValues:\n",
        times.len()
    );
    for (index, time) in times.iter().enumerate() {
        text.push_str(&format!(" {index}\t{time:e}\n\t5e-01\n\n"));
    }
    text
}

fn seconds(timeout: u64) -> RunOptions {
    RunOptions { timeout: Duration::from_secs(timeout), ..RunOptions::default() }
}

/// Whether a file grows within a time, because the process that keeps writing to it is alive.
fn grows(path: &Path, within: Duration) -> bool {
    let size = || fs::metadata(path).map_or(0, |file| file.len());
    let (start, before) = (Instant::now(), size());
    while start.elapsed() < within {
        thread::sleep(Duration::from_millis(20));
        if size() > before {
            return true;
        }
    }
    false
}

const A_MOMENT: Duration = Duration::from_secs(1);

#[test]
fn detects_a_tool_and_pins_the_program() -> Result<()> {
    let bench = Bench::ngspice("");
    let found = bench.detect(Tool::Ngspice)?;
    assert_eq!((found.tool, found.version.as_str(), &found.executable), (Tool::Ngspice, "42", &bench.executable()));
    assert_eq!(found.sha256.len(), 64);
    let klayout = Bench::klayout("");
    assert_eq!(klayout.detect(Tool::KLayout)?.version, "0.29.7");

    let netlist = divider();
    let job = NgspiceJob { netlist: &netlist, testbench: "", models: &[], analysis: &transient() };
    let changed = ToolVersion { sha256: "0".repeat(64), ..found.clone() };
    let refused = run_ngspice(&changed, &job, &bench.workdir(), &RunOptions::default());
    assert!(matches!(refused, Err(Refusal::Conflict { reason, .. }) if reason.contains("detect it again")));
    let other = ToolVersion { tool: Tool::KLayout, ..found };
    assert!(matches!(run_ngspice(&other, &job, &bench.workdir(), &RunOptions::default()), Err(Refusal::Invalid { .. })));
    assert!(!bench.workdir().exists(), "a refused job leaves nothing behind");
    Ok(())
}

#[test]
fn a_program_without_a_known_version_is_refused() {
    let bench = Bench::ngspice("");
    for (script, expected) in [
        ("say ngspice\nsay from my computer", "printed no version that this adapter knows\n  ngspice\n  from my computer"),
        ("", "printed no version"),
        ("hang", "timed out"),
    ] {
        bench.beside("ngspice.version", script);
        let timeout = if script == "hang" { 1 } else { 60 };
        match detect(Tool::Ngspice, Some(&bench.executable()), &seconds(timeout)) {
            Err(Refusal::Tool { reason, .. }) => assert!(reason.contains(expected), "{script:?}: {reason}"),
            other => panic!("{script:?} gave {other:?}"),
        }
    }
    bench.beside("ngspice.version", &format!("{BANNER}exit 3"));
    assert_eq!(bench.detect(Tool::Ngspice).map(|found| found.version), Ok("42".to_owned()), "the exit code is not documented");
}

#[test]
fn only_a_program_given_by_its_absolute_path_is_started() {
    let bench = Bench::ngspice("");
    let batch = bench.beside("ngspice.bat", "echo ngspice");
    let mut wrong = vec![PathBuf::from("ngspice"), PathBuf::from("./ngspice.exe"), bench.folder.clone(), bench.folder.join("missing.exe")];
    // A batch file on Windows, and a file without the permission to run it elsewhere.
    wrong.push(batch);
    for path in wrong {
        let refused = detect(Tool::Ngspice, Some(&path), &RunOptions::default());
        assert!(matches!(refused, Err(Refusal::Invalid { .. } | Refusal::Io { .. })), "{path:?}: {refused:?}");
    }
}

/// The part of the next test that runs in a process with another environment.
#[test]
#[ignore = "started by the test below"]
fn detect_and_print() {
    match detect(Tool::Ngspice, None, &RunOptions::default()) {
        Ok(found) => println!("found {}", found.executable.display()),
        Err(refusal) => println!("refused {refusal}"),
    }
}

#[test]
fn the_variable_and_the_search_path_find_a_tool_but_the_current_directory_does_not() {
    let bench = Bench::ngspice("");
    let detect_with = |variable: &str, search: &str| {
        let mut command = Command::new(std::env::current_exe().expect("this test"));
        command.args(["--exact", "detect_and_print", "--ignored", "--nocapture"]).current_dir(&bench.folder);
        command.env("SILICONCRAFT_NGSPICE", variable).env("PATH", search);
        String::from_utf8_lossy(&command.output().expect("its output").stdout).into_owned()
    };
    let found = format!("found {}", bench.executable().display());
    let folder = bench.folder.display().to_string();
    let executable = bench.executable().display().to_string();
    assert!(detect_with("", &folder).contains(&found));
    assert!(detect_with(&executable, "").contains(&found));
    // The program is in the current directory.
    for (variable, search) in [("", ""), ("", "."), ("ngspice", &folder), ("ngspice.exe", &folder)] {
        let output = detect_with(variable, search);
        assert!(output.contains("refused adapters::detect"), "{variable:?} {search:?}: {output}");
    }
}

#[test]
fn a_tool_does_not_read_what_the_user_types() {
    let bench = Bench::ngspice("");
    let seen = bench.folder.join("seen.txt");
    bench.beside("ngspice.version", &format!("describe {}\n{BANNER}", seen.display()));
    let mut command = Command::new(std::env::current_exe().expect("this test"));
    command.args(["--exact", "detect_and_print", "--ignored", "--nocapture"]).env("SILICONCRAFT_NGSPICE", bench.executable());
    let mut caller = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("the caller");
    caller.stdin.take().expect("its input").write_all(b"quit").expect("some input");
    let output = String::from_utf8_lossy(&caller.wait_with_output().expect("its output").stdout).into_owned();
    assert!(output.contains("found "), "{output}");
    let seen = fs::read_to_string(seen).expect("the description");
    assert!(seen.starts_with("stdin 0\n"), "{seen}");
}

#[test]
fn a_simulation_comes_back_with_a_full_record() -> Result<()> {
    let bench = Bench::ngspice("describe seen.txt\nsay Note: Starting source stepping\ncomplain Doing analysis at TEMP = 27.0\ncopy result.raw");
    let corners = bench.beside("corners é.lib", ".lib tt\n.model d1 d\n.endl\n");
    let netlist = divider();
    let models = [ModelFile { path: corners.clone(), sha256: None, section: Some("tt".into()) }];
    let job = NgspiceJob { netlist: &netlist, testbench: "V1 in 0 1", models: &models, analysis: &transient() };
    let mut options = seconds(60);
    options.environment.push(("SPICE_LIB_DIR".into(), "/opt/ngspice".into()));
    let (waveforms, run) = run_ngspice(&bench.detect(Tool::Ngspice)?, &job, &bench.workdir(), &options)?;

    assert_eq!((waveforms.title.as_str(), waveforms.analysis.as_str()), ("a divider", "Transient Analysis"));
    let sweep = waveforms.sweep.expect("a transient has a sweep");
    assert_eq!((sweep.quantity, sweep.values), (Quantity::Time, vec![0.0, 5e-9, 1e-8]));

    assert_eq!(run.tool.version, "42");
    assert_eq!(run.arguments, ["-n", "-b", "-r", "result.raw", "circuit.cir"]);
    assert_eq!((run.exit, run.log_bytes_omitted), (Exit::Code(0), 0));
    let log = run.log.replace("\r\n", "\n");
    assert_eq!(log, "Note: Starting source stepping\nDoing analysis at TEMP = 27.0\n", "both streams, in order");
    assert_eq!(run.warnings, ["Note: Starting source stepping"]);
    let names = |files: &[siliconcraft_adapters::FileRecord]| files.iter().map(|file| file.path.clone()).collect::<Vec<_>>();
    let inside = |name: &str| bench.workdir().join(name);
    assert_eq!(names(&run.inputs), [inside("circuit.cir"), inside("models-1.spice"), corners]);
    assert_eq!(run.inputs[1].sha256, run.inputs[2].sha256);
    assert_eq!(names(&run.outputs), [inside("result.raw")]);
    let circuit = fs::read_to_string(inside("circuit.cir")).expect("the circuit");
    assert_eq!(circuit, "SiliconCraft\n.lib models-1.spice tt\nR1 in out 1k\nR2 out 0 1k\nV1 in 0 1\n.tran 0.000000001 0.00000001\n.end\n");
    assert_eq!(fs::read_to_string(inside("tool.log")).expect("the log"), run.log);

    // What the program itself saw.
    let seen = fs::read_to_string(inside("seen.txt")).expect("the description");
    assert!(seen.starts_with("stdin 0\n"), "{seen}");
    let variables: Vec<&str> = seen.lines().filter_map(|line| line.strip_prefix("variable ")).collect();
    for (name, value) in &run.environment {
        assert!(variables.contains(&format!("{name}={value}").as_str()), "{name} is missing in {variables:?}");
    }
    let known = |variable: &&&str| {
        let name = variable.split('=').next().unwrap_or_default();
        run.environment.iter().any(|(known, _)| known == name)
    };
    let unknown: Vec<_> = variables.iter().filter(|variable| !known(variable)).collect();
    // macOS adds one that says how the program reads text.
    assert!(unknown.iter().all(|variable| variable.starts_with("__CF_USER_TEXT_ENCODING=")), "{unknown:?}");
    assert!(run.environment.contains(&("SPICE_LIB_DIR".into(), "/opt/ngspice".into())));
    Ok(())
}

#[test]
fn models_that_changed_since_they_were_checked_are_not_used() -> Result<()> {
    let bench = Bench::ngspice("copy result.raw");
    let (tool, netlist) = (bench.detect(Tool::Ngspice)?, divider());
    // As another program calculates it.
    let sha256 = "de8f2ef0125d48461e4760be056eec61c1b2bdf2ade8483b86cddd2cf51f187e";
    let model = ModelFile { path: bench.beside("core.lib", "* no models yet\n"), sha256: Some(sha256.to_uppercase()), section: None };
    let models = [model.clone()];
    let job = NgspiceJob { netlist: &netlist, testbench: "V1 in 0 1", models: &models, analysis: &transient() };
    let (_, run) = run_ngspice(&tool, &job, &bench.workdir(), &seconds(60))?;
    assert_eq!(run.inputs[1].sha256, sha256);
    fs::remove_dir_all(bench.workdir()).expect("the run's folder");
    fs::write(&model.path, "* no models yet!\n").expect("a changed file");
    let refused = run_ngspice(&tool, &job, &bench.workdir(), &seconds(60));
    assert!(matches!(&refused, Err(Refusal::Conflict { reason, .. }) if reason.contains("core.lib has changed since it was checked")), "{refused:?}");
    assert!(!bench.workdir().exists(), "nothing ran");
    Ok(())
}

#[test]
fn a_run_that_went_wrong_is_never_a_result() {
    let bench = Bench::ngspice("");
    let partial = raw(&[0.0, 5e-9]);
    let whole = raw(&[0.0, 1e-8]);
    let cases = [
        ("copy result.raw\nsay Error: no such model\nexit 1", None, "exited with code 1; its output is in"),
        ("say all is well\nexit 7", None, "\n  all is well"),
        ("copy result.raw\ncomplain doAnalyses: TRAN:  Timestep too small", None, "reported errors"),
        ("copy result.raw\nsay No convergence in DC operating point", None, "\n  No convergence in DC operating point"),
        ("say done", None, "did not write result.raw"),
        ("folder result.raw", None, "did not write result.raw"),
        ("copy result.raw", Some(String::new()), "did not write result.raw"),
        ("copy result.raw", Some(partial), "covers 0e0 to 5e-9, which is not all of \".tran"),
        ("copy result.raw", Some(whole[..whole.len() - 12].to_owned()), "cannot be used: waveform::read_ngspice_raw"),
        ("copy result.raw", Some(whole.repeat(2)), "has 2 plots instead of one"),
        ("copy result.raw", Some(whole.replace("5e-01", "nan")), "not a finite number"),
        ("copy result.raw", Some("not a raw file\n".to_owned()), "cannot be used"),
    ];
    for (script, raw, expected) in cases {
        bench.beside("ngspice.run", script);
        if let Some(raw) = &raw {
            bench.beside("result.raw", raw);
        }
        let reason = bench.refusal(&seconds(60));
        assert!(reason.contains(expected), "{script:?}: {reason}");
        fs::remove_dir_all(bench.workdir()).expect("the run's folder");
    }
}

#[test]
fn a_refused_result_comes_with_the_log() {
    // The end of a real log is about the time and memory that ngspice took.
    let bench = Bench::ngspice("say Warning: v1: something odd\nflood 2000\nsay Total DRAM available = 1 MB\ncopy result.raw");
    bench.beside("result.raw", &raw(&[0.0, 5e-9]));
    let reason = bench.refusal(&seconds(60));
    assert!(reason.contains("covers 0e0 to 5e-9"), "{reason}");
    assert!(reason.contains(&format!("its output is in {}\n  Warning: v1: something odd\n", bench.workdir().join("tool.log").display())), "{reason}");
    assert!(reason.ends_with("\n  Total DRAM available = 1 MB"), "{reason}");
}

#[test]
fn a_run_that_cannot_start_leaves_no_folder_behind() -> Result<()> {
    let variables = vec![("A=B".to_owned(), "1".to_owned())];
    let wrong = [
        (RunOptions { timeout: Duration::MAX, ..RunOptions::default() }, "timeout"),
        (RunOptions { environment: variables, ..RunOptions::default() }, "\"A=B\""),
    ];
    for (options, expected) in &wrong {
        let named = |refusal: Option<Refusal>| match refusal {
            Some(Refusal::Invalid { reason, .. }) => assert!(reason.contains(expected), "{reason}"),
            other => panic!("expected invalid options, not {other:?}"),
        };
        let bench = Bench::ngspice("copy result.raw");
        named(detect(Tool::Ngspice, Some(&bench.executable()), options).err());
        named(bench.simulate(options).err());
        assert!(!bench.workdir().exists(), "it would be in the way of the next run");
        let bench = Bench::klayout("report report");
        named(bench.check(options).err());
        assert!(!bench.workdir().exists(), "it would be in the way of the next run");
    }

    let bench = Bench::klayout("report report");
    let tool = bench.detect(Tool::KLayout)?;
    let (gds, deck) = (bench.folder.join("inverter 1.gds"), bench.folder.join("rules.drc"));
    let variables = [("threads".to_owned(), "1\u{0}2".to_owned())];
    let job = DrcJob { gds: &gds, deck: &deck, gds_variable: "input", report_variable: "report", variables: &variables, deck_files: &[] };
    let refused = run_klayout_drc(&tool, &job, &bench.workdir(), &RunOptions::default());
    assert!(matches!(&refused, Err(Refusal::Invalid { reason, .. }) if reason.contains("\"threads\"")), "{refused:?}");
    assert!(!bench.workdir().exists());
    Ok(())
}

/// Windows does not start a program in a folder with such a long path.
#[cfg(windows)]
#[test]
fn a_folder_that_a_program_cannot_run_in_is_named() -> Result<()> {
    let bench = Bench::ngspice("copy result.raw");
    let deep = bench.folder.join("d".repeat(100)).join("e".repeat(100));
    fs::create_dir_all(&deep).expect("a deep folder");
    let netlist = divider();
    let job = NgspiceJob { netlist: &netlist, testbench: "", models: &[], analysis: &transient() };
    let refused = run_ngspice(&bench.detect(Tool::Ngspice)?, &job, &deep.join("run"), &seconds(60));
    let folder = deep.join("run").display().to_string();
    assert!(matches!(&refused, Err(Refusal::Io { reason, .. }) if reason.contains(&folder)), "{refused:?}");
    Ok(())
}

#[test]
fn a_saved_signal_that_ngspice_leaves_out_is_missed() -> Result<()> {
    let bench = Bench::ngspice("copy result.raw");
    let (tool, netlist) = (bench.detect(Tool::Ngspice)?, divider());
    let simulate = |testbench: &str| {
        let job = NgspiceJob { netlist: &netlist, testbench, models: &[], analysis: &transient() };
        let result = run_ngspice(&tool, &job, &bench.workdir(), &seconds(60));
        fs::remove_dir_all(bench.workdir()).expect("the run's folder");
        result
    };
    simulate("V1 in 0 1\n.save v(OUT)")?;
    let refused = simulate("V1 in 0 1\n.save v(out) v(ouT2)");
    assert!(matches!(&refused, Err(Refusal::Tool { reason, .. }) if reason.contains("lacks \"v(out2)\"")), "{refused:?}");
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_crash_names_its_signal() {
    let reason = Bench::ngspice("copy result.raw\nabort").refusal(&seconds(60));
    assert!(reason.contains("ngspice was ended by signal 6"), "{reason}");
}

#[test]
fn a_timeout_ends_the_tool_and_what_it_started() {
    let bench = Bench::ngspice("copy result.raw\nspawn child.txt\nhang");
    let start = Instant::now();
    let reason = bench.refusal(&seconds(4));
    assert!(reason.contains("timed out: it did not finish within 4s"), "{reason}");
    assert!(!reason.contains("still be running"), "{reason}");
    assert!(start.elapsed() < SOON, "{:?}", start.elapsed());
    assert!(!grows(&bench.workdir().join("child.txt"), A_MOMENT), "the child was ended too");
}

#[test]
fn a_cancelled_run_stops_soon_and_says_so() {
    let bench = Bench::ngspice("copy result.raw\nspawn child.txt\nhang");
    let options = seconds(60);
    let cancel: Cancel = options.cancel.clone();
    let child = bench.workdir().join("child.txt");
    let start = Instant::now();
    let reason = thread::scope(|scope| {
        scope.spawn(|| {
            grows(&child, SOON);
            cancel.cancel();
        });
        bench.refusal(&options)
    });
    assert!(reason.contains("ngspice was cancelled"), "{reason}");
    assert!(start.elapsed() < SOON, "{:?}", start.elapsed());
    assert!(!grows(&child, A_MOMENT), "the child was ended too");

    let again = Bench::ngspice("copy result.raw");
    let tool = again.detect(Tool::Ngspice).expect("the tool");
    let netlist = divider();
    let job = NgspiceJob { netlist: &netlist, testbench: "", models: &[], analysis: &transient() };
    let refused = run_ngspice(&tool, &job, &again.workdir(), &options);
    assert!(matches!(refused, Err(Refusal::Tool { reason, .. }) if reason.contains("cancelled before it started")));
}

#[test]
fn a_run_cancelled_while_its_last_output_arrives_is_no_result() {
    // The tool is done, but the process it started still has its output open.
    let bench = Bench::ngspice("copy result.raw\nspawn child.txt");
    let options = seconds(60);
    let child = bench.workdir().join("child.txt");
    let result = thread::scope(|scope| {
        scope.spawn(|| {
            grows(&child, SOON);
            thread::sleep(Duration::from_millis(500));
            options.cancel.cancel();
            fs::write(bench.workdir().join("stop"), "").expect("the sign to stop");
        });
        bench.simulate(&options)
    });
    assert!(matches!(&result, Err(Refusal::Tool { reason, .. }) if reason.contains("ngspice was cancelled")), "{result:?}");
}

#[test]
fn a_process_left_behind_does_not_hold_up_the_caller() {
    let bench = Bench::ngspice("copy result.raw\nspawn child.txt");
    // A run that waited for the child to end would be a result. How long this takes depends on how busy the computer is.
    let reason = bench.refusal(&seconds(60));
    assert!(reason.contains("left a process running that still had its output open"), "{reason}");
    // Windows has no way to find it once its parent is gone, and the refusal says so.
    assert_eq!(reason.contains("may still be running"), cfg!(windows), "{reason}");
    let child = bench.workdir().join("child.txt");
    assert_eq!(grows(&child, if cfg!(windows) { SOON } else { A_MOMENT }), cfg!(windows));
    fs::write(bench.workdir().join("stop"), "").expect("the sign to stop");
    while grows(&child, A_MOMENT) {}
}

#[test]
fn a_flood_of_output_neither_blocks_nor_hides_an_error() -> Result<()> {
    let options = RunOptions { max_log_bytes: 1000, ..seconds(60) };
    let bench = Bench::ngspice("say start\nflood 3000000\ncopy result.raw\nsay end");
    let (_, run) = bench.simulate(&options)?;
    assert!(run.log.len() < 1100 && run.log.starts_with("start") && run.log.trim_end().ends_with("end"), "{}", run.log);
    assert!(run.log.contains(&format!("\n[SiliconCraft left out {} bytes of output here]\n", run.log_bytes_omitted)));
    assert!((2_999_000..3_000_100).contains(&run.log_bytes_omitted), "{}", run.log_bytes_omitted);

    let bench = Bench::ngspice("flood 3000000\nsay Error: lost in the middle\nflood 3000000\ncopy result.raw");
    let reason = bench.refusal(&options);
    assert!(reason.contains("reported errors") && reason.ends_with("\n  Error: lost in the middle"), "{reason}");
    Ok(())
}

#[test]
fn a_result_that_grows_too_large_ends_the_run() {
    let options = RunOptions { max_output_bytes: 1_000_000, ..seconds(60) };
    let start = Instant::now();
    let reason = Bench::ngspice("grow result.raw\nhang").refusal(&options);
    assert!(reason.contains("grew beyond 1000000 bytes"), "{reason}");
    assert!(start.elapsed() < SOON, "{:?}", start.elapsed());
    // The file may also pass the limit just before the tool exits.
    let bench = Bench::ngspice("copy result.raw");
    let reason = bench.refusal(&RunOptions { max_output_bytes: 10, ..seconds(60) });
    assert!(reason.contains("10 bytes"), "{reason}");
}

#[test]
fn a_tool_that_takes_too_much_memory_is_ended() -> Result<()> {
    let bench = Bench::ngspice("copy result.raw\nfill 200000000\nhang");
    let start = Instant::now();
    let reason = bench.refusal(&RunOptions { max_memory_bytes: 100_000_000, ..seconds(60) });
    assert!(reason.contains("ngspice was stopped, because it took more than 100000000 bytes of memory"), "{reason}");
    assert!(start.elapsed() < SOON, "{:?}", start.elapsed());
    // Less than the limit is no reason to stop.
    let bench = Bench::ngspice("copy result.raw\npause 2500");
    bench.simulate(&RunOptions { max_memory_bytes: 100_000_000, ..seconds(60) })?;
    Ok(())
}

#[test]
fn a_folder_with_something_in_it_is_left_alone() -> Result<()> {
    let bench = Bench::ngspice("copy result.raw");
    fs::create_dir(bench.workdir()).expect("a folder");
    let old = bench.workdir().join("result.raw");
    fs::write(&old, "an older result").expect("a file");
    assert!(matches!(bench.simulate(&seconds(60)), Err(Refusal::Invalid { reason, .. }) if reason.contains("not empty")));
    assert_eq!(fs::read_to_string(&old).expect("the file"), "an older result");
    fs::remove_file(&old).expect("the file is removed");
    bench.simulate(&seconds(60))?;
    assert!(matches!(bench.simulate(&seconds(60)), Err(Refusal::Invalid { .. })), "a run does not reuse the folder of another");
    Ok(())
}

#[test]
fn a_rule_check_returns_its_report_and_a_full_record() -> Result<()> {
    let bench = Bench::klayout("describe seen.txt\nsay Warning: layer 5/0 is empty\nreport report");
    let (report, run) = bench.check(&seconds(60))?;
    assert_eq!(report, bench.workdir().join("report.lyrdb"));
    assert_eq!(fs::read_to_string(&report).expect("the report"), "<report-database/>");
    let path = |name: &str| bench.folder.join(name).display().to_string();
    let expected = [
        "-b".to_owned(),
        "-r".to_owned(),
        path("rules.drc"),
        "-rd".to_owned(),
        format!("input={}", path("inverter 1.gds")),
        "-rd".to_owned(),
        format!("report={}", report.display()),
        "-rd".to_owned(),
        "threads=2".to_owned(),
    ];
    assert_eq!(run.arguments, expected);
    let seen = fs::read_to_string(bench.workdir().join("seen.txt")).expect("the description");
    assert_eq!(seen.lines().filter_map(|line| line.strip_prefix("argument ")).collect::<Vec<_>>(), expected, "the program got them unchanged");
    assert_eq!((run.tool.version.as_str(), run.exit, &run.warnings[..]), ("0.29.7", Exit::Code(0), &["Warning: layer 5/0 is empty".to_owned()][..]));
    assert_eq!(run.inputs.iter().map(|file| file.sha256.as_str()).collect::<Vec<_>>(), [LAYOUT_SHA256, DECK_SHA256]);
    assert_eq!((run.outputs.len(), &run.outputs[0].path), (1, &report));
    Ok(())
}

#[test]
fn a_rule_check_that_went_wrong_has_no_report() {
    let bench = Bench::klayout("");
    let cases = [
        ("report report\nsay ERROR: undefined method", "reported errors"),
        ("report report\nexit 1", "KLayout exited with code 1"),
        ("say done", "did not write report.lyrdb"),
        ("hang", "timed out"),
    ];
    for (script, expected) in cases {
        bench.beside("klayout.run", script);
        let timeout = if script == "hang" { 1 } else { 60 };
        match bench.check(&seconds(timeout)) {
            Err(Refusal::Tool { reason, .. }) => assert!(reason.contains(expected), "{script:?}: {reason}"),
            other => panic!("{script:?} gave {other:?}"),
        }
        fs::remove_dir_all(bench.workdir()).expect("the run's folder");
    }
    bench.beside("klayout.run", "append input\nreport report");
    assert!(
        matches!(bench.check(&seconds(60)), Err(Refusal::Conflict { reason, .. }) if reason.contains("inverter 1.gds changed while KLayout ran"))
    );
}

#[test]
fn a_rule_check_needs_a_deck_and_the_names_of_its_variables() -> Result<()> {
    let bench = Bench::klayout("report report");
    let tool = bench.detect(Tool::KLayout)?;
    let (gds, deck) = (bench.folder.join("inverter 1.gds"), bench.folder.join("rules.drc"));
    let job = DrcJob { gds: &gds, deck: &deck, gds_variable: "input", report_variable: "report", variables: &[], deck_files: &[] };
    let check = |job: DrcJob| run_klayout_drc(&tool, &job, &bench.workdir(), &RunOptions::default());
    let twice = [("input".to_owned(), "x".to_owned())];
    let missing = [bench.folder.join("missing.rb")];
    assert!(matches!(check(DrcJob { deck: &gds, ..job }), Err(Refusal::Unsupported { reason, .. }) if reason.contains("not a .drc")));
    for name in ["", "$input", "in put", "a=b", "1st"] {
        assert!(matches!(check(DrcJob { gds_variable: name, ..job }), Err(Refusal::Invalid { .. })), "{name:?}");
    }
    assert!(matches!(check(DrcJob { variables: &twice, ..job }), Err(Refusal::Invalid { reason, .. }) if reason.contains("twice")));
    assert!(matches!(check(DrcJob { gds: &bench.folder, ..job }), Err(Refusal::Invalid { .. })));
    assert!(matches!(check(DrcJob { deck_files: &missing, ..job }), Err(Refusal::Io { .. })));
    assert!(!bench.workdir().exists(), "a refused job leaves nothing behind");
    let recorded = [bench.beside("common.rb", "deck")];
    assert_eq!(check(DrcJob { deck_files: &recorded, ..job })?.1.inputs[2].sha256, DECK_SHA256);
    Ok(())
}
