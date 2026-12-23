//! Random small designs for tests, and every placed shape in them by a flattening of their own.

use std::collections::{BTreeMap, BTreeSet};

use proptest::prelude::*;
use siliconcraft_database::{ArraySpec, CellId, Geometry, PathStep, ShapeId, ViewKind};
use siliconcraft_geometry::{Path, PathEnd, Polygon, Rotation, Transform};
use siliconcraft_layout::Detail;

use crate::exact;
use crate::grid::PixelGrid;
use crate::outline::Outline;
use crate::{Coord, Database, LayerId, Point, Rect, Result, ViewId};

pub(crate) fn p(x: Coord, y: Coord) -> Point {
    Point { x, y }
}

pub(crate) fn rect(x0: Coord, y0: Coord, x1: Coord, y1: Coord) -> Geometry {
    Geometry::Rect(Rect { min: p(x0, y0), max: p(x1, y1) })
}

pub(crate) fn polygon(points: &[(Coord, Coord)]) -> Geometry {
    Geometry::Polygon(Polygon { points: points.iter().map(|&(x, y)| p(x, y)).collect() })
}

pub(crate) fn wire(points: &[(Coord, Coord)], width: Coord, end: PathEnd) -> Geometry {
    Geometry::Path(Path { points: points.iter().map(|&(x, y)| p(x, y)).collect(), width, end })
}

pub(crate) fn label(x: Coord, y: Coord, text: &str) -> Geometry {
    Geometry::Label { at: p(x, y), text: text.into() }
}

pub(crate) fn at(x: Coord, y: Coord) -> Transform {
    Transform { offset: p(x, y), ..Transform::default() }
}

/// A design with one library. The first cell is made first.
pub(crate) struct Builder {
    pub(crate) design: Database,
    library: siliconcraft_database::LibraryId,
    names: u32,
}

impl Builder {
    pub(crate) fn new() -> Result<Self> {
        let mut design = Database::new()?;
        let library = design.create_library("lib")?;
        Ok(Self { design, library, names: 0 })
    }

    pub(crate) fn layout(&mut self, name: &str, shapes: &[(u32, Geometry)]) -> Result<(CellId, ViewId)> {
        let cell = self.design.create_cell(self.library, name)?;
        let view = self.design.add_view(cell, ViewKind::Layout)?;
        for (layer, geometry) in shapes {
            self.design.insert_shape(view, LayerId(*layer), geometry.clone())?;
        }
        Ok((cell, view))
    }

    pub(crate) fn place(&mut self, view: ViewId, cell: CellId, transform: Transform) -> Result<()> {
        self.names += 1;
        self.design.place_instance(view, cell, &format!("x{}", self.names), transform)?;
        Ok(())
    }

    pub(crate) fn array(&mut self, view: ViewId, cell: CellId, transform: Transform, counts: (u32, u32), columns: Point, rows: Point) -> Result<()> {
        self.names += 1;
        let array = ArraySpec { columns: counts.0, rows: counts.1, column_pitch: columns, row_pitch: rows };
        self.design.place_array_instance(view, cell, &format!("x{}", self.names), transform, array)?;
        Ok(())
    }
}

/// A shape where it is placed.
#[derive(Debug, Clone)]
pub(crate) struct Placed {
    pub(crate) shape: ShapeId,
    pub(crate) layer: LayerId,
    pub(crate) path: Vec<PathStep>,
    pub(crate) geometry: Geometry,
    /// The images of (0, 0), (1, 0) and (0, 1).
    frame: [[i128; 2]; 3],
}

impl Placed {
    pub(crate) fn place(&self, point: Point) -> [i128; 2] {
        let [zero, right, up] = self.frame;
        [0, 1].map(|axis| zero[axis] + i128::from(point.x) * (right[axis] - zero[axis]) + i128::from(point.y) * (up[axis] - zero[axis]))
    }

    /// The pixels on the canvas that the shape lights by its own rule.
    pub(crate) fn lit(&self, grid: &PixelGrid) -> Result<BTreeSet<(u32, u32)>> {
        Ok(exact::lit(grid, &Outline::of(&self.geometry)?, |point| self.place(point)))
    }

    pub(crate) fn is_approximate(&self) -> Result<bool> {
        Ok(Outline::of(&self.geometry)?.detail() == Detail::Approximate)
    }
}

/// Every placed shape. It recurses, so only for small designs.
pub(crate) fn all_placed(design: &Database, view: ViewId) -> Result<Vec<Placed>> {
    fn expand(design: &Database, view: ViewId, frame: [[i128; 2]; 3], path: &mut Vec<PathStep>, all: &mut Vec<Placed>) -> Result<()> {
        let layout = design.view(view)?;
        for shape in layout.shapes.values() {
            all.push(Placed { shape: shape.id, layer: shape.layer, path: path.clone(), geometry: shape.geometry.clone(), frame });
        }
        for instance in layout.instances.values() {
            let Some(below) = design.find_view(instance.master, ViewKind::Layout)? else { continue };
            let one = ArraySpec { columns: 1, rows: 1, column_pitch: p(0, 0), row_pitch: p(0, 0) };
            let array = instance.array.unwrap_or(one);
            for (column, row) in (0..array.columns).flat_map(|column| (0..array.rows).map(move |row| (column, row))) {
                let up = |point: Point| {
                    let point = instance.transform.apply(point)?;
                    let shift = |a: Coord, b: Coord| a * Coord::from(column) + b * Coord::from(row);
                    let (x, y) = (point.x + shift(array.column_pitch.x, array.row_pitch.x), point.y + shift(array.column_pitch.y, array.row_pitch.y));
                    let outer = Placed { shape: ShapeId(0), layer: LayerId(0), path: Vec::new(), geometry: label(0, 0, "a"), frame };
                    Ok(outer.place(p(x, y)))
                };
                let inner = [up(p(0, 0))?, up(p(1, 0))?, up(p(0, 1))?];
                path.push(PathStep { instance: instance.id, column, row });
                expand(design, below, inner, path, all)?;
                path.pop();
            }
        }
        Ok(())
    }
    let mut all = Vec::new();
    expand(design, view, [[0, 0], [1, 0], [0, 1]], &mut Vec::new(), &mut all)?;
    Ok(all)
}

