//! A layout as nested groups of placed shapes, for work that has to be bounded by a screen.
//!
//! [`HierarchySpatialIndex`](super::HierarchySpatialIndex) lists every placed shape in an area, which can be
//! more than any memory holds. [`LayoutGroups`] offers the shapes in groups, from large to small, with what
//! is in each of them. The caller goes into a group, or passes it as a whole.

use std::collections::{BTreeMap, BTreeSet};

use siliconcraft_database::{ArraySpec, CellId, Database, Geometry, InstanceId, PathStep, ShapeId, ViewId, ViewKind};
use siliconcraft_geometry::{Point, Rect, Transform};
use siliconcraft_pdk::LayerId;

use super::placement::{ArrayWindow, IndexBlock, WideRect, WideTransform};
use crate::{Refusal, Result, layout_view};

#[cfg(test)]
mod tests;
mod tree;

use tree::Tree;

const WHAT: &str = "layout::LayoutGroups";
/// The most memory for the layers of the groups: 2^28 bytes. It only matters with thousands of layers.
const MAX_LAYER_SET_BYTES: u128 = 1 << 28;
/// The most parts of a layout that wait while a walk is inside another part. Each takes about 200 bytes. A
/// level of the hierarchy leaves a few tens waiting, so this is reached with thousands of levels.
const MAX_WAITING: usize = 1 << 18;

/// A closed box in the open layout's coordinates. It may leave the `i64` range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WideBox {
    pub min: [i128; 2],
    pub max: [i128; 2],
}

impl From<WideRect> for WideBox {
    fn from(rect: WideRect) -> Self {
        Self { min: rect.min, max: rect.max }
    }
}

impl From<WideBox> for WideRect {
    fn from(bounds: WideBox) -> Self {
        Self { min: bounds.min, max: bounds.max }
    }
}

impl From<Rect> for WideBox {
    fn from(rect: Rect) -> Self {
        WideRect::from(rect).into()
    }
}

impl WideBox {
    /// Whether the two boxes share at least a point.
    pub fn touches(&self, other: &WideBox) -> bool {
        (0..2).all(|axis| self.min[axis] <= other.max[axis] && other.min[axis] <= self.max[axis])
    }
}

/// What the caller will draw for a shape, in the shape's own coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cover {
    /// Contains all of it.
    pub bounds: Rect,
    pub detail: Detail,
}

/// How a shape relates to its box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Detail {
    /// The box is the shape.
    Box,
    /// A label. The box is its anchor.
    Anchor,
    /// A shape with an exact outline inside the box.
    Exact,
    /// A shape that can only be drawn approximately, inside the box.
    Approximate,
}

/// Where a placed cell is in the open layout.
#[derive(Debug, Clone, Copy)]
pub struct Placement(WideTransform);

impl Placement {
    /// Follow the instances of a path down from a layout view. A path that is not in the design is refused.
    pub fn along(database: &Database, view: ViewId, path: &[PathStep]) -> Result<Self> {
        const WHAT: &str = "layout::Placement::along";
        let mut here = Some(layout_view(database, view, WHAT)?);
        let mut to_top = WideTransform::default();
        for step in path {
            let missing = || Refusal::invalid(WHAT, format!("{step:?} is not placed on this path of {view:?}"));
            let instance = here.and_then(|view| view.instances.get(&step.instance)).ok_or_else(missing)?;
            let array = instance.array.unwrap_or(SINGLE);
            if step.column >= array.columns || step.row >= array.rows {
                return Err(missing());
            }
            let offset = [(array.column_pitch.x, array.row_pitch.x), (array.column_pitch.y, array.row_pitch.y)]
                .map(|(column, row)| i128::from(column) * i128::from(step.column) + i128::from(row) * i128::from(step.row));
            to_top = WideTransform::from(instance.transform).translated(offset)?.compose(to_top)?;
            here = database.find_view(instance.master, ViewKind::Layout)?.map(|view| database.view(view)).transpose()?;
        }
        Ok(Self(to_top))
    }

    /// Where a point of the placed cell is in the open layout.
    pub fn place(&self, point: Point) -> Result<[i128; 2]> {
        self.0.place([point.x.into(), point.y.into()])
    }

    /// Where a point of the open layout is in the placed cell.
    pub fn local(&self, point: [i128; 2]) -> Result<[i128; 2]> {
        self.0.local(point)
    }
}

