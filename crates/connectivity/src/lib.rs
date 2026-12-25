//! Connectivity extracted from layout geometry, with shorts and opens
//!
//! - Design: DESIGN_SPEC.md §6.2
//! - Milestone: M2
//!
//! **Status:** extraction through the placed hierarchy for polygons with edges at any angle, net
//! lookup by point or shape, the geometry of a net, shorts, opens, and pin and label layers that
//! belong to a conductor are implemented. Wires with a sloped segment are refused. Incremental
//! updates are planned.
//!
//! This is connectivity of declared conductors, not device extraction. In [`extract`], a diffusion
//! shape that runs under a gate stays one conductor and joins the source and drain of its
//! transistor. [`extract_separated`] cuts named layers by others first, such as diffusion by gates.
//! `siliconcraft-lvs` uses it to find transistors.
//!
//! # What connects
//!
//! - A conductor is a shape with area on a layer the technology declares conducting. Two of them
//!   on one layer connect when they overlap or share an edge of positive length. Contact at a
//!   point does not connect, and neither do shapes with two common corners and a gap between them.
//! - Contact is judged as drawn, at any angle and without rounding or a tolerance. An overlap or a
//!   gap that is far narrower than 1 nm counts, although no process makes or keeps it. A sloped edge
//!   that should lie on another one has to have both of its ends on it.
//! - A cut is a shape with area on the cut layer of a via definition. It completes a via where it
//!   covers positive area of a conductor on the bottom layer and of one on the top layer. It then
//!   joins every conductor it covers on those two layers, wherever each of them meets the cut. A
//!   cut that completes several vias joins all their layers.
//! - A cut that completes no via joins nothing, even where it lies on two separate conductors of
//!   one layer. A cut that completes a via can also cover a conductor on a layer of another via,
//!   which it does not complete. That conductor stays apart. Both are reported as a
//!   [`DanglingCut`]. Each cut shape stands alone, so two abutting cuts that each cover one layer
//!   are two dangling cuts.
//! - Layers are taken as declared. A pin layer that conducts is a conductor apart from the drawing
//!   layer even when they share a GDS layer number, and only a via definition joins two layers. A
//!   shape on a layer that neither conducts, nor is the cut of a declared via, nor belongs to a
//!   conductor is not read or reported, so a via missing from the technology shows up as opens.
//! - The intended net recorded on an authored shape is not used (DESIGN_SPEC.md §6.2).
//!
//! # Points and squares
//!
//! - A point is on every conductor that has it inside or on its boundary. Without sloped edges at
//!   most two nets meet at a point. The corners of sloped shapes can be so narrow that any number of
//!   nets meet at one.
//! - A unit square can hold area of two sloped nets that do not touch, and is refused then.
//!   Everything else covers a square whole or not at all.
//!
//! # Labels and pins on their own layers
//!
//! Many processes draw names on a text layer and pins on a pin layer. The `conductor` of such a
//! layer ([`siliconcraft_pdk::LayerDef`]) says which conducting layer it belongs to.
//!
//! - A label there is looked up as if it stood on the conductor's own layer, and everything about
//!   labels holds for it: which net it is on, shorts, opens and coverage. Its own layer stays in
//!   [`PlacedLabel::placed`], and [`ExtractedNet::linked_names`] says which names need it.
//! - A shape with area there is a mark, never a conductor. It connects nothing, is on no net and
//!   gives no name. It has to lie on what is drawn on the conductor. If it does not, it is an
//!   [`UncoveredPin`]: the technology may mean it as metal, and then a net is missing a piece. A gap
//!   beside a sloped edge counts, however small it is.
//! - No link is guessed. A label on another layer that does not conduct names nothing, and is
//!   reported with that reason.
//!
//! # Names
//!
//! - Two labels give one name if [`net_key`] gives one key for both: names that differ only in the
//!   case of ASCII letters are one name, and so are `gnd` and `0`, the ground. Netlists and
//!   `siliconcraft-lvs` compare the names of nets by the same key. A rule of its own here would list
//!   a net as a short that is none in LVS, and pass over an open that LVS finds.
//! - [`Connectivity::shorts`], [`Connectivity::opens`], [`Connectivity::coverage`],
//!   [`Connectivity::status`] and [`ExtractedNet::linked_names`] all go by it.
//! - Results hold every name as its label writes it. A net with the labels `gnd` and `0` lists both,
//!   and that is no short.
//! - A name never joins anything. Two nets with one name stay two nets, and are an [`Open`].
//! - Any text is a name here. LVS reports one that a netlist cannot hold, such as `a b`, and does
//!   not count it among the names of a net.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use siliconcraft_database::{Database, PathStep, Provenance, ShapeId, ViewId, ViewKind};
use siliconcraft_geometry::{Point, Rect};
use siliconcraft_netlist::net_key;
use siliconcraft_pdk::{LayerId, Technology};
pub use siliconcraft_refusal::{Refusal, Result};

