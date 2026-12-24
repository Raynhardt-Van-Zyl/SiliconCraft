//! Tool definitions (MCP `Tool`: name, description, input schema, annotations) and the check of a
//! call's arguments against the definition it was listed with.
//!
//! Ported from `crates/mcp-server/src/schema.rs` of SolidCraft (tangency-labs/solidcraft, revision
//! 6fc7c8262cbb9e9fc5b3a422383a502256fde73f), MIT OR Apache-2.0, copyright 2026 SolidCraft
//! contributors. Changes for SiliconCraft:
//!
//! - [`check`] covers every keyword the schemas use, at every depth, where the original checked the
//!   types and enums of the top level. A refusal names the place.
//! - What the schema refuses is refused: null does not stand for an absent argument, and the text
//!   `"true"` is not a boolean.
//! - The effects of a tool are told apart by whether it only adds something or can replace it.
//! - Hints for SolidCraft's own tools and the prompt checks are left out.

use serde_json::{Map, Value, json};

/// The largest whole number every JSON client can hold: many read numbers as 64-bit floating point.
pub const MAX_EXACT: i64 = (1 << 53) - 1;

/// Text without spaces around it, as the design database requires of names.
pub const NAME_PATTERN: &str = r"^\S([\s\S]*\S)?$";
/// A plain file name that ends in `.gds`: no folders, drives or streams.
pub const GDS_FILE_PATTERN: &str = r"^[A-Za-z0-9_][A-Za-z0-9_.-]{0,95}\.gds$";
/// The same for `.cir`.
pub const NETLIST_FILE_PATTERN: &str = r"^[A-Za-z0-9_][A-Za-z0-9_.-]{0,95}\.cir$";

/// A pattern a schema may use, with the check it stands for.
type Pattern = (&'static str, fn(&str) -> bool);
pub const PATTERNS: [Pattern; 3] =
    [(NAME_PATTERN, is_trimmed), (GDS_FILE_PATTERN, |text| is_plain_file(text, ".gds")), (NETLIST_FILE_PATTERN, |text| is_plain_file(text, ".cir"))];

fn is_trimmed(text: &str) -> bool {
    !text.is_empty() && text.trim() == text
}

fn is_plain_file(text: &str, extension: &str) -> bool {
    let word = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'_';
    text.strip_suffix(extension).is_some_and(|stem| {
        stem.len() <= 96 && stem.as_bytes().first().is_some_and(word) && stem.bytes().all(|byte| word(&byte) || b".-".contains(&byte))
    })
}

/// What a tool may do, for the client's approval prompts (MCP tool annotations). Clients that
/// auto-approve on these hints must not be told less than the truth.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Only looks.
    ReadOnly,
    /// Adds something and leaves everything else as it is.
    Adds,
    /// Changes, removes or replaces something.
    Changes,
}

/// A tool's definition, its annotations from `effect`.
pub fn tool(name: &str, description: &str, schema: Value, effect: Effect) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": schema,
        "annotations": {
            "readOnlyHint": effect == Effect::ReadOnly,
            "destructiveHint": effect == Effect::Changes,
            "openWorldHint": false,
        },
    })
}

/// An object schema with these `properties`, the `required` ones, and no other keys.
pub fn object(properties: Value, required: &[&str]) -> Value {
    let mut schema = json!({"type": "object", "properties": properties, "additionalProperties": false});
    if !required.is_empty() {
        schema["required"] = json!(required);
    }
    schema
}

/// The whole number a JSON number stands for, if a client that reads numbers as floating point sees
/// the same one. JSON Schema counts `5.0` as the integer 5.
pub fn exact_integer(value: &Value) -> Option<i64> {
    let whole = value.as_i64().or_else(|| value.as_f64().filter(|v| v.fract() == 0.0 && v.abs() <= MAX_EXACT as f64).map(|v| v as i64));
    whole.filter(|v| v.unsigned_abs() <= MAX_EXACT.unsigned_abs())
}

