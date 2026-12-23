//! The declared rules as a generator needs them: the strictest value for each layer or pair of
//! layers, rounded up to the manufacturing grid.
//!
//! Lengths are `i128`. Parameters and rule values fit in `i64`, so a length rounded up to the grid
//! stays below 2^64, and the cell size limit keeps every sum of them far inside `i128`.

use std::collections::BTreeMap;

use siliconcraft_geometry::Coord;
use siliconcraft_pdk::{DesignRule, LayerDef, LayerId, LayerPurpose, Technology, ViaDef};

use crate::{Refusal, Result};

pub(crate) struct Rules<'a> {
    /// The function that refuses.
    pub what: &'static str,
    pub technology: &'a Technology,
    pub grid: i128,
    /// The vias the cell draws, each once.
    pub vias: Vec<&'a ViaDef>,
    widths: BTreeMap<LayerId, i128>,
    /// In square nanometres, as declared.
    areas: BTreeMap<LayerId, i128>,
    /// Keyed by the lower layer ID first, because spacing has no direction.
    spacings: BTreeMap<(LayerId, LayerId), i128>,
    /// Keyed by inner, then outer.
    enclosures: BTreeMap<(LayerId, LayerId), i128>,
    /// Keyed by the layer that extends, then the layer it extends over.
    extensions: BTreeMap<(LayerId, LayerId), i128>,
}

/// Keep the largest value declared for a key: every one of them has to hold.
fn keep_strictest<K: Ord>(table: &mut BTreeMap<K, i128>, key: K, value: i128) {
    let kept = table.entry(key).or_insert(value);
    *kept = value.max(*kept);
}

fn unordered(a: LayerId, b: LayerId) -> (LayerId, LayerId) {
    (a.min(b), a.max(b))
}

impl<'a> Rules<'a> {
    /// Read the rules of a technology. The package loader has already checked their values, but the
    /// fields of [`Technology`] are public, so the values are checked again here.
    pub fn new(what: &'static str, technology: &'a Technology) -> Result<Self> {
        if technology.grid <= 0 {
            return Err(Refusal::invalid(what, format!("the manufacturing grid must be positive, not {} nm", technology.grid)));
        }
        let mut rules = Self {
            what,
            technology,
            grid: i128::from(technology.grid),
            vias: Vec::new(),
            widths: BTreeMap::new(),
            areas: BTreeMap::new(),
            spacings: BTreeMap::new(),
            enclosures: BTreeMap::new(),
            extensions: BTreeMap::new(),
        };
        for rule in &technology.rules {
            let least = i128::from(matches!(rule.rule, DesignRule::MinWidth { .. } | DesignRule::MinArea { .. }));
            let checked = |value: i128| {
                if value < least {
                    return Err(Refusal::invalid(what, format!("rule {:?} has the value {value}, which must be at least {least}", rule.id)));
                }
                Ok(value)
            };
            let length = |value: Coord| Ok(rules.up(checked(i128::from(value))?));
            match rule.rule {
                DesignRule::MinWidth { layer, width } => {
                    let width = length(width)?;
                    keep_strictest(&mut rules.widths, layer, width);
                }
                DesignRule::MinArea { layer, area_nm2 } => {
                    let area = checked(area_nm2)?;
                    keep_strictest(&mut rules.areas, layer, area);
                }
                DesignRule::MinSpacing { layer, other, spacing } => {
                    let spacing = length(spacing)?;
                    keep_strictest(&mut rules.spacings, unordered(layer, other.unwrap_or(layer)), spacing);
                }
                DesignRule::MinEnclosure { inner, outer, enclosure } => {
                    let enclosure = length(enclosure)?;
                    keep_strictest(&mut rules.enclosures, (inner, outer), enclosure);
                }
                DesignRule::MinExtension { layer, over, extension } => {
                    let extension = length(extension)?;
                    keep_strictest(&mut rules.extensions, (layer, over), extension);
                }
                DesignRule::Density { .. } | DesignRule::Unsupported { .. } => {}
            }
        }
        Ok(rules)
    }

