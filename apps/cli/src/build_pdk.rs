//! Building an installed package from a downloaded copy of a public PDK.

use std::ffi::OsStr;
use std::path::PathBuf;

use serde_json::json;
use siliconcraft_pdk::{BuildReport, BuildRequest, NotChecked, RevisionSource, build_ihp_sg13g2};

use crate::{CliCommand, Refusal, Result, text_option};

const PROCESS: &str = "ihp-sg13g2";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildPdkArgs {
    /// The downloaded PDK.
    pub source: PathBuf,
    /// The folder for packages.
    pub packages: PathBuf,
    pub revision: Option<String>,
    pub json: bool,
}

fn invalid(reason: impl Into<String>) -> Refusal {
    Refusal::invalid("cli::parse_args", reason)
}

/// Parse the arguments after `build-pdk`.
pub(crate) fn parse<'a>(mut args: impl Iterator<Item = &'a OsStr>) -> Result<CliCommand> {
    let mut positional = Vec::new();
    let (mut packages, mut revision, mut json, mut positional_only) = (None, None, false, false);
    while let Some(arg) = args.next() {
        match if positional_only { None } else { arg.to_str() } {
            Some("--") => positional_only = true,
            Some("--help" | "-h") => return Ok(CliCommand::Help),
            Some("--version") => return Ok(CliCommand::Version),
            Some("--json") => json = true,
            Some("--into") if packages.is_none() => {
                packages = Some(args.next().map(PathBuf::from).ok_or_else(|| invalid("--into requires a value"))?);
            }
            Some("--revision") if revision.is_none() => revision = Some(text_option(&mut args, "--revision")?.to_owned()),
            _ if !positional_only && arg.as_encoded_bytes().starts_with(b"-") => {
                return Err(invalid(format!("unexpected option {arg:?}. Use --help for usage.")));
            }
            _ => positional.push(arg),
        }
    }
    let Ok([process, source]) = <[&OsStr; 2]>::try_from(positional) else {
        return Err(invalid("build-pdk takes the name of a process and the folder of its PDK. Use --help for usage."));
    };
    if process != PROCESS {
        return Err(Refusal::unsupported("cli::parse_args", format!("build-pdk knows no process {process:?}, only {PROCESS}")));
    }
    let packages = packages.ok_or_else(|| invalid("--into is required to say in which folder the packages are"))?;
    Ok(CliCommand::BuildPdk(BuildPdkArgs { source: source.into(), packages, revision, json }))
}

/// Build the package and return the report.
pub(crate) fn run(args: &BuildPdkArgs) -> Result<String> {
    let report = build_ihp_sg13g2(&BuildRequest { source: &args.source, revision: args.revision.as_deref(), packages: &args.packages })?;
    Ok(if args.json { to_json(&report) } else { to_text(&report) })
}

const fn revision_source(source: RevisionSource) -> &'static str {
    match source {
        RevisionSource::Git => "git",
        RevisionSource::Stated => "stated",
    }
}

/// The group of a reason, for JSON, and what a line of text says after the number of its rules.
const fn reason(why: &NotChecked) -> (&'static str, &'static str) {
    match why {
        NotChecked::NoKind => ("no_rule_kind", "that no kind of rule can say"),
        NotChecked::LayerLeftOut => ("layer_left_out", "about layers that are left out"),
        NotChecked::MaximumOf(_) => ("maximum", "for the largest size of something whose smallest size is checked"),
        NotChecked::HoldsWith(_) => ("holds_with_another", "that hold wherever a checked rule holds"),
        NotChecked::Relaxed(_) => ("relaxed", "that allow more in one place than a checked rule"),
        NotChecked::Unexplained => ("unexplained_settings", "for the settings that no rule of the PDK explains"),
        NotChecked::Unread => ("rules_document", "for the rules document, which is not the one that this command was made for"),
        _ => ("other", "for another reason"),
    }
}

fn to_json(report: &BuildReport) -> String {
    let unsupported: Vec<_> = report.unsupported.iter().map(|(id, why)| json!({ "rule": id, "why": reason(why).0 })).collect();
    let left_out: Vec<_> = report
        .left_out
        .iter()
        .map(|layer| json!({ "name": layer.name, "gds_layer": layer.gds.layer, "gds_datatype": layer.gds.datatype, "reason": layer.reason }))
        .collect();
    json!({
        "package": report.lock,
        "directory": report.directory.to_str(),
        "revision": report.revision,
        "revision_from": revision_source(report.revision_from),
        "rules_document_is_the_known_one": report.document_read,
        "checked_rules": report.checked,
        "unsupported_rules": unsupported,
        "layers_left_out": left_out,
        "compared_with_official_rule_deck": false,
    })
    .to_string()
}