/// A set of the positions in [`LayoutGroups::layers`], one bit for each.
#[derive(Debug, Clone, Copy)]
pub struct LayerSet<'a>(&'a [u64]);

impl<'a> LayerSet<'a> {
    /// The set whose position `p` is bit `p % 64` of word `p / 64`. Positions beyond the words are not in it.
    pub fn from_words(words: &'a [u64]) -> Self {
        Self(words)
    }

    /// Whether the sets have a layer in common.
    pub fn intersects(self, other: LayerSet<'_>) -> bool {
        self.0.iter().zip(other.0).any(|(a, b)| a & b != 0)
    }

    /// Whether a position is in the set.
    pub fn contains(self, position: usize) -> bool {
        self.0.get(position / 64).is_some_and(|word| word >> (position % 64) & 1 == 1)
    }

    /// The positions, ascending.
    pub fn positions(self) -> impl Iterator<Item = usize> + 'a {
        self.0.iter().enumerate().flat_map(|(index, &word)| ones(index, word))
    }

    /// The positions that are in both sets, ascending. The others cost no more than reading the words.
    pub fn shared(self, other: LayerSet<'a>) -> impl Iterator<Item = usize> + 'a {
        self.0.iter().zip(other.0).enumerate().flat_map(|(index, (&a, &b))| ones(index, a & b))
    }
}

/// The positions of the set bits in the word at an index.
fn ones(index: usize, word: u64) -> impl Iterator<Item = usize> {
    std::iter::successors((word != 0).then_some(word), |word| Some(word & (word - 1)).filter(|&word| word != 0))
        .map(move |word| index * 64 + word.trailing_zeros() as usize)
}

/// Two groups of one walk with equal places hold the same shapes at the same coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Place {
    /// A placed cell has the number of the cell. A block of an array has the number of the cell around it,
    /// with the number of the array and the size of the block.
    cell: u32,
    array: Option<(u32, [u32; 2])>,
    orientation: u8,
    offset: [i128; 2],
}

/// The elements of a block of an array, along the open layout's x and y.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Repeat {
    /// The size of one element's box.
    pub element: [u128; 2],
    /// The distance between neighbours. It is 0 along an axis with one element.
    pub pitch: [u128; 2],
}

/// A branch of a cell's tree, a block of array elements, or one placed cell.
#[derive(Debug, Clone, Copy)]
pub struct Group<'a> {
    pub bounds: WideBox,
    /// The layers of the shapes in the group. Each has at least one.
    pub layers: LayerSet<'a>,
    /// How many shapes there are on all layers, stopping at `u64::MAX`.
    pub shapes: u64,
    /// Whether a label is among them.
    pub labels: bool,
    /// Set for a block of elements whose columns and rows run along different axes.
    pub repeat: Option<Repeat>,
    /// Set where the same shapes can come again at the same place: for a placed cell that has placements of
    /// its own, and for a block of an array that puts elements on top of each other.
    pub place: Option<Place>,
}

/// One placed shape.
#[derive(Debug, Clone, Copy)]
pub struct GroupedShape<'a> {
    pub view: ViewId,
    pub shape: ShapeId,
    /// The position in [`LayoutGroups::layers`].
    pub layer: usize,
    pub bounds: WideBox,
    pub detail: Detail,
    pub placement: Placement,
    pub path: &'a [PathStep],
}

/// What a walk does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Go on, and into the group.
    Into,
    /// Go on after the group.
    Past,
    /// End the walk. What was not visited is reported to [`Walker::unvisited`].
    Stop,
}