    /// Round up to the grid.
    pub fn up(&self, value: i128) -> i128 {
        self.down(value + self.grid - 1)
    }

    /// Round down to the grid.
    pub fn down(&self, value: i128) -> i128 {
        value.div_euclid(self.grid) * self.grid
    }

    /// Look up a via the cell draws. From here on its cut spacing counts as a rule of its cut layer.
    pub fn draw_via(&mut self, name: &str) -> Result<&'a ViaDef> {
        let via = self.technology.via(name)?;
        let unsupported = |reason: String| Err(Refusal::unsupported(self.what, format!("via {name:?} {reason}")));
        for (part, id) in [("bottom", via.bottom), ("cut", via.cut), ("top", via.top)] {
            let layer = self.layer(id)?;
            if layer.purpose != LayerPurpose::Drawing {
                return unsupported(format!("has the {part} layer {}, which must have the purpose drawing", self.name(id)));
            }
            if part != "cut" && !layer.conducting {
                return unsupported(format!("has the {part} layer {}, which must be conducting", self.name(id)));
            }
        }
        if via.bottom == via.cut || via.bottom == via.top || via.cut == via.top {
            return Err(Refusal::invalid(self.what, format!("via {name:?} needs three different layers")));
        }
        if via.cut_size <= 0 || via.cut_spacing < 0 {
            let reason =
                format!("via {name:?} needs a positive cut_size and a nonnegative cut_spacing, not {} and {}", via.cut_size, via.cut_spacing);
            return Err(Refusal::invalid(self.what, reason));
        }
        if i128::from(via.cut_size) % self.grid != 0 {
            return unsupported(format!("has a cut_size of {} nm, which is not a multiple of the {} nm manufacturing grid", via.cut_size, self.grid));
        }
        let spacing = self.up(i128::from(via.cut_spacing));
        keep_strictest(&mut self.spacings, (via.cut, via.cut), spacing);
        if !self.vias.contains(&via) {
            self.vias.push(via);
        }
        Ok(via)
    }

    pub fn width(&self, layer: LayerId) -> Option<i128> {
        self.widths.get(&layer).copied()
    }

    /// The least distance between shapes of two layers, or between shapes of one layer.
    pub fn spacing(&self, a: LayerId, b: LayerId) -> Option<i128> {
        self.spacings.get(&unordered(a, b)).copied()
    }

    /// The largest declared spacing that names this layer, or 0.
    pub fn widest_spacing(&self, layer: LayerId) -> i128 {
        self.spacings.iter().filter(|((a, b), _)| *a == layer || *b == layer).map(|(_, &spacing)| spacing).max().unwrap_or(0)
    }

    /// How far `outer` must reach past `inner` on every side. `min_extension` of `outer` over
    /// `inner` asks for the same thing.
    pub fn enclosure(&self, inner: LayerId, outer: LayerId) -> Option<i128> {
        self.enclosures.get(&(inner, outer)).copied().max(self.extension(outer, inner))
    }

    pub fn extension(&self, layer: LayerId, over: LayerId) -> Option<i128> {
        self.extensions.get(&(layer, over)).copied()
    }

    /// The least height on the grid at which a rectangle this wide has the layer's minimum area.
    pub fn height_for_area(&self, layer: LayerId, width: i128) -> Result<i128> {
        let Some(&area) = self.areas.get(&layer) else { return Ok(0) };
        let height = area.div_euclid(width) + i128::from(area.rem_euclid(width) != 0);
        if height > i128::from(Coord::MAX) {
            return Err(Refusal::overflow(self.what));
        }
        Ok(self.up(height))
    }

    pub fn layer(&self, id: LayerId) -> Result<&'a LayerDef> {
        let layer = self.technology.layers.iter().find(|layer| layer.id == id);
        layer.ok_or_else(|| Refusal::invalid(self.what, format!("the technology has no layer with the ID {}", id.0)))
    }

    /// The layer's name as a refusal shows it.
    pub fn name(&self, id: LayerId) -> String {
        match self.technology.layers.iter().find(|layer| layer.id == id) {
            Some(layer) => format!("{:?} (ID {})", layer.name, id.0),
            None => format!("ID {}", id.0),
        }
    }
}

