//! The declared rules as a generator needs them: the strictest value for each layer or pair of
//! layers, rounded up to the manufacturing grid.
//!
//! Lengths are `i128`. Parameters and rule values fit in `i64`, so a length rounded up to the grid
//! stays below 2^64, and the cell size limit keeps every sum of them far inside `i128`.

use std::collections::BTreeMap;

use siliconcraft_geometry::Coord;
use siliconcraft_pdk::{DesignRule, LayerDef, LayerId, LayerPurpose, Permission, Technology, ViaDef};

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
    /// The IDs of the spacing rules that forbid their two layers to overlap, keyed like `spacings`.
    no_overlap: BTreeMap<(LayerId, LayerId), Vec<&'a str>>,
    /// The IDs of the enclosure rules that forbid a shape of `inner` beside `outer`, keyed like `enclosures`.
    no_inner_beside: BTreeMap<(LayerId, LayerId), Vec<&'a str>>,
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
            no_overlap: BTreeMap::new(),
            no_inner_beside: BTreeMap::new(),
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
                DesignRule::MinSpacing { layer, other, overlap, spacing } => {
                    let spacing = length(spacing)?;
                    let pair = unordered(layer, other.unwrap_or(layer));
                    keep_strictest(&mut rules.spacings, pair, spacing);
                    if overlap == Permission::Forbidden {
                        rules.no_overlap.entry(pair).or_default().push(&rule.id);
                    }
                }
                DesignRule::MinEnclosure { inner, outer, inner_beside_outer, enclosure } => {
                    let enclosure = length(enclosure)?;
                    keep_strictest(&mut rules.enclosures, (inner, outer), enclosure);
                    if inner_beside_outer == Permission::Forbidden {
                        rules.no_inner_beside.entry((inner, outer)).or_default().push(&rule.id);
                    }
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

    /// The IDs of all rules that forbid two layers to overlap.
    fn forbids_overlap(&self, a: LayerId, b: LayerId) -> &[&'a str] {
        self.no_overlap.get(&unordered(a, b)).map_or(&[], Vec::as_slice)
    }

    /// The IDs of all rules that forbid a shape of `inner` that shares no area with `outer`.
    fn forbids_beside(&self, inner: LayerId, outer: LayerId) -> &[&'a str] {
        self.no_inner_beside.get(&(inner, outer)).map_or(&[], Vec::as_slice)
    }

    /// Whether a via of the cell with this cut layer starts on this layer.
    pub fn cut_starts_on(&self, cut: LayerId, bottom: LayerId) -> bool {
        self.vias.iter().any(|via| via.cut == cut && via.bottom == bottom)
    }

    /// Whether a via of the cell with this cut layer starts on another layer, beside this one.
    pub fn cut_starts_beside(&self, cut: LayerId, bottom: LayerId) -> bool {
        self.vias.iter().any(|via| via.cut == cut && via.bottom != bottom)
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

/// Reads the rules a cell can't be drawn without. It notes every rule that is missing or forbids what the cell
/// has to do, so a single refusal names them all. A value it returns for a missing rule is never used: call
/// [`Needs::finish`] first.
pub(crate) struct Needs<'r, 'a> {
    rules: &'r Rules<'a>,
    missing: Vec<String>,
    /// Rules declared as 0 where parts of the cell would touch.
    zero: Vec<String>,
    /// Rules without a permission that the cell needs.
    forbidding: Vec<String>,
}

fn note(list: &mut Vec<String>, entry: String) {
    if !list.contains(&entry) {
        list.push(entry);
    }
}

impl<'r, 'a> Needs<'r, 'a> {
    pub fn new(rules: &'r Rules<'a>) -> Self {
        Self { rules, missing: Vec::new(), zero: Vec::new(), forbidding: Vec::new() }
    }

    fn take(&mut self, value: Option<i128>, may_be_zero: bool, name: String) -> i128 {
        match value {
            None => note(&mut self.missing, name),
            Some(0) if !may_be_zero => note(&mut self.zero, name),
            Some(_) => {}
        }
        value.unwrap_or(0)
    }

    pub fn width(&mut self, layer: LayerId) -> i128 {
        self.take(self.rules.width(layer), false, format!("min_width of {}", self.rules.name(layer)))
    }

    /// A spacing of an implant, which may be 0. `overlaps` says whether the cell itself draws the two layers over
    /// each other.
    pub fn spacing(&mut self, a: LayerId, b: LayerId, overlaps: bool) -> i128 {
        self.any_spacing(a, b, overlaps, true)
    }

    /// A spacing between conductors or cuts, where 0 would let two nets touch. `overlaps` is the same as in
    /// [`Self::spacing`].
    pub fn clearance(&mut self, a: LayerId, b: LayerId, overlaps: bool) -> i128 {
        self.any_spacing(a, b, overlaps, false)
    }

    /// The gap between two cuts. The vias of the cell always give a value. Cuts that abut would merge
    /// into a larger one, so 0 is refused.
    pub fn cut_gap(&mut self, cut: LayerId) -> i128 {
        self.take(self.rules.spacing(cut, cut), false, format!("the spacing of cuts on {}", self.rules.name(cut)))
    }

    fn any_spacing(&mut self, a: LayerId, b: LayerId, overlaps: bool, may_be_zero: bool) -> i128 {
        let rules = self.rules;
        for id in rules.forbids_overlap(a, b).iter().filter(|_| overlaps) {
            let entry = format!("rule {id:?} doesn't say overlap = \"allowed\", but the cell needs {} to overlap {}", rules.name(a), rules.name(b));
            note(&mut self.forbidding, entry);
        }
        let (a, b) = unordered(a, b);
        let mut name = format!("min_spacing of {}", rules.name(a));
        if a != b {
            name += &format!(" to {}", rules.name(b));
        }
        if overlaps {
            name += " with overlap = \"allowed\"";
        }
        self.take(rules.spacing(a, b), may_be_zero, name)
    }

    /// `beside` says whether the cell also has shapes of `inner` that share no area with `outer`.
    pub fn enclosure(&mut self, inner: LayerId, outer: LayerId, beside: bool) -> i128 {
        let rules = self.rules;
        for id in rules.forbids_beside(inner, outer).iter().filter(|_| beside) {
            let layers = format!("{} beside {}", rules.name(inner), rules.name(outer));
            note(&mut self.forbidding, format!("rule {id:?} doesn't say inner_beside_outer = \"allowed\", but the cell also needs {layers}"));
        }
        let mut name = format!("min_enclosure of {} in {}", rules.name(inner), rules.name(outer));
        if beside {
            name += " with inner_beside_outer = \"allowed\"";
        }
        self.take(rules.enclosure(inner, outer), true, name)
    }

    /// How far a gate must pass the diffusion. A gate that ends flush with it does not separate the
    /// source from the drain, so 0 is refused.
    pub fn end_cap(&mut self, gate: LayerId, active: LayerId) -> i128 {
        let name = format!("min_extension of {} over {}", self.rules.name(gate), self.rules.name(active));
        self.take(self.rules.extension(gate, active), false, name)
    }

    pub fn finish(self) -> Result<()> {
        let mut reasons = Vec::new();
        if !self.missing.is_empty() {
            reasons.push(format!(
                "the package doesn't declare {} the cell depends on: {}. Declare 0 for a spacing, an enclosure or an extension only if the process has no such limit",
                if self.missing.len() == 1 { "a rule" } else { "rules" },
                self.missing.join("; ")
            ));
        }
        if !self.zero.is_empty() {
            let zero = self.zero.join("; ");
            reasons.push(format!("the package declares 0 for {zero}, but only a positive distance keeps those parts of the cell apart"));
        }
        if !self.forbidding.is_empty() {
            reasons.push(format!("{}. Add the field if that is what the process means", self.forbidding.join("; ")));
        }
        if reasons.is_empty() { Ok(()) } else { Err(Refusal::unsupported(self.rules.what, reasons.join(". "))) }
    }
}