use expand::{Placed, expand};
use graph::{ChainSearch, Graph};
use members::Members;
use slopes::Budget;

mod expand;
mod graph;
mod layers;
mod members;
mod pins;
mod separate;
mod slopes;
#[cfg(test)]
mod tests;
mod tree;

/// One occurrence of an authored shape under the extracted view. The shape ID names the source
/// definition and the path tells its placements apart. The path is empty for a shape directly in
/// the extracted view. Occurrences order by path, then shape.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PlacedShape {
    pub path: Vec<PathStep>,
    pub shape: ShapeId,
    pub layer: LayerId,
}

/// Where a shape on `by` covers the layer `conductor`, there is no conductor on that layer. A gate
/// separates diffusion this way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Separation {
    pub conductor: LayerId,
    pub by: LayerId,
}

/// One occurrence of a label, with its anchor in the extracted view's coordinates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedLabel {
    /// The label itself, with the layer it is drawn on.
    pub placed: PlacedShape,
    pub at: Point,
    pub text: Arc<str>,
    /// The layer whose conductors the label names: the `conductor` of its own layer, or else its own
    /// layer. It does not conduct exactly if the label is reported as
    /// [`UnattachedReason::LayerNotConducting`].
    pub target: LayerId,
}

impl PlacedLabel {
    /// Whether the label is on a pin or label layer that belongs to a conductor.
    pub fn is_linked(&self) -> bool {
        self.target != self.placed.layer
    }
}

/// A shape on a pin or label layer that is not wholly on what is drawn on the conductor of that layer.
///
/// The shape is a mark, so nothing was connected through it. If the process makes metal from it, it has to be
/// drawn on the conductor's layer as well.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UncoveredPin {
    pub pin: PlacedShape,
    /// The layer that the shape has to lie on.
    pub conductor: LayerId,
    /// The box around the whole shape, in the extracted view's coordinates.
    pub bounds: Rect,
    /// The lower left corner of a unit square in which the shape has area without conductor: the
    /// lowest, then the leftmost. There can be more of them. Beside a sloped edge a part of the square
    /// can be covered, or lie outside the shape.
    pub gap: Point,
}

/// A net found from geometry. Kept apart from the intended (schematic) nets until LVS (§6.2).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExtractedNet {
    /// The different texts of the labels of the extracted view itself, sorted. They are more than one
    /// name, and then a [`Short`], unless [`net_key`] is equal for all of them.
    pub names: Vec<String>,
    /// Every label on the net's conductors, also from a layer that belongs to them, in path and
    /// shape order. A label inside a placed cell is listed here and gives no name. It is local to
    /// that cell: each placement of an inverter has its own `OUT`, so taking it as a name would
    /// report false opens and shorts.
    pub labels: Vec<PlacedLabel>,
    /// The net's conductors and the cuts that join them, in path and shape order. A shape that
    /// [`extract_separated`] cut is here once for each of its parts on the net.
    pub shapes: Vec<PlacedShape>,
}