/// Reads the rules a cell can't be drawn without. It notes every missing one, so a single refusal
/// names them all. A value it returns for a missing rule is never used: call [`Needs::finish`] first.
pub(crate) struct Needs<'r, 'a> {
    rules: &'r Rules<'a>,
    missing: Vec<String>,
    /// Rules declared as 0 where parts of the cell would touch.
    zero: Vec<String>,
}

impl<'r, 'a> Needs<'r, 'a> {
    pub fn new(rules: &'r Rules<'a>) -> Self {
        Self { rules, missing: Vec::new(), zero: Vec::new() }
    }

    fn take(&mut self, value: Option<i128>, may_be_zero: bool, name: String) -> i128 {
        let list = if value.is_none() { &mut self.missing } else { &mut self.zero };
        if (value.is_none() || (value == Some(0) && !may_be_zero)) && !list.contains(&name) {
            list.push(name);
        }
        value.unwrap_or(0)
    }

    pub fn width(&mut self, layer: LayerId) -> i128 {
        self.take(self.rules.width(layer), false, format!("min_width of {}", self.rules.name(layer)))
    }

    /// A spacing between implants, which may be 0.
    pub fn spacing(&mut self, a: LayerId, b: LayerId) -> i128 {
        self.any_spacing(a, b, true)
    }

    /// A spacing between conductors or cuts, where 0 would let two nets touch.
    pub fn clearance(&mut self, a: LayerId, b: LayerId) -> i128 {
        self.any_spacing(a, b, false)
    }

    /// The gap between two cuts. The vias of the cell always give a value. Cuts that abut would merge
    /// into a larger one, so 0 is refused.
    pub fn cut_gap(&mut self, cut: LayerId) -> i128 {
        self.take(self.rules.spacing(cut, cut), false, format!("the spacing of cuts on {}", self.rules.name(cut)))
    }

    fn any_spacing(&mut self, a: LayerId, b: LayerId, may_be_zero: bool) -> i128 {
        let (a, b) = unordered(a, b);
        let name = if a == b {
            format!("min_spacing of {}", self.rules.name(a))
        } else {
            format!("min_spacing of {} to {}", self.rules.name(a), self.rules.name(b))
        };
        self.take(self.rules.spacing(a, b), may_be_zero, name)
    }

    pub fn enclosure(&mut self, inner: LayerId, outer: LayerId) -> i128 {
        let name = format!("min_enclosure of {} in {}", self.rules.name(inner), self.rules.name(outer));
        self.take(self.rules.enclosure(inner, outer), true, name)
    }

    /// How far a gate must pass the diffusion. A gate that ends flush with it does not separate the
    /// source from the drain, so 0 is refused.
    pub fn end_cap(&mut self, gate: LayerId, active: LayerId) -> i128 {
        let name = format!("min_extension of {} over {}", self.rules.name(gate), self.rules.name(active));
        self.take(self.rules.extension(gate, active), false, name)
    }

    pub fn finish(self) -> Result<()> {
        let what = self.rules.what;
        if !self.missing.is_empty() {
            let reason = format!(
                "the package doesn't declare {} the cell depends on: {}. Declare 0 for a spacing, an enclosure or an extension only if the process has no such limit",
                if self.missing.len() == 1 { "a rule" } else { "rules" },
                self.missing.join("; ")
            );
            return Err(Refusal::unsupported(what, reason));
        }
        if !self.zero.is_empty() {
            let reason =
                format!("the package declares 0 for {}, but only a positive distance keeps those parts of the cell apart", self.zero.join("; "));
            return Err(Refusal::unsupported(what, reason));
        }
        Ok(())
    }
}
