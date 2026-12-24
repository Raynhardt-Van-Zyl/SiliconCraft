//! The tool list, and that each schema accepts what its handler accepts and refuses what it refuses.

use std::collections::BTreeSet;

use proptest::prelude::*;
use proptest::sample::Index;
use proptest::test_runner::{Config, TestRunner};

use super::*;
use crate::protocol::{Effect, GDS_FILE_PATTERN, MAX_EXACT, NAME_PATTERN, NETLIST_FILE_PATTERN, PATTERNS, Tools, check};
use crate::tools::args::READER;

const READING: [&str; 25] = [
    "project.inspect",
    "library.list",
    "library.list_cells",
    "cell.inspect",
    "cell.list_instances",
    "layout.list_shapes",
    "layout.get_shape",
    "layout.list_off_grid_shapes",
    "layout.measure_distance",
    "net.list",
    "port.list",
    "technology.list_layers",
    "technology.list_rules",
    "history.audit_log",
    "schematic.list_objects",
    "schematic.list_nets",
    "schematic.inspect_symbol",
    "schematic.get_netlist",
    "technology.list_devices",
    "verification.run_drc",
    "verification.get_coverage",
    "verification.run_erc",
    "verification.extract_nets",
    "verification.run_lvs",
    "verification.get_status",
];

const EXPORTING: [&str; 2] = ["export.write_gds", "export.write_netlist"];

const EDITING: [&str; 36] = [
    "library.create",
    "library.create_cell",
    "cell.add_view",
    "layout.create_shape",
    "layout.set_shape_geometry",
    "layout.set_shape_layer",
    "layout.remove_shape",
    "cell.place_instance",
    "cell.place_array",
    "cell.move_instance",
    "cell.remove_instance",
    "cell.set_parameter",
    "net.create",
    "net.assign_shape",
    "port.create",
    "port.remove",
    "schematic.create",
    "schematic.commit_edits",
    "schematic.place_device",
    "schematic.place_cell",
    "schematic.move_instance",
    "schematic.set_parameters",
    "schematic.draw_wire",
    "schematic.add_label",
    "schematic.add_junction",
    "schematic.add_port",
    "schematic.remove_objects",
    "schematic.generate_symbol",
    "transaction.commit",
    "transaction.preview",
    "layout.align_shapes",
    "layout.snap_shapes",
    "layout.combine_layers",
    "history.undo",
    "history.redo",
    "project.save",
];

fn listed(client: &Client) -> Vec<Value> {
    client.request("tools/list", &json!({}))["result"]["tools"].as_array().unwrap().clone()
}

fn names(tools: &[Value]) -> Vec<&str> {
    tools.iter().map(|tool| tool["name"].as_str().unwrap()).collect()
}

/// The tools offered at each level are exactly these, and none of them is one that the design spec
/// plans and the engine does not have.
#[test]
fn each_permission_lists_the_tools_that_work() {
    let (scratch, _, editor) = sample_client(Permission::Edit);
    assert_eq!(names(&listed(&editor)), [&READING[..], &EXPORTING, &EDITING].concat());
    assert_eq!(names(&listed(&scratch.serve(Permission::ReadOnly))), [&READING[..], &EXPORTING].concat());
    let session = Session::open(&scratch.0.join("project")).unwrap();
    assert_eq!(names(&listed(&Client::new(Project::new(session, Permission::ReadOnly, None).unwrap()))), READING);
}

/// A request that is too long is refused before its ID is read, so the client cannot match the reply. The
/// agent has to know the limits before it meets them.
#[test]
fn the_instructions_name_the_limits() {
    let (_scratch, _, client) = sample_client(Permission::Edit);
    let instructions = client.0.borrow().tools().instructions();
    for limit in ["at most 32768 bytes", "at most 1048576 bytes", "beyond 9007199254740991"] {
        assert!(instructions.contains(limit), "{limit}: {instructions}");
    }
}

/// Clients ask the person before a tool runs unless it only looks.
#[test]
fn the_hints_say_which_tools_change_something() {
    for tool in all() {
        let looks = READING.contains(&tool.name) || tool.name == "transaction.preview";
        assert_eq!(tool.effect == Effect::ReadOnly, looks, "{}", tool.name);
        assert!(!tool.description.is_empty() && tool.description.is_ascii(), "{}", tool.name);
    }
    let adding: Vec<_> = all().filter(|tool| tool.effect == Effect::Adds).map(|tool| tool.name).collect();
    let expected = [
        "export.write_gds",
        "export.write_netlist",
        "library.create",
        "library.create_cell",
        "cell.add_view",
        "layout.create_shape",
        "cell.place_instance",
        "cell.place_array",
        "net.create",
        "port.create",
        "schematic.create",
        "schematic.place_device",
        "schematic.place_cell",
        "schematic.draw_wire",
        "schematic.add_label",
        "schematic.add_junction",
        "schematic.add_port",
        "layout.combine_layers",
    ];
    assert_eq!(adding, expected);
}

