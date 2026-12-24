//! The real server as a client runs it: a child process that is spoken to over pipes.

#![allow(clippy::unwrap_used)]

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use siliconcraft_engine::Session;

struct Sandbox(PathBuf);

impl Sandbox {
    /// A folder with an empty project in `chip` and an empty folder `out`.
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!("siliconcraft-mcp-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir(&path).unwrap();
        fs::create_dir(path.join("out")).unwrap();
        Session::create(&path.join("chip"), "Chip", None).unwrap();
        Self(path)
    }

    /// Write the package of docs/pdk-package-format.md to `process`, and create a project for it in `amplifier`.
    fn add_amplifier(&self) {
        let package = self.0.join("process");
        fs::create_dir_all(package.join("models")).unwrap();
        for (fence, comment) in [("```toml\n", "# "), ("```spice\n", "* ")] {
            for block in include_str!("../../../docs/pdk-package-format.md").split(fence).skip(1) {
                let text = block.split("```").next().unwrap();
                let name = text.lines().next().and_then(|line| line.strip_prefix(comment)).unwrap();
                fs::write(package.join(name), text).unwrap();
            }
        }
        Session::create(&self.0.join("amplifier"), "Amplifier", Some(&package)).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_siliconcraft-mcp"));
        command.current_dir(&self.0).args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        command
    }

    /// Start a server that ends before it reads anything.
    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn connect(&self, args: &[&str]) -> Connection {
        let mut child = self.command(args).spawn().unwrap();
        let (input, output) = (child.stdin.take(), BufReader::new(child.stdout.take().unwrap()));
        Connection { child, input, output, id: 0 }
    }

    fn saved_libraries(&self) -> Vec<String> {
        Session::open(&self.0.join("chip")).unwrap().summary().unwrap().libraries
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Connection {
    child: Child,
    /// `None` once the client has closed it.
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    id: u64,
}

impl Connection {
    fn write(&mut self, bytes: &[u8]) {
        let input = self.input.as_mut().unwrap();
        input.write_all(bytes).unwrap();
        input.flush().unwrap();
    }

    fn send(&mut self, line: &[u8]) {
        self.write(line);
        self.write(b"\n");
    }

    /// The next line the server writes. All of them have to be protocol messages.
    fn receive(&mut self) -> Value {
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        let message: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(message["jsonrpc"], "2.0", "{line}");
        message
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let request = json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params});
        self.send(request.to_string().as_bytes());
        let reply = self.receive();
        assert_eq!(reply["id"], self.id);
        reply
    }