/// Check `arguments` against a tool's input schema: missing and unknown keys, types, ranges, lengths,
/// enums and patterns, at every depth. The message names the first problem and where it is.
pub fn check(schema: &Value, arguments: &Map<String, Value>) -> Result<(), String> {
    check_fields(schema, arguments).map_err(
        |Mismatch { path, problem }| {
            if path.is_empty() { format!("the call {problem}") } else { format!("`{path}` {problem}") }
        },
    )
}

/// What is wrong, and the way there from the value that was checked.
struct Mismatch {
    path: String,
    problem: String,
}

impl Mismatch {
    fn new(problem: impl Into<String>) -> Self {
        Self { path: String::new(), problem: problem.into() }
    }

    fn inside(mut self, step: &str) -> Self {
        let separator = if self.path.is_empty() || self.path.starts_with('[') { "" } else { "." };
        self.path = format!("{step}{separator}{}", self.path);
        self
    }
}

fn check_value(schema: &Value, value: &Value) -> Result<(), Mismatch> {
    if let Some(options) = schema["anyOf"].as_array() {
        // Report what is wrong with the option that the value was probably meant to be.
        let mut closest = None;
        for option in options {
            match check_value(option, value) {
                Ok(()) => return Ok(()),
                Err(problem) if has_type(option, value) => closest = Some(problem),
                Err(_) => {}
            }
        }
        let kinds: Vec<&str> = options.iter().map(kind_name).collect();
        return Err(closest.unwrap_or_else(|| Mismatch::new(format!("must be {}, not {}", kinds.join(" or "), described(value)))));
    }
    if !has_type(schema, value) {
        return Err(Mismatch::new(format!("must be {}, not {}", kind_name(schema), described(value))));
    }
    if let Some(allowed) = schema["enum"].as_array()
        && !allowed.iter().any(|option| option == value || exact_integer(option).is_some_and(|option| Some(option) == exact_integer(value)))
    {
        return Err(Mismatch::new(format!("must be one of {}, not {}", schema["enum"], described(value))));
    }
    match value {
        Value::Number(_) => check_range(schema, value),
        Value::String(text) => check_text(schema, text),
        Value::Array(items) => {
            check_count(schema, "minItems", "maxItems", items.len(), "item(s)")?;
            items
                .iter()
                .enumerate()
                .try_for_each(|(i, item)| check_value(&schema["items"], item).map_err(|problem| problem.inside(&format!("[{i}]"))))
        }
        Value::Object(fields) => check_fields(schema, fields),
        Value::Null | Value::Bool(_) => Ok(()),
    }
}

fn check_range(schema: &Value, value: &Value) -> Result<(), Mismatch> {
    let (min, max) = (schema["minimum"].as_i64(), schema["maximum"].as_i64());
    match exact_integer(value) {
        Some(whole) if min.is_none_or(|min| whole >= min) && max.is_none_or(|max| whole <= max) => Ok(()),
        _ => {
            let (min, max) = (min.unwrap_or(-MAX_EXACT), max.unwrap_or(MAX_EXACT));
            Err(Mismatch::new(format!("must be a whole number from {min} to {max}, not {}", described(value))))
        }
    }
}

fn check_text(schema: &Value, text: &str) -> Result<(), Mismatch> {
    check_count(schema, "minLength", "maxLength", text.chars().count(), "character(s)")?;
    match schema["pattern"].as_str() {
        Some(pattern) if !PATTERNS.iter().any(|&(known, matches)| known == pattern && matches(text)) => {
            Err(Mismatch::new(format!("must match the pattern {pattern}, and {} does not", described(&json!(text)))))
        }
        _ => Ok(()),
    }
}

fn check_count(schema: &Value, min: &str, max: &str, count: usize, unit: &str) -> Result<(), Mismatch> {
    let count = count as u64;
    if let Some(min) = schema[min].as_u64().filter(|&min| count < min) {
        return Err(Mismatch::new(format!("must have at least {min} {unit}, not {count}")));
    }
    if let Some(max) = schema[max].as_u64().filter(|&max| count > max) {
        return Err(Mismatch::new(format!("must have at most {max} {unit}, not {count}")));
    }
    Ok(())
}