/// Decides how far a walk goes.
pub trait Walker {
    fn group(&mut self, group: &Group<'_>) -> Result<Step>;
    /// [`Step::Into`] and [`Step::Past`] mean the same here.
    fn shape(&mut self, shape: &GroupedShape<'_>) -> Result<Step>;
    /// Called when a walk ends early, once for the part that stopped it and once for each part still waiting. A
    /// part is a group, so up to seven shapes that were visited can be in one with the shape that stopped it.
    /// A walk also ends early by itself when more than 2^18 parts are waiting.
    fn unvisited(&mut self, bounds: &WideBox, layers: LayerSet<'_>) -> Result<()>;
}

/// What a layout has that its groups do not.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LeftOut {
    /// How many authored shapes had no box, however often their cells are placed.
    pub shapes: u64,
    /// The first of them, from the open layout down, with the reason.
    pub first: Option<(ViewId, ShapeId, String)>,
    /// Cells that are placed but have no layout, with how many elements place each of them directly.
    pub cells_without_layout: Vec<(CellId, u128)>,
}

const SINGLE: ArraySpec = ArraySpec { columns: 1, rows: 1, column_pitch: Point { x: 0, y: 0 }, row_pitch: Point { x: 0, y: 0 } };

/// An owned index of a layout and everything placed in it. Each cell is stored once, so it takes memory for
/// what the design stores and not for what it places. It does not follow later edits.
///
/// Unlike [`HierarchySpatialIndex`](super::HierarchySpatialIndex) it leaves out what it cannot index and
/// says so in [`LayoutGroups::left_out`].
#[derive(Debug, Clone)]
pub struct LayoutGroups {
    layers: Vec<LayerId>,
    /// The cells, each after the ones placed in it, so the open layout is the last.
    cells: Vec<CellGroups>,
    /// The layer sets of all groups, `set_words` each.
    sets: Vec<u64>,
    set_words: usize,
    left_out: LeftOut,
}

#[derive(Debug, Clone)]
struct CellGroups {
    view: ViewId,
    shapes: Vec<ShapeItem>,
    shape_tree: Tree,
    arrays: Vec<ArrayItem>,
    array_tree: Tree,
    /// Everything in the cell. A cell without shapes has none.
    whole: Option<Summary>,
}

#[derive(Debug, Clone, Copy)]
struct ShapeItem {
    bounds: Rect,
    shape: ShapeId,
    layer: u32,
    detail: Detail,
}

/// An instance, which is an array of one element if it is not one.
#[derive(Debug, Clone, Copy)]
struct ArrayItem {
    instance: InstanceId,
    /// The number of the placed cell, which has shapes.
    master: u32,
    transform: Transform,
    array: ArraySpec,
    /// Whether two elements can be at the same place.
    overlays: bool,
}

/// What is in a group.
#[derive(Debug, Clone, Copy)]
struct Summary {
    bounds: WideRect,
    /// Where its layers start in [`LayoutGroups::sets`].
    set: usize,
    shapes: u64,
    labels: bool,
}

impl Summary {
    fn and(self, other: Self) -> Self {
        Self {
            bounds: self.bounds.union(other.bounds),
            set: self.set,
            shapes: self.shapes.saturating_add(other.shapes),
            labels: self.labels || other.labels,
        }
    }
}

/// Whether two elements of an array can be at the same place.
fn overlays(array: ArraySpec) -> bool {
    let (p, q) = (array.column_pitch, array.row_pitch);
    let still = |pitch: Point, count: u32| count > 1 && pitch == Point::default();
    // The difference of two i64 products fits i128.
    let parallel = i128::from(p.x) * i128::from(q.y) == i128::from(p.y) * i128::from(q.x);
    still(p, array.columns) || still(q, array.rows) || (parallel && array.columns > 1 && array.rows > 1)
}

impl LayoutGroups {
    /// Index a layout view and everything placed in it. `cover` says what is drawn for a shape. A shape it
    /// refuses is left out, and so is a placed cell that has no layout.
    pub fn build(database: &Database, view: ViewId, cover: impl Fn(&Geometry) -> Result<Cover>) -> Result<Self> {
        Self::build_within(database, view, cover, MAX_LAYER_SET_BYTES)
    }

    fn build_within(database: &Database, view: ViewId, cover: impl Fn(&Geometry) -> Result<Cover>, max_set_bytes: u128) -> Result<Self> {
        layout_view(database, view, WHAT)?;
        let mut left_out = LeftOut::default();
        let mut missing: BTreeMap<CellId, u128> = BTreeMap::new();
        let mut used = BTreeSet::new();
        let mut groups = 0u128;
        // From the open layout down, so the first shape left out is one the reader finds.
        let mut stored = Vec::new();
        for (cell, _) in database.hierarchy(view)? {
            let Some(view) = database.find_view(cell, ViewKind::Layout)? else {
                missing.entry(cell).or_default();
                continue;
            };
            let layout = database.view(view)?;
            let mut shapes = Vec::with_capacity(layout.shapes.len());
            for shape in layout.shapes.values() {
                match cover(&shape.geometry) {
                    Ok(cover) => {
                        used.insert(shape.layer);
                        shapes.push((shape.id, shape.layer, cover));
                    }
                    Err(reason) => {
                        left_out.shapes += 1;
                        left_out.first.get_or_insert_with(|| (view, shape.id, reason.to_string()));
                    }
                }
            }
            groups += 1 + Tree::nodes_for(shapes.len()) + Tree::nodes_for(layout.instances.len());
            stored.push((cell, layout, shapes));
        }
        let layers: Vec<LayerId> = used.into_iter().collect();
        let set_words = layers.len().div_ceil(64);
        let bytes = groups * set_words as u128 * 8;
        if bytes > max_set_bytes {
            let reason = format!("{} layers in {groups} groups of shapes need {bytes} bytes, more than {max_set_bytes}", layers.len());
            return Err(Refusal::unsupported(WHAT, reason));
        }

        let mut index = Self { layers, cells: Vec::with_capacity(stored.len()), sets: Vec::new(), set_words, left_out };
        let mut numbers: BTreeMap<CellId, u32> = BTreeMap::new();
        for (cell, layout, shapes) in stored.into_iter().rev() {
            let number = u32::try_from(index.cells.len()).map_err(|_| Refusal::overflow(WHAT))?;
            let shapes = shapes
                .into_iter()
                .map(|(shape, layer, Cover { bounds, detail })| {
                    let layer = index.layers.binary_search(&layer).ok().and_then(|position| u32::try_from(position).ok());
                    Ok(ShapeItem { bounds, shape, layer: layer.ok_or(Refusal::overflow(WHAT))?, detail })
                })
                .collect::<Result<Vec<_>>>()?;
            let mut arrays = Vec::new();
            for instance in layout.instances.values() {
                let array = instance.array.unwrap_or(SINGLE);
                if let Some(places) = missing.get_mut(&instance.master) {
                    *places += u128::from(array.columns) * u128::from(array.rows);
                }
                let master = numbers.get(&instance.master).copied().filter(|&master| index.cells[master as usize].whole.is_some());
                if let Some(master) = master
                    && IndexBlock::all(array).is_some()
                {
                    arrays.push(ArrayItem { instance: instance.id, master, transform: instance.transform, array, overlays: overlays(array) });
                }
            }
            let shape_boxes: Vec<WideRect> = shapes.iter().map(|shape| shape.bounds.into()).collect();
            let array_boxes = arrays.iter().map(|array| index.array_bounds(array)).collect::<Result<Vec<_>>>()?;
            let (shapes, shape_tree) = index.plant(shapes, &shape_boxes, |index, item, bounds| {
                let set = index.new_set();
                index.sets[set + item.layer as usize / 64] |= 1 << (item.layer % 64);
                Ok(Summary { bounds, set, shapes: 1, labels: item.detail == Detail::Anchor })
            })?;
            let (arrays, array_tree) = index.plant(arrays, &array_boxes, |index, item, bounds| {
                let master = index.cells[item.master as usize].whole.ok_or_else(|| Refusal::invalid(WHAT, "an array of a cell without shapes"))?;
                let elements = u128::from(item.array.columns) * u128::from(item.array.rows);
                let shapes = u64::try_from(elements.saturating_mul(master.shapes.into())).unwrap_or(u64::MAX);
                let set = index.new_set();
                index.add_layers(set, master.set);
                Ok(Summary { bounds, set, shapes, ..master })
            })?;
            let whole = match (shape_tree.root(), array_tree.root()) {
                (Some(shapes), Some(arrays)) => {
                    let set = index.new_set();
                    index.add_layers(set, shapes.set);
                    index.add_layers(set, arrays.set);
                    Some(Summary { set, ..shapes.and(arrays) })
                }
                (root, None) | (None, root) => root,
            };
            index.cells.push(CellGroups { view: layout.id, shapes, shape_tree, arrays, array_tree, whole });
            numbers.insert(cell, number);
        }
        index.left_out.cells_without_layout = missing.into_iter().collect();
        Ok(index)
    }

    /// Sort items into a tree. `summary` says what is in one item, with a layer set of its own.
    fn plant<T: Copy>(
        &mut self,
        items: Vec<T>,
        boxes: &[WideRect],
        mut summary: impl FnMut(&mut Self, &T, WideRect) -> Result<Summary>,
    ) -> Result<(Vec<T>, Tree)> {
        let order = tree::packed_order(boxes).ok_or(Refusal::overflow(WHAT))?;
        let sorted: Vec<T> = order.iter().map(|&position| items[position as usize]).collect();
        drop(items);
        let tree = Tree::build(sorted.len(), |children| {
            let own = self.sets.len();
            let mut whole: Option<Summary> = None;
            for child in children {
                let next = match child {
                    tree::Child::Item(position) => summary(self, &sorted[position], boxes[order[position] as usize])?,
                    tree::Child::Node(node) => {
                        let set = self.new_set();
                        self.add_layers(set, node.set);
                        Summary { set, ..node }
                    }
                };
                whole = Some(match whole {
                    Some(whole) => {
                        self.add_layers(whole.set, next.set);
                        // The set of the node stays, and the one of the child goes.
                        self.sets.truncate(own + self.set_words);
                        whole.and(next)
                    }
                    None => next,
                });
            }
            whole.ok_or_else(|| Refusal::invalid(WHAT, "a group without shapes"))
        })?;
        Ok((sorted, tree))
    }

    fn new_set(&mut self) -> usize {
        let start = self.sets.len();
        self.sets.resize(start + self.set_words, 0);
        start
    }

    fn add_layers(&mut self, to: usize, from: usize) {
        for word in 0..self.set_words {
            self.sets[to + word] |= self.sets[from + word];
        }
    }

    fn layer_set(&self, set: usize) -> LayerSet<'_> {
        LayerSet(&self.sets[set..set + self.set_words])
    }

    /// The box around the first element of an array, in the coordinates of the cell it is in.
    fn element_bounds(&self, item: &ArrayItem) -> Result<WideRect> {
        let master = self.cells[item.master as usize].whole.ok_or_else(|| Refusal::invalid(WHAT, "an array of a cell without shapes"))?;
        WideTransform::from(item.transform).place_rect(master.bounds)
    }

    fn array_bounds(&self, item: &ArrayItem) -> Result<WideRect> {
        let block = IndexBlock::all(item.array).ok_or_else(|| Refusal::invalid(WHAT, "an array without elements"))?;
        self.element_bounds(item)?.displaced(block.envelope(item.array))
    }

    fn whole(&self) -> Option<Summary> {
        self.cells.last().and_then(|cell| cell.whole)
    }

    /// The box around everything in the open layout. A layout without shapes has none.
    pub fn bounds(&self) -> Option<WideBox> {
        self.whole().map(|whole| whole.bounds.into())
    }

    /// The layers that have shapes, ascending.
    pub fn layers(&self) -> &[LayerId] {
        &self.layers
    }

    /// How many placed shapes there are, stopping at `u64::MAX`.
    pub fn shapes(&self) -> u64 {
        self.whole().map_or(0, |whole| whole.shapes)
    }

    pub fn left_out(&self) -> &LeftOut {
        &self.left_out
    }

    /// Visit what touches a closed area: the shapes of a cell before the cells placed in it, and a group before
    /// anything inside it. With [`Step::Into`] for every group, each placed shape whose box touches the area is
    /// visited once. The order depends only on the design. An array is cut to the part near the area first.
    ///
    /// The walk keeps its place in a list and not on the call stack, however deep cells are nested.
    // `dyn`, so that all of it is compiled in this crate, where the small functions it calls can be inlined.
    pub fn walk(&self, area: &WideBox, walker: &mut dyn Walker) -> Result<()> {
        self.walk_within(area, walker, MAX_WAITING)
    }

    fn walk_within(&self, area: &WideBox, walker: &mut dyn Walker, max_waiting: usize) -> Result<()> {
        if (0..2).any(|axis| area.min[axis] > area.max[axis]) {
            return Err(Refusal::invalid(WHAT, format!("inverted area {area:?}")));
        }
        let Some(top) = self.cells.len().checked_sub(1) else {
            return Ok(());
        };
        let mut walk = Walk { index: self, waiting: Vec::new(), levels: Vec::new(), path: Vec::new(), area: (*area).into() };
        walk.enter(top, WideTransform::default(), false)?;
        while let Some(part) = walk.waiting.pop() {
            let step = walk.visit(&part, walker)?;
            if step == Step::Stop || walk.waiting.len() > max_waiting {
                if step == Step::Stop {
                    walk.report(&part, walker)?;
                }
                return walk.waiting.iter().rev().try_for_each(|part| walk.report(part, walker));
            }
        }
        Ok(())
    }
}

/// A walk in progress.
struct Walk<'a> {
    index: &'a LayoutGroups,
    waiting: Vec<Part>,
    /// The cells from the open layout down to the one being visited.
    levels: Vec<Level<'a>>,
    /// The step into each level but the first.
    path: Vec<PathStep>,
    area: WideRect,
}

