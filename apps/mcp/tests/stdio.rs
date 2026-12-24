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
    let without = "engine::Session::open_with_pdk does not support this: the project was made without a PDK package, and one cannot be added \
                   later. To work with a package, make a new project with it: siliconcraft-cli new <new folder> --pdk <package folder>\n";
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
