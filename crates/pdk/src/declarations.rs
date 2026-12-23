//! Native rule and via declarations from an installed technology package.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use siliconcraft_geometry::Coord;

use super::package::parse_toml;
use super::{DesignRule, LayerDef, LayerId, Permission, Refusal, Result, Rule, ViaDef};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuleDeck {
    rules: Vec<toml::Table>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum RuleRecord {
    MinWidth {
        layer: LayerId,
        width_nm: Coord,
    },
    MinSpacing {
        layer: LayerId,
        other: Option<LayerId>,
        overlap: Option<Permission>,
        spacing_nm: Coord,
    },
    MinEnclosure {
        inner: LayerId,
        outer: LayerId,
        #[serde(default)]
        inner_beside_outer: Permission,
        enclosure_nm: Coord,
    },
    MinExtension {
        layer: LayerId,
        over: LayerId,
        extension_nm: Coord,
    },
    MinArea {
        layer: LayerId,
        area_nm2: AreaRecord,
    },
    Density {
        layer: LayerId,
        min_percent: u8,
        max_percent: u8,
        window_nm: Coord,
    },
    Unsupported {
        description: String,
    },
}

#[derive(Deserialize)]
#[serde(untagged)]
enum AreaRecord {
    Integer(i64),
    Decimal(String),
}

impl RuleRecord {
    fn into_rule(self, what: &'static str, id: String) -> Result<Rule> {
        let invalid = |reason: &str| Refusal::invalid(what, format!("rules.toml: rule {id:?} {reason}"));
        let positive = |value, field| {
            if value > 0 { Ok(value) } else { Err(invalid(&format!("{field} must be positive"))) }
        };
        let nonnegative = |value, field| {
            if value >= 0 { Ok(value) } else { Err(invalid(&format!("{field} must be nonnegative"))) }
        };
        let rule = match self {
            Self::MinWidth { layer, width_nm } => DesignRule::MinWidth { layer, width: positive(width_nm, "width_nm")? },
            Self::MinSpacing { layer, other, overlap, spacing_nm } => {
                if overlap.is_some() && other.is_none_or(|other| other == layer) {
                    return Err(invalid("has the field overlap, which needs another layer in the field other"));
                }
                DesignRule::MinSpacing { layer, other, overlap: overlap.unwrap_or_default(), spacing: nonnegative(spacing_nm, "spacing_nm")? }
            }
            Self::MinEnclosure { inner, outer, inner_beside_outer, enclosure_nm } => {
                DesignRule::MinEnclosure { inner, outer, inner_beside_outer, enclosure: nonnegative(enclosure_nm, "enclosure_nm")? }
            }
            Self::MinExtension { layer, over, extension_nm } => {
                DesignRule::MinExtension { layer, over, extension: nonnegative(extension_nm, "extension_nm")? }
            }
            Self::MinArea { layer, area_nm2 } => {
                let area_nm2 = match area_nm2 {
                    AreaRecord::Integer(area) => i128::from(area),
                    AreaRecord::Decimal(area) => {
                        area.parse::<i128>().map_err(|_| invalid("area_nm2 must be a decimal integer in the signed 128-bit range"))?
                    }
                };
                if area_nm2 <= 0 {
                    return Err(invalid("area_nm2 must be positive"));
                }
                DesignRule::MinArea { layer, area_nm2 }
            }
            Self::Density { layer, min_percent, max_percent, window_nm } => {
                if min_percent > max_percent || max_percent > 100 {
                    return Err(invalid("density percentages must satisfy 0 <= min_percent <= max_percent <= 100"));
                }
                DesignRule::Density { layer, min_percent, max_percent, window: positive(window_nm, "window_nm")? }
            }
            Self::Unsupported { description } => {
                if description.trim().is_empty() {
                    return Err(invalid("description must be nonempty"));
                }
                DesignRule::Unsupported { description }
            }
        };
        Ok(Rule { id, rule })
    }
}

pub(super) fn parse_rules(what: &'static str, text: &str) -> Result<Vec<Rule>> {
    let RuleDeck { rules } = parse_toml(what, "rules.toml", text)?;
    let mut ids = BTreeSet::new();
    rules
        .into_iter()
        .enumerate()
        .map(|(index, mut fields)| {
            let id = identifier(what, &mut fields, "id", &format!("rules.toml: rule entry {}", index + 1))?;
            if !ids.insert(id.clone()) {
                return Err(Refusal::invalid(what, format!("rules.toml: duplicate rule ID {id:?}")));
            }
            let record: RuleRecord = fields.try_into().map_err(|error| Refusal::invalid(what, format!("rules.toml: rule {id:?}: {error}")))?;
            record.into_rule(what, id)
        })
        .collect()
}

pub(super) fn rule_layers(rule: &DesignRule) -> impl Iterator<Item = LayerId> {
    let layers = match *rule {
        DesignRule::MinWidth { layer, .. } | DesignRule::MinArea { layer, .. } | DesignRule::Density { layer, .. } => [Some(layer), None],
        DesignRule::MinSpacing { layer, other, .. } => [Some(layer), other],
        DesignRule::MinEnclosure { inner, outer, .. } => [Some(inner), Some(outer)],
        DesignRule::MinExtension { layer, over, .. } => [Some(layer), Some(over)],
        DesignRule::Unsupported { .. } => [None, None],
    };
    layers.into_iter().flatten()
}

pub(super) fn validate_rule_layers(what: &'static str, rules: &[Rule], layers: &[LayerDef]) -> Result<()> {
    let known: BTreeSet<_> = layers.iter().map(|layer| layer.id).collect();
    for rule in rules {
        if let Some(layer) = rule_layers(&rule.rule).find(|layer| !known.contains(layer)) {
            return Err(Refusal::invalid(what, format!("rules.toml: rule {:?} refers to unknown layer ID {}", rule.id, layer.0)));
        }
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ViaDeck {
    vias: Vec<toml::Table>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ViaRecord {
    bottom: LayerId,
    cut: LayerId,
    top: LayerId,
    cut_size_nm: Coord,
    cut_spacing_nm: Coord,
}

pub(super) fn parse_vias(what: &'static str, text: &str, layers: &[LayerDef]) -> Result<Vec<ViaDef>> {
    let ViaDeck { vias } = parse_toml(what, "vias.toml", text)?;
    let known: BTreeMap<_, _> = layers.iter().map(|layer| (layer.id, layer)).collect();
    let mut names = BTreeSet::new();
    vias.into_iter()
        .enumerate()
        .map(|(index, mut fields)| {
            let name = identifier(what, &mut fields, "name", &format!("vias.toml: via entry {}", index + 1))?;
            if !names.insert(name.clone()) {
                return Err(Refusal::invalid(what, format!("vias.toml: duplicate via name {name:?}")));
            }
            let record: ViaRecord = fields.try_into().map_err(|error| Refusal::invalid(what, format!("vias.toml: via {name:?}: {error}")))?;
            let invalid = |reason: &str| Refusal::invalid(what, format!("vias.toml: via {name:?} {reason}"));
            let layer = |id: LayerId, role: &str| known.get(&id).ok_or_else(|| invalid(&format!("{role} refers to unknown layer ID {}", id.0)));
            let (bottom, top) = (layer(record.bottom, "bottom")?, layer(record.top, "top")?);
            layer(record.cut, "cut")?;
            if record.bottom == record.top || record.bottom == record.cut || record.top == record.cut {
                return Err(invalid("requires distinct bottom, cut and top layers"));
            }
            for (terminal, role) in [(bottom, "bottom"), (top, "top")] {
                if !terminal.conducting {
                    return Err(invalid(&format!("{role} layer {:?} (ID {}) must be conducting", terminal.name, terminal.id.0)));
                }
            }
            if record.cut_size_nm <= 0 {
                return Err(invalid("cut_size_nm must be positive"));
            }
            if record.cut_spacing_nm < 0 {
                return Err(invalid("cut_spacing_nm must be nonnegative"));
            }
            Ok(ViaDef {
                name,
                bottom: record.bottom,
                cut: record.cut,
                top: record.top,
                cut_size: record.cut_size_nm,
                cut_spacing: record.cut_spacing_nm,
            })
        })
        .collect()
}

pub(super) fn identifier(what: &'static str, fields: &mut toml::Table, key: &str, entry: &str) -> Result<String> {
    let Some(toml::Value::String(name)) = fields.remove(key) else {
        return Err(Refusal::invalid(what, format!("{entry} requires a string {key}")));
    };
    if name.is_empty() || name.trim() != name || name.chars().any(char::is_control) {
        return Err(Refusal::invalid(what, format!("{entry} has invalid {key} {name:?}")));
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GdsLayer, LayerPurpose};

    const WHAT: &str = "declaration test";
    const WIDE_AREA: &str = "170141183460469231731687303715884105727";
    const RULES: &str = r#"
[[rules]]
id = "M1.width"
kind = "min_width"
layer = 1
width_nm = 10

[[rules]]
id = "M1.space"
kind = "min_spacing"
layer = 1
other = 3
spacing_nm = 0

[[rules]]
id = "M1.local"
kind = "min_spacing"
layer = 1
spacing_nm = 15

[[rules]]
id = "M1.enclosure"
kind = "min_enclosure"
inner = 2
outer = 1
enclosure_nm = 0

[[rules]]
id = "M2.extension"
kind = "min_extension"
layer = 3
over = 2
extension_nm = 0

[[rules]]
id = "M2.area"
kind = "min_area"
layer = 3
area_nm2 = "170141183460469231731687303715884105727"

[[rules]]
id = "M2.density"
kind = "density"
layer = 3
min_percent = 20
max_percent = 100
window_nm = 1000

[[rules]]
id = "M1.antenna"
kind = "unsupported"
description = "Synthetic antenna rule"
"#;

    const VIAS: &str = r#"
[[vias]]
name = "via_wide"
bottom = 1
cut = 2
top = 3
cut_size_nm = 20
cut_spacing_nm = 0

[[vias]]
name = "via_tight"
bottom = 1
cut = 2
top = 3
cut_size_nm = 10
cut_spacing_nm = 12
"#;

    fn test_layers() -> [LayerDef; 4] {
        [(1, "metal1", true), (2, "cut", false), (3, "metal2", true), (4, "block", false)].map(|(id, name, conducting)| LayerDef {
            id: LayerId(u32::from(id)),
            name: name.to_owned(),
            gds: GdsLayer { layer: id, datatype: 0 },
            purpose: LayerPurpose::Drawing,
            conducting,
            conductor: None,
        })
    }

    fn assert_invalid<T>(result: Result<T>, expected: &[&str]) {
        assert!(
            matches!(&result, Err(Refusal::Invalid { what: WHAT, reason }) if expected.iter().all(|text| reason.contains(text))),
            "expected invalid declaration containing {expected:?}, got {:?}",
            result.err()
        );
    }

    fn spacing(other: Option<LayerId>, overlap: Permission, spacing: Coord) -> DesignRule {
        DesignRule::MinSpacing { layer: LayerId(1), other, overlap, spacing }
    }

    fn enclosure(inner_beside_outer: Permission) -> DesignRule {
        DesignRule::MinEnclosure { inner: LayerId(2), outer: LayerId(1), inner_beside_outer, enclosure: 0 }
    }

    #[test]
    fn parses_all_rule_kinds_in_authored_order() -> Result<()> {
        let rules = parse_rules(WHAT, RULES)?;
        let expected = [
            ("M1.width", DesignRule::MinWidth { layer: LayerId(1), width: 10 }),
            ("M1.space", spacing(Some(LayerId(3)), Permission::Forbidden, 0)),
            ("M1.local", spacing(None, Permission::Forbidden, 15)),
            ("M1.enclosure", enclosure(Permission::Forbidden)),
            ("M2.extension", DesignRule::MinExtension { layer: LayerId(3), over: LayerId(2), extension: 0 }),
            ("M2.area", DesignRule::MinArea { layer: LayerId(3), area_nm2: i128::MAX }),
            ("M2.density", DesignRule::Density { layer: LayerId(3), min_percent: 20, max_percent: 100, window: 1000 }),
            ("M1.antenna", DesignRule::Unsupported { description: "Synthetic antenna rule".into() }),
        ];
        assert_eq!(rules, expected.map(|(id, rule)| Rule { id: id.into(), rule }));
        validate_rule_layers(WHAT, &rules, &test_layers())?;

        let small = RULES.replace(&format!("\"{WIDE_AREA}\""), "42");
        assert_eq!(parse_rules(WHAT, &small)?[5].rule, DesignRule::MinArea { layer: LayerId(3), area_nm2: 42 });
        assert!(parse_rules(WHAT, "rules = []")?.is_empty());
        Ok(())
    }

    #[test]
    fn refuses_bad_rule_fields_with_the_authored_id() {
        for (original, replacement, id, field) in [
            ("width_nm = 10", "width_nm = 0", "M1.width", "width_nm"),
            ("width_nm = 10", "width_nm = 5.5", "M1.width", "floating point"),
            ("width_nm = 10", "width_nm = 10\nextra = true", "M1.width", "extra"),
            ("\"min_width\"", "\"diagonal_width\"", "M1.width", "diagonal_width"),
            ("spacing_nm = 0", "spacing_nm = -1", "M1.space", "spacing_nm"),
            ("enclosure_nm = 0", "enclosure_nm = -1", "M1.enclosure", "enclosure_nm"),
            ("extension_nm = 0", "extension_nm = -1", "M2.extension", "extension_nm"),
            (WIDE_AREA, "170141183460469231731687303715884105728", "M2.area", "area_nm2"),
            (WIDE_AREA, "0", "M2.area", "area_nm2"),
            ("max_percent = 100", "max_percent = 19", "M2.density", "min_percent"),
            ("max_percent = 100", "max_percent = 101", "M2.density", "max_percent"),
            ("window_nm = 1000", "window_nm = 0", "M2.density", "window_nm"),
            ("Synthetic antenna rule", " ", "M1.antenna", "description"),
        ] {
            assert_invalid(parse_rules(WHAT, &RULES.replace(original, replacement)), &["rules.toml", id, field]);
        }
        assert_invalid(parse_rules(WHAT, &RULES.replace("M1.local", "M1.space")), &["duplicate rule ID", "M1.space"]);
        assert_invalid(parse_rules(WHAT, &RULES.replace("M1.local", " ")), &["invalid id"]);
        assert_invalid(parse_rules(WHAT, "rules = []\nextra = true"), &["rules.toml", "extra"]);
    }

    /// Both positions are forbidden unless the package allows them, as before the fields existed.
    #[test]
    fn a_rule_says_whether_its_layers_may_overlap_or_lie_apart() -> Result<()> {
        for (text, permission) in [("forbidden", Permission::Forbidden), ("allowed", Permission::Allowed)] {
            let rules = parse_rules(WHAT, &RULES.replace("other = 3", &format!("other = 3\noverlap = \"{text}\"")))?;
            assert_eq!(rules[1].rule, spacing(Some(LayerId(3)), permission, 0));
            let rules = parse_rules(WHAT, &RULES.replace("inner = 2", &format!("inner = 2\ninner_beside_outer = \"{text}\"")))?;
            assert_eq!(rules[3].rule, enclosure(permission));

            // Without another layer there is nothing to permit, so either value is a mistake.
            for other in ["", "\nother = 1"] {
                let alone = RULES.replace("layer = 1\nspacing_nm = 15", &format!("layer = 1{other}\noverlap = \"{text}\"\nspacing_nm = 15"));
                assert_invalid(parse_rules(WHAT, &alone), &["M1.local", "overlap", "another layer"]);
            }
        }
        for (original, field, id) in [
            ("other = 3", "overlap = \"permitted\"", "M1.space"),
            ("other = 3", "overlap = true", "M1.space"),
            ("other = 3", "inner_beside_outer = \"allowed\"", "M1.space"),
            ("inner = 2", "inner_beside_outer = \"Allowed\"", "M1.enclosure"),
            ("inner = 2", "overlap = \"allowed\"", "M1.enclosure"),
            ("over = 2", "overlap = \"allowed\"", "M2.extension"),
            ("width_nm = 10", "overlap = \"allowed\"", "M1.width"),
        ] {
            assert_invalid(parse_rules(WHAT, &RULES.replace(original, &format!("{original}\n{field}"))), &["rules.toml", id]);
        }
        Ok(())
    }

    #[test]
    fn validates_all_rule_layer_roles() -> Result<()> {
        let rules = parse_rules(WHAT, RULES)?;
        let used: Vec<_> = rules.iter().map(|rule| rule_layers(&rule.rule).map(|layer| layer.0).collect::<Vec<_>>()).collect();
        assert_eq!(used, [vec![1], vec![1, 3], vec![1], vec![2, 1], vec![3, 2], vec![3], vec![3], vec![]]);
        for (old, new, id) in
            [("other = 3", "other = 99", "M1.space"), ("outer = 1", "outer = 99", "M1.enclosure"), ("over = 2", "over = 99", "M2.extension")]
        {
            let rules = parse_rules(WHAT, &RULES.replace(old, new))?;
            assert_invalid(validate_rule_layers(WHAT, &rules, &test_layers()), &[id, "unknown layer ID 99"]);
        }
        Ok(())
    }

    #[test]
    fn vias_follow_authored_order_and_require_valid_layers_and_dimensions() -> Result<()> {
        let layers = test_layers();
        let vias = parse_vias(WHAT, VIAS, &layers)?;
        let build = |name: &str, cut_size, cut_spacing| ViaDef {
            name: name.into(),
            bottom: LayerId(1),
            cut: LayerId(2),
            top: LayerId(3),
            cut_size,
            cut_spacing,
        };
        assert_eq!(vias, [build("via_wide", 20, 0), build("via_tight", 10, 12)]);
        assert!(parse_vias(WHAT, "vias = []", &layers)?.is_empty());

        for (original, replacement, diagnostic) in [
            ("cut = 2", "cut = 99", "cut refers to unknown layer ID 99"),
            ("cut = 2", "cut = 1", "distinct"),
            ("top = 3", "top = 4", "must be conducting"),
            ("bottom = 1", "bottom = 4", "must be conducting"),
            ("cut_size_nm = 20", "cut_size_nm = 0", "cut_size_nm"),
            ("cut_spacing_nm = 0", "cut_spacing_nm = -1", "cut_spacing_nm"),
            ("cut_size_nm = 20", "cut_size_nm = 20\nextra = true", "extra"),
        ] {
            assert_invalid(parse_vias(WHAT, &VIAS.replace(original, replacement), &layers), &["vias.toml", "via_wide", diagnostic]);
        }
        assert_invalid(parse_vias(WHAT, &VIAS.replace("via_tight", "via_wide"), &layers), &["duplicate via name", "via_wide"]);
        assert_invalid(parse_vias(WHAT, &VIAS.replace("via_tight", " "), &layers), &["invalid name"]);
        Ok(())
    }
}