struct Level<'a> {
    number: u32,
    cell: &'a CellGroups,
    to_top: WideTransform,
    /// The area in the cell's own coordinates.
    area: WideRect,
}

/// Something in the cell at a level that touches the area.
#[derive(Clone, Copy)]
struct Part {
    level: usize,
    /// In the open layout's coordinates.
    bounds: WideRect,
    kind: PartKind,
}

#[derive(Clone, Copy)]
enum PartKind {
    /// A node of one of the cell's trees. `known` if the walker has just gone into a group with the same
    /// contents.
    Node {
        arrays: bool,
        node: usize,
        known: bool,
    },
    Block {
        array: usize,
        block: IndexBlock,
        window: ArrayWindow,
    },
}

impl<'a> Walk<'a> {
    /// Go into a cell. `known` if the walker has just gone into a group of everything in it.
    fn enter(&mut self, number: usize, to_top: WideTransform, known: bool) -> Result<()> {
        let index = self.index;
        let cell = &index.cells[number];
        self.levels.push(Level { number: number as u32, cell, to_top, area: to_top.local_rect(self.area)? });
        let trees = [(true, &cell.array_tree), (false, &cell.shape_tree)];
        let known = known && trees.iter().any(|(_, tree)| tree.root().is_none());
        for (arrays, tree) in trees {
            if let Some(node) = tree.root_position() {
                self.wait_for_node(arrays, node, known)?;
            }
        }
        Ok(())
    }

