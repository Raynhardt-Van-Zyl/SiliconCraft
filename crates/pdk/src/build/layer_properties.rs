//! The layer names of a PDK and their GDSII numbers, from its layer properties file for layout viewers (`.lyp`).
//!
//! The file is XML. This reads the small part of XML that such files use, elements with text and comments, and refuses the
//! rest, so that no name or number is read in another way than a real XML reader would.

use std::collections::BTreeMap;

use super::{ByName, WHAT};
use crate::{GdsLayer, Refusal, Result};

/// Deepest nesting that is read. A file without groups of layers needs four levels.
const MAX_DEPTH: usize = 32;
const ROOT: &str = "layer-properties";
const LAYER: &str = "properties";

/// The name and the source of the layer that is being read.
#[derive(Default)]
struct Entry {
    name: Option<String>,
    source: Option<String>,
}

/// Every layer by its name. The text has only LF at the end of its lines.
pub(super) fn read_layer_properties(text: &str) -> Result<ByName<GdsLayer>> {
    let mut layers = BTreeMap::new();
    let mut pairs = BTreeMap::new();
    let mut open: Vec<&str> = Vec::new();
    let mut entry = Entry::default();
    let mut content = String::new();
    let mut seen_root = false;
    let mut rest = text;
    if let Some(declaration) = rest.strip_prefix("<?xml ") {
        rest = declaration.split_once("?>").ok_or_else(|| at(text, rest, "an XML declaration without an end"))?.1;
    }
    while !rest.is_empty() {
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = comment.split_once("-->").ok_or_else(|| at(text, rest, "a comment without an end"))?.1;
            continue;
        }
        let Some(markup) = rest.strip_prefix('<') else {
            let (run, next) = rest.split_at(rest.find('<').unwrap_or(rest.len()));
            if run.contains('&') {
                return Err(at(text, rest, "an entity, which is not supported"));
            }
            if open.len() < 2 && !run.trim().is_empty() {
                return Err(at(text, rest, "text outside a layer"));
            }
            content += run;
            rest = next;
            continue;
        };
        if markup.starts_with(['!', '?']) {
            return Err(at(text, rest, "a declaration, CDATA or processing instruction, which is not supported"));
        }
        let (tag, next) = markup.split_once('>').ok_or_else(|| at(text, rest, "a tag without an end"))?;
        if let Some(name) = tag.strip_prefix('/') {
            if open.pop() != Some(name) {
                return Err(at(text, rest, format!("the end of <{name}>, which is not the element that is open")));
            }
            match (open.as_slice(), name) {
                ([ROOT, LAYER], "name") => set(&mut entry.name, &content).map_err(|reason| at(text, rest, reason))?,
                ([ROOT, LAYER], "source") => set(&mut entry.source, &content).map_err(|reason| at(text, rest, reason))?,
                ([ROOT], LAYER) => {
                    let (name, gds) = finish(std::mem::take(&mut entry)).map_err(|reason| at(text, rest, reason))?;
                    if let Some(other) = pairs.insert(gds, name.clone()) {
                        return Err(at(text, rest, format!("layers {other:?} and {name:?} with the same source {}/{}", gds.layer, gds.datatype)));
                    }
                    if layers.insert(name.clone(), gds).is_some() {
                        return Err(at(text, rest, format!("two layers {name:?}")));
                    }
                }
                _ => {}
            }
        } else {
            let (name, empty) = tag.strip_suffix('/').map_or((tag, false), |name| (name, true));
            if name.is_empty() || !name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-') {
                return Err(at(text, rest, format!("the tag <{}>, which is no plain element", shortened(tag))));
            }
            if open.is_empty() && (seen_root || name != ROOT) {
                return Err(at(text, rest, format!("<{name}> where a single <{ROOT}> is expected")));
            }
            seen_root = true;
            if name == "group-members" || (name == LAYER && (open.as_slice() != [ROOT] || empty)) {
                return Err(at(text, rest, format!("<{name}>: groups of layers and empty layers are not supported")));
            }
            // An element inside a name or a source would split its text.
            if let [ROOT, LAYER, parent @ ("name" | "source"), ..] = open.as_slice() {
                return Err(at(text, rest, format!("<{name}> inside <{parent}>")));
            }
            if empty {
                if open.as_slice() == [ROOT, LAYER] && matches!(name, "name" | "source") {
                    return Err(at(text, rest, format!("a layer with an empty {name}")));
                }
            } else {
                if open.len() == MAX_DEPTH {
                    return Err(at(text, rest, format!("elements nested deeper than {MAX_DEPTH}")));
                }
                open.push(name);
            }
        }
        content.clear();
        rest = next;
    }
    if let Some(name) = open.last() {
        return Err(at(text, rest, format!("the end of the file inside <{name}>")));
    }
    if layers.is_empty() {
        return Err(Refusal::invalid(WHAT, "it has no layer"));
    }
    Ok(layers)
}

/// A refusal that names the line where `rest` starts.
fn at(text: &str, rest: &str, reason: impl std::fmt::Display) -> Refusal {
    let read = text.get(..text.len().saturating_sub(rest.len())).unwrap_or(text);
    Refusal::invalid(WHAT, format!("line {}: {reason}", read.matches('\n').count() + 1))
}