/// Why a label is on no net.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnattachedReason {
    /// Its layer does not conduct, and the technology does not say which conductor it belongs to, so
    /// none is assumed. A pin or label layer can say so with its `conductor`.
    LayerNotConducting,
    /// No conductor on its [target](PlacedLabel::target) covers the anchor or has it on its boundary.
    NoConductor,
    /// These two nets meet at the anchor without connecting, and the label could name either.
    BetweenNets([usize; 2]),
}

/// A label that could not be attached to a net.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnattachedLabel {
    pub label: PlacedLabel,
    pub reason: UnattachedReason,
}

/// A cut that covers a conductor it does not join, or no conductor at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DanglingCut {
    pub cut: PlacedShape,
    /// The layers on which it covers a conductor, among those its vias could join.
    pub lands_on: Vec<LayerId>,
    /// The layers in `lands_on` that it joins, as the bottom or top of a via it completes. Empty
    /// for a cut that completes no via. Conductors on the other layers stay apart.
    pub joins: Vec<LayerId>,
}

/// A net with more than one name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Short {
    pub net: usize,
    /// Every name on the net as it is written, sorted. Some of them can be one name, such as `0` and
    /// `gnd` on a net that is also called `out`.
    pub names: Vec<String>,
    /// The labels at the two ends of `path`: one with the first of `names`, which can be written in
    /// another way there, and the nearest one with another name.
    pub between: [String; 2],
    /// A chain of connected shapes from a label with the first name to one with the second. No
    /// chain from the first name to any other name has fewer shapes. Cuts count as shapes. Ties
    /// go to the shapes that come first in the net, compared from the end of the chain.
    pub path: Vec<PlacedShape>,
}

/// One name on several nets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Open {
    /// The name as it is written, or the first way in byte order if the labels write it in several.
    /// [`ExtractedNet::labels_named`] finds the labels on each net, however they write it.
    pub name: String,
    /// The nets with this name, in ascending order. Each one is an island.
    pub nets: Vec<usize>,
}

impl Open {
    /// How many separate pieces the named net has.
    pub fn islands(&self) -> usize {
        self.nets.len()
    }
}

/// The names given by the labels of the extracted view itself. They are all that shorts and opens
/// can be found from. A name that is written in several ways counts once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NameCoverage {
    /// How many different names are on a net. Only two different names can show a short.
    pub names: usize,
    /// How many of them have labels in more than one place, which is a conducting layer and a point.
    /// Only such a name can show an open, because labels in one place are on one net. A label and one
    /// at the same point on a layer that belongs to its conductor are in one place.
    pub repeated: usize,
}

/// Everything besides shorts and opens that makes the [`Status`] of a result [`Status::Found`], in the view
/// and in the cells placed under it.
///
/// A report that takes this apart without `..` no longer compiles when a kind is added, so it cannot leave
/// one out unseen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LooseEnds<'a> {
    /// [`Connectivity::unattached_labels`].
    pub unattached_labels: &'a [UnattachedLabel],
    /// [`Connectivity::dangling_cuts`].
    pub dangling_cuts: &'a [DanglingCut],
    /// [`Connectivity::without_area`].
    pub without_area: &'a [PlacedShape],
    /// [`Connectivity::uncovered_pins`].
    pub uncovered_pins: &'a [UncoveredPin],
}

impl LooseEnds<'_> {
    /// How many there are of all kinds together.
    pub fn count(&self) -> usize {
        let Self { unattached_labels, dangling_cuts, without_area, uncovered_pins } = self;
        unattached_labels.len() + dangling_cuts.len() + without_area.len() + uncovered_pins.len()
    }
}