    fn wait(&mut self, bounds: WideRect, kind: PartKind) -> Result<()> {
        let level = self.levels.len() - 1;
        let bounds = self.levels[level].to_top.place_rect(bounds)?;
        self.waiting.push(Part { level, bounds, kind });
        Ok(())
    }

    fn wait_for_node(&mut self, arrays: bool, node: usize, known: bool) -> Result<()> {
        let level = &self.levels[self.levels.len() - 1];
        let tree = if arrays { &level.cell.array_tree } else { &level.cell.shape_tree };
        let bounds = tree.node(node).bounds;
        if level.area.intersection(bounds).is_some() { self.wait(bounds, PartKind::Node { arrays, node, known }) } else { Ok(()) }
    }

    /// Offer some shapes of the last cell to the walker.
    fn visit_shapes(&self, positions: std::ops::Range<usize>, walker: &mut dyn Walker) -> Result<Step> {
        let level = &self.levels[self.levels.len() - 1];
        for item in &level.cell.shapes[positions] {
            let bounds = item.bounds.into();
            if level.area.intersection(bounds).is_none() {
                continue;
            }
            let step = walker.shape(&GroupedShape {
                view: level.cell.view,
                shape: item.shape,
                layer: item.layer as usize,
                bounds: level.to_top.place_rect(bounds)?.into(),
                detail: item.detail,
                placement: Placement(level.to_top),
                path: &self.path,
            })?;
            if step == Step::Stop {
                return Ok(step);
            }
        }
        Ok(Step::Into)
    }

