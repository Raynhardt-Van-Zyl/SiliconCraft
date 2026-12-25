//! README.md from start to finish: what the page tells a reader to do, in its order and in one folder.

use std::ffi::OsString;
use std::fs::File;

use siliconcraft_netlist::{Dialect, flatten, parse};

use super::schematic::{PDK, write_documented_package};
use super::simulate::{Lab, step, words};
use super::*;

const PAGE: &str = include_str!("../../../../README.md");
const CLI: &str = "cargo run -p siliconcraft-cli -- ";
const SERVER: &str = "cargo run -p siliconcraft-mcp -- ";

/// Commands of the page that the tests do not run, and why. The last ones are in its text and not in a block.
const NOT_RUN: [(&str, &str); 11] = [
    ("git clone https://github.com/Raynhardt-Van-Zyl/SiliconCraft", "needs a network"),
    ("cd SiliconCraft", "is for the shell of the reader"),
    ("cargo build --release", "Cargo has built the programs under test"),
    ("cargo run --release -p siliconcraft-desktop -- ./amplifier --cell Amp --library analog --pdk ./pdks/example/1.0.0", "opens a window"),
    (
        "cargo run --release -p siliconcraft-desktop -- ./amplifier --cell Amp --picture amp.png --size 1600x1000 --area \"-500,-600,1100,1300\"",
        "needs a program that Cargo does not build for these tests; apps/desktop/tests writes pictures",
    ),
    ("cargo test --workspace", "runs these tests"),
    ("cargo run", "is only the start of the commands"),
    ("siliconcraft-cli nets", "is on the page with its arguments too"),
    ("siliconcraft --help", "needs the desktop program"),
    ("cargo add siliconcraft-netlist --git https://github.com/Raynhardt-Van-Zyl/SiliconCraft", "needs a network"),
    ("cargo build --release -p siliconcraft-mcp", "Cargo has built the programs under test"),
];

/// Commands of the page that find something in its example and so end with 2, and what tells the reader so.
const FINDS: [(&str, &str); 3] = [
    ("nets ", "So the example has one, and the command ends with 2."),
    ("off-grid ", "is off the grid, so `off-grid` ends with 2."),
    ("probe ./inverter INV ", "Here there are no wires yet, so the comparison can't tell, and `probe` ends with 2."),
];

