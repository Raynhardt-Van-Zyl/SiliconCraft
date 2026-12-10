//! Physical quantities, units and layout length input, independent of UI or project state.
//!
//! Ported from PCBCraft's `pcbcraft-units` (`crates/units/src/lib.rs`) at
//! tangency-labs/pcbcraft revision `94de587cd2fd09d391d1f5565225e5022cc6e6a4`,
//! MIT OR Apache-2.0, copyright 2026 PCBCraft contributors. SiliconCraft adds the
//! nanometre and micrometre units an IC layout is drawn in and makes the micrometre the
//! default; see ATTRIBUTION.md.
//!
//! [`quantity`] supplies canonical physical values and the standard unit registry. Layout
//! lengths are whole integer nanometres (`i64`). A caller supplies the default unit for bare
//! text; a suffix overrides it. Conversion rounds once to the nearest nanometre, and callers
//! apply their own manufacturing-grid, width or spacing constraints afterward.
//!
//! ```
//! use siliconcraft_units::{Unit, edit_label, parse_length};
//!
//! assert_eq!(parse_length("0.13 um", Unit::Nm), Ok(130));
//! assert_eq!(parse_length("130 nm", Unit::Um), Ok(130));
//! assert_eq!(parse_length("1.5", Unit::Um), Ok(1_500));
//! let draft = edit_label(-1_005, Unit::Um);
//! assert_eq!(parse_length(&draft, Unit::Nm), Ok(-1_005));
//! ```

/// Canonical physical quantities and standard unit definitions shared by every host.
pub mod quantity;

use std::fmt;

use serde::{Deserialize, Serialize};

/// Nanometres in one micrometre (micron).
pub const NM_PER_UM: i64 = 1_000;
/// Nanometres in one millimetre.
pub const NM_PER_MM: i64 = 1_000_000;
/// Nanometres in one mil (a thousandth of an inch), exactly.
pub const NM_PER_MIL: i64 = 25_400;
/// Nanometres in one inch.
const NM_PER_INCH: i64 = 1000 * NM_PER_MIL;
/// The largest length [`parse_length`] accepts either side of zero: one kilometre, well inside
/// the range where every nanometre is exact in `f64`.
pub const MAX_LENGTH_NM: i64 = 1_000_000_000_000;

/// The explicit default for bare human-entered lengths and the unit of exact edit text.
/// Callers choose it; parsing never reads a view preference.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Unit {
    /// Nanometres, the database unit.
    Nm,
    /// Micrometres, the unit IC layouts and design rules are usually written in.
    #[default]
    Um,
    /// Millimetres, for die and package dimensions.
    Mm,
    /// Thousandths of an inch, for package and board-facing dimensions.
    Mil,
}

impl Unit {
    /// Every unit, in display order.
    pub const ALL: [Self; 4] = [Self::Nm, Self::Um, Self::Mm, Self::Mil];

    /// The unit's short name, as shown after a value: `nm`, `um`, `mm` or `mil`.
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Nm => "nm",
            Self::Um => "um",
            Self::Mm => "mm",
            Self::Mil => "mil",
        }
    }

    /// Exact nanometres per unit; this factor does not apply field-specific bounds.
    pub const fn nm_per_unit(self) -> i64 {
        match self {
            Self::Nm => 1,
            Self::Um => NM_PER_UM,
            Self::Mm => NM_PER_MM,
            Self::Mil => NM_PER_MIL,
        }
    }

    /// Decimal places that let any whole nanometre round-trip through [`edit_label`].
    const fn edit_decimals(self) -> usize {
        match self {
            Self::Nm => 0,
            Self::Um => 3,
            Self::Mil => 5,
            Self::Mm => 6,
        }
    }
}

/// Why typed text is not a length.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LengthError {
    /// No non-whitespace input was supplied.
    Empty,
    /// The numeric portion is missing or malformed.
    NotANumber,
    /// The text after the number, which is not a known unit.
    Unit(String),
    /// Further from zero than [`MAX_LENGTH_NM`].
    OutOfRange,
}