    /// Wait for the part of an array that is near the area.
    fn wait_for_array(&mut self, position: usize) -> Result<()> {
        let level = &self.levels[self.levels.len() - 1];
        let item = &level.cell.arrays[position];
        let element = self.index.element_bounds(item)?;
        let window = level.area.offset_window(element)?;
        let restricted = IndexBlock::all(item.array).and_then(|block| block.restrict(item.array, window));
        match restricted {
            Some((block, window)) => self.wait_for_block(position, element, block, window),
            None => Ok(()),
        }
    }

    fn wait_for_block(&mut self, position: usize, element: WideRect, block: IndexBlock, window: ArrayWindow) -> Result<()> {
        let array = self.levels[self.levels.len() - 1].cell.arrays[position].array;
        if !window.intersects(block, array) {
            return Ok(());
        }
        self.wait(element.displaced(block.envelope(array))?, PartKind::Block { array: position, block, window })
    }

    /// Offer a part to the walker. If it goes in, what is inside waits next.
    fn visit(&mut self, part: &Part, walker: &mut dyn Walker) -> Result<Step> {
        self.levels.truncate(part.level + 1);
        self.path.truncate(part.level);
        let index = self.index;
        let level = &self.levels[part.level];
        let (cell, to_top) = (level.cell, level.to_top);
        let bounds = part.bounds.into();
        match part.kind {
            PartKind::Node { arrays, node, known } => {
                let tree = if arrays { &cell.array_tree } else { &cell.shape_tree };
                let children = tree.children(node);
                // A group of one shape would only say what the shape says.
                let alone = !arrays && matches!(&children, tree::Children::Items(items) if items.len() == 1);
                if !known && !alone {
                    let Summary { set, shapes, labels, .. } = *tree.node(node);
                    let step = walker.group(&Group { bounds, layers: index.layer_set(set), shapes, labels, repeat: None, place: None })?;
                    if step != Step::Into {
                        return Ok(step);
                    }
                }
                // The last one to wait is the first one visited.
                match children {
                    tree::Children::Nodes(nodes) => nodes.rev().try_for_each(|node| self.wait_for_node(arrays, node, false))?,
                    tree::Children::Items(items) if arrays => items.rev().try_for_each(|position| self.wait_for_array(position))?,
                    tree::Children::Items(items) => return self.visit_shapes(items, walker),
                }
                Ok(Step::Into)
            }
            PartKind::Block { array: position, block, window } => {
                let item = &cell.arrays[position];
                let master = &index.cells[item.master as usize];
                let Some(whole) = master.whole else {
                    return Ok(Step::Past);
                };
                // Where the first element of the block is.
                let first = || WideTransform::from(item.transform).translated(block.offset(item.array)?)?.compose(to_top);
                let halves = block.split(item.array);
                let counts = block.counts();
                let known_by = if halves.is_some() {
                    item.overlays.then_some((level.number, Some((position as u32, counts))))
                } else {
                    (!master.arrays.is_empty()).then_some((item.master, None))
                };
                let place = match known_by {
                    Some((cell, array)) => {
                        let (orientation, offset) = first()?.key();
                        Some(Place { cell, array, orientation, offset })
                    }
                    None => None,
                };
                let element = index.element_bounds(item)?;
                let repeat = if halves.is_some() { block.axis_pitches(item.array) } else { None };
                let repeat = repeat.map(|pitch| {
                    let mut repeat = Repeat { element: [0, 1].map(|axis| element.max[axis].abs_diff(element.min[axis])), pitch };
                    if to_top.swaps_axes() {
                        repeat.element.reverse();
                        repeat.pitch.reverse();
                    }
                    repeat
                });
                let elements = u128::from(counts[0]) * u128::from(counts[1]);
                let shapes = u64::try_from(elements.saturating_mul(whole.shapes.into())).unwrap_or(u64::MAX);
                let step = walker.group(&Group { bounds, layers: index.layer_set(whole.set), shapes, labels: whole.labels, repeat, place })?;
                if step != Step::Into {
                    return Ok(step);
                }
                match halves {
                    Some(halves) => halves.into_iter().rev().try_for_each(|half| self.wait_for_block(position, element, half, window))?,
                    None => {
                        let first = first()?;
                        let (column, row) = block.first();
                        self.path.push(PathStep { instance: item.instance, column, row });
                        self.enter(item.master as usize, first, true)?;
                    }
                }
                Ok(Step::Into)
            }
        }
    }

    /// Tell the walker about a part that the walk did not get to.
    fn report(&self, part: &Part, walker: &mut dyn Walker) -> Result<()> {
        let index = self.index;
        let cell = self.levels[part.level].cell;
        let set = match part.kind {
            PartKind::Node { arrays, node, .. } => (if arrays { &cell.array_tree } else { &cell.shape_tree }).node(node).set,
            PartKind::Block { array, .. } => match index.cells[cell.arrays[array].master as usize].whole {
                Some(whole) => whole.set,
                None => return Ok(()),
            },
        };
        walker.unvisited(&part.bounds.into(), index.layer_set(set))
    }
}
