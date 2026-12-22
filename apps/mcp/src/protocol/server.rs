//! JSON-RPC 2.0 framing, the MCP lifecycle and the tool methods.
//!
//! Ported from `crates/mcp-server/src/server.rs` and `content.rs` of SolidCraft
//! (tangency-labs/solidcraft, revision 6fc7c8262cbb9e9fc5b3a422383a502256fde73f), MIT OR Apache-2.0,
//! copyright 2026 SolidCraft contributors. Changes for SiliconCraft:
//!
//! - Only tools remain. HTTP, resources, prompts, completions, images, progress and cancellation are
//!   left out.
//! - A client must send `initialize`, with its name, before it can use tools, and only once. The audit
//!   log records that name.
//! - Arguments that break a tool's schema are a tool error, so the model that wrote them sees why.
//! - A tool that exists but is switched off says how to switch it on.
//! - A batch holds at most 16 messages, and an error quotes at most 64 characters of the input.

use std::io::{BufRead, ErrorKind, Write};

use serde_json::{Map, Value, json};

use super::schema::{check, nearest, shown};

/// The newest protocol revision we speak. A client that asks for one we don't know is offered this.
pub const PROTOCOL_VERSION: &str = "2025-06-18";
pub const SUPPORTED_VERSIONS: &[&str] = &[PROTOCOL_VERSION, "2025-03-26", "2024-11-05"];

pub(super) const PARSE_ERROR: i64 = -32700;
pub(super) const INVALID_REQUEST: i64 = -32600;
pub(super) const METHOD_NOT_FOUND: i64 = -32601;
pub(super) const INVALID_PARAMS: i64 = -32602;

/// Most messages in one JSON-RPC batch, so that one line in cannot ask for an endless line out.
pub(super) const MAX_BATCH: usize = 16;

/// The longest client name, in characters. It is repeated in every audit entry.
const MAX_CLIENT_NAME: usize = 100;

/// An app's tools, served by [`Server`].
pub trait Tools {
    /// What every client is told at `initialize`.
    fn instructions(&self) -> String;
    /// The definition of every tool a client may call now ([`super::tool`]).
    fn list(&self) -> &[Value];
    /// How to switch on a tool that exists but is not listed. `None` if there is no such tool.
    fn withheld(&self, name: &str) -> Option<String>;
    /// A client said who it is. Called once, before any tool runs.
    fn connected(&mut self, client: &str);
    /// Run a listed tool with arguments that match its schema. A failure is a result with `isError`.
    fn call(&mut self, name: &str, arguments: &Map<String, Value>) -> Value;
}

/// Who the server says it is at `initialize`, and the longest request line it reads.
#[derive(Clone, Copy, Debug)]
pub struct Info {
    pub name: &'static str,
    pub title: &'static str,
    pub version: &'static str,
    /// Longest accepted request line, in bytes. A longer one is refused in bounded space.
    pub max_line: usize,
}

/// An MCP server over the app's [`Tools`].
pub struct Server<T: Tools> {
    info: Info,
    tools: T,
    initialized: bool,
}

/// A tool result of one text block, flagged as an error when `is_error`. The model sees the text of
/// an error too, because it is still a result and not a JSON-RPC error.
pub fn text_result(text: String, is_error: bool) -> Value {
    let mut result = json!({"content": [{"type": "text", "text": text}]});
    if is_error {
        result["isError"] = json!(true);
    }
    result
}

fn refused(kind: &str, message: &str) -> Value {
    text_result(json!({"error": {"kind": kind, "message": message}}).to_string(), true)
}

fn error(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message.into()}})
}

/// A valid MCP `RequestId`: a string or an integer, not a fraction, a boolean or null.
fn is_request_id(value: &Value) -> bool {
    value.is_string() || value.is_i64() || value.is_u64()
}

/// One message read from a newline-delimited stream by [`read_message`].
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Incoming {
    /// A line to handle, without its newline.
    Line(String),
    /// A line refused unread (too long, not UTF-8): the error reply to send for it.
    Refused(String),
}