/// The check covers every keyword that a schema uses, no number can be rounded by a client, and no
/// object takes unknown members. The list stays small enough for an agent to read.
#[test]
fn every_schema_is_closed_and_uses_only_checked_keywords() {
    fn inspect(place: &str, schema: &Value) {
        let known = [
            "type",
            "description",
            "properties",
            "required",
            "additionalProperties",
            "minProperties",
            "maxProperties",
            "items",
            "minItems",
            "maxItems",
            "enum",
            "minimum",
            "maximum",
            "minLength",
            "maxLength",
            "pattern",
            "anyOf",
        ];
        let members = schema.as_object().unwrap();
        for keyword in members.keys() {
            assert!(known.contains(&keyword.as_str()), "{place}: {keyword}");
        }
        let limits = |min: &str, max: &str| assert!(schema[min].is_u64() && schema[max].is_u64(), "{place}: {schema}");
        match schema["type"].as_str() {
            Some("integer") if schema.get("enum").is_some() => {}
            Some("integer") => {
                let (min, max) = (schema["minimum"].as_i64().unwrap(), schema["maximum"].as_i64().unwrap());
                assert!(-MAX_EXACT <= min && min < max && max <= MAX_EXACT, "{place}");
            }
            Some("string") if schema.get("enum").is_some() => {}
            Some("string") => {
                let pattern = schema["pattern"].as_str();
                assert!(pattern.is_none_or(|pattern| PATTERNS.iter().any(|(known, _)| *known == pattern)), "{place}");
                if pattern.is_none_or(|pattern| pattern == NAME_PATTERN) {
                    limits("minLength", "maxLength");
                }
            }
            Some("array") => {
                limits("minItems", "maxItems");
                inspect(&format!("{place}[]"), &schema["items"]);
            }
            Some("object") => {
                assert_eq!(schema["additionalProperties"], false, "{place}");
                let properties = schema["properties"].as_object().unwrap();
                for required in schema["required"].as_array().into_iter().flatten() {
                    assert!(properties.contains_key(required.as_str().unwrap()), "{place}: {required}");
                }
                for (name, property) in properties {
                    inspect(&format!("{place}.{name}"), property);
                }
            }
            Some("boolean" | "null") => {}
            Some(other) => panic!("{place}: {other}"),
            None => schema["anyOf"].as_array().unwrap().iter().for_each(|option| inspect(place, option)),
        }
    }
    for tool in all() {
        inspect(tool.name, &tool.definition()["inputSchema"]);
    }
    let unique: BTreeSet<_> = all().map(|tool| tool.name).collect();
    assert_eq!(unique.len(), all().count());
    let bytes: usize = all().map(|tool| tool.definition().to_string().len()).sum();
    assert!(bytes < 80 * 1024, "the tool list has {bytes} bytes");
}

/// What JSON Schema says about the keywords above, written apart from the server's own check.
fn model(schema: &Value, value: &Value) -> bool {
    if let Some(options) = schema["anyOf"].as_array() {
        return options.iter().any(|option| model(option, value));
    }
    let count = |min: &str, max: &str, count: usize| {
        let count = count as u64;
        schema[min].as_u64().unwrap_or(0) <= count && count <= schema[max].as_u64().unwrap_or(u64::MAX)
    };
    let typed = match (schema["type"].as_str().unwrap(), value) {
        ("null", Value::Null) | ("boolean", Value::Bool(_)) => true,
        ("integer", Value::Number(number)) => {
            let number = number.as_f64().unwrap();
            let limit = |key: &str, default: i64| schema[key].as_i64().unwrap_or(default) as f64;
            number.fract() == 0.0 && limit("minimum", -MAX_EXACT) <= number && number <= limit("maximum", MAX_EXACT)
        }
        ("string", Value::String(text)) => {
            let fits = match schema["pattern"].as_str() {
                Some(NAME_PATTERN) => !text.starts_with(char::is_whitespace) && !text.ends_with(char::is_whitespace) && !text.is_empty(),
                Some(pattern @ (GDS_FILE_PATTERN | NETLIST_FILE_PATTERN)) => {
                    let extension = if pattern == GDS_FILE_PATTERN { ".gds" } else { ".cir" };
                    let plain = text
                        .chars()
                        .enumerate()
                        .all(|(i, c)| matches!(c, '0'..='9' | 'A'..='Z' | 'a'..='z' | '_') || (i > 0 && matches!(c, '.' | '-')));
                    plain && text.ends_with(extension) && (5..=100).contains(&text.len())
                }
                _ => true,
            };
            fits && count("minLength", "maxLength", text.chars().count())
        }
        ("array", Value::Array(items)) => count("minItems", "maxItems", items.len()) && items.iter().all(|item| model(&schema["items"], item)),
        ("object", Value::Object(members)) => {
            count("minProperties", "maxProperties", members.len())
                && members.iter().all(|(key, value)| schema["properties"].get(key).is_some_and(|property| model(property, value)))
                && schema["required"].as_array().into_iter().flatten().all(|key| members.contains_key(key.as_str().unwrap()))
        }
        _ => false,
    };
    let same = |option: &Value| option == value || (option.is_number() && option.as_f64() == value.as_f64());
    typed && schema["enum"].as_array().is_none_or(|options| options.iter().any(same))
}