fn check_fields(schema: &Value, fields: &Map<String, Value>) -> Result<(), Mismatch> {
    let none = Map::new();
    let properties = schema["properties"].as_object().unwrap_or(&none);
    let names = || -> String {
        let names: Vec<&str> = properties.keys().map(String::as_str).collect();
        if names.is_empty() { "none".to_owned() } else { names.join(", ") }
    };
    for (key, value) in fields {
        let Some(property) = properties.get(key) else {
            let valid: Vec<&str> = properties.keys().map(String::as_str).collect();
            let hint = nearest(key, &valid).map(|near| format!(" (did you mean `{near}`?)")).unwrap_or_default();
            return Err(Mismatch::new(format!("does not take `{}`{hint}; it takes: {}", shown(key), names())));
        };
        check_value(property, value).map_err(|problem| problem.inside(key))?;
    }
    if let Some(missing) = schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str).find(|key| !fields.contains_key(*key)) {
        return Err(Mismatch::new(format!("is missing the required argument `{missing}`")));
    }
    check_count(schema, "minProperties", "maxProperties", fields.len(), &format!("of: {}", names()))
}

fn has_type(schema: &Value, value: &Value) -> bool {
    match schema["type"].as_str() {
        Some("string") => value.is_string(),
        // Whether the number is whole is part of the range check, which can say what is wrong.
        Some("integer") => value.is_number(),
        Some("boolean") => value.is_boolean(),
        Some("array") => value.is_array(),
        Some("object") => value.is_object(),
        Some("null") => value.is_null(),
        _ => false,
    }
}

fn kind_name(schema: &Value) -> &'static str {
    match schema["type"].as_str() {
        Some("string") => "text",
        Some("integer") => "a whole number",
        Some("boolean") => "true or false",
        Some("array") => "a list",
        Some("object") => "an object",
        Some("null") => "null",
        _ => "something else",
    }
}

/// What a value is, for a refusal: its JSON type and the value itself, cut to 64 characters.
fn described(value: &Value) -> String {
    let kind = match value {
        Value::Null => return "null".to_owned(),
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "text",
        Value::Array(_) => "list",
        Value::Object(_) => "object",
    };
    format!("the {kind} {}", shown(&value.to_string()))
}

/// Text from the client as an error quotes it: at most 64 characters.
pub(super) fn shown(text: &str) -> String {
    let mut shown: String = text.chars().take(64).collect();
    if shown.len() < text.len() {
        shown.push_str("...");
    }
    shown
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    let mut current = vec![0; b.len() + 1];
    for (i, ac) in a.chars().enumerate() {
        current[0] = i + 1;
        for (j, &bc) in b.iter().enumerate() {
            let cost = usize::from(ac != bc);
            current[j + 1] = (previous[j + 1] + 1).min(current[j] + 1).min(previous[j] + cost);
        }
        std::mem::swap(&mut previous, &mut current);
    }
    previous[b.len()]
}

/// The name `key` was probably meant to be: the one of `names` a few letters away (`veiw_id` for
/// `view_id`), when exactly one is nearest. A long key is not compared.
pub(super) fn nearest<'a>(key: &str, names: &[&'a str]) -> Option<&'a str> {
    let key = key.to_ascii_lowercase();
    if key.is_empty() || key.len() > 64 {
        return None;
    }
    let near = (key.chars().count() / 4).max(2).min(key.chars().count() - 1);
    let mut found: Vec<(usize, &str)> =
        names.iter().map(|name| (edit_distance(&key, &name.to_ascii_lowercase()), *name)).filter(|(distance, _)| *distance <= near).collect();
    found.sort_unstable();
    match found.as_slice() {
        [(distance, name), rest @ ..] if rest.first().is_none_or(|(next, _)| next > distance) => Some(name),
        _ => None,
    }
}