/// Read the next line of newline-delimited JSON-RPC from `input`; `None` once it closes. A line
/// longer than `max_line` is consumed in bounded space, so a client cannot exhaust memory by
/// sending an arbitrarily long request without a newline. An unterminated last line counts.
pub(super) fn read_message(input: &mut impl BufRead, max_line: usize) -> std::io::Result<Option<Incoming>> {
    let mut line = Vec::new();
    let mut oversized = false;
    let mut received = false;
    loop {
        let chunk = match input.fill_buf() {
            Ok(chunk) => chunk,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if chunk.is_empty() {
            break;
        }
        let newline = chunk.iter().position(|&byte| byte == b'\n');
        let content = &chunk[..newline.unwrap_or(chunk.len())];
        if !oversized {
            if line.len().saturating_add(content.len()) > max_line {
                oversized = true;
                line = Vec::new();
            } else {
                line.extend_from_slice(content);
            }
        }
        let consumed = content.len() + usize::from(newline.is_some());
        input.consume(consumed);
        received = true;
        if newline.is_some() {
            break;
        }
    }
    if !received {
        return Ok(None);
    }
    if oversized {
        let message = format!("the message is longer than the limit of {max_line} bytes");
        return Ok(Some(Incoming::Refused(error(Value::Null, INVALID_REQUEST, message).to_string())));
    }
    Ok(Some(match String::from_utf8(line) {
        Ok(line) => Incoming::Line(line),
        // Not UTF-8: answer with a parse error and keep serving.
        Err(_) => Incoming::Refused(error(Value::Null, PARSE_ERROR, "parse error: input is not UTF-8").to_string()),
    }))
}

impl<T: Tools> Server<T> {
    pub fn new(info: Info, tools: T) -> Self {
        Self { info, tools, initialized: false }
    }

    pub fn tools(&self) -> &T {
        &self.tools
    }

    /// Serve newline-delimited JSON-RPC until `input` closes. Only protocol messages go to
    /// `output`; diagnostics belong on standard error.
    pub fn serve(&mut self, mut input: impl BufRead, mut output: impl Write) -> std::io::Result<()> {
        while let Some(incoming) = read_message(&mut input, self.info.max_line)? {
            let reply = match incoming {
                Incoming::Line(line) => self.handle_line(&line),
                Incoming::Refused(reply) => Some(reply),
            };
            if let Some(reply) = reply {
                output.write_all(reply.as_bytes())?;
                output.write_all(b"\n")?;
                output.flush()?;
            }
        }
        Ok(())
    }

    /// One line in, at most one line out. Notifications get no reply.
    pub fn handle_line(&mut self, line: &str) -> Option<String> {
        let line = line.trim();
        if line.is_empty() {
            return None;
        }
        let reply = match serde_json::from_str::<Value>(line) {
            Ok(value) => self.handle_value(value),
            Err(e) => Some(error(Value::Null, PARSE_ERROR, format!("parse error: {e}"))),
        };
        reply.map(|reply| reply.to_string())
    }

    /// One parsed JSON-RPC message or batch in, at most one JSON-RPC reply out.
    fn handle_value(&mut self, value: Value) -> Option<Value> {
        match value {
            Value::Array(batch) if batch.is_empty() => Some(error(Value::Null, INVALID_REQUEST, "empty batch")),
            Value::Array(batch) if batch.len() > MAX_BATCH => {
                Some(error(Value::Null, INVALID_REQUEST, format!("a batch holds at most {MAX_BATCH} messages")))
            }
            Value::Array(batch) => {
                let replies: Vec<Value> = batch.into_iter().filter_map(|message| self.handle(&message)).collect();
                (!replies.is_empty()).then_some(Value::Array(replies))
            }
            message => self.handle(&message),
        }
    }

    fn handle(&mut self, message: &Value) -> Option<Value> {
        let Value::Object(fields) = message else {
            return Some(error(Value::Null, INVALID_REQUEST, "message must be an object"));
        };
        let id = fields.get("id");
        // MCP: a request id is a string or an integer, never null. The client could not match a reply to
        // another id, so the request is refused unrun.
        let known_id = id.filter(|id| is_request_id(id)).cloned().unwrap_or(Value::Null);
        let Some(method) = fields.get("method").and_then(Value::as_str) else {
            // A response to a request of ours (we send none) or junk.
            if fields.contains_key("result") || fields.contains_key("error") {
                return None;
            }
            return Some(error(known_id, INVALID_REQUEST, "missing `method`"));
        };
        // Every notification a client can send is about something this server does not do in parallel.
        id?;
        if known_id.is_null() {
            return Some(error(Value::Null, INVALID_REQUEST, "`id` must be a string or an integer"));
        }
        Some(match self.request(method, fields.get("params").unwrap_or(&Value::Null)) {
            Ok(result) => json!({"jsonrpc": "2.0", "id": known_id, "result": result}),
            Err((code, message)) => error(known_id, code, message),
        })
    }

    fn request(&mut self, method: &str, params: &Value) -> Result<Value, (i64, String)> {
        match method {
            "ping" => Ok(json!({})),
            "initialize" => self.initialize(params),
            "tools/list" | "tools/call" if !self.initialized => Err((INVALID_REQUEST, "send `initialize` first".into())),
            "tools/list" => Ok(json!({"tools": self.tools.list()})),
            "tools/call" => self.call(params),
            _ => Err((METHOD_NOT_FOUND, format!("method `{}` not found", shown(method)))),
        }
    }

    fn initialize(&mut self, params: &Value) -> Result<Value, (i64, String)> {
        if self.initialized {
            return Err((INVALID_REQUEST, "this connection is already initialized".into()));
        }
        let name = params["clientInfo"]["name"].as_str().map(str::trim).unwrap_or_default();
        if !(1..=MAX_CLIENT_NAME).contains(&name.chars().count()) {
            let message = format!("`clientInfo.name` must have 1 to {MAX_CLIENT_NAME} characters: the audit log names the client");
            return Err((INVALID_PARAMS, message));
        }
        self.tools.connected(name);
        self.initialized = true;
        let asked = params["protocolVersion"].as_str().unwrap_or(PROTOCOL_VERSION);
        let version = if SUPPORTED_VERSIONS.contains(&asked) { asked } else { PROTOCOL_VERSION };
        let Info { name, title, version: server_version, .. } = self.info;
        Ok(json!({
            "protocolVersion": version,
            "capabilities": {"tools": {"listChanged": false}},
            "serverInfo": {"name": name, "title": title, "version": server_version},
            "instructions": self.tools.instructions(),
        }))
    }

    fn call(&mut self, params: &Value) -> Result<Value, (i64, String)> {
        let name = params["name"].as_str().ok_or((INVALID_PARAMS, "missing tool `name`".to_owned()))?;
        let none = Map::new();
        let arguments = match params.get("arguments") {
            None | Some(Value::Null) => &none,
            Some(Value::Object(arguments)) => arguments,
            Some(_) => return Err((INVALID_PARAMS, "`arguments` must be an object".into())),
        };
        let Some(definition) = self.tools.list().iter().find(|tool| tool["name"] == name) else {
            if let Some(reason) = self.tools.withheld(name) {
                return Ok(refused("not_permitted", &reason));
            }
            let names: Vec<&str> = self.tools.list().iter().filter_map(|tool| tool["name"].as_str()).collect();
            let hint = nearest(name, &names).map(|near| format!(" (did you mean `{near}`?)")).unwrap_or_default();
            return Err((INVALID_PARAMS, format!("unknown tool `{}`{hint}", shown(name))));
        };
        if let Err(problem) = check(&definition["inputSchema"], arguments) {
            return Ok(refused("invalid_arguments", &problem));
        }
        Ok(self.tools.call(name, arguments))
    }
}