/// Values that match a schema: mostly small ones, so that IDs often name something, and the limits.
fn matching(schema: &Value) -> BoxedStrategy<Value> {
    if let Some(options) = schema["anyOf"].as_array() {
        return proptest::strategy::Union::new(options.iter().map(matching).collect::<Vec<_>>()).boxed();
    }
    if let Some(options) = schema["enum"].as_array() {
        return proptest::sample::select(options.clone()).boxed();
    }
    let number = |key: &str| schema[key].as_u64().unwrap() as usize;
    match schema["type"].as_str().unwrap() {
        "null" => Just(Value::Null).boxed(),
        "boolean" => any::<bool>().prop_map(Value::from).boxed(),
        "integer" => {
            let (min, max) = (schema["minimum"].as_i64().unwrap(), schema["maximum"].as_i64().unwrap());
            let small = (min.max(-20)..=max.min(20)).prop_map(Value::from);
            let as_float = (min.max(-20)..=max.min(20)).prop_map(|value| json!(value as f64));
            prop_oneof![12 => small, 1 => as_float, 1 => Just(json!(min)), 1 => Just(json!(max))].boxed()
        }
        "string" => match schema["pattern"].as_str() {
            Some(GDS_FILE_PATTERN) => "[a-zA-Z0-9_][a-zA-Z0-9_.-]{0,20}\\.gds".prop_map(Value::from).boxed(),
            Some(NETLIST_FILE_PATTERN) => "[a-zA-Z0-9_][a-zA-Z0-9_.-]{0,20}\\.cir".prop_map(Value::from).boxed(),
            Some(_) => "[a-zé\"\\\\]([ -~\n]{0,8}[a-z])?".prop_map(Value::from).boxed(),
            None => proptest::collection::vec(any::<char>(), number("minLength")..=number("maxLength").min(12))
                .prop_map(|text| json!(text.into_iter().collect::<String>()))
                .boxed(),
        },
        "array" => {
            let items = number("minItems")..=number("maxItems").min(number("minItems") + 3);
            proptest::collection::vec(matching(&schema["items"]), items).prop_map(Value::Array).boxed()
        }
        _ => {
            let properties = schema["properties"].as_object().unwrap();
            if schema["maxProperties"] == 1 {
                let one = properties.iter().map(|(key, property)| {
                    let key = key.clone();
                    matching(property).prop_map(move |value| json!({ key.clone(): value })).boxed()
                });
                return proptest::strategy::Union::new(one.collect::<Vec<_>>()).boxed();
            }
            let required: BTreeSet<_> = schema["required"].as_array().into_iter().flatten().map(|key| key.as_str().unwrap()).collect();
            let members = properties.iter().map(|(key, property)| {
                let (key, required) = (key.clone(), required.contains(key.as_str()));
                (any::<bool>(), matching(property)).prop_map(move |(given, value)| (required || given).then(|| (key.clone(), value)))
            });
            members.collect::<Vec<_>>().prop_map(|members| Value::Object(members.into_iter().flatten().collect())).boxed()
        }
    }
}

