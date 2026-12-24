//! The real PDK, which is not part of this repository. docs/ihp-sg13g2.md says how to run this.

use std::path::Path;

use super::*;

/// The folder in `SILICONCRAFT_IHP_PDK`.
fn pdk() -> PathBuf {
    std::env::var_os("SILICONCRAFT_IHP_PDK").map(PathBuf::from).expect("SILICONCRAFT_IHP_PDK must name a copy of the IHP Open PDK")
}

fn tables(source: &Path) -> BTreeMap<String, rule_tables::TableRule> {
    let read = |file: &&str| fs::read_to_string(source.join(file)).expect("table");
    let rules = ihp_sg13g2::MAPPING.files.rules.iter().map(read).flat_map(|text| rule_tables::read_rule_table(&text).expect("rules"));
    rules.map(|rule| (rule.id.clone(), rule)).collect()
}

#[test]
#[ignore = "needs a copy of the IHP Open PDK in SILICONCRAFT_IHP_PDK"]
fn the_ihp_package_covers_every_rule_of_the_pdk() {
    let (source, scratch) = (pdk(), Scratch::new());
    let report = build_ihp_sg13g2(&BuildRequest { source: &source, revision: None, packages: &scratch.0 }).expect("package");
    let technology = crate::load(&report.directory).expect("package");
    println!("{:?}", report.lock);
    println!("{} checked, {} not checked, {} layers left out", report.checked.len(), report.unsupported.len(), report.left_out.len());
    assert_eq!((report.revision_from, report.document_read), (RevisionSource::Git, true));
    assert_eq!(report.checked.len(), 80);
    assert_eq!(technology.rules.len(), report.checked.len() + report.unsupported.len());

    // Each rule of the tables is there under its own ID, or as its smallest and its largest size.
    let ids: BTreeSet<_> = technology.rules.iter().map(|rule| rule.id.as_str()).collect();
    let tables = tables(&source);
    println!("{} rules in the tables", tables.len());
    for (id, rule) in &tables {
        let halves = [format!("{id} (min)"), format!("{id} (max)")];
        assert!(ids.contains(id.as_str()) != halves.iter().all(|half| ids.contains(half.as_str())), "{id}");
        if let Some(DesignRule::Unsupported { description }) = technology.rules.iter().find(|found| found.id == *id).map(|found| &found.rule) {
            assert!(description.starts_with(rule.sentence.trim_end_matches('.')), "{id}: {description}");
        }
    }
    assert_eq!(technology.layers.len() + report.left_out.len(), 378);
    assert!(report.left_out.iter().all(|layer| !layer.reason.is_empty()));
}

/// The kind of a rule and its layers, and whether it gives a largest size too, by nothing but the words of the PDK.
fn by_words(sentence: &str) -> (&'static str, &str, Option<&str>, bool) {
    let words: Vec<_> = sentence.split_once("Min. ").expect("a smallest size").1.split_whitespace().collect();
    let (words, exact) = words.strip_prefix(&["and", "max."]).map_or((words.as_slice(), false), |rest| (rest, true));
    let (kind, layer, other) = match *words {
        [layer, "width"] => ("width", layer, None),
        [layer, "space"] | [layer, "space", "or", "notch", ..] | [layer, "space", "(merge", ..] => ("space", layer, None),
        [layer, "area", _] => ("area", layer, None),
        [outer, "enclosure", "of", inner] => ("enclosure", inner, Some(outer)),
        [layer, "extension", "over", over] | [layer, "extension", "over", over, "(end", "cap)"] => ("extension", layer, Some(over)),
        [layer, "space", "to", other] | [layer, "on", _, "space", "to", other] => ("beside", layer, Some(other)),
        ["space", "between", layer, "and", other, "outside", ..] => ("beside", layer, Some(other)),
        _ => panic!("nobody can read {sentence:?}"),
    };
    (kind, layer, other, exact)
}

/// A wrong layer or kind in the mapping gives a package that checks something else than the PDK asks for, and a layout then passes
/// that the rule forbids. No other test sees that, because the shapes in them are drawn from the rules of the package.
#[test]
#[ignore = "needs a copy of the IHP Open PDK in SILICONCRAFT_IHP_PDK"]
fn every_checked_rule_says_what_its_text_says() {
    let tables = tables(&pdk());
    let mut without_text = Vec::new();
    for row in ihp_sg13g2::MAPPING.checked {
        if row.sentence.is_none() {
            without_text.push(row.id);
            continue;
        }
        let (kind, layer, other) = match row.kind {
            Width(layer) => ("width", layer, None),
            Space(layer) => ("space", layer, None),
            Area(layer) => ("area", layer, None),
            SpaceBeside { layer, other } => ("beside", layer, Some(other)),
            Enclosure { inner, outer, .. } => ("enclosure", inner, Some(outer)),
            Extension { layer, over } => ("extension", layer, Some(over)),
        };
        let named = |layer: L| layer.strip_suffix(".drawing").map_or_else(|| layer.replace('.', ":"), str::to_owned);
        let (layer, other) = (named(layer), other.map(named));
        let sentence = &tables[row.id].sentence;
        assert_eq!((kind, layer.as_str(), other.as_deref(), row.minimum_only), by_words(sentence), "{}: {sentence}", row.id);
    }
    // Somebody has to read the document for these.
    assert_eq!(without_text, ["Act.c", "Cnt.c.digibnd"]);
}