    fn initialize(&mut self) {
        let client = json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test client", "version": "1"}});
        let reply = self.request("initialize", client);
        assert_eq!(reply["result"]["serverInfo"]["name"], "siliconcraft-mcp");
        self.send(br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    }

    fn call(&mut self, tool: &str, arguments: Value) -> Value {
        let reply = self.request("tools/call", json!({"name": tool, "arguments": arguments}));
        serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    /// Close the input, as a client does that disconnects. The server has to end by itself, with
    /// nothing more on standard output.
    fn disconnect(self) -> String {
        let Self { mut child, input, mut output, .. } = self;
        // The server only ends when its input does.
        drop(input);
        let (mut rest, mut diagnostics) = (String::new(), String::new());
        output.read_to_string(&mut rest).unwrap();
        child.stderr.take().unwrap().read_to_string(&mut diagnostics).unwrap();
        assert!(child.wait().unwrap().success(), "{diagnostics}");
        assert_eq!(rest, "");
        diagnostics
    }
}

/// From an empty project to a saved layout and a GDSII file, by an agent that only follows IDs.
#[test]
fn an_agent_draws_saves_and_exports_a_cell() {
    let sandbox = Sandbox::new();
    let mut agent = sandbox.connect(&["chip", "--edit", "--export-dir", "out"]);
    agent.initialize();
    let tools = agent.request("tools/list", json!({}));
    assert!(tools["result"]["tools"].as_array().unwrap().iter().any(|tool| tool["name"] == "layout.create_shape"));

    let project = agent.call("project.inspect", json!({}));
    assert_eq!((&project["edits_allowed"], &project["exports_allowed"]), (&json!(true), &json!(true)));
    let mut revision = project["revision"].clone();
    let mut edit = |tool: &str, mut arguments: Value| {
        arguments["base_revision"] = revision.clone();
        let answer = agent.call(tool, arguments);
        revision = answer["revision"].clone();
        answer["created"][0]["id"].clone()
    };
    let library = edit("library.create", json!({"name": "pads"}));
    let cell = edit("library.create_cell", json!({"library_id": library, "name": "PAD"}));
    let view = edit("cell.add_view", json!({"cell_id": cell, "kind": "layout"}));
    let square = json!({"rect": {"min_nm": [0, 0], "max_nm": [100, 100]}});
    edit("layout.create_shape", json!({"view_id": view, "layer_id": 11, "geometry": square}));
    let stale = agent.call("project.save", json!({"base_revision": 0}));
    assert_eq!((&stale["error"]["kind"], &stale["revision"]), (&json!("conflict"), &json!(4)));
    assert!(sandbox.saved_libraries().is_empty());
    assert_eq!(agent.call("project.save", json!({"base_revision": 4}))["saved_revision"], 4);
    let layers = json!([{"layer_id": 11, "gds_layer": 5, "gds_datatype": 0}]);
    let export = agent.call("export.write_gds", json!({"cell_id": cell, "file_name": "pad.gds", "layers": layers}));
    assert_eq!(export["bytes"], fs::metadata(sandbox.0.join("out/pad.gds")).unwrap().len());
    let log = agent.call("history.audit_log", json!({}));
    assert_eq!((&log["entry_count"], &log["entries"][3]["origin_name"]), (&json!(4), &json!("test client")));
    assert_eq!(agent.disconnect(), "", "everything is saved, so there is nothing to say");
    assert_eq!(sandbox.saved_libraries(), ["pads"]);
}

/// The commands of the README that draw an inverter and write its netlist to `by_hand.cir`, on a project of
/// their own in `by_hand`.
fn inverter_by_hand(sandbox: &Sandbox) -> String {
    let [project, package, netlist] = ["by_hand", "process", "by_hand.cir"].map(|name| sandbox.0.join(name).to_str().unwrap().to_owned());
    let run = |args: &[&str]| {
        let args: Vec<String> = args.iter().map(|&arg| arg.to_owned()).collect();
        let result = siliconcraft_cli::run(&args);
        assert!(result.is_ok(), "{args:?}: {result:?}");
    };
    let library = ["--library", "work"];
    let with_pdk = ["--library", "work", "--pdk", &package];
    let draw = |action: &str, args: &[&str], options: &[&str]| run(&[&["schematic", action, &project, "INV"], args, options].concat());
    run(&["new", &project, "--pdk", &package]);
    run(&["add-library", &project, "work"]);
    draw("create", &[], &with_pdk);
    draw("device", &["MN", "nmos_core", "--at", "0,0", "--set", "w=1u", "--set", "l=130n"], &with_pdk);
    draw("device", &["MP", "pmos_core", "--at", "0,600", "--set", "w=2u", "--set", "l=130n"], &with_pdk);
    let wires = [["MN.d", "MP.d"], ["MN.g", "MP.g"], ["MP.s", "MP.b"], ["MN.s", "MN.b"], ["0,300", "400,300"], ["-200,300", "-400,300"]];
    wires.iter().for_each(|wire| draw("wire", wire, &library));
    let ports = [["A", "input", "-400,300"], ["Y", "output", "400,300"], ["VDD", "supply", "MP.s"], ["VSS", "ground", "MN.s"]];
    ports.iter().for_each(|port| draw("port", port, &library));
    draw("symbol", &[], &library);
    draw("netlist", &[&netlist], &with_pdk);
    fs::read_to_string(netlist).unwrap()
}

/// From an empty project to a schematic and a layout that match, by an agent that sees nothing but the answers.
#[test]
fn an_agent_draws_an_inverter_and_a_layout_that_matches_it() {
    let sandbox = Sandbox::new();
    sandbox.add_amplifier();
    let by_hand = inverter_by_hand(&sandbox);
    let mut agent = sandbox.connect(&["amplifier", "--pdk", "process", "--edit", "--export-dir", "out"]);
    agent.initialize();
    let mut revision = agent.call("project.inspect", json!({}))["revision"].clone();
    let mut edit = |agent: &mut Connection, tool: &str, mut arguments: Value| {
        arguments["base_revision"] = revision.clone();
        let answer = agent.call(tool, arguments);
        assert!(answer.get("error").is_none(), "{answer}");
        revision = answer["revision"].clone();
        answer
    };
    let library = edit(&mut agent, "library.create", json!({"name": "work"}))["created"][0]["id"].clone();

    // The agent learns where the pins are from the placed devices, and draws the rest from there.
    let created = edit(&mut agent, "schematic.create", json!({"library_id": library, "cell_name": "INV"}));
    let (cell, schematic) = (created["cell_id"].clone(), created["view_id"].clone());
    let place = |device: &str, name: &str, offset: [i64; 2], width: &str| {
        let parameters = json!([{"name": "w", "value": width}, {"name": "l", "value": "130n"}]);
        json!({"schematic.place_device": {"device": device, "name": name, "offset": offset, "parameters": parameters}})
    };
    let edits = json!([place("nmos_core", "MN", [0, 0], "1u"), place("pmos_core", "MP", [0, 600], "2u")]);
    let placed = edit(&mut agent, "schematic.commit_edits", json!({"view_id": schematic, "label": "Place the transistors", "edits": edits}));
    let pin = |instance: usize, pin: usize| placed["objects"][instance]["pins"][pin]["at"].as_array().unwrap().iter().map(|v| v.as_i64().unwrap());
    assert_eq!(placed["objects"][0]["pins"][0]["pin"], "d");
    let middle = |a: Vec<i64>, b: Vec<i64>| [a[0], i64::midpoint(a[1], b[1])];
    let drain = middle(pin(0, 0).collect(), pin(1, 0).collect());
    let gate = middle(pin(0, 1).collect(), pin(1, 1).collect());
    let (output, input) = ([drain[0] + 400, drain[1]], [gate[0] - 200, gate[1]]);
    let wire = |from: Value, to: Value| json!({"schematic.draw_wire": {"from": from, "to": to}});
    let port = |name: &str, direction: &str, at: Value| json!({"schematic.add_port": {"name": name, "direction": direction, "at": at}});
    let edits = json!([
        wire(json!("MN.d"), json!("MP.d")),
        wire(json!("MN.g"), json!("MP.g")),
        wire(json!("MP.s"), json!("MP.b")),
        wire(json!("MN.s"), json!("MN.b")),
        wire(json!(drain), json!(output)),
        wire(json!(gate), json!(input)),
        port("A", "input", json!(input)),
        port("Y", "output", json!(output)),
        port("VDD", "supply", json!("MP.s")),
        port("VSS", "ground", json!("MN.s")),
        {"schematic.generate_symbol": {}},
    ]);
    let wired = edit(&mut agent, "schematic.commit_edits", json!({"view_id": schematic, "label": "Wire the inverter", "edits": edits}));
    assert_eq!((&wired["ports_in_order"], &wired["nets"][0]["pins"]), (&json!(["A", "Y", "VDD", "VSS"]), &json!(["MN.d", "MP.d"])));

    let erc = agent.call("verification.run_erc", json!({"view_id": schematic}));
    assert_eq!((&erc["status"], &erc["violation_count"]), (&json!("passed_checked_rules"), &json!(0)));
    // The same steps by the CLI give the same text, with the revision and the PDK in its title.
    let netlist = agent.call("schematic.get_netlist", json!({"view_id": schematic}));
    assert!(by_hand.contains("MP Y A VDD VDD pmos_core_model w=2u l=130n"), "{by_hand}");
    assert_eq!(netlist["text"].as_str().unwrap(), by_hand);
    let export = agent.call("export.write_netlist", json!({"view_id": schematic, "file_name": "inv.cir"}));
    assert_eq!(export["bytes"], by_hand.len());
    assert_eq!(fs::read_to_string(sandbox.0.join("out/inv.cir")).unwrap(), by_hand);

    // An NMOS of 1000 by 130 nm under a PMOS of 2000 by 130 nm, each with a tap.
    let layout = edit(&mut agent, "cell.add_view", json!({"cell_id": cell, "kind": "layout"}))["created"][0]["id"].clone();
    let shape = |layer: u32, geometry: Value| json!({"layout.create_shape": {"view_id": layout, "layer_id": layer, "geometry": geometry}});
    let rect = |layer: u32, [x0, y0, x1, y1]: [i64; 4]| shape(layer, json!({"rect": {"min_nm": [x0, y0], "max_nm": [x1, y1]}}));
    let label = |layer: u32, at: [i64; 2], text: &str| shape(layer, json!({"label": {"at_nm": at, "text": text}}));
    let commands = json!([
        rect(1, [0, 1600, 330, 3600]),
        rect(1, [0, 0, 330, 1000]),
        rect(2, [100, -20, 230, 3620]),
        rect(3, [-30, -30, 360, 1030]),
        rect(4, [-30, 1570, 360, 3630]),
        rect(5, [-240, 1450, 1000, 3900]),
        rect(1, [500, 50, 600, 150]),
        rect(4, [470, 20, 630, 180]),
        rect(1, [500, 1650, 600, 1750]),
        rect(3, [470, 1620, 630, 1780]),
        rect(11, [0, -200, 900, -100]),
        rect(11, [0, -200, 60, 60]),
        rect(11, [540, -200, 580, 100]),
        rect(11, [0, 3700, 900, 3760]),
        rect(11, [0, 3560, 60, 3760]),
        rect(11, [540, 1700, 580, 3760]),
        rect(11, [270, 0, 330, 3600]),
        rect(10, [20, 20, 40, 40]),
        rect(10, [550, 60, 570, 80]),
        rect(10, [20, 3570, 40, 3590]),
        rect(10, [550, 1710, 570, 1730]),
        rect(10, [290, 100, 310, 120]),
        rect(10, [290, 1800, 310, 1820]),
        label(11, [300, -150], "VSS"),
        label(11, [300, 3730], "VDD"),
        label(11, [300, 1300], "Y"),
        label(2, [165, 1300], "A"),
    ]);
    let drawn = edit(&mut agent, "transaction.commit", json!({"label": "Draw the layout", "commands": commands}));
    let nets = agent.call("verification.extract_nets", json!({"view_id": layout, "show": "nets"}));
    let names: Vec<_> = nets["nets"].as_array().unwrap().iter().flat_map(|net| net["names"].as_array().unwrap()).collect();
    assert_eq!(names.len(), 4, "{nets}");
    // Diffusion conducts under a gate here, so the output shorts to both supplies. Only the comparison knows transistors.
    assert_eq!((&nets["short_count"], &nets["open_count"]), (&json!(1), &json!(0)));
    let compare = json!({"view_id": layout, "schematic_view_id": schematic});
    let matching = agent.call("verification.run_lvs", compare.clone());
    assert_eq!((&matching["status"], &matching["matched"], &matching["problems"]), (&json!("matched"), &json!(true), &json!([])), "{matching}");
    // The file that the CLI wrote says the same.
    let from_text = agent.call("verification.run_lvs", json!({"view_id": layout, "netlist": by_hand, "top": "INV"}));
    assert_eq!(from_text["matched"], true);

    // One edge moves by 100 nm. The match is stale at once, and the next comparison names the transistor on both sides.
    let narrower = json!({"rect": {"min_nm": [0, 1700], "max_nm": [330, 3600]}});
    let change = json!({"view_id": layout, "shape_id": drawn["created"][0]["id"], "geometry": narrower});
    edit(&mut agent, "layout.set_shape_geometry", change);
    let status = agent.call("verification.get_status", json!({"view_id": layout}));
    let lvs = status["checks"].as_array().unwrap().iter().find(|check| check["tool"] == "verification.run_lvs").unwrap();
    assert_eq!((&lvs["status"], &lvs["status_when_checked"]), (&json!("stale"), &json!("matched")));
    let differing = agent.call("verification.run_lvs", compare);
    assert_eq!((&differing["status"], &differing["matched"], &differing["difference_count"]), (&json!("mismatched"), &json!(false), &json!(1)));
    let difference = &differing["problems"][0];
    assert_eq!((&difference["parameter"], &difference["layout"], &difference["other"]), (&json!("w"), &json!("1900n"), &json!("2u")));
    assert_eq!(difference["devices"][0]["other"], "MP");
    assert_eq!(difference["layout_places"][0]["channel"]["bounds"], json!({"min_nm": [100, 1700], "max_nm": [230, 3600]}));

    edit(&mut agent, "project.save", json!({}));
    assert_eq!(agent.disconnect(), "");
    let saved = Session::open(&sandbox.0.join("amplifier")).unwrap();
    assert!(saved.find_schematic("work", "INV").is_ok() && saved.find_layout("work", "INV").is_ok());
}

/// Unsaved edits end with the connection, and the person who started the server can read that.
#[test]
fn unsaved_edits_are_lost_when_the_client_disconnects() {
    let sandbox = Sandbox::new();
    let mut agent = sandbox.connect(&["--edit", "chip"]);
    agent.initialize();
    let answer = agent.call("library.create", json!({"name": "draft", "base_revision": 0}));
    assert_eq!(answer["unsaved_changes"], true);
    assert!(agent.disconnect().contains("What is not saved is lost"));
    assert!(sandbox.saved_libraries().is_empty());
}

/// A client that closes every pipe at once, standard error included, does not make the server fail.
#[test]
fn a_client_that_closes_standard_error_does_not_break_the_server() {
    let sandbox = Sandbox::new();
    let mut agent = sandbox.connect(&["chip", "--edit"]);
    agent.initialize();
    agent.call("library.create", json!({"name": "draft", "base_revision": 0}));
    drop(agent.child.stderr.take());
    agent.input = None;
    assert!(agent.child.wait().unwrap().success());
}

#[test]
fn a_server_is_read_only_unless_it_is_started_for_editing() {
    let sandbox = Sandbox::new();
    let mut agent = sandbox.connect(&["chip"]);
    agent.initialize();
    let answer = agent.call("library.create", json!({"name": "draft", "base_revision": 0}));
    assert_eq!(answer["error"]["kind"], "not_permitted");
    let project = agent.call("project.inspect", json!({}));
    assert_eq!((&project["edits_allowed"], &project["exports_allowed"]), (&json!(false), &json!(false)));
    assert_eq!(agent.disconnect(), "");
    assert!(sandbox.saved_libraries().is_empty());
}

#[test]
fn hostile_input_is_answered_and_the_server_goes_on() {
    let sandbox = Sandbox::new();
    let mut agent = sandbox.connect(&["chip"]);
    assert_eq!(agent.request("tools/call", json!({"name": "project.inspect"}))["error"]["code"], -32600);
    agent.initialize();
    let deep = [b"{\"id\":1,\"method\":".to_vec(), vec![b'['; 100_000]].concat();
    let lines: [(&[u8], i64); 6] = [
        (&vec![b'x'; 2 * 1024 * 1024], -32600),
        (b"\xc3\x28", -32700),
        (&deep, -32700),
        (b"{\"id\":1,\"method\":\"ping\",\"params\":1e999}", -32700),
        (b"[]", -32600),
        (b"\"tools/call\"", -32600),
    ];
    for (line, code) in lines {
        agent.send(line);
        assert_eq!(agent.receive()["error"]["code"], code);
    }
    assert_eq!(agent.request("tools/call", json!({"name": "simulation.run"}))["error"]["code"], -32602);
    assert_eq!(agent.request("prompts/list", json!({}))["error"]["code"], -32601);
    for arguments in
        [json!({"cell_id": 1e300}), json!({"cell_id": "1"}), json!({"cell_id": [[[]]]}), json!({"cell_id": 1, "path": "/etc"}), json!({})]
    {
        assert_eq!(agent.call("cell.inspect", arguments)["error"]["kind"], "invalid_arguments");
    }
    assert_eq!(agent.request("ping", Value::Null)["result"], json!({}));
    // The last request has no newline, and is still answered before the server ends.
    agent.write(br#"{"jsonrpc":"2.0","id":"last","method":"ping"}"#);
    agent.input = None;
    assert_eq!(agent.receive()["id"], "last");
    assert_eq!(agent.disconnect(), "");
}

/// The version is no part of the protocol, so the program ends without waiting for what a client sends.
#[test]
fn the_version_is_printed_in_place_of_serving() {
    let sandbox = Sandbox::new();
    for args in [&["--version"][..], &["chip", "--edit", "--version"], &["nowhere", "--version", "--help", "--bogus"]] {
        let mut program = sandbox.command(args).spawn().unwrap();
        // Open and empty, as in a terminal. A program that reads it does not end.
        let input = program.stdin.take();
        let started = Instant::now();
        while program.try_wait().unwrap().is_none() {
            if started.elapsed() > Duration::from_secs(60) {
                program.kill().unwrap();
                panic!("{args:?}: the program waits for its input");
            }
            sleep(Duration::from_millis(10));
        }
        drop(input);
        let output = program.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{args:?}");
        assert_eq!(String::from_utf8(output.stdout).unwrap(), concat!("siliconcraft-mcp ", env!("CARGO_PKG_VERSION"), "\n"), "{args:?}");
        assert!(output.stderr.is_empty(), "{args:?}");
    }
}

/// The person who starts the server with a package that does not fit reads why, and no client is served.
#[test]
fn a_package_that_the_project_was_not_made_with_is_refused_before_serving() {
    let sandbox = Sandbox::new();
    let package = |name: &str, version: &str| {
        let folder = sandbox.0.join(name);
        fs::create_dir(&folder).unwrap();
        let manifest = format!("schema = 1\nname = 'kit'\nversion = '{version}'\nprocess = 'Test process'\ngrid_nm = 5\n");
        fs::write(folder.join("pdk.toml"), manifest).unwrap();
        let layer = "[[layers]]\nid = 4\nname = 'metal1'\ngds_layer = 5\ngds_datatype = 0\npurpose = 'drawing'\nconducting = true\n";
        fs::write(folder.join("layers.toml"), layer).unwrap();
        folder
    };
    Session::create(&sandbox.0.join("bound"), "Bound", Some(&package("kit", "1.0"))).unwrap();
    package("newer", "1.1");
    let without = "engine::Session::open_with_pdk does not support this: the project has no PDK package. Add one with siliconcraft-cli \
                   add-package <project folder> --pdk <package folder>\n";
    for (args, reason) in [
        (["chip", "--pdk", "kit"], without),
        (["bound", "--pdk", "newer"], "and newer holds another one, \"kit\" version \"1.1\" (SHA-256 "),
        (["bound", "--pdk", "out"], "out has no pdk.toml"),
    ] {
        let output = sandbox.run(&args);
        let message = String::from_utf8(output.stderr).unwrap();
        assert!(output.status.code() == Some(1) && message.contains(reason), "{args:?}: {message}");
        assert!(output.stdout.is_empty());
    }
    // Starting it does not add the package either.
    assert!(!sandbox.0.join("chip/technology.lock").exists());
}

/// A server that cannot start says why on standard error and writes nothing on standard output.
#[test]
fn a_bad_command_line_or_project_is_refused_before_serving() {
    let sandbox = Sandbox::new();
    fs::write(sandbox.0.join("file"), "").unwrap();
    let cases: [(&[&str], &str); 13] = [
        (&[], "a project folder is required"),
        (&["--edit"], "a project folder is required"),
        (&["chip", "chip"], "a server has one project"),
        (&["chip", "--eddit"], "unknown option"),
        (&["chip", "--pdk"], "needs a folder"),
        (&["chip", "--pdk", "--version"], "needs a folder"),
        (&["chip", "--export-dir", "--edit"], "needs a folder"),
        (&["chip", "--export-dir", ""], "needs a folder"),
        (&["chip", "--export-dir", "out", "--export-dir", "out"], "more than once"),
        (&["chip", "--export-dir", "missing"], "missing"),
        (&["chip", "--export-dir", "file"], "is not a folder"),
        (&["out"], "is not a SiliconCraft project"),
        (&["--", "--edit"], "is not a SiliconCraft project"),
    ];
    for (args, reason) in cases {
        let output = sandbox.run(args);
        let message = String::from_utf8(output.stderr).unwrap();
        assert!(!output.status.success() && message.contains(reason), "{args:?}: {message}");
        assert!(output.stdout.is_empty());
    }
    for option in ["--help", "-h"] {
        let help = sandbox.run(&["chip", option]);
        assert!(help.status.success() && help.stdout.is_empty());
        let help = String::from_utf8(help.stderr).unwrap();
        assert!(help.contains("--export-dir") && help.contains("siliconcraft-mcp --version"), "{help}");
    }
}