/// One change somewhere in a value, which often breaks its schema.
fn changed(value: &Value, place: Index, change: u8, replacement: &Value) -> Value {
    fn count(value: &Value) -> usize {
        1 + match value {
            Value::Array(items) => items.iter().map(count).sum(),
            Value::Object(members) => members.values().map(count).sum(),
            _ => 0,
        }
    }
    fn visit(value: &mut Value, left: &mut usize, change: u8, replacement: &Value) {
        if *left == 0 {
            *left = usize::MAX;
            match (change, &mut *value) {
                (0, Value::Object(members)) => {
                    if let Some(key) = members.keys().next().cloned() {
                        members.remove(&key);
                    }
                }
                (1, Value::Object(members)) => {
                    members.insert("surprise".into(), replacement.clone());
                }
                (0, Value::Array(items)) => {
                    items.pop();
                }
                (1, Value::Array(items)) => items.push(items.first().cloned().unwrap_or_default()),
                _ => value.clone_from(replacement),
            }
            return;
        }
        if *left == usize::MAX {
            return;
        }
        *left -= 1;
        match value {
            Value::Array(items) => items.iter_mut().for_each(|item| visit(item, left, change, replacement)),
            Value::Object(members) => members.values_mut().for_each(|member| visit(member, left, change, replacement)),
            _ => {}
        }
    }
    let mut result = value.clone();
    let mut place = place.index(count(value));
    // The arguments themselves stay an object: the protocol refuses anything else before the check.
    let change = if place == 0 { change % 2 } else { change };
    visit(&mut result, &mut place, change, replacement);
    result
}

/// For every tool: arguments that match the schema are never refused for their form, and arguments
/// that do not match it are always refused for their form.
#[test]
fn schemas_and_handlers_agree() {
    let replacements = [
        Value::Null,
        json!(true),
        json!(""),
        json!(" x"),
        json!("x"),
        json!(1.5),
        json!(-1),
        json!(MAX_EXACT + 1),
        json!(-MAX_EXACT - 1),
        json!(1e300),
        json!(4_294_967_296_u64),
        json!([]),
        json!({}),
        json!([1, 2, 3]),
        json!("y".repeat(600)),
    ];
    let (_scratch, _, client) = sample_client(Permission::Edit);
    for tool in all() {
        let schema = tool.definition()["inputSchema"].clone();
        let edits = tool.run.is_edit();
        let breakage = (any::<Index>(), 0..4_u8, proptest::sample::select(replacements.to_vec()));
        let mut runner = TestRunner::new(Config { cases: 48, failure_persistence: None, ..Config::default() });
        let result = runner.run(&(matching(&schema), breakage), |(mut arguments, (place, change, replacement))| {
            if edits {
                arguments["base_revision"] = json!(client.revision());
            }
            prop_assert!(model(&schema, &arguments), "the generator makes matching values");
            for arguments in [changed(&arguments, place, change, &replacement), arguments] {
                let matches = model(&schema, &arguments);
                prop_assert_eq!(check(&schema, arguments.as_object().unwrap()).is_ok(), matches, "{}", arguments);
                let (text, is_error) = client.text(tool.name, &arguments);
                let kind = serde_json::from_str::<Value>(&text).unwrap()["error"]["kind"].clone();
                prop_assert_eq!(kind == "invalid_arguments", !matches, "{}: {}", arguments, text);
                prop_assert!(!is_error || !text.contains(READER), "the reader disagrees with the schema: {} {}", arguments, text);
            }
            Ok(())
        });
        assert!(result.is_ok(), "{}: {}", tool.name, result.unwrap_err());
    }
}

/// Any text on a line is answered or ignored, and never ends the server.
#[test]
fn any_line_leaves_the_server_running() {
    let (_scratch, _, client) = sample_client(Permission::Edit);
    let words = [
        "{",
        "}",
        "[",
        "]",
        ":",
        ",",
        "\"id\"",
        "\"method\"",
        "\"params\"",
        "\"tools/call\"",
        "\"name\"",
        "\"arguments\"",
        "1",
        "1e999",
        "null",
        "\"\\ud800\"",
    ];
    let text =
        prop_oneof![any::<String>(), proptest::collection::vec(proptest::sample::select(words.to_vec()), 0..20).prop_map(|words| words.concat())];
    let mut runner = TestRunner::new(Config { cases: 512, failure_persistence: None, ..Config::default() });
    let result = runner.run(&text, |line| {
        let reply = client.0.borrow_mut().handle_line(&line);
        prop_assert!(reply.is_none_or(|reply| !reply.contains('\n') && serde_json::from_str::<Value>(&reply).is_ok()));
        prop_assert_eq!(&client.request("ping", &Value::Null)["result"], &json!({}));
        Ok(())
    });
    assert!(result.is_ok(), "{result:?}");
}
