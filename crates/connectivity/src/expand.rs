//! Placing the shapes that matter for connectivity, after counting them.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use siliconcraft_database::{ArraySpec, CellId, CellView, Database, Geometry, Instance, InstanceId, PathStep, Shape, ShapeId, ViewKind};
use siliconcraft_geometry::{AngleClass, Path, Point, Rect, Slab, Slabs, Transform, decompose_rectangles};
use siliconcraft_pdk::LayerId;

use crate::layers::Layer;
use crate::slopes::{Slopes, sorted};
use crate::{PlacedLabel, PlacedShape, Refusal, Result};

/// The most rectangles and labels one extraction places. Adding up its allocations gives about
/// 1.2 GB at this limit, which has not been measured. A cut's rectangle counts once for each layer
/// it can land on, and once more if its own layer conducts. A pin's rectangle takes less memory than
/// a conductor's, and the index that checks the pins is dropped before the nets are traced. A slab
/// with a sloped side takes twice as much as a rectangle, and counts as two.
pub(crate) const MAX_PLACED: u128 = 1 << 21;
/// The most path steps they may have together. A deep hierarchy has long paths.
pub(crate) const MAX_PATH_STEPS: u128 = 1 << 24;

/// Everything placed under the top view that takes part in connectivity, each list in path and
/// shape order.
#[derive(Default)]
pub(crate) struct Placed {
    /// Conductors and cuts that have area.
    pub(crate) shapes: Vec<PlacedShape>,
    /// The rectangles that make up `shapes`, in the same order. Those with a sloped edge have slabs as well.
    pub(crate) pieces: Vec<Rect>,
    /// Where each shape's rectangles start in `pieces`, and the end of the last.
    pub(crate) starts: Vec<usize>,
    pub(crate) slopes: Slopes,
    pub(crate) labels: Vec<PlacedLabel>,
    /// Shapes with area on the pin and label layers of a conductor. They are not among `shapes`, so
    /// they can neither connect anything nor move a net number.
    pub(crate) pins: Vec<PlacedPin>,
    pub(crate) without_area: Vec<PlacedShape>,
    /// How much of [`MAX_PLACED`] and [`MAX_PATH_STEPS`] this uses.
    pub(crate) rectangles: u128,
    pub(crate) steps: u128,
}

/// One occurrence of a shape that marks a pin on a conductor.
pub(crate) struct PlacedPin {
    pub(crate) placed: PlacedShape,
    /// The layer it has to lie on.
    pub(crate) conductor: LayerId,
    /// The rectangles that it divides into.
    pub(crate) pieces: Vec<Rect>,
    /// The rest of a pin with a sloped edge.
    pub(crate) slabs: Vec<Slab>,
}

/// One cell's shapes, read and divided once however often it is placed.
struct Definition {
    shapes: Vec<Authored>,
    placements: Vec<Placement>,
}

struct Authored {
    id: ShapeId,
    layer: LayerId,
    content: Content,
}

/// What a shape divides into, in the coordinates of its cell.
enum Pieces {
    Rectangles(Vec<Rect>),
    /// A polygon with a sloped edge.
    Slabs(Box<Slabs>),
}

impl Pieces {
    /// How much one placement counts for each layer that it is indexed on.
    fn weight(&self) -> usize {
        match self {
            Self::Rectangles(pieces) => pieces.len(),
            Self::Slabs(slabs) => slabs.weight(),
        }
    }
}

enum Content {
    /// A conductor or a cut.
    Area(Pieces),
    /// A mark on this conductor.
    Pin(Pieces, LayerId),
    WithoutArea,
    Label {
        at: Point,
        text: Arc<str>,
        target: LayerId,
    },
}

struct Placement {
    id: InstanceId,
    master: CellId,
    transform: Transform,
    array: ArraySpec,
}

impl Placement {
    fn new(instance: &Instance) -> Self {
        let single = ArraySpec { columns: 1, rows: 1, column_pitch: Point::default(), row_pitch: Point::default() };
        Self { id: instance.id, master: instance.master, transform: instance.transform, array: instance.array.unwrap_or(single) }
    }