/// What an extraction shows about the view (DESIGN_SPEC.md §16.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// There is a short, an open or one of the [`LooseEnds`].
    Found,
    /// Nothing was found, but the labels of the view name a net in fewer than two places. Neither a
    /// short nor an open could have shown.
    NotChecked,
    /// Nothing was found from the names in the [`NameCoverage`].
    NothingFound,
}

/// The extracted connectivity of one layout view and everything placed under it.
///
/// An owned snapshot of one design revision, which stays usable after the design changes. Net
/// numbers are indices into [`Connectivity::nets`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connectivity {
    view: ViewId,
    provenance: Provenance,
    nets: Vec<ExtractedNet>,
    unattached_labels: Vec<UnattachedLabel>,
    dangling_cuts: Vec<DanglingCut>,
    without_area: Vec<PlacedShape>,
    uncovered_pins: Vec<UncoveredPin>,
    separations: Vec<Separation>,
    covered: Vec<PlacedShape>,
    graph: Graph,
    members: Members,
}

impl Connectivity {
    /// The extracted view, whose coordinates every point here uses.
    pub fn view(&self) -> ViewId {
        self.view
    }

    /// The design revision, PDK and tool version behind this result.
    pub fn provenance(&self) -> &Provenance {
        &self.provenance
    }

    /// The nets, ordered by their first shape.
    pub fn nets(&self) -> &[ExtractedNet] {
        &self.nets
    }

    /// Labels on no net, in path and shape order. Every label under the view is either here or in
    /// the `labels` of one net.
    pub fn unattached_labels(&self) -> &[UnattachedLabel] {
        &self.unattached_labels
    }

    /// Cuts that leave a conductor they cover apart, or cover none, in path and shape order. One
    /// that completes no via is on no net, unless its layer conducts and it is a conductor as well.
    pub fn dangling_cuts(&self) -> &[DanglingCut] {
        &self.dangling_cuts
    }

    /// Rectangles without width or height on conducting and cut layers, and on the pin and label
    /// layers of a conductor. They connect nothing and are on no net.
    pub fn without_area(&self) -> &[PlacedShape] {
        &self.without_area
    }

    /// Shapes on the pin and label layers of a conductor that are not wholly on it, each once, in
    /// path and shape order.
    ///
    /// They are compared with everything drawn on the conductor's layer, whichever cells it is placed
    /// in, before any separation. So the list is the same for [`extract`] and [`extract_separated`].
    /// While it is empty, drawing every such shape on its conductor's layer too would change no net.
    pub fn uncovered_pins(&self) -> &[UncoveredPin] {
        &self.uncovered_pins
    }

