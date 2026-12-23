//! What is stored for a found shape, for a panel beside the drawing.

use std::ops::Range;

use siliconcraft_database::{Geometry, InstanceId, PathStep};
use siliconcraft_geometry::PathEnd;
use siliconcraft_layout::{Detail, Group, GroupedShape, LayerSet, Placement, Step, Walker, WideBox};

use crate::hits::Hit;
use crate::outline::{Outline, around, rough_reason};
use crate::raster::Budget;
use crate::scene::{SceneIndex, layer_words};
use crate::text::{NAME_LENGTH, plain, shorten};
use crate::{Coord, LayerId, Point, Rect, Refusal, Result};

const WHAT: &str = "rendering::SceneIndex::facts";
/// How many points of an outline are listed.
const MOST_POINTS: usize = 32;
/// How many labels on a shape are listed.
const MOST_LABELS: usize = 16;
const LABEL_STEPS: u64 = 1 << 22;
/// How many instances of a long path are named from each end.
const ENDS: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeKind {
    Rectangle,
    Polygon,
    Wire,
    Label,
}

/// What is stored for a placed shape. Coordinates are exact and in nanometres. Texts are cut after 200
/// characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShapeFacts {
    pub kind: ShapeKind,
    pub layer: LayerId,
    /// The library and the cell that have the shape.
    pub library: String,
    pub cell: String,
    /// The instances from the open layout down, as `X1/bars[2,0]`, with special names in quotes. Of more than 11
    /// only the first and the last five are named. Empty for a shape of the open layout itself.
    pub path: String,
    /// The lower left and the upper right corner in the open layout. For a wire that is drawn approximately
    /// these are the bounds of its points.
    pub bounds: [[i128; 2]; 2],
    /// The first 32 points in the open layout: two corners of a rectangle, the corners of a polygon, the centreline
    /// of a wire or the anchor of a label.
    pub points: Vec<[i128; 2]>,
    pub points_left_out: usize,
    /// The same points in the shape's own cell.
    pub own_points: Vec<Point>,
    pub width: Option<Coord>,
    pub end: Option<PathEnd>,
    /// The text of a label.
    pub text: Option<String>,
    /// The name of the net that the shape is assigned to. This is what the design says, and not extraction.
    pub stored_net: Option<String>,
    /// The different texts of the other labels on the same layer whose anchor is on the shape or its edge, on
    /// any level, up to 16. `None` if the shape has no exact outline.
    pub labels_on_it: Option<Vec<String>>,
    /// Whether these are all.
    pub labels_complete: bool,
    /// Why the outline is not exact, if it is not.
    pub approximate: Option<&'static str>,
}

impl SceneIndex {
    /// What is stored for a shape that [`SceneIndex::hits`] found in this index.
    pub fn facts(&self, hit: &Hit) -> Result<ShapeFacts> {
        let view = self.design.view(hit.view)?;
        let missing = || Refusal::invalid(WHAT, format!("{:?} is not in {:?}", hit.shape, hit.view));
        let shape = view.shapes.get(&hit.shape).ok_or_else(missing)?;
        let cell = self.design.cell(view.cell)?;
        let placement = Placement::along(&self.design, self.view, &hit.path)?;
        let (kind, all): (ShapeKind, &[Point]) = match &shape.geometry {
            Geometry::Rect(rect) => (ShapeKind::Rectangle, &[rect.min, rect.max]),
            Geometry::Polygon(polygon) => (ShapeKind::Polygon, &polygon.points),
            Geometry::Path(path) => (ShapeKind::Wire, &path.points),
            Geometry::Label { at, .. } => (ShapeKind::Label, std::slice::from_ref(at)),
        };
        let outline = self.outline(hit.view, hit.shape, hit.detail)?;
        let bounds = match outline {
            Outline::RoughWire(_) => around(all.iter().copied()).ok_or_else(missing)?,
            _ => outline.cover()?.bounds,
        };
        let bounds = placed(&bounds, &placement)?;
        let (width, end) = match &shape.geometry {
            Geometry::Path(path) => (Some(path.width), Some(path.end)),
            _ => (None, None),
        };
        let text = match &shape.geometry {
            Geometry::Label { text, .. } => Some(shorten(text, NAME_LENGTH)),
            _ => None,
        };
        let own_points: Vec<Point> = all.iter().take(MOST_POINTS).copied().collect();
        let (labels_on_it, labels_complete) = match hit.detail {
            Detail::Approximate => (None, true),
            _ => {
                let (labels, complete) = self.labels_on(hit, &outline, &placement, &bounds)?;
                (Some(labels), complete)
            }
        };
        Ok(ShapeFacts {
            kind,
            layer: shape.layer,
            library: shorten(&self.design.library(cell.library)?.name, NAME_LENGTH),
            cell: shorten(&cell.name, NAME_LENGTH),
            path: self.path_text(&hit.path)?,
            bounds: [bounds.min, bounds.max],
            points: own_points.iter().map(|&point| placement.place(point)).collect::<Result<_>>()?,
            points_left_out: all.len() - own_points.len(),
            own_points,
            width,
            end,
            text,
            stored_net: shape.net.and_then(|net| view.nets.get(&net)).map(|net| shorten(&net.name, NAME_LENGTH)),
            labels_on_it,
            labels_complete,
            approximate: (hit.detail == Detail::Approximate).then(|| rough_reason(&shape.geometry)),
        })
    }