    fn elements(&self) -> u128 {
        u128::from(self.array.columns) * u128::from(self.array.rows)
    }

    /// The transform of one element into the coordinates of the placing cell.
    fn element(&self, what: &'static str, column: u32, row: u32) -> Result<Transform> {
        let ArraySpec { column_pitch, row_pitch, .. } = self.array;
        // Two 96-bit products and a coordinate cannot leave i128.
        let shifted = |origin: i64, column_pitch: i64, row_pitch: i64| {
            let sum = i128::from(origin) + i128::from(column) * i128::from(column_pitch) + i128::from(row) * i128::from(row_pitch);
            i64::try_from(sum).map_err(|_| Refusal::overflow(what))
        };
        let Transform { offset, .. } = self.transform;
        Ok(Transform {
            offset: Point { x: shifted(offset.x, column_pitch.x, row_pitch.x)?, y: shifted(offset.y, column_pitch.y, row_pitch.y)? },
            ..self.transform
        })
    }
}

/// How often a cell is placed under the top view, and the total length of the paths to it.
#[derive(Clone, Copy, Default)]
struct Occurrences {
    count: u128,
    steps: u128,
}

/// Say which object a refusal is about. An overflow carries no text, so it becomes an unsupported
/// input that names the object.
pub(crate) fn about(what: &'static str, object: fmt::Arguments<'_>, refusal: Refusal) -> Refusal {
    match refusal {
        Refusal::Invalid { reason, .. } => Refusal::invalid(what, format!("{object}: {reason}")),
        Refusal::Unsupported { reason, .. } => Refusal::unsupported(what, format!("{object}: {reason}")),
        Refusal::Overflow { .. } => Refusal::unsupported(what, format!("{object}: {refusal}")),
        other => other,
    }
}

/// Read a shape if it matters: a conductor, a cut, a pin on a conductor or a label.
fn read_shape(what: &'static str, shape: &Shape, layers: &BTreeMap<LayerId, Layer>) -> Result<Option<Authored>> {
    let Some(layer) = layers.get(&shape.layer) else {
        return Err(Refusal::invalid(what, format!("the technology does not declare layer {}", shape.layer.0)));
    };
    // A layer with a conductor neither conducts nor holds cuts.
    let area = |pieces| match layer.conductor {
        Some(conductor) => Content::Pin(pieces, conductor),
        None => Content::Area(pieces),
    };
    let content = match &shape.geometry {
        Geometry::Label { at, text } => Content::Label { at: *at, text: text.as_str().into(), target: layer.conductor.unwrap_or(shape.layer) },
        _ if !layer.conducting && !layer.is_cut() && layer.conductor.is_none() => return Ok(None),
        Geometry::Rect(_) => {
            let rect = shape.geometry.bounding_box()?;
            if rect.min.x == rect.max.x || rect.min.y == rect.max.y { Content::WithoutArea } else { area(Pieces::Rectangles(vec![rect])) }
        }
        Geometry::Polygon(polygon) if polygon.angle_class()? != AngleClass::Manhattan => area(Pieces::Slabs(Box::new(Slabs::new(polygon)?))),
        Geometry::Polygon(polygon) => area(Pieces::Rectangles(decompose_rectangles(polygon)?)),
        Geometry::Path(path) => {
            let outline = path.to_polygon().map_err(|refusal| about_slope(what, path, refusal))?;
            area(Pieces::Rectangles(decompose_rectangles(&outline)?))
        }
    };
    Ok(Some(Authored { id: shape.id, layer: shape.layer, content }))
}

/// Say what to do about a wire that was refused for a sloped segment. Its corners are not at whole nanometres.
fn about_slope(what: &'static str, path: &Path, refusal: Refusal) -> Refusal {
    let is_sloped = path.points.windows(2).any(|ends| ends[0].x != ends[1].x && ends[0].y != ends[1].y);
    match refusal {
        Refusal::Unsupported { reason, .. } if is_sloped => {
            Refusal::unsupported(what, format!("{reason}. The edges of a sloped wire are not at whole nanometres; draw it as a polygon"))
        }
        other => other,
    }
}