    /// The lists of loose ends together.
    pub fn loose_ends(&self) -> LooseEnds<'_> {
        LooseEnds {
            unattached_labels: &self.unattached_labels,
            dangling_cuts: &self.dangling_cuts,
            without_area: &self.without_area,
            uncovered_pins: &self.uncovered_pins,
        }
    }

    /// The separations this was extracted with, sorted, each once. Empty for [`extract`], so the two
    /// kinds of result can be told apart.
    pub fn separations(&self) -> &[Separation] {
        &self.separations
    }

    /// Conductors that the shapes separating them cover whole, in path and shape order. Nothing is
    /// left of them, so they are on no net. Empty for [`extract`].
    pub fn covered(&self) -> &[PlacedShape] {
        &self.covered
    }

    /// TODO(M2): Update after shapes changed, without re-extracting the whole view (DB-006).
    #[allow(unused_variables)] // Stub parameters.
    pub fn update(&mut self, database: &Database, changed: &[ShapeId]) -> Result<()> {
        Err(Refusal::not_implemented("connectivity::Connectivity::update", "§6.2"))
    }

    /// The net whose conductors on `layer` cover the point, boundary included.
    ///
    /// Several nets can meet at a point without connecting. None is a better answer there, so that
    /// point is refused with the two lowest net numbers. A layer that does not conduct is refused as well:
    /// a cut's net is found through the conductors it joins.
    pub fn net_at(&self, layer: LayerId, at: Point) -> Result<Option<usize>> {
        const WHAT: &str = "connectivity::Connectivity::net_at";
        match self.nets_on_point(WHAT, layer, at, 2)?[..] {
            [] => Ok(None),
            [net] => Ok(Some(net)),
            [first, second, ..] => {
                Err(Refusal::unsupported(WHAT, format!("nets {first} and {second} meet at {at:?} on layer {} without connecting", layer.0)))
            }
        }
    }

    /// Every net with a conductor on `layer` that covers the point, boundary included, in ascending order. At most two
    /// nets meet at a point if no conductor on it has a sloped edge, and otherwise there can be any number of them.
    ///
    /// Unlike [`Self::net_at`], this answers where several nets meet at the point. A layer that does not conduct is
    /// refused, and so is a point at which more than 2^26 comparisons with sloped shapes would find nothing.
    pub fn nets_at(&self, layer: LayerId, at: Point) -> Result<Vec<usize>> {
        self.nets_on_point("connectivity::Connectivity::nets_at", layer, at, usize::MAX)
    }

    /// All nets on the point, or the lowest two at least.
    fn nets_on_point(&self, what: &'static str, layer: LayerId, at: Point, most: usize) -> Result<Vec<usize>> {
        if !self.graph.conducts(layer) {
            return Err(Refusal::invalid(what, format!("the technology declares no conducting layer {}", layer.0)));
        }
        self.graph.nets_at(&self.members, (layer, at), most, &Budget::new(what, separate::LIMITS.fruitless))
    }

    /// The net whose conductor on `layer` has area in the unit square with its lower left corner at
    /// `corner`. Without a sloped edge there, it covers the square whole.
    ///
    /// Conductors on the four squares around a point can be asked for one by one where [`Self::net_at`]
    /// refuses it. Unlike a point, a square is on two nets only if sloped edges run through it, less than
    /// 1 nm apart in places. Such a square is refused with two of the nets. A layer that does not conduct
    /// is refused, and so is a square with the comparisons that [`Self::nets_at`] refuses.
    pub fn net_on_square(&self, layer: LayerId, corner: Point) -> Result<Option<usize>> {
        const WHAT: &str = "connectivity::Connectivity::net_on_square";
        if !self.graph.conducts(layer) {
            return Err(Refusal::invalid(WHAT, format!("the technology declares no conducting layer {}", layer.0)));
        }
        match self.graph.nets_on_square(&self.members, (layer, corner), &Budget::new(WHAT, separate::LIMITS.fruitless))?[..] {
            [] => Ok(None),
            [net] => Ok(Some(net)),
            [a, b, ..] => {
                let (first, second) = (a.min(b), a.max(b));
                let reason = format!("nets {first} and {second} both have area in the unit square at {corner:?} on layer {}", layer.0);
                Err(Refusal::unsupported(WHAT, reason))
            }
        }
    }

    /// Nets with several names, in net order. [`net_key`] says which labels give one name.
    pub fn shorts(&self) -> Result<Vec<Short>> {
        const WHAT: &str = "connectivity::Connectivity::shorts";
        let mut shorts = Vec::new();
        let mut search = None;
        for (number, net) in self.nets.iter().enumerate() {
            let [first, _, ..] = &net.names[..] else {
                continue;
            };
            let key = net_key(first);
            let first: BTreeSet<&str> = net.names.iter().map(String::as_str).filter(|name| net_key(name) == key).collect();
            if first.len() == net.names.len() {
                continue;
            }
            // Naming labels are in shape order, so equal texts stay in that order.
            let mut labels: Vec<_> = net.naming_labels().collect();
            labels.sort_by(|a, b| a.text.cmp(&b.text));
            let (starts, ends): (Vec<_>, Vec<_>) = labels.into_iter().partition(|label| first.contains(&*label.text));
            let anchors = |labels: &[&PlacedLabel]| labels.iter().map(|label| (label.target, label.at)).collect::<Vec<_>>();
            let search = search.get_or_insert_with(|| ChainSearch::new(&self.graph, Budget::new(WHAT, separate::LIMITS.fruitless)));
            let Some((chain, [start, end])) = search.shortest(&anchors(&starts), &anchors(&ends))? else {
                return Err(Refusal::invalid(WHAT, format!("no chain of shapes joins the names on net {number}")));
            };
            shorts.push(Short {
                net: number,
                names: net.names.clone(),
                between: [starts[start].text.to_string(), ends[end].text.to_string()],
                path: chain.into_iter().map(|node| self.placed(node).clone()).collect(),
            });
        }
        Ok(shorts)
    }

    /// Names on several nets, sorted by name. [`net_key`] says which labels give one name.
    pub fn opens(&self) -> Result<Vec<Open>> {
        let mut names: BTreeMap<String, (&str, Vec<usize>)> = BTreeMap::new();
        for (number, net) in self.nets.iter().enumerate() {
            for name in &net.names {
                let (first, nets) = names.entry(net_key(name)).or_insert_with(|| (name, Vec::new()));
                *first = (*first).min(name);
                // A net that writes the name in several ways is one piece.
                if nets.last() != Some(&number) {
                    nets.push(number);
                }
            }
        }
        let several = names.into_values().filter(|(_, nets)| nets.len() > 1);
        let mut opens: Vec<_> = several.map(|(name, nets)| Open { name: name.to_owned(), nets }).collect();
        opens.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        Ok(opens)
    }

    /// The names that shorts and opens were found from.
    pub fn coverage(&self) -> NameCoverage {
        // The first place of each name, and whether it has another.
        let mut names = BTreeMap::new();
        for label in self.nets.iter().flat_map(ExtractedNet::naming_labels) {
            let place = (label.target, label.at);
            let (first, repeated) = names.entry(net_key(&label.text)).or_insert((place, false));
            *repeated |= *first != place;
        }
        NameCoverage { names: names.len(), repeated: names.values().filter(|(_, repeated)| *repeated).count() }
    }

    /// Whether anything was found, and whether there was anything to find it from.
    pub fn status(&self) -> Status {
        let NameCoverage { names, repeated } = self.coverage();
        let on_each: Vec<usize> = self.nets.iter().map(ExtractedNet::name_count).collect();
        let shorted = on_each.iter().any(|&names| names > 1);
        // A name on several nets counts once for each of them.
        let open = on_each.iter().sum::<usize>() > names;
        if shorted || open || self.loose_ends().count() > 0 {
            Status::Found
        } else if names < 2 && repeated == 0 {
            Status::NotChecked
        } else {
            Status::NothingFound
        }
    }
}