impl fmt::Display for LengthError {
    /// Preserve the shared conversion diagnostics without applying field-specific validation.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "Enter a length, such as 0.13 um or 130 nm"),
            Self::NotANumber => write!(f, "Enter a number, such as 0.13 um or 130 nm"),
            Self::Unit(unit) => write!(f, "Unknown unit \"{unit}\". Use nm, um, mm, mil or in"),
            Self::OutOfRange => write!(f, "That length is too large"),
        }
    }
}

/// Read a typed length in whole nanometres. An optional `-` or `+` may lead; then a decimal
/// number; then, with or without a space and in any case, `nm`, `um`, `µm`, `μm`, `micron`,
/// `microns`, `mm`, `mil`, `mils`, `th`, `thou`, `in` or `"`. A number with no unit is in
/// `default`. The value is rounded once to the nearest nanometre and must be within
/// [`MAX_LENGTH_NM`] of zero. Exponents and unknown units are refused, so nothing is guessed.
/// Callers check any narrower range, and any manufacturing grid, of their own.
pub fn parse_length(text: &str, default: Unit) -> Result<i64, LengthError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(LengthError::Empty);
    }
    let (negative, rest) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let split = rest.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(rest.len());
    let (number, unit) = rest.split_at(split);
    let nm_per_unit = match unit.trim().to_lowercase().as_str() {
        "" => default.nm_per_unit(),
        "nm" => 1,
        "um" | "µm" | "μm" | "micron" | "microns" => NM_PER_UM,
        "mm" => NM_PER_MM,
        "mil" | "mils" | "th" | "thou" => NM_PER_MIL,
        "in" | "\"" => NM_PER_INCH,
        _ if number.is_empty() => return Err(LengthError::NotANumber),
        _ => return Err(LengthError::Unit(unit.trim().to_owned())),
    };
    if !number.bytes().any(|b| b.is_ascii_digit()) {
        return Err(LengthError::NotANumber);
    }
    let value: f64 = number.parse().map_err(|_| LengthError::NotANumber)?;
    let nm = (value * nm_per_unit as f64).round();
    if !nm.is_finite() || nm > MAX_LENGTH_NM as f64 {
        return Err(LengthError::OutOfRange);
    }
    let nm = nm as i64;
    Ok(if negative { -nm } else { nm })
}

