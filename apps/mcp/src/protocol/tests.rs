//! The protocol without a design behind it.
//!
//! Adapted from `crates/mcp-server/src/tests.rs` of SolidCraft (tangency-labs/solidcraft, revision
//! 6fc7c8262cbb9e9fc5b3a422383a502256fde73f), MIT OR Apache-2.0, copyright 2026 SolidCraft
//! contributors. SiliconCraft keeps the cases of the methods it serves, and adds those of the
//! lifecycle, the deeper argument check and tools that are switched off.

use std::io::{BufReader, Cursor, Read};

use serde_json::{Map, Value, json};

use super::schema::nearest;
use super::server::{INVALID_PARAMS, INVALID_REQUEST, MAX_BATCH, METHOD_NOT_FOUND, PARSE_ERROR};
use super::{Effect, Info, MAX_EXACT, Server, Tools, check, exact_integer, object, text_result, tool};

/// `echo` and `level`, with nothing behind them, and `erase`, which is switched off.
struct Echo {
    definitions: Vec<Value>,
    calls: Vec<Value>,
    clients: Vec<String>,
}

impl Echo {
    fn new() -> Self {
        let echo = object(json!({"text": {"type": "string"}}), &["text"]);
        let level = object(json!({"level": {"type": "string", "enum": ["low", "high"]}}), &[]);
        let definitions = vec![tool("echo", "Say `text` back.", echo, Effect::ReadOnly), tool("level", "Set the level.", level, Effect::Changes)];
        Self { definitions, calls: Vec::new(), clients: Vec::new() }
    }
}

impl Tools for Echo {
    fn instructions(&self) -> String {
        "Echo test tools.".into()
    }
    fn list(&self) -> &[Value] {
        &self.definitions
    }
    fn withheld(&self, name: &str) -> Option<String> {
        (name == "erase").then(|| "start with --erase".into())
    }
    fn connected(&mut self, client: &str) {
        self.clients.push(client.into());
    }
    fn call(&mut self, name: &str, arguments: &Map<String, Value>) -> Value {
        self.calls.push(json!({"name": name, "arguments": arguments}));
        text_result(arguments.get("text").and_then(Value::as_str).unwrap_or_default().into(), false)
    }
}

const INFO: Info = Info { name: "echo", title: "Echo", version: "1.0.0", max_line: 1 << 16 };

fn initialize() -> Value {
    json!({"jsonrpc": "2.0", "id": "init", "method": "initialize", "params": {"protocolVersion": "2025-03-26", "clientInfo": {"name": " tester "}}})
}

fn call(id: usize, name: &str, arguments: &Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": arguments}})
}

fn ping(id: usize) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "ping"})
}

/// Serve raw input through a reader with a tiny buffer, so that lines and characters are split.
fn serve_bytes(input: impl Read) -> (Server<Echo>, Vec<Value>) {
    let mut output = Vec::new();
    let mut server = Server::new(INFO, Echo::new());
    server.serve(BufReader::with_capacity(7, input), &mut output).unwrap();
    assert!(output.is_empty() || output.ends_with(b"\n"));
    let replies = String::from_utf8(output).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    (server, replies)
}

fn serve(lines: &[Value]) -> (Server<Echo>, Vec<Value>) {
    serve_bytes(Cursor::new(lines.iter().map(|line| format!("{line}\r\n")).collect::<String>()))
}

fn codes(replies: &[Value]) -> Vec<i64> {
    replies.iter().map(|reply| reply["error"]["code"].as_i64().unwrap_or_default()).collect()
}

#[test]
fn a_listed_tool_is_served_after_the_client_says_who_it_is() {
    let initialized = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    let list = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"});
    let (server, replies) = serve(&[initialize(), initialized, list, call(3, "echo", &json!({"text": "hi"}))]);
    assert_eq!(replies.len(), 3, "the notification gets no reply: {replies:?}");
    assert_eq!(
        replies[0]["result"],
        json!({
            "protocolVersion": "2025-03-26",
            "capabilities": {"tools": {"listChanged": false}},
            "serverInfo": {"name": "echo", "title": "Echo", "version": "1.0.0"},
            "instructions": "Echo test tools.",
        })
    );
    let hints = |index: usize| replies[1]["result"]["tools"][index]["annotations"].clone();
    assert_eq!(hints(0), json!({"readOnlyHint": true, "destructiveHint": false, "openWorldHint": false}));
    assert_eq!(hints(1), json!({"readOnlyHint": false, "destructiveHint": true, "openWorldHint": false}));
    assert_eq!(replies[2], json!({"jsonrpc": "2.0", "id": 3, "result": {"content": [{"type": "text", "text": "hi"}]}}));
    assert_eq!(server.tools().calls, [json!({"name": "echo", "arguments": {"text": "hi"}})]);
    assert_eq!(server.tools().clients, ["tester"]);
}