impl ExtractedNet {
    /// The labels that name the net: those of the extracted view itself. They come first in `labels`, so
    /// the labels of placed cells, which can be very many, are not looked at.
    pub fn naming_labels(&self) -> impl Iterator<Item = &PlacedLabel> {
        let naming = self.labels.partition_point(|label| label.placed.path.is_empty());
        self.labels.iter().take(naming)
    }

    /// The labels that give the net this name, however they write it. [`net_key`] says which do.
    ///
    /// This looks at every label that names the net.
    pub fn labels_named(&self, name: &str) -> impl Iterator<Item = &PlacedLabel> {
        let key = net_key(name);
        self.naming_labels().filter(move |label| net_key(&label.text) == key)
    }

    /// How many different names the net has. A name that is written in several ways counts once.
    fn name_count(&self) -> usize {
        if self.names.len() < 2 { self.names.len() } else { self.names.iter().map(|name| net_key(name)).collect::<BTreeSet<_>>().len() }
    }

    /// The names that no label on a conductor's own layer gives this net, however it writes them, each
    /// as it is written with the layers of its labels. The net would lose exactly these without the
    /// labels on layers that belong to a conductor.
    pub fn linked_names(&self) -> BTreeMap<&str, BTreeSet<LayerId>> {
        let mut names: BTreeMap<&str, BTreeSet<LayerId>> = BTreeMap::new();
        let mut own = BTreeSet::new();
        for label in self.naming_labels() {
            if label.is_linked() {
                names.entry(&label.text).or_default().insert(label.placed.layer);
            } else {
                own.insert(&*label.text);
            }
        }
        if !names.is_empty() {
            let own: BTreeSet<String> = own.into_iter().map(net_key).collect();
            names.retain(|name, _| !own.contains(&net_key(name)));
        }
        names
    }
}