    fn labels_on(&self, hit: &Hit, outline: &Outline<'_>, placement: &Placement, bounds: &WideBox) -> Result<(Vec<String>, bool)> {
        let position = self.layers().binary_search(&hit.layer).ok();
        let mut finder = Finder {
            scene: self,
            hit,
            outline,
            placement,
            area: *bounds,
            layer: layer_words(self.layers().len(), position.into_iter()),
            texts: Vec::new(),
            complete: true,
            budget: Budget::new(LABEL_STEPS),
        };
        self.groups.walk(bounds, &mut finder)?;
        Ok((finder.texts, finder.complete))
    }

    /// The instances of a path by name, with the column and row of an array element.
    fn path_text(&self, path: &[PathStep]) -> Result<String> {
        let hidden: Range<usize> = if path.len() > 2 * ENDS + 1 { ENDS..path.len() - ENDS } else { 0..0 };
        let mut view = Some(self.view);
        let mut parts = Vec::new();
        for (index, step) in path.iter().enumerate() {
            let missing = |instance: InstanceId| Refusal::invalid(WHAT, format!("{instance:?} is not on the path"));
            let instance = match view {
                Some(view) => self.design.view(view)?.instances.get(&step.instance).ok_or_else(|| missing(step.instance))?,
                None => return Err(missing(step.instance)),
            };
            view = self.design.find_view(instance.master, siliconcraft_database::ViewKind::Layout)?;
            if hidden.contains(&index) {
                if index == hidden.start {
                    parts.push(format!("({} more)", hidden.len()));
                }
                continue;
            }
            let element = if instance.array.is_some() { format!("[{},{}]", step.column, step.row) } else { String::new() };
            parts.push(plain(&instance.name) + &element);
        }
        Ok(parts.join("/"))
    }
}

pub(crate) fn placed(bounds: &Rect, placement: &Placement) -> Result<WideBox> {
    let (a, b) = (placement.place(bounds.min)?, placement.place(bounds.max)?);
    Ok(WideBox { min: [a[0].min(b[0]), a[1].min(b[1])], max: [a[0].max(b[0]), a[1].max(b[1])] })
}

/// Collects the texts of the labels on a shape.
struct Finder<'a> {
    scene: &'a SceneIndex,
    hit: &'a Hit,
    outline: &'a Outline<'a>,
    placement: &'a Placement,
    area: WideBox,
    layer: Vec<u64>,
    texts: Vec<String>,
    complete: bool,
    budget: Budget,
}

impl Walker for Finder<'_> {
    fn group(&mut self, group: &Group<'_>) -> Result<Step> {
        if self.budget.is_spent() {
            return Ok(Step::Stop);
        }
        self.budget.spend_group(1, self.layer.len());
        let wanted = group.labels && group.layers.intersects(LayerSet::from_words(&self.layer)) && group.bounds.touches(&self.area);
        Ok(if wanted { Step::Into } else { Step::Past })
    }

    fn shape(&mut self, shape: &GroupedShape<'_>) -> Result<Step> {
        if self.budget.is_spent() {
            return Ok(Step::Stop);
        }
        self.budget.spend(1);
        let itself = shape.shape == self.hit.shape && shape.path == self.hit.path;
        if shape.detail != Detail::Anchor || itself || !LayerSet::from_words(&self.layer).contains(shape.layer) {
            return Ok(Step::Past);
        }
        let [x, y] = self.placement.local(shape.bounds.min)?;
        let (Ok(x), Ok(y)) = (Coord::try_from(x), Coord::try_from(y)) else {
            return Ok(Step::Past);
        };
        self.budget.spend(self.outline.corners());
        if self.outline.contains(Point { x, y })? != Some(true) {
            return Ok(Step::Past);
        }
        let text = shorten(self.scene.label_text(shape)?, NAME_LENGTH);
        if self.texts.contains(&text) {
            return Ok(Step::Past);
        }
        if self.texts.len() == MOST_LABELS {
            return Ok(Step::Stop);
        }
        self.texts.push(text);
        Ok(Step::Past)
    }

    fn unvisited(&mut self, _: &WideBox, _: LayerSet<'_>) -> Result<()> {
        self.complete = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