#[test]
fn tools_need_one_initialize_with_a_client_name() {
    let nameless = |params: Value| json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": params});
    let mut other = initialize();
    other["params"]["clientInfo"]["name"] = json!("someone else");
    let lines = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
        call(2, "echo", &json!({"text": "hi"})),
        nameless(Value::Null),
        nameless(json!([])),
        nameless(json!({"clientInfo": {"name": "  "}})),
        nameless(json!({"clientInfo": {"name": 7}})),
        nameless(json!({"clientInfo": {"name": "x".repeat(101)}})),
        ping(3),
        initialize(),
        other,
        call(4, "level", &Value::Null),
    ];
    let (server, replies) = serve(&lines);
    let no_name = [INVALID_PARAMS; 5];
    assert_eq!(codes(&replies), [&[INVALID_REQUEST; 2][..], &no_name, &[0, 0, INVALID_REQUEST, 0]].concat(), "{replies:?}");
    assert_eq!(server.tools().clients, ["tester"], "the name in the audit log cannot change later");
    let longest = "é".repeat(100);
    assert_eq!(serve(&[nameless(json!({"clientInfo": {"name": longest}}))]).0.tools().clients, [longest]);
    assert_eq!(server.tools().calls, [json!({"name": "level", "arguments": {}})]);
}