/// Extract the nets of a layout view and everything placed under it.
///
/// The result is exact for polygons with edges at any angle over the full coordinate range. These
/// inputs refuse the whole call, because leaving them out could hide a short or invent an open:
///
/// - a polygon that is not simple, or a path without a supported exact Manhattan outline, on a
///   conducting or cut layer, or on the pin or label layer of a conductor. The refusal names the
///   shape. The corners of a path with a sloped segment are not at whole nanometres, so such a wire
///   has to be drawn as a polygon. Such geometry on other layers is not read;
/// - a shape on a layer the technology does not declare;
/// - a technology without a conducting layer, or with several and no via;
/// - a technology in which the `conductor` of a layer is not what a package may declare
///   ([`siliconcraft_pdk::check_conductors`]);
/// - a placed cell without a layout, or one whose origin or geometry is placed outside the
///   coordinate range;
/// - a hierarchy that places more than 2^21 rectangles and labels, or whose placement paths have
///   more than 2^24 steps in all. A polygon counts as the rectangles it divides into, and a cut's
///   rectangle once for each layer its vias could join, and once more if its own layer conducts.
///   Pins count like conductors. A polygon with a sloped edge divides at the height of each of its
///   corners, and a piece with a sloped side counts as two. The count runs before anything is placed;
/// - more than 2^24 lookups of what covers the pins, for all of them together. Each rectangle of a pin
///   takes at most one for each rectangle of the conductor under it, and one for a gap. Passing over 16
///   parts of it that are covered up to different heights counts as one more. Where the pin or the
///   conductor has a sloped edge, each comparison of a part of the pin with a piece of the conductor
///   counts as one;
/// - more than 2^26 comparisons with sloped shapes that find no contact. Wires at 45 degrees take few,
///   and so do short ones at any angle. The limit is reached by more than about 10000 wires side by side
///   in another direction, each as long as all of them are wide, and by as many sloped shapes with a
///   corner at one point. The refusal names the layer.
///
/// Checking the outline of a path takes time quadratic in its number of points.
pub fn extract(database: &Database, view: ViewId, technology: &Technology) -> Result<Connectivity> {
    trace("connectivity::extract", database, view, technology, &[], separate::LIMITS)
}

/// Extract the nets as [`extract`] does, after cutting conductors where another layer covers them.
///
/// Each placed shape on the `conductor` of a [`Separation`] is replaced by its edge-connected parts
/// outside all shapes on `by`, whichever cells they are placed in. Each part is a conductor of its
/// own, and every rule about contact applies to what remains. So diffusion `[0,0,300,240]` under a
/// gate `[100,-20,200,260]` leaves `[0,0,100,240]` and `[200,0,300,240]` on two nets unless something
/// else joins them, a contact on the gate does not reach the diffusion below it, and a contact on
/// both joins both. Without separations the result is that of [`extract`].
///
/// These inputs are refused as well:
///
/// - a separation of a layer that does not conduct, or that also holds the cuts of a via, one by
///   itself, and one by a layer that neither conducts nor holds cuts;
/// - a separating shape with a sloped edge that runs through a separated conductor, even where another
///   shape covers that edge. A gate may bend beside the active area. The refusal names both shapes and
///   the edge;
/// - a separated conductor with a sloped edge, if a separating shape shares area with it;
/// - more than 2^22 overlaps between a rectangle of a separated conductor and one of the merged
///   shapes that separate it, or a sloped piece of one of them. They are counted before anything is cut;
/// - parts that exceed the limits of [`extract`] on rectangles and path steps.
pub fn extract_separated(database: &Database, view: ViewId, technology: &Technology, separations: &[Separation]) -> Result<Connectivity> {
    trace("connectivity::extract_separated", database, view, technology, separations, separate::LIMITS)
}