/// What the page has for a reader who follows it.
#[derive(Debug, PartialEq)]
enum Step<'a> {
    /// A command of `siliconcraft-cli`.
    Cli(&'a str),
    /// A file of the repository with messages for `siliconcraft-mcp`, and the arguments of that.
    Messages { file: &'a str, args: &'a str },
    /// The folder for the package of docs/pdk-package-format.md.
    Package(&'a str),
    /// The file for the example of docs/lef-abstracts.md.
    Abstracts(&'a str),
    /// A file that is on the page itself.
    Save { file: &'a str, text: &'a str },
    /// What a file holds after the commands above.
    Holds { file: &'a str, text: &'a str },
    /// The measured values of the simulations above.
    Values(&'a str),
    /// Lines of the report of `pex` above.
    Lines(&'a str),
    /// The settings of an MCP client.
    Settings(&'a str),
    /// Rust code that uses `siliconcraft-netlist`.
    Code(&'a str),
}

/// The names in backquotes that follow these words.
fn named<'a>(prose: &'a str, words: &str) -> Vec<&'a str> {
    let parts: Vec<_> = prose.split('`').collect();
    let follows = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ").ends_with(words);
    parts.as_chunks().0.iter().filter(|[before, _]| follows(before)).map(|[_, name]| *name).collect()
}

/// The commands in backquotes in a text, each on one line. A name without arguments is not one.
fn commands(prose: &str) -> impl Iterator<Item = String> {
    let programs = ["cargo", "git", "siliconcraft", "siliconcraft-cli", "siliconcraft-mcp"];
    let spans = prose.split('`').skip(1).step_by(2).map(|span| span.split_whitespace().collect::<Vec<_>>());
    spans.filter(move |words| words.len() > 1 && programs.contains(&words[0])).map(|words| words.join(" "))
}

/// Whether Bash, PowerShell 7 and Windows PowerShell 5.1 read a line as the same words. A backslash at its end, an
/// apostrophe, a dollar sign or a comma outside of quotes are some that they do not. PowerShell also splits `-a.b` and
/// `"a"b` in two, version 5.1 drops `""`, and Git Bash puts its own folder before a path that starts with a slash.
pub(super) fn is_the_same_in_every_shell(line: &str) -> bool {
    let line = format!(" {line} ");
    let known = |text: &str, more: &str| text.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:= ".contains(c) || more.contains(c));
    let word = |word: &str| !word.starts_with('-') || word.starts_with("--") || !word.contains(['.', ':', '=']);
    let plain = |text: &str| known(text, "|") && text.starts_with(' ') && text.ends_with(' ') && text.split(' ').all(word);
    let quoted = |text: &str| known(text, ",()") && !text.is_empty();
    let slashes = line.split('/').rev().skip(1).all(|before| before.ends_with(|c: char| c.is_ascii_alphanumeric() || "-_.".contains(c)));
    let parts: Vec<_> = line.split('"').collect();
    parts.len() % 2 == 1 && slashes && parts.iter().enumerate().all(|(index, part)| if index % 2 == 0 { plain(part) } else { quoted(part) })
}

/// The steps of a page in its order. What the tests neither do nor list is an error, and so is a command that some
/// readers cannot paste.
fn steps(page: &str) -> Result<Vec<Step<'_>>, String> {
    let mut steps = Vec::new();
    let parts: Vec<_> = page.split("```").collect();
    if parts.len() % 2 == 0 {
        return Err("a block without an end".into());
    }
    for (index, part) in parts.iter().enumerate() {
        if index % 2 == 0 {
            let unknown = commands(part).find(|command| NOT_RUN.iter().all(|(listed, _)| listed != command));
            if let Some(command) = unknown.or_else(|| part.contains("cargo run -").then(|| (*part).to_owned())) {
                return Err(format!("a command outside of a block of commands: {command}"));
            }
            steps.extend(named(part, "in the folder").into_iter().map(Step::Package));
            steps.extend(named(part, "LEF abstracts](docs/lef-abstracts.md) as").into_iter().map(Step::Abstracts));
            continue;
        }
        let (language, text) = part.split_once('\n').unwrap_or((part, ""));
        let before = parts[index - 1].trim_end().rsplit("\n\n").next().unwrap_or_default().trim_start();
        let held = before.strip_prefix('`').and_then(|before| before.split_once("` then holds "));
        let step = match (language, named(before, "Save it as").pop(), held) {
            ("sh", ..) => {
                for line in text.lines() {
                    if NOT_RUN.iter().any(|(command, _)| *command == line) {
                        continue;
                    }
                    if !is_the_same_in_every_shell(line) {
                        return Err(format!("shells read this command in different ways: {line}"));
                    }
                    let messages = line.strip_prefix("cat ").and_then(|line| line.split_once(" | "));
                    if let Some(command) = line.strip_prefix(CLI) {
                        steps.push(Step::Cli(command));
                    } else if let Some((file, args)) = messages.and_then(|(file, server)| Some((file, server.strip_prefix(SERVER)?))) {
                        steps.push(Step::Messages { file, args });
                    } else {
                        return Err(format!("a command that this test neither runs nor lists with a reason: {line}"));
                    }
                }
                continue;
            }
            ("spice", Some(file), _) => Step::Save { file, text },
            ("spice", None, Some((file, _))) => Step::Holds { file, text },
            ("text", None, None) if before.ends_with("the reports have these values:") => Step::Values(text),
            ("text", None, None) if before == "These are some lines of the report of `pex`:" => Step::Lines(text),
            ("json", None, None) if before.contains("your client's list of servers") => Step::Settings(text),
            ("rust", None, None) if before.contains("`siliconcraft-netlist`") => Step::Code(text),
            _ => return Err(format!("a block that this test does not know, after {before:?}")),
        };
        steps.push(step);
    }
    Ok(steps)
}

/// Do what the page says with the program that `cli` returns for each command. Returns the commands with their reports.
pub(super) fn follow(lab: &Lab, cli: impl Fn(&str) -> Command) -> Vec<(&'static str, String)> {
    let mut reports = Vec::new();
    let save = |file: &str, text: &str| fs::write(lab.path(file), text).unwrap();
    for step in steps(PAGE).unwrap() {
        match step {
            Step::Cli(command) => {
                let code = if FINDS.iter().any(|(name, _)| command.starts_with(name)) { 2 } else { 0 };
                reports.push((command, lab.run(&mut cli(command), command, code)));
            }
            Step::Messages { file, args } => serve(lab, file, args),
            Step::Package(folder) => {
                assert_eq!(folder, PDK);
                write_documented_package(&lab.0);
            }
            Step::Abstracts(file) => {
                let page: Vec<_> = include_str!("../../../../docs/lef-abstracts.md").split("```lef\n").collect();
                assert_eq!(page.len(), 2, "that page has one example");
                save(file, page[1].split("```").next().unwrap());
            }
            Step::Save { file, text } => save(file, text),
            Step::Holds { file, text } => assert!(lab.read(file).contains(text), "{file} holds {}", lab.read(file)),
            Step::Lines(text) => {
                let (_, report) = reports.iter().rfind(|(command, _)| command.starts_with("pex ")).unwrap();
                let mut found = report.lines();
                assert!(text.lines().all(|line| found.any(|found| found == line)), "{report}\ndoes not have in this order:\n{text}");
            }
            Step::Values(_) | Step::Settings(_) | Step::Code(_) => {}
        }
    }
    reports
}

/// The values that the page shows for its simulations: those of the inverter alone, and those with the wires of its layout.
pub(super) fn shown_values() -> [&'static str; 2] {
    let values = steps(PAGE).unwrap().into_iter().filter_map(|step| if let Step::Values(text) = step { Some(text) } else { None });
    values.collect::<Vec<_>>().try_into().unwrap()
}

/// Pass the messages in a file of the repository on to `siliconcraft-mcp`, and expect that it does all of them and
/// saves.
fn serve(lab: &Lab, file: &str, args: &str) {
    serve_file(lab, &Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(file), args);
}

/// The same with any file.
pub(super) fn serve_file(lab: &Lab, file: &Path, args: &str) {
    let messages = fs::read_to_string(file).unwrap();
    // PowerShell can change other characters on their way to a program. It can also put a byte order mark before the
    // first line, which the server refuses with that line.
    assert!(messages.is_ascii() && messages.lines().next() == Some(""), "the file is ASCII and starts with an empty line");
    let requests = messages.lines().skip(1).map(|line| serde_json::from_str::<Value>(line).unwrap());
    let asked = requests.filter(|request| request.get("id").is_some()).count();

    let mut server = Command::new(std::env::current_exe().unwrap());
    server.args(["--exact", "readme::serve_messages", "--ignored", "--nocapture"]).env("SILICONCRAFT_README_SERVER", args);
    let output = server.current_dir(lab.path("")).stdin(File::open(file).unwrap()).output().unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(output.status.success(), "{text}{}", String::from_utf8_lossy(&output.stderr));
    // The test program writes lines of its own, and can write the start of one before the first answer.
    let answers: Vec<Value> =
        text.lines().filter_map(|line| line.find("{\"id\":").map(|start| serde_json::from_str(&line[start..]).unwrap())).collect();
    assert_eq!(answers.len(), asked, "{text}");
    for answer in &answers {
        assert!(answer.get("error").is_none() && answer["result"].get("isError").is_none(), "{answer}");
    }
    assert!(answers.last().unwrap().to_string().contains("saved_revision"), "{text}");
}

/// `siliconcraft-mcp` for the function above. Cargo builds a program only for the tests of its own package, so this test
/// program takes its place in a process of its own.
#[test]
#[ignore = "started by the test of the page"]
fn serve_messages() {
    if let Ok(args) = std::env::var("SILICONCRAFT_README_SERVER") {
        siliconcraft_mcp::run(&words(&args).into_iter().map(OsString::from).collect::<Vec<_>>()).unwrap();
    }
}

#[test]
fn the_page_works_from_start_to_finish() {
    let lab = Lab(Sandbox::new());
    lab.install("copy result.raw");
    let reports = follow(&lab, |line| {
        if line.contains("amp_step.cir") {
            lab.write("tool 回路/result.raw", &step());
        }
        let mut command = lab.cli();
        command.env("SILICONCRAFT_NGSPICE", lab.ngspice());
        command
    });
    let all = |start: &str| reports.iter().filter(|(command, _)| command.starts_with(start)).collect::<Vec<_>>();
    let one = |start: &str| match all(start)[..] {
        [(command, report)] => (*command, report.as_str()),
        ref found => panic!("{start}: {found:?}"),
    };
    let json = |start: &str| serde_json::from_str::<Value>(one(start).1).unwrap();

    let info = json("info ");
    assert_eq!((&info["name"], &info["libraries"], &info["technology"]["name"]), (&json!("Amplifier"), &json!(["analog"]), &json!("example")));
    let import = json("import-gds ./amplifier ");
    assert_eq!((&import["cells"][0]["name"], &import["not_kept"], &import["warnings"]), (&json!("Amp"), &json!(null), &json!(null)));
    assert_eq!(json("drc ")["unsupported_rules"], json!(["contact.landing"]));
    let (_, nets) = one("nets ");
    assert!(nets.contains("\nFound 1 short(s), 0 open(s) and 0 loose end(s)\n"), "{nets}");
    // The page names the one shape that is off the grid.
    let (snap, _) = one("snap ");
    let (off_grid, report) = one("off-grid ");
    let shape = snap.split_once(" --shape ").unwrap().1;
    assert!(report.contains("\n1 of 26 shape(s) off the 5 nm grid\n") && report.contains(&format!("\n  ID {shape}: ")), "{report}");
    assert!(PAGE.contains(&format!("Shape {shape} of the example is off the grid")));
    lab.run(&mut lab.cli(), off_grid, 0);
    let (_, lvs) = one("lvs ");
    assert!(lvs.contains("\nMatched: 2 device(s) and 4 net(s) correspond\n"), "{lvs}");

    let (_, erc) = one("schematic erc ");
    assert!(erc.contains("ERC passed the checked rules in 1 schematic(s)"), "{erc}");
    // The page shows what is in the file after the title. Flattened, it is the two transistors of an inverter and
    // nothing else.
    let netlist = parse(&lab.read("inverter.cir"), Dialect::Ngspice).unwrap();
    let lock = siliconcraft_engine::Session::open(&lab.path("inverter")).unwrap().summary().unwrap().technology.unwrap();
    assert!(netlist.title.starts_with("* INV, revision ") && netlist.title.ends_with(&format!("PDK example 1.0.0 (SHA-256 {})", lock.sha256)));
    let flat = flatten(&netlist, "INV").unwrap();
    assert_eq!((flat.ports.join(" "), flat.instances.len()), ("A Y VDD VSS".to_owned(), 0));
    let devices: Vec<_> = flat.devices.iter().map(|device| (device.element, device.name.as_str(), device.terminals.join(" "))).collect();
    assert_eq!(devices, [('M', "MN", "Y A VSS VSS".to_owned()), ('M', "MP", "Y A VDD VDD".to_owned())]);
    let sizes = |w: &str| vec![("w".to_owned(), w.to_owned()), ("l".to_owned(), "130n".to_owned())];
    for (device, (model, w)) in flat.devices.iter().zip([("nmos_core_model", "1u"), ("pmos_core_model", "2u")]) {
        assert_eq!((device.model.as_deref(), &device.parameters), (Some(model), &sizes(w)));
    }

    // The page says what the first and the last answer are, and all of them are certain.
    let (_, import) = one("import-gds ./inverter ");
    assert!(import.contains("Amp"), "{import}");
    let probes = all("probe ./inverter Amp ");
    let channel = "from (0, 0) to (130, 1000) nm";
    assert!(PAGE.split_whitespace().collect::<Vec<_>>().join(" ").contains(&format!("the transistor `M_0_0`, with its channel {channel}")));
    let found = format!("  layout: M_0_0 (\"nmos_core\"), channel {}, formed by ", &channel["from ".len()..]);
    for ((command, report), (asked, lines)) in probes.iter().zip([
        ("--instance X1/MN", vec!["Certain: 1 transistor(s) of the layout are this instance and nothing else", "  schematic: X1/MN (\"nmos_core\")"]),
        ("--net Y", vec!["Certain: this is the only net that it can be"]),
        ("--at \"60,500\"", vec!["Certain: everything here has one counterpart", "  schematic: X1/MN (\"nmos_core\")", "  schematic: A"]),
    ]) {
        assert!(command.ends_with(asked), "{command}");
        assert!(lines.iter().all(|line| report.lines().any(|found| found == *line)), "{report}");
        assert!(asked == "--net Y" || report.lines().any(|line| line.starts_with(&found)), "{report}");
    }
    assert_eq!(probes.len(), 3);

    let (_, placed) = one("place-layout ");
    assert!(placed.starts_with("Placed the layout of 2 instance(s) of cell \"INV\" in library \"work\", now at revision "), "{placed}");
    let (_, found) = one("probe ./inverter INV ");
    assert!(found.contains("\nThe cell that was placed for it is \"MN\", within (0, 0) to (470, 1620) nm\n"), "{found}");

    // The stand-in for ngspice gives other values than those of the page, for the same measurements in the same units.
    let simulations = all("simulate ");
    let [shown, shown_with_wires] = shown_values();
    let mut shown = shown.lines();
    assert_eq!(simulations.len(), 4);
    for ((command, report), (corner, section)) in simulations.iter().zip([("typical", "tt"), ("slow", "ss")]) {
        assert!(report.contains(&format!("Corner \"{corner}\": section \"{section}\"")), "{report}");
        assert!(lab.read(&format!("inverter_{corner}.csv")).starts_with("v(v-sweep),v(in),v(out),i(vdd)\n0.0,0.0,1.8,"));
        assert!(report.contains("ERC passed the checked rules"), "{report}");
        assert_eq!(shown.next(), Some(corner));
        for line in shown.by_ref().take(command.matches("--measure").count()) {
            let ((name, _), (_, unit)) = (line.split_once(" = ").unwrap(), line.rsplit_once(' ').unwrap());
            assert!(command.contains(&format!("--measure \"{}\"", name.trim())), "{line}: {command}");
            let same = |found: &str| found.starts_with(&format!("{name} = ")) && found.ends_with(&format!(" {unit}"));
            assert!(report.lines().any(same), "{line}: {report}");
        }
    }
    assert_eq!(shown.next(), None);

    // The wires of the layout, whose values are calculated by hand. The gate has 70,200 nm2 and 1,400 nm beside active, and the
    // metal on it 20,560 nm2 and 674 nm. The output has 140,000 nm2 and 4,140 nm, and the supply 371,450 nm2 and 8,170 nm.
    let mut shown = shown_with_wires.lines();
    for ((command, report), (name, says)) in
        simulations[2..].iter().zip([("without wires", "Without the capacitance of wires"), ("with wires", "With wire capacitance to the substrate")])
    {
        assert_eq!(shown.next(), Some(name));
        let ((measure, _), (_, asked)) = (shown.next().unwrap().split_once(" = ").unwrap(), command.split_once("--measure ").unwrap());
        assert!(asked.starts_with(&format!("\"{}\"", measure.trim())), "{command}");
        assert!(report.lines().any(|line| line.starts_with(says)) && report.contains(&format!("\n{measure} = ")), "{report}");
    }
    assert_eq!(shown.next(), None);
    lab.run(lab.cli().env("SILICONCRAFT_NGSPICE", lab.ngspice()), &format!("{} --run-folder wires", simulations[3].0), 0);
    let circuit = lab.read("wires/circuit.cir");
    let mut capacitors: Vec<_> = circuit.lines().filter(|line| line.starts_with('C')).collect();
    capacitors.sort_unstable();
    assert_eq!(capacitors, ["C.A.1 A VSS 0.1048024f", "C.VDD.1 VDD VSS 0.341658f", "C.Y.1 Y VSS 0.1712f", "CL out 0 1f"]);
    let (_, pex) = one("pex ");
    assert!(pex.contains("\nAdded to the circuit: 3 capacitor(s) with 0.618 fF together"), "{pex}");
    assert!(lab.read("amp.spef").contains("\n*D_NET *2 0.1048024\n"), "{}", lab.read("amp.spef"));
}

#[test]
fn the_other_blocks_and_the_list_of_this_test_are_up_to_date() {
    for (command, reason) in NOT_RUN {
        let in_text = PAGE.split("```").step_by(2).flat_map(commands).any(|found| found == command);
        assert!(in_text || PAGE.lines().any(|line| line == command), "the page has no command {command}, which {reason}");
        assert!(is_the_same_in_every_shell(&command.replace("https://", "")), "shells read this command in different ways: {command}");
    }
    let steps = steps(PAGE).unwrap();
    let text = PAGE.split_whitespace().collect::<Vec<_>>().join(" ");
    for (name, notice) in FINDS {
        assert!(steps.iter().any(|step| matches!(step, Step::Cli(command) if command.starts_with(name))), "{name}");
        assert!(text.contains(notice), "the page does not say that `{name}` ends with 2");
    }
    let settings = steps.iter().find_map(|step| if let Step::Settings(text) = step { Some(*text) } else { None });
    let settings: Value = serde_json::from_str(settings.unwrap()).unwrap();
    let args = settings["mcpServers"]["siliconcraft"]["args"].as_array().unwrap();
    let args: Vec<_> = args.iter().map(|arg| OsString::from(arg.as_str().unwrap())).collect();
    let siliconcraft_mcp::Request::Serve(options) = siliconcraft_mcp::parse_args(&args).unwrap() else { panic!("{args:?} serves nothing") };
    assert!(!options.edit && options.exports.is_none() && options.pdk.is_some(), "the page says that such an agent changes nothing");
    // The crate has the same code in its own documentation, where a test runs it as a function that returns a result. The
    // hidden line there is what a reader has to add.
    let code = steps.iter().find_map(|step| if let Step::Code(text) = step { Some(*text) } else { None });
    let documentation: Vec<_> = include_str!("../../../../crates/netlist/src/lib.rs").lines().map_while(|line| line.strip_prefix("//!")).collect();
    let documentation: Vec<_> = documentation.iter().map(|line| line.strip_prefix(' ').unwrap_or(line)).collect();
    assert!(documentation.join("\n").contains(&format!("```\n{}# Ok::<(), Refusal>(())\n```\n", code.unwrap())));
    assert!(PAGE.contains("returns `Result<(), Refusal>` and ends with `Ok(())`:\n\n```rust\n"));
}

#[test]
fn a_page_with_something_that_the_test_does_not_do_is_an_error() {
    let commands = |lines: &str| format!("Text.\n\n```sh\n{lines}\n```\n");
    let new = "cargo run -p siliconcraft-cli -- new ./chip";
    assert_eq!(steps(&commands(&format!("{new}\ncd SiliconCraft"))), Ok(vec![Step::Cli("new ./chip")]));
    assert_eq!(
        steps(&commands("cat ./a.jsonl | cargo run -p siliconcraft-mcp -- ./chip")),
        Ok(vec![Step::Messages { file: "./a.jsonl", args: "./chip" }])
    );
    assert_eq!(steps("Save it as `./a.cir`:\n\n```spice\n.end\n```\n"), Ok(vec![Step::Save { file: "./a.cir", text: ".end\n" }]));
    assert_eq!(steps("`a.cir` then holds this:\n\n```spice\n.end\n```\n"), Ok(vec![Step::Holds { file: "a.cir", text: ".end\n" }]));
    for (page, reason) in [
        (commands("siliconcraft-cli new ./chip"), "neither runs nor lists"),
        (commands("cargo run --release -p siliconcraft-cli -- new ./chip"), "neither runs nor lists"),
        (commands("cat ./a.jsonl | cargo run -p siliconcraft-cli -- new ./chip"), "neither runs nor lists"),
        (commands(&format!("{new} \\\n  --json")), "different ways"),
        (commands(&format!("{new} --name 'A chip'")), "different ways"),
        (commands(&format!("{new} --name \"A chip")), "different ways"),
        (commands(&format!("{new} --name \"$HOME\"")), "different ways"),
        (commands("cargo run -p siliconcraft-cli -- schematic wire ./chip INV 0,300 400,300"), "different ways"),
        (commands(&format!("{new} --name \"\"")), "different ways"),
        (commands(&format!("{new} --name \"A\"chip")), "different ways"),
        (commands(&format!("{new} -n.a")), "different ways"),
        (commands(&format!("{new} --pdk /pdks/example")), "different ways"),
        (commands(&format!("{new} --pdk \"/pdks/example\"")), "different ways"),
        (format!("Text.\n\n```powershell\n{new}\n```\n"), "does not know"),
        (format!("Text.\n\n```\n{new}\n```\n"), "does not know"),
        (format!("Text.\n\n```sh\n{new}\n"), "without an end"),
        (format!("Type `{new}`."), "outside of a block"),
        ("Type `cargo run --release -p siliconcraft-cli -- new ./chip`.".into(), "outside of a block"),
        (format!("Type this:\n\n    {new}\n"), "outside of a block"),
        ("Type `siliconcraft-cli\nnew ./chip`.".into(), "a block of commands: siliconcraft-cli new ./chip"),
        ("The program `siliconcraft-cli` is new. Type `cargo clean`.".into(), "a block of commands: cargo clean"),
        ("Text.\n\n```text\nPassed\n```\n".into(), "does not know"),
        ("Text.\n\n```spice\n.end\n```\n".into(), "does not know"),
    ] {
        let found = steps(&page);
        assert!(matches!(&found, Err(error) if error.contains(reason)), "{page}: {found:?}");
    }
}