/// The pixels that each layer lights when every placed shape is drawn by its own rule.
pub(crate) fn lit_by_layer(all: &[Placed], grid: &PixelGrid) -> Result<BTreeMap<LayerId, BTreeSet<(u32, u32)>>> {
    let mut layers: BTreeMap<LayerId, BTreeSet<(u32, u32)>> = BTreeMap::new();
    for placed in all {
        layers.entry(placed.layer).or_default().extend(placed.lit(grid)?);
    }
    Ok(layers)
}

fn points(least: usize, side: Coord) -> impl Strategy<Value = Vec<Point>> {
    prop::collection::vec((-side..=side, -side..=side).prop_map(|(x, y)| p(x, y)), least..6)
}

fn geometries() -> impl Strategy<Value = Geometry> {
    let end = prop_oneof![Just(PathEnd::Flush), Just(PathEnd::HalfWidth), Just(PathEnd::Round), Just(PathEnd::Extended { begin: 3, end: -2 })];
    let box_at = |side: Coord| {
        (-side..=side, -side..=side, prop::sample::select(vec![0i64, 1, 2, 5, 9, 20]), prop::sample::select(vec![0i64, 1, 2, 5, 9, 20]))
            .prop_map(|(x, y, width, height)| rect(x, y, x + width, y + height))
    };
    prop_oneof![
        6 => box_at(12),
        1 => (-12i64..=12, -12i64..=12).prop_map(|(x, y)| label(x, y, "a")),
        2 => prop_oneof![points(3, 3), points(3, 15)].prop_map(|points| Geometry::Polygon(Polygon { points })),
        1 => (points(1, 12), 0i64..6, end.clone()).prop_map(|(points, width, end)| Geometry::Path(Path { points, width, end })),
        1 => (8i64..30, 8i64..30, prop::sample::select(vec![2i64, 4]), end)
            .prop_map(|(across, up, width, end)| wire(&[(0, 0), (across, 0), (across, up)], width, end)),
    ]
}

pub(crate) type ShapeSpec = (u32, Geometry);
/// The master, the transform, the counts and the pitches of a placement.
pub(crate) type PlaceSpec = (usize, Transform, (u32, u32), Point, Point);
pub(crate) type CellSpec = (Vec<ShapeSpec>, Vec<PlaceSpec>);

fn cells(most_places: usize) -> impl Strategy<Value = CellSpec> {
    let step = prop_oneof![-3i64..=3, -20i64..=20];
    let pitches = prop_oneof![
        3 => (step.clone(), step.clone()).prop_map(|(x, y)| (p(x, 0), p(0, y))),
        2 => (step.clone(), step.clone()).prop_map(|(x, y)| (p(0, y), p(x, 0))),
        1 => (step.clone(), step.clone(), step.clone(), step.clone()).prop_map(|(a, b, c, d)| (p(a, b), p(c, d))),
        1 => (step.clone(), step.clone(), -1i64..=1).prop_map(|(x, y, times)| (p(x, y), p(x * times, y * times))),
        // Both along one axis, where neither says how dense the elements are.
        1 => (step.clone(), step).prop_map(|(x, y)| (p(x, 0), p(y, 0))),
    ];
    let place = (0usize..4, 0u8..4, any::<bool>(), (-30i64..=30, -30i64..=30), (1u32..6, 1u32..6), pitches).prop_map(
        |(master, turns, mirror_x, offset, counts, (columns, rows))| {
            let transform = Transform { mirror_x, rotation: Rotation::from_quarter_turns(turns), offset: p(offset.0, offset.1) };
            (master, transform, counts, columns, rows)
        },
    );
    let shapes = prop::collection::vec((1u32..4, geometries()), 0..5);
    (shapes, prop::collection::vec(place, 0..=most_places))
}

/// Up to four cells, where each places earlier ones. The last one is the open layout.
pub(crate) fn designs() -> impl Strategy<Value = Vec<CellSpec>> {
    prop_oneof![
        1 => prop::collection::vec(cells(0), 1),
        2 => (cells(0), cells(2)).prop_map(|(a, b)| vec![a, b]),
        2 => (cells(0), cells(0), cells(1), cells(2)).prop_map(|(a, b, c, d)| vec![a, b, c, d]),
    ]
}

pub(crate) fn build(cells: &[CellSpec]) -> Result<(Database, ViewId)> {
    let mut builder = Builder::new()?;
    let mut made: Vec<CellId> = Vec::new();
    let mut last = ViewId(0);
    for (number, (shapes, places)) in cells.iter().enumerate() {
        let (cell, view) = builder.layout(&format!("c{number}"), shapes)?;
        for &(master, transform, counts, columns, rows) in places {
            if let Some(&master) = made.get(master % made.len().max(1)) {
                builder.array(view, master, transform, counts, columns, rows)?;
            }
        }
        made.push(cell);
        last = view;
    }
    Ok((builder.design, last))
}