fn trace(
    what: &'static str,
    database: &Database,
    view: ViewId,
    technology: &Technology,
    separations: &[Separation],
    limits: separate::Limits,
) -> Result<Connectivity> {
    let top = database.view(view)?;
    if top.kind != ViewKind::Layout {
        return Err(Refusal::invalid(what, format!("{view:?} is a {:?} view, expected a layout", top.kind)));
    }
    let layers = layers::read_layers(what, technology)?;
    let separations: Vec<_> = BTreeSet::from_iter(separations.iter().copied()).into_iter().collect();
    let mut placed = expand(what, database, top, &layers)?;
    let budget = Budget::new(what, limits.fruitless);
    let uncovered_pins = pins::uncovered(what, std::mem::take(&mut placed.pins), &placed, limits.lookups, &budget)?;
    let (mut placed, covered) = separate::cut(what, database, placed, &layers, &separations, limits, &budget)?;
    let (graph, dangling) = Graph::new(&mut placed, &layers, &budget)?;
    let (net_of, count) = graph.trace(&budget)?;
    let corners = graph.corners(&net_of);
    let members = Members::new(net_of, count, &dangling, corners);
    let Placed { shapes, labels, without_area, .. } = placed;
    let dangling_cuts =
        dangling.into_iter().map(|cut| DanglingCut { cut: shapes[cut.node].clone(), lands_on: cut.lands_on, joins: cut.joins }).collect();
    let mut nets = vec![ExtractedNet::default(); count];
    for (shape, net) in shapes.into_iter().zip(&members.net_of) {
        if let Some(net) = *net {
            nets[net].shapes.push(shape);
        }
    }
    let mut unattached_labels = Vec::new();
    // Many narrow corners can be at one point, and all of them are looked at for each quadrant. So labels at one point on
    // a layer with sloped conductors take one search.
    let mut searched: BTreeMap<_, Vec<usize>> = BTreeMap::new();
    for label in labels {
        let place = (label.target, label.at);
        let found = match searched.get(&place) {
            Some(found) => found.clone(),
            None => {
                let found = graph.nets_at(&members, place, 2, &budget)?;
                if graph.has_slopes(label.target) {
                    searched.insert(place, found.clone());
                }
                found
            }
        };
        let reason = match found[..] {
            _ if !graph.conducts(label.target) => UnattachedReason::LayerNotConducting,
            [] => UnattachedReason::NoConductor,
            [net] => {
                nets[net].labels.push(label);
                continue;
            }
            [first, second, ..] => UnattachedReason::BetweenNets([first, second]),
        };
        unattached_labels.push(UnattachedLabel { label, reason });
    }
    for net in &mut nets {
        let names: BTreeSet<_> = net.naming_labels().map(|label| label.text.to_string()).collect();
        net.names = names.into_iter().collect();
    }
    let provenance = Provenance {
        revision: database.revision()?,
        pdk: technology.lock.clone(),
        tool: "SiliconCraft connectivity".to_owned(),
        tool_version: env!("CARGO_PKG_VERSION").to_owned(),
    };
    Ok(Connectivity { view, provenance, nets, unattached_labels, dangling_cuts, without_area, uncovered_pins, separations, covered, graph, members })
}