/// Format an editable length with enough precision to round-trip whole nanometres through
/// [`parse_length`] within [`MAX_LENGTH_NM`]. An explicit suffix keeps a draft's physical meaning
/// when the display unit changes. Display-only rounding must remain separate from editable text.
pub fn edit_label(nm: i64, unit: Unit) -> String {
    let decimals = unit.edit_decimals();
    let text = format!("{:.*}", decimals, nm as f64 / unit.nm_per_unit() as f64);
    let text = if decimals == 0 { text.as_str() } else { text.trim_end_matches('0').trim_end_matches('.') };
    format!("{text} {}", unit.symbol())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// IC units convert exactly to the nanometre, and a value typed in any unit lands on the
    /// same nanometre.
    #[test]
    fn layout_units_convert_exactly() {
        assert_eq!(parse_length("0.13 um", Unit::Mm), Ok(130));
        assert_eq!(parse_length("130nm", Unit::Mm), Ok(130));
        assert_eq!(parse_length("0.005 µm", Unit::Mm), Ok(5));
        assert_eq!(parse_length("0.005 μm", Unit::Mm), Ok(5));
        assert_eq!(parse_length("2 microns", Unit::Nm), Ok(2_000));
        assert_eq!(parse_length("1 mm", Unit::Nm), Ok(NM_PER_MM));
        assert_eq!(parse_length("100 mil", Unit::Mm), Ok(2_540_000));
        assert_eq!(parse_length("1 in", Unit::Mm), Ok(1000 * NM_PER_MIL));
        assert_eq!(parse_length("0.5\"", Unit::Mm), Ok(500 * NM_PER_MIL));
    }

    /// Editing an unchanged field must preserve every nanometre, including values that labels
    /// round to zero and coordinates near the accepted extremes, read back in any unit.
    #[test]
    fn editable_lengths_round_trip_nanometres() {
        for unit in Unit::ALL {
            for other in Unit::ALL {
                for nm in [0, 1, -1, 5, 130, 25_401, -123_456_789, 987_299_999, MAX_LENGTH_NM - 1, -MAX_LENGTH_NM] {
                    assert_eq!(parse_length(&edit_label(nm, unit), other), Ok(nm), "{nm} {unit:?} read as {other:?}");
                }
            }
        }
    }

    /// A bare number takes the explicit default; a suffix overrides it in any case and spacing.
    #[test]
    fn bare_numbers_use_the_explicit_default_and_suffixes_override_it() {
        assert_eq!(parse_length("0.5", Unit::Um), Ok(500));
        assert_eq!(parse_length("500", Unit::Nm), Ok(500));
        assert_eq!(parse_length("50", Unit::Mil), Ok(1_270_000));
        assert_eq!(parse_length("1.27MM", Unit::Um), Ok(1_270_000));
        assert_eq!(parse_length(" 0.5 UM ", Unit::Mm), Ok(500));
        assert_eq!(parse_length("50th", Unit::Mm), Ok(1_270_000));
        assert_eq!(parse_length(".5 um", Unit::Nm), Ok(500));
        assert_eq!(parse_length("5.", Unit::Um), Ok(5_000));
    }

    /// Both signs parse, and negative zero becomes the canonical integer zero.
    #[test]
    fn signed_lengths_parse_to_canonical_nanometres() {
        assert_eq!(parse_length("-0.25 um", Unit::Mm), Ok(-250));
        assert_eq!(parse_length("+1.5", Unit::Um), Ok(1_500));
        assert_eq!(parse_length("-0", Unit::Nm), Ok(0));
    }

    /// Rounding happens once, at the nanometre, even far from zero; the limit is a kilometre.
    #[test]
    fn precision_holds_near_the_limits() {
        assert_eq!(parse_length("0.0004 um", Unit::Nm), Ok(0));
        assert_eq!(parse_length("0.0005 um", Unit::Nm), Ok(1));
        assert_eq!(parse_length("1000000 mm", Unit::Um), Ok(MAX_LENGTH_NM));
        assert_eq!(parse_length("-1000000 mm", Unit::Um), Ok(-MAX_LENGTH_NM));
        assert_eq!(parse_length("1000000.000001 mm", Unit::Um), Err(LengthError::OutOfRange));
        assert_eq!(parse_length("123456.789012 mm", Unit::Um), Ok(123_456_789_012));
        assert_eq!(parse_length(&"9".repeat(400), Unit::Mm), Err(LengthError::OutOfRange));
    }

    /// Text that isn't a plain length is refused with the reason, never guessed at.
    #[test]
    fn invalid_text_is_refused() {
        assert_eq!(parse_length("  ", Unit::Um), Err(LengthError::Empty));
        assert_eq!(parse_length("um", Unit::Um), Err(LengthError::NotANumber));
        assert_eq!(parse_length("-", Unit::Um), Err(LengthError::NotANumber));
        assert_eq!(parse_length(".", Unit::Um), Err(LengthError::NotANumber));
        assert_eq!(parse_length("1.2.3", Unit::Um), Err(LengthError::NotANumber));
        assert_eq!(parse_length("--5", Unit::Um), Err(LengthError::NotANumber));
        assert_eq!(parse_length("1e3", Unit::Um), Err(LengthError::Unit("e3".into())));
        assert_eq!(parse_length("5 cm", Unit::Um), Err(LengthError::Unit("cm".into())));
        assert_eq!(parse_length("5 um nm", Unit::Um), Err(LengthError::Unit("um nm".into())));
        assert_eq!(LengthError::Unit("cm".into()).to_string(), "Unknown unit \"cm\". Use nm, um, mm, mil or in");
    }

    /// Unit identity and default stay independent of any view; edit text names its unit.
    #[test]
    fn the_default_unit_is_the_micrometre() {
        assert_eq!(Unit::default(), Unit::Um);
        assert_eq!(edit_label(130, Unit::Um), "0.13 um");
        assert_eq!(edit_label(130, Unit::Nm), "130 nm");
        assert_eq!(edit_label(1_000, Unit::Um), "1 um");
    }
}