/// How much of the limit one placement of the shape uses.
fn weight(shape: &Authored, layers: &BTreeMap<LayerId, Layer>) -> u128 {
    match &shape.content {
        Content::Area(pieces) => {
            let roles = layers.get(&shape.layer).map_or(0, |layer| usize::from(layer.conducting) + layer.lands_on.len());
            pieces.weight() as u128 * roles as u128
        }
        Content::Pin(pieces, _) => pieces.weight() as u128,
        Content::WithoutArea | Content::Label { .. } => 1,
    }
}

/// Place every conductor, cut, pin and label under `top` in its coordinates.
///
/// The hierarchy is counted from the top down before any of it is expanded. Each cell is read
/// once, and a cell that is only placed by empty arrays is not read at all.
pub(crate) fn expand(what: &'static str, database: &Database, top: &CellView, layers: &BTreeMap<LayerId, Layer>) -> Result<Placed> {
    let mut occurrences = BTreeMap::from([(top.cell, Occurrences { count: 1, steps: 0 })]);
    let mut definitions = BTreeMap::new();
    let (mut placed, mut steps) = (0u128, 0u128);
    let hierarchy = database.hierarchy(top.id)?;
    // Every cell comes after all the cells that place it.
    for &(cell, _) in &hierarchy {
        let name = &database.cell(cell)?.name;
        let layout =
            database.find_view(cell, ViewKind::Layout)?.ok_or_else(|| Refusal::invalid(what, format!("placed cell {name:?} has no layout")))?;
        let layout = database.view(layout)?;
        let here = occurrences.get(&cell).copied().unwrap_or_default();
        if here.count == 0 {
            continue;
        }
        let mut shapes = Vec::new();
        for shape in layout.shapes.values() {
            let read = read_shape(what, shape, layers);
            shapes.extend(read.map_err(|refusal| about(what, format_args!("shape {} in cell {name:?}", shape.id.0), refusal))?);
        }
        let weight = shapes.iter().map(|shape| weight(shape, layers)).fold(0, u128::saturating_add);
        placed = placed.saturating_add(weight.saturating_mul(here.count));
        steps = steps.saturating_add((shapes.len() as u128).saturating_mul(here.steps));

        let placements: Vec<_> = layout.instances.values().map(Placement::new).filter(|placement| placement.elements() != 0).collect();
        for placement in &placements {
            let master = occurrences.entry(placement.master).or_default();
            master.count = master.count.saturating_add(here.count.saturating_mul(placement.elements()));
            master.steps = master.steps.saturating_add(here.steps.saturating_add(here.count).saturating_mul(placement.elements()));
        }
        definitions.insert(cell, Definition { shapes, placements });
    }
    if placed > MAX_PLACED {
        return Err(Refusal::unsupported(
            what,
            format!(
                "the hierarchy places {placed} rectangles and labels, counting a cut once for each layer it could join, \
                 more than the limit of {MAX_PLACED}"
            ),
        ));
    }
    if steps > MAX_PATH_STEPS {
        return Err(Refusal::unsupported(
            what,
            format!("the paths to the placed shapes have {steps} steps, more than the limit of {MAX_PATH_STEPS}"),
        ));
    }

    // Leave out cells with nothing in or below them. Each remaining placement leads to a counted
    // shape, so the limit on path steps also bounds the walk.
    for (cell, _) in hierarchy.iter().rev() {
        let Some(mut definition) = definitions.remove(cell) else {
            continue;
        };
        definition.placements.retain(|placement| definitions.contains_key(&placement.master));
        if !definition.shapes.is_empty() || !definition.placements.is_empty() {
            definitions.insert(*cell, definition);
        }
    }
    Ok(Placed { rectangles: placed, steps, ..place(what, top.cell, &definitions)? })
}

/// A placed cell on the way down to the current one, and the next element to visit in it.
struct Visit<'a> {
    definition: &'a Definition,
    to_top: Transform,
    placement: usize,
    column: u32,
    row: u32,
}