fn to_text(report: &BuildReport) -> String {
    let from = match report.revision_from {
        RevisionSource::Git => "as its .git folder says. Files changed since the checkout do not show there",
        RevisionSource::Stated => "as you stated. Nothing in the copy confirms it",
    };
    let mut lines = vec![
        format!("Built the package {} {}", report.lock.name, report.lock.version),
        format!("Folder {}", report.directory.display()),
        format!("SHA-256 {}", report.lock.sha256),
        format!("From revision {} of the PDK, {from}", report.revision),
        format!("Rules that drc checks {}", report.checked.len()),
        format!("Rules that nothing checks {}. The package lists each one with the reason", report.unsupported.len()),
    ];
    let mut groups: Vec<(&str, usize)> = Vec::new();
    for (_, why) in &report.unsupported {
        let words = reason(why).1;
        match groups.iter_mut().find(|(known, _)| *known == words) {
            Some((_, count)) => *count += 1,
            None => groups.push((words, 1)),
        }
    }
    lines.extend(groups.iter().map(|(words, count)| format!("  {count} {words}")));
    lines.extend([
        format!("Layers left out {}. import-gds refuses a layout that uses one. provenance.toml lists them", report.left_out.len()),
        "The numbers and texts come from the PDK, under the licence in the file LICENSE of the package".to_owned(),
        "Nothing here was compared with the official rule deck of the process. A clean check is no sign-off".to_owned(),
    ]);
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use siliconcraft_pdk::{GdsLayer, LeftOutLayer, PdkLock};

    use super::*;

    fn report() -> BuildReport {
        BuildReport {
            lock: PdkLock { name: "toy".into(), version: "0123-1".into(), sha256: "ab".into() },
            directory: PathBuf::from("packages"),
            revision: "0123".into(),
            revision_from: RevisionSource::Stated,
            checked: vec!["A.w".into(), "C.w (min)".into()],
            unsupported: vec![
                ("U.d".into(), NotChecked::NoKind),
                ("C.w (max)".into(), NotChecked::MaximumOf("C.w (min)".into())),
                ("U.e".into(), NotChecked::NoKind),
                ("unexplained settings".into(), NotChecked::Unexplained),
                ("rules document".into(), NotChecked::Unread),
            ],
            left_out: vec![LeftOutLayer { name: "Coil.drawing".into(), gds: GdsLayer { layer: 7, datatype: 0 }, reason: "it is a coil".into() }],
            document_read: false,
        }
    }

    #[test]
    fn the_text_counts_every_rule_and_layer_and_claims_no_more() {
        let text = to_text(&report());
        for expected in [
            "Built the package toy 0123-1\n",
            "\nFrom revision 0123 of the PDK, as you stated. Nothing in the copy confirms it\n",
            "\nRules that drc checks 2\nRules that nothing checks 5. ",
            "\n  2 that no kind of rule can say\n  1 for the largest size of something whose smallest size is checked\n  1 for the settings \
             that no rule of the PDK explains\n  1 for the rules document,",
            "\nLayers left out 1. ",
            "A clean check is no sign-off",
        ] {
            assert!(text.contains(expected), "{expected}: {text}");
        }
        assert!(to_text(&BuildReport { revision_from: RevisionSource::Git, ..report() }).contains("as its .git folder says"));
    }

    #[test]
    fn the_json_names_every_rule_and_layer() {
        let found: serde_json::Value = serde_json::from_str(&to_json(&report())).expect("JSON");
        let expected = json!({
            "package": { "name": "toy", "version": "0123-1", "sha256": "ab" },
            "directory": "packages",
            "revision": "0123",
            "revision_from": "stated",
            "rules_document_is_the_known_one": false,
            "checked_rules": ["A.w", "C.w (min)"],
            "unsupported_rules": [
                { "rule": "U.d", "why": "no_rule_kind" },
                { "rule": "C.w (max)", "why": "maximum" },
                { "rule": "U.e", "why": "no_rule_kind" },
                { "rule": "unexplained settings", "why": "unexplained_settings" },
                { "rule": "rules document", "why": "rules_document" },
            ],
            "layers_left_out": [{ "name": "Coil.drawing", "gds_layer": 7, "gds_datatype": 0, "reason": "it is a coil" }],
            "compared_with_official_rule_deck": false,
        });
        assert_eq!(found, expected);
    }

    fn parse_words(words: &[&str]) -> Result<CliCommand> {
        parse(words.iter().map(OsStr::new))
    }

    #[test]
    fn parses_the_process_and_the_folders() {
        let args = |revision: Option<&str>, json| {
            CliCommand::BuildPdk(BuildPdkArgs { source: "pdk".into(), packages: "packages".into(), revision: revision.map(str::to_owned), json })
        };
        assert_eq!(parse_words(&["ihp-sg13g2", "pdk", "--into", "packages"]), Ok(args(None, false)));
        assert_eq!(parse_words(&["--json", "--revision", "abc", "--into", "packages", "--", "ihp-sg13g2", "pdk"]), Ok(args(Some("abc"), true)));
        assert_eq!(parse_words(&["--help"]), Ok(CliCommand::Help));
    }

    #[test]
    fn refuses_what_is_missing_or_unknown() {
        for (words, expected) in [
            (&["ihp-sg13g2", "pdk"][..], "--into is required"),
            (&["ihp-sg13g2", "pdk", "--into"], "--into requires a value"),
            (&["ihp-sg13g2", "--into", "a"], "takes the name of a process"),
            (&["other", "pdk", "--into", "a"], "knows no process \"other\""),
            (&["ihp-sg13g2", "pdk", "--into", "a", "--into", "b"], "unexpected option \"--into\""),
            (&["ihp-sg13g2", "pdk", "--out", "a"], "unexpected option \"--out\""),
        ] {
            let error = parse_words(words).expect_err("refused").to_string();
            assert!(error.contains(expected), "{words:?}: {error}");
        }
    }
}