/// Arguments that break the schema are a tool error, which the model sees. An unknown tool or method
/// is a protocol error, and a tool that is switched off says how to switch it on.
#[test]
fn only_a_listed_tool_with_matching_arguments_runs() {
    let list_as_arguments = json!({"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {"name": "echo", "arguments": [1]}});
    let (server, replies) = serve(&[
        initialize(),
        call(1, "echo", &json!({})),
        call(2, "echo", &json!({"text": 3})),
        call(3, "echo", &json!({"text": "a", "txet": true})),
        call(4, "erase", &json!({"nonsense": 1})),
        call(5, "ehco", &json!({})),
        list_as_arguments,
        json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call"}),
        json!({"jsonrpc": "2.0", "id": 8, "method": "x".repeat(1000)}),
        json!({"jsonrpc": "2.0", "id": 9, "method": "resources/list"}),
    ]);
    let problem = |index: usize| -> Value {
        assert_eq!(replies[index]["result"]["isError"], true, "{replies:?}");
        serde_json::from_str(replies[index]["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
    };
    let invalid = |message: &str| json!({"error": {"kind": "invalid_arguments", "message": message}});
    assert_eq!(problem(1), invalid("the call is missing the required argument `text`"));
    assert_eq!(problem(2), invalid("`text` must be text, not the number 3"));
    assert_eq!(problem(3), invalid("the call does not take `txet` (did you mean `text`?); it takes: text"));
    assert_eq!(problem(4), json!({"error": {"kind": "not_permitted", "message": "start with --erase"}}));
    let expected = [INVALID_PARAMS, INVALID_PARAMS, INVALID_PARAMS, METHOD_NOT_FOUND, METHOD_NOT_FOUND];
    assert_eq!(codes(&replies[5..]), expected, "{replies:?}");
    assert_eq!(replies[5]["error"]["message"], "unknown tool `ehco` (did you mean `echo`?)");
    assert_eq!(replies[8]["error"]["message"], format!("method `{}...` not found", "x".repeat(64)));
    assert!(server.tools().calls.is_empty());
}

/// Oversized lines, bad UTF-8, bad JSON and deep nesting are answered, and the server goes on.
#[test]
fn hostile_lines_are_answered_and_serving_goes_on() {
    let max_line = INFO.max_line;
    let mut input = vec![b'x'; max_line + 1];
    input.extend_from_slice(b"\n\xff\xfe\n{not json\n[]\n\n   \n3\n{\"id\":1e999}\n");
    input.extend_from_slice("[".repeat(max_line).as_bytes());
    // An accepted line of exactly the longest length, and a last one without a newline.
    let longest = ping(8).to_string();
    input.extend_from_slice(format!("\n{longest}{}\n{}", " ".repeat(max_line - longest.len()), ping(9)).as_bytes());
    let (_, replies) = serve_bytes(Cursor::new(input));
    let expected = [INVALID_REQUEST, PARSE_ERROR, PARSE_ERROR, INVALID_REQUEST, INVALID_REQUEST, PARSE_ERROR, PARSE_ERROR, 0, 0];
    assert_eq!(codes(&replies), expected, "{replies:?}");
    assert!(replies[..7].iter().all(|reply| reply["id"].is_null()));
    assert_eq!((&replies[7]["id"], &replies[8]["id"]), (&json!(8), &json!(9)));
}

/// A line that never ends is read without keeping it.
#[test]
fn an_endless_line_is_refused_in_bounded_space() {
    let endless = std::io::repeat(b'[').take(3 * INFO.max_line as u64).chain(Cursor::new(format!("\n{}\n", ping(1))));
    let (_, replies) = serve_bytes(endless);
    assert_eq!(codes(&replies), [INVALID_REQUEST, 0]);
    assert_eq!(replies[0]["error"]["message"], "the message is longer than the limit of 65536 bytes");
}

#[test]
fn batches_answer_their_requests_up_to_the_limit() {
    let notification = json!({"jsonrpc": "2.0", "method": "notifications/progress"});
    let batch = |pings: usize| Value::Array((0..pings).map(ping).chain([notification.clone()]).collect());
    let (_, replies) = serve(&[batch(2), json!([notification]), batch(MAX_BATCH - 1), batch(MAX_BATCH)]);
    assert_eq!(replies.len(), 3, "a batch of notifications gets no reply");
    assert_eq!(replies[0], json!([{"jsonrpc": "2.0", "id": 0, "result": {}}, {"jsonrpc": "2.0", "id": 1, "result": {}}]));
    assert_eq!(replies[1].as_array().unwrap().len(), MAX_BATCH - 1);
    assert_eq!(replies[2]["error"], json!({"code": INVALID_REQUEST, "message": "a batch holds at most 16 messages"}));
}

#[test]
fn a_response_we_never_asked_for_is_ignored() {
    let (_, replies) = serve(&[json!({"jsonrpc": "2.0", "id": 1, "result": {}}), json!({"jsonrpc": "2.0", "id": 1, "error": {}}), json!({"id": 2})]);
    assert_eq!(codes(&replies), [INVALID_REQUEST]);
    assert_eq!(replies[0]["id"], 2);
}

/// MCP allows only string and integer request ids. Another one could not be matched to its reply.
#[test]
fn a_request_whose_id_is_not_a_string_or_an_integer_is_refused_unrun() {
    let ids = [Value::Null, json!(1.5), json!(true), json!([1]), json!({"a": 1})];
    let lines: Vec<Value> = ids.iter().map(|id| json!({"jsonrpc": "2.0", "id": id, "method": "ping"})).collect();
    let (_, replies) = serve(&lines);
    assert_eq!(codes(&replies), [INVALID_REQUEST; 5]);
    assert!(replies.iter().all(|reply| reply["id"].is_null()));
    let (_, replies) = serve(&[json!({"jsonrpc": "2.0", "id": u64::MAX, "method": "ping"}), json!({"jsonrpc": "2.0", "id": "", "method": "ping"})]);
    assert_eq!((&replies[0]["id"], &replies[1]["id"]), (&json!(u64::MAX), &json!("")));
}

#[test]
fn an_unknown_protocol_version_gets_ours() {
    for (asked, answered) in [("2024-11-05", "2024-11-05"), ("2025-06-18", "2025-06-18"), ("1999-01-01", "2025-06-18")] {
        let mut request = initialize();
        request["params"]["protocolVersion"] = json!(asked);
        let (_, replies) = serve(&[request]);
        assert_eq!(replies[0]["result"]["protocolVersion"], answered);
    }
}

fn verdict(schema: &Value, value: &Value) -> String {
    let schema = object(json!({"value": schema}), &[]);
    let arguments = json!({ "value": value });
    check(&schema, arguments.as_object().unwrap()).err().unwrap_or_default()
}

/// Every keyword the check knows, with a value on each side of it, and where the message points.
#[test]
fn the_argument_check_covers_every_keyword_at_every_depth() {
    let range = json!({"type": "integer", "minimum": -2, "maximum": 5});
    for good in [json!(-2), json!(5), json!(5.0), json!(-0.0)] {
        assert_eq!(verdict(&range, &good), "", "{good}");
    }
    for bad in [json!(-3), json!(6), json!(1.5), json!(1e300), json!(u64::MAX)] {
        assert_eq!(verdict(&range, &bad), format!("`value` must be a whole number from -2 to 5, not the number {bad}"));
    }
    let name = json!({"type": "string", "minLength": 1, "maxLength": 3, "pattern": super::NAME_PATTERN});
    assert_eq!(verdict(&name, &json!("éèê")), "", "lengths are in characters");
    assert_eq!(verdict(&name, &json!("")), "`value` must have at least 1 character(s), not 0");
    assert_eq!(verdict(&name, &json!("éèêé")), "`value` must have at most 3 character(s), not 4");
    assert!(verdict(&name, &json!(" a")).starts_with("`value` must match the pattern"));
    assert!(verdict(&json!({"type": "string", "pattern": "unknown"}), &json!("a")).contains("must match"), "an unknown pattern refuses");
    let file = json!({"type": "string", "pattern": super::GDS_FILE_PATTERN});
    for good in ["a.gds", "_top-1.2_final.gds", "a..gds", &format!("{}.gds", "x".repeat(96))] {
        assert_eq!(verdict(&file, &json!(good)), "", "{good}");
    }
    let bad = ["", ".gds", "a.GDS", "a.gds ", "a.gds\n", "../a.gds", "a/b.gds", "a\\b.gds", "c:a.gds", "a:b.gds", "-a.gds", "é.gds", "a.gds\0"];
    for bad in bad.map(str::to_owned).into_iter().chain([format!("{}.gds", "x".repeat(97))]) {
        assert!(verdict(&file, &json!(bad)).contains("must match the pattern"), "{bad}");
    }
    let list = json!({"type": "array", "items": range, "minItems": 1, "maxItems": 2});
    assert_eq!(verdict(&list, &json!([])), "`value` must have at least 1 item(s), not 0");
    assert_eq!(verdict(&list, &json!([1, 2, 3])), "`value` must have at most 2 item(s), not 3");
    assert_eq!(verdict(&list, &json!([1, "2"])), "`value[1]` must be a whole number, not the text \"2\"");
    let mut one_of = object(json!({"a": list, "b": object(json!({"flag": {"type": "boolean"}}), &["flag"])}), &[]);
    one_of["minProperties"] = json!(1);
    one_of["maxProperties"] = json!(1);
    assert_eq!(verdict(&one_of, &json!({"b": {"flag": true}})), "");
    assert_eq!(verdict(&one_of, &json!({"a": [[]]})), "`value.a[0]` must be a whole number, not the list []");
    assert_eq!(verdict(&one_of, &json!({"b": {}})), "`value.b` is missing the required argument `flag`");
    assert_eq!(verdict(&one_of, &json!({"b": {"flag": "true"}})), "`value.b.flag` must be true or false, not the text \"true\"");
    assert_eq!(verdict(&one_of, &json!({})), "`value` must have at least 1 of: a, b, not 0");
    assert_eq!(verdict(&one_of, &json!({"a": [1], "b": {"flag": true}})), "`value` must have at most 1 of: a, b, not 2");
    let either = json!({"anyOf": [{"type": "string", "enum": ["x", "y"]}, range, {"type": "null"}]});
    for good in [json!("x"), json!(3), Value::Null] {
        assert_eq!(verdict(&either, &good), "");
    }
    assert_eq!(verdict(&either, &json!("z")), "`value` must be one of [\"x\",\"y\"], not the text \"z\"");
    assert_eq!(verdict(&either, &json!([])), "`value` must be text or a whole number or null, not the list []");
    let turns = json!({"type": "integer", "minimum": 0, "maximum": 270, "enum": [0, 90, 180, 270]});
    assert_eq!(
        (verdict(&turns, &json!(90.0)), verdict(&turns, &json!(45)).as_str()),
        (String::new(), "`value` must be one of [0,90,180,270], not the number 45")
    );
    assert!(verdict(&json!({}), &json!(1)).contains("something else"), "a schema without a type accepts nothing");
    assert!(verdict(&json!({"type": "null"}), &json!("x".repeat(10_000))).len() < 200, "a refusal does not repeat a long value");
}

#[test]
fn whole_numbers_are_those_that_floating_point_keeps() {
    let exact = [json!(MAX_EXACT), json!(-MAX_EXACT), json!(MAX_EXACT as f64)];
    assert_eq!(exact.each_ref().map(exact_integer), [Some(MAX_EXACT), Some(-MAX_EXACT), Some(MAX_EXACT)]);
    for bad in [json!(MAX_EXACT + 1), json!(-MAX_EXACT - 1), json!(i64::MIN), json!(u64::MAX), json!(9_007_199_254_740_992.0), json!(0.5), json!("1")]
    {
        assert_eq!(exact_integer(&bad), None, "{bad}");
    }
}

#[test]
fn a_misspelt_name_suggests_the_only_one_near_it() {
    let names = ["view_id", "shape_id", "layer_id"];
    assert_eq!(nearest("veiw_id", &names), Some("view_id"));
    assert_eq!(nearest("Shape_ID", &names), Some("shape_id"));
    for far in ["", "x", "id", "geometry", &"view_id".repeat(1000)] {
        assert_eq!(nearest(far, &names), None, "{far:.20}");
    }
    assert_eq!(nearest("aa", &["ab", "ac"]), None, "two are equally near");
}