impl<'a> Visit<'a> {
    fn new(definition: &'a Definition, to_top: Transform) -> Self {
        Self { definition, to_top, placement: 0, column: 0, row: 0 }
    }

    /// The next array element, in the order of its [`PathStep`].
    fn next(&mut self) -> Option<(&'a Placement, u32, u32)> {
        let placement = self.definition.placements.get(self.placement)?;
        let element = (placement, self.column, self.row);
        self.row += 1;
        if self.row == placement.array.rows {
            self.row = 0;
            self.column += 1;
        }
        if self.column == placement.array.columns {
            self.column = 0;
            self.placement += 1;
        }
        Some(element)
    }
}

/// Walk the counted placements depth first. A cell's own shapes come before those of the cells it
/// places, so the output is in path and shape order.
fn place(what: &'static str, top: CellId, definitions: &BTreeMap<CellId, Definition>) -> Result<Placed> {
    let mut out = Placed { starts: vec![0], ..Placed::default() };
    let mut path = Vec::new();
    let mut visits = Vec::new();
    if let Some(definition) = definitions.get(&top) {
        out.add(what, definition, &Transform::default(), &path)?;
        visits.push(Visit::new(definition, Transform::default()));
    }
    while let Some(visit) = visits.last_mut() {
        let Some((placement, column, row)) = visit.next() else {
            visits.pop();
            path.pop();
            continue;
        };
        let to_top = placement
            .element(what, column, row)
            .and_then(|element| element.compose(&visit.to_top))
            .map_err(|refusal| about(what, format_args!("the origin of instance {} at column {column}, row {row}", placement.id.0), refusal))?;
        let Some(definition) = definitions.get(&placement.master) else {
            continue;
        };
        path.push(PathStep { instance: placement.id, column, row });
        out.add(what, definition, &to_top, &path)?;
        visits.push(Visit::new(definition, to_top));
    }
    Ok(out)
}

impl Placed {
    fn add(&mut self, what: &'static str, definition: &Definition, to_top: &Transform, path: &[PathStep]) -> Result<()> {
        for shape in &definition.shapes {
            // Only a placement can move a shape, so an empty path never gets here with a refusal.
            let instance = path.last().map_or(0, |step| step.instance.0);
            let outside = |refusal| about(what, format_args!("shape {} placed by instance {instance}", shape.id.0), refusal);
            let placed = PlacedShape { path: path.to_vec(), shape: shape.id, layer: shape.layer };
            let moved = |piece: &Rect| Ok(Rect::from_corners(to_top.apply(piece.min)?, to_top.apply(piece.max)?));
            match &shape.content {
                Content::Area(pieces) => {
                    match pieces {
                        Pieces::Rectangles(pieces) => {
                            for piece in pieces {
                                self.pieces.push(moved(piece).map_err(outside)?);
                            }
                        }
                        Pieces::Slabs(slabs) => {
                            let corners = slabs.corners().transformed(to_top).map_err(outside)?;
                            let sloped = sorted(slabs.placed(to_top).map_err(outside)?, &mut self.pieces);
                            self.slopes.push(self.shapes.len(), &corners.points, sloped);
                        }
                    }
                    self.shapes.push(placed);
                    self.starts.push(self.pieces.len());
                }
                Content::Pin(pieces, conductor) => {
                    let (pieces, slabs) = match pieces {
                        Pieces::Rectangles(pieces) => (pieces.iter().map(moved).collect::<Result<_>>().map_err(outside)?, Vec::new()),
                        Pieces::Slabs(slabs) => {
                            let mut pieces = Vec::new();
                            let sloped = sorted(slabs.placed(to_top).map_err(outside)?, &mut pieces);
                            (pieces, sloped)
                        }
                    };
                    self.pins.push(PlacedPin { placed, conductor: *conductor, pieces, slabs });
                }
                Content::WithoutArea => self.without_area.push(placed),
                Content::Label { at, text, target } => {
                    let at = to_top.apply(*at).map_err(outside)?;
                    self.labels.push(PlacedLabel { placed, at, text: Arc::clone(text), target: *target });
                }
            }
        }
        Ok(())
    }
}
