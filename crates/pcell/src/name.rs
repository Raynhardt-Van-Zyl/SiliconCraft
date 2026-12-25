//! A cell name that stands for everything in a generated cell.

use sha2::{Digest, Sha256};
use siliconcraft_database::Geometry;

use crate::{CellSource, GeneratedCell, MosParams, ParamValue, Refusal, Result};

/// The most characters of the device name that begin the name.
const DEVICE: usize = 12;
/// The bytes of the digest that end it, each as two digits.
const DIGEST: usize = 8;
/// What is hashed first. It changes if the list of fields does.
const FORMAT: &str = "siliconcraft-cell/1";

impl GeneratedCell {
    /// The name for this cell in a library: at most 12 characters of the device, `_` and 16 hexadecimal digits, such as
    /// `nmos_core_0123456789abcdef`. So it has at most 29 characters, all letters, digits or `_`, and fits in GDSII with
    /// room for a suffix.
    ///
    /// The digits are the start of a SHA-256 over the generator with its version, the package, the parameters and every
    /// shape. The same cell always has the same name, and another generator, package, parameter or shape gives another one.
    /// `params` are those that the cell was generated with.
    ///
    /// It names the cell as it is generated. Somebody can edit it in the library afterwards, so whoever finds a cell of this
    /// name has to compare the shapes.
    pub fn content_name(&self, params: &MosParams) -> Result<String> {
        const WHAT: &str = "pcell::GeneratedCell::content_name";
        let CellSource { generator, version, pdk } = &self.source;
        let mut hash = Sha256::new();
        // With its length in front, no text can run into the next one.
        let mut add = |text: &str| {
            hash.update(format!("{}:", text.len()));
            hash.update(text);
        };
        // The case of the digits is no difference between two packages.
        let package = pdk.sha256.to_ascii_lowercase();
        for text in [FORMAT, generator, &version.to_string(), &pdk.name, &pdk.version, &package] {
            add(text);
        }
        for (name, value) in params.values() {
            add(&name);
            add(&match value {
                ParamValue::Length(value) => value.to_string(),
                ParamValue::Count(value) => value.to_string(),
                ParamValue::Flag(value) => value.to_string(),
                ParamValue::Text(value) => value,
            });
        }
        for (layer, geometry) in &self.shapes {
            let Geometry::Rect(area) = geometry else {
                return Err(Refusal::unsupported(WHAT, "only a cell of rectangles has such a name"));
            };
            add(&layer.0.to_string());
            for side in [area.min.x, area.min.y, area.max.x, area.max.y] {
                add(&side.to_string());
            }
        }
        let is_plain = |letter: char| letter.is_ascii_alphanumeric() || letter == '_';
        let device = params.device.chars().take(DEVICE).map(|letter| if is_plain(letter) { letter } else { '_' });
        let digits = hash.finalize().into_iter().take(DIGEST).map(|byte| format!("{byte:02x}"));
        Ok(device.chain(['_']).chain(digits.collect::<String>().chars()).collect())
    }
}