fn shortened(tag: &str) -> String {
    tag.chars().take(40).collect()
}

fn set(field: &mut Option<String>, content: &str) -> std::result::Result<(), String> {
    match field.replace(content.trim().to_owned()) {
        Some(_) => Err("a layer with two names or sources".to_owned()),
        None => Ok(()),
    }
}

fn finish(entry: Entry) -> std::result::Result<(String, GdsLayer), String> {
    let name = entry.name.filter(|name| !name.is_empty() && !name.chars().any(char::is_control)).ok_or("a layer without a plain name")?;
    let source = entry.source.ok_or_else(|| format!("layer {name:?} without a source"))?;
    let pair = source.split_once('/').and_then(|(layer, datatype)| Some(GdsLayer { layer: number(layer)?, datatype: number(datatype)? }));
    pair.map(|gds| (name.clone(), gds))
        .ok_or_else(|| format!("layer {name:?} with the source {:?}, which is not of the form 1/0", shortened(&source)))
}

/// Only digits: `parse` alone would take a plus sign.
fn number(text: &str) -> Option<u16> {
    text.bytes().all(|byte| byte.is_ascii_digit()).then(|| text.parse().ok())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(body: &str) -> String {
        format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<!-- a & <b> -->\n<layer-properties>\n{body}</layer-properties>\n")
    }

    fn layer(name: &str, source: &str) -> String {
        format!(" <properties>\n  <visible>true</visible>\n  <animation/>\n  <name>{name}</name>\n  <source>{source}</source>\n </properties>\n")
    }

    fn refused(text: &str) -> String {
        match read_layer_properties(text) {
            Err(Refusal::Invalid { reason, .. }) => reason,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn reads_names_and_sources_and_skips_the_styles() {
        let style = " <custom-line-style>\n  <pattern><line>*.</line></pattern>\n  <name>dashed</name>\n </custom-line-style>\n <name>all</name>\n";
        let text = file(&(layer("One.drawing", "1/0") + &layer("Two.pin", " 65535/2 ") + style));
        let layers = read_layer_properties(&text).expect("layers");
        let expected = [("One.drawing", (1, 0)), ("Two.pin", (65535, 2))];
        assert_eq!(layers, expected.map(|(name, (layer, datatype))| (name.to_owned(), GdsLayer { layer, datatype })).into());
    }

    #[test]
    fn refuses_a_layer_that_is_not_clear() {
        for (body, reason) in [
            (" <properties>\n  <name>One</name>\n </properties>\n".to_owned(), "line 6: layer \"One\" without a source"),
            (" <properties><source>1/0</source></properties>".to_owned(), "line 4: a layer without a plain name"),
            (" <properties><name>A</name><name>B</name></properties>".to_owned(), "line 4: a layer with two names or sources"),
            (" <properties><name>A</name><source>1/0</source><source>1/0</source></properties>".to_owned(), "two names or sources"),
            (" <properties><name/></properties>".to_owned(), "empty name"),
            (" <properties><name>A<b>x</b></name></properties>".to_owned(), "<b> inside <name>"),
            (layer("One", "8/0@1"), "layer \"One\" with the source \"8/0@1\""),
            (layer("One", "8"), "not of the form 1/0"),
            (layer("One", "+8/0"), "not of the form 1/0"),
            (layer("One", "65536/0"), "not of the form 1/0"),
            (layer("One", "/"), "not of the form 1/0"),
            (layer("One", "1/0") + &layer("One", "2/0"), "two layers \"One\""),
            (layer("One", "1/0") + &layer("Two", "1/0"), "layers \"One\" and \"Two\" with the same source 1/0"),
            (layer("O&amp;e", "1/0"), "an entity"),
            (layer("<![CDATA[One]]>", "1/0"), "CDATA"),
            (" <properties><group-members></group-members></properties>".to_owned(), "groups of layers"),
            (" <properties><properties></properties></properties>".to_owned(), "groups of layers"),
            (" <properties a=\"b\"></properties>".to_owned(), "no plain element"),
            (" <properties></visible>".to_owned(), "not the element that is open"),
            ("text".to_owned(), "text outside a layer"),
            (String::new(), "it has no layer"),
        ] {
            let found = refused(&file(&body));
            assert!(found.contains(reason), "{body}: {found}");
        }
    }

    #[test]
    fn refuses_a_file_that_is_no_plain_layer_list() {
        for (text, reason) in [
            ("<!DOCTYPE a><layer-properties/>", "a declaration"),
            ("<layers></layers>", "a single <layer-properties>"),
            ("<layer-properties></layer-properties><layer-properties></layer-properties>", "a single <layer-properties>"),
            ("<layer-properties>", "the end of the file inside <layer-properties>"),
            ("<layer-properties", "a tag without an end"),
            ("<layer-properties><!-- x", "a comment without an end"),
            ("<?xml x", "an XML declaration without an end"),
            ("", "it has no layer"),
        ] {
            let found = refused(text);
            assert!(found.contains(reason), "{text}: {found}");
        }
    }

    #[test]
    fn deep_nesting_is_refused_early() {
        assert!(refused(&file(&"<a>".repeat(100_000))).contains("nested deeper than 32"));
    }
}
