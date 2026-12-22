//! Process corner declarations from an installed technology package.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::declarations::identifier;
use super::devices::is_spice_word;
use super::fingerprint::CORNERS;
use super::package::{package_component, parse_toml};
use super::{Corner, Refusal, Result};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CornerDeck {
    corners: Vec<toml::Table>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CornerRecord {
    model_library: String,
    section: String,
}

/// Whether a path stays below the package directory on every platform. Windows also separates
/// components at `\`, reads `:` as a drive or stream, and drops trailing dots and spaces. A double
/// quote would end the quoted path in a SPICE `.lib` line.
fn is_package_path(path: &str) -> bool {
    path.split('/').all(package_component) && !path.contains('"')
}

/// Read the corners. `members` holds the relative path of every hashed package file, in ascending
/// order.
pub(super) fn parse_corners(what: &'static str, text: &str, members: &[String]) -> Result<Vec<Corner>> {
    let CornerDeck { corners } = parse_toml(what, CORNERS, text)?;
    let mut names = BTreeMap::new();
    corners
        .into_iter()
        .enumerate()
        .map(|(index, mut fields)| {
            let name = identifier(what, &mut fields, "name", &format!("{CORNERS}: corner entry {}", index + 1))?;
            if let Some(other) = names.insert(name.to_lowercase(), name.clone()) {
                return Err(Refusal::invalid(
                    what,
                    format!("{CORNERS}: duplicate corner name {name:?}: it matches {other:?} when letter case is ignored"),
                ));
            }
            let CornerRecord { model_library, section } =
                fields.try_into().map_err(|error| Refusal::invalid(what, format!("{CORNERS}: corner {name:?}: {error}")))?;
            let invalid = |reason: String| Refusal::invalid(what, format!("{CORNERS}: corner {name:?} {reason}"));
            if !is_package_path(&model_library) {
                return Err(invalid(format!(
                    "has model_library {model_library:?}, which is not a relative path inside the package with / separators"
                )));
            }
            if members.binary_search(&model_library).is_err() {
                return Err(invalid(format!("has model_library {model_library:?}, but the package has no file with that exact path")));
            }
            if !is_spice_word(&section) {
                return Err(invalid(format!("has invalid section {section:?}: use ASCII letters, digits and underscores")));
            }
            Ok(Corner { name, model_library, section })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const WHAT: &str = "corner test";
    const CORNERS_TEXT: &str = r#"
[[corners]]
name = "typical"
model_library = "models/core.lib"
section = "tt"

[[corners]]
name = "Slow 1.6 V"
model_library = "extra.lib"
section = "0_slow"
"#;

    fn members() -> Vec<String> {
        ["extra.lib", "models/core.lib", "pdk.toml"].map(String::from).into()
    }

    fn assert_invalid(text: &str, expected: &[&str]) {
        let result = parse_corners(WHAT, text, &members());
        assert!(
            matches!(&result, Err(Refusal::Invalid { what: WHAT, reason }) if reason.starts_with("corners.toml: ") && expected.iter().all(|part| reason.contains(part))),
            "expected an invalid declaration containing {expected:?}, got {result:?}"
        );
    }

    #[test]
    fn reads_corners_in_authored_order() -> Result<()> {
        let corner = |name: &str, library: &str, section: &str| Corner { name: name.into(), model_library: library.into(), section: section.into() };
        let corners = parse_corners(WHAT, CORNERS_TEXT, &members())?;
        assert_eq!(corners, [corner("typical", "models/core.lib", "tt"), corner("Slow 1.6 V", "extra.lib", "0_slow")]);
        assert!(parse_corners(WHAT, "corners = []", &members())?.is_empty());
        Ok(())
    }

    #[test]
    fn refuses_bad_corner_fields_with_the_entry() {
        for (old, new, expected) in [
            ("\"Slow 1.6 V\"", "\"typical\"", ["duplicate corner name", "\"typical\""]),
            ("\"Slow 1.6 V\"", "\"TYPICAL\"", ["duplicate corner name \"TYPICAL\"", "\"typical\""]),
            ("\"Slow 1.6 V\"", "\" slow\"", ["corner entry 2", "invalid name"]),
            ("name = \"typical\"\n", "", ["corner entry 1", "name"]),
            ("\"tt\"", "\"\"", ["\"typical\"", "invalid section"]),
            ("\"tt\"", "\"t t\"", ["\"typical\"", "invalid section"]),
            ("section = \"tt\"", "", ["\"typical\"", "section"]),
            ("section = \"tt\"", "section = \"tt\"\nextra = 1", ["\"typical\"", "extra"]),
        ] {
            assert_invalid(&CORNERS_TEXT.replace(old, new), &expected);
        }
        assert_invalid("corners = []\nextra = true", &["extra"]);
    }

    #[test]
    fn model_libraries_are_files_inside_the_package() {
        for path in [
            "",
            "/models/core.lib",
            "../core.lib",
            "models/../../core.lib",
            "models/../extra.lib",
            "./extra.lib",
            "models//core.lib",
            "models/",
            r"models\core.lib",
            r"..\core.lib",
            r"\\server\share\core.lib",
            "C:/core.lib",
            "C:core.lib",
            "extra.lib:stream",
            "extra.lib.",
            "extra.lib ",
            "extra.lib\n",
            "extra\".lib",
        ] {
            let text = CORNERS_TEXT.replace("\"models/core.lib\"", &format!("{path:?}"));
            // Present under the same name, as a Linux package could have it, and still refused.
            let mut files = members();
            files.push(path.to_owned());
            files.sort_unstable();
            let result = parse_corners(WHAT, &text, &files);
            assert!(
                matches!(&result, Err(Refusal::Invalid { reason, .. }) if reason.contains("\"typical\"") && reason.contains("inside the package")),
                "{path:?}: {result:?}"
            );
        }
        for path in ["models/missing.lib", "models", "Models/core.lib", "models/CORE.lib"] {
            assert_invalid(&CORNERS_TEXT.replace("models/core.lib", path), &["\"typical\"", path, "no file with that exact path"]);
        }
    }

    /// Where a path leads from the package directory when `\` separates too and a component loses
    /// its trailing dots and spaces, as on Windows. `None` means it leaves the directory.
    fn windows_target(path: &str) -> Option<Vec<String>> {
        if path.contains(':') || path.starts_with(['/', '\\']) {
            return None;
        }
        let mut target = Vec::new();
        for part in path.split(['/', '\\']) {
            match part {
                "" | "." => {}
                ".." => {
                    target.pop()?;
                }
                _ => target.push(part.trim_end_matches(['.', ' ']).to_owned()),
            }
        }
        Some(target)
    }

    proptest! {
        /// An accepted path leads to the same file below the package on Windows and elsewhere.
        #[test]
        fn accepted_paths_mean_the_same_file_everywhere(path in "[ab./: \\\\]{0,8}") {
            let components: Vec<_> = path.split('/').map(str::to_owned).collect();
            if is_package_path(&path) {
                prop_assert_eq!(windows_target(&path), Some(components));
            } else {
                // The only other paths refused here are those with a leading space in a component.
                let same = windows_target(&path).is_some_and(|target| target == components && !target.contains(&String::new()));
                prop_assert!(!same || components.iter().any(|part| part.starts_with(' ')), "{:?}", path);
            }
        }
    }
}
