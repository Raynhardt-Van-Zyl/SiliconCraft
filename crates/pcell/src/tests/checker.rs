//! A second rule checker, written from the rule meanings in docs/pdk-package-format.md. It shares no code with the
//! generators, with `siliconcraft-drc` or with `geometry::Region`: it paints the layers into a table of cells
//! between their coordinates and compares every pair of sides, corners or cells there.

use std::collections::{BTreeMap, BTreeSet};

use siliconcraft_geometry::Rect;
use siliconcraft_pdk::{DesignRule, LayerId, Permission, Technology};

/// Left, bottom, right, top.
type Quad = [i128; 4];

fn quad(rect: &Rect) -> Quad {
    [rect.min.x, rect.min.y, rect.max.x, rect.max.y].map(i128::from)
}

fn overlap(a: &Quad, b: &Quad) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// Whether a diagonal with this extent is shorter than `least`. Checking the sides first keeps the squares small.
fn shorter(dx: i128, dy: i128, least: i128) -> bool {
    dx < least && dy < least && dx * dx + dy * dy < least * least
}

fn closer(a: &Quad, b: &Quad, least: i128) -> bool {
    let gap = |low: usize, high: usize| (b[low] - a[high]).max(a[low] - b[high]).max(0);
    shorter(gap(0, 2), gap(1, 3), least)
}

/// Rows of cells that are covered or not.
type Cells = Vec<Vec<bool>>;

/// The lines between the cells. There is an empty row and column of cells around all shapes, and nothing at all
/// without shapes.
struct Table {
    xs: Vec<i128>,
    ys: Vec<i128>,
}

impl Table {
    fn of(layers: &[&[Quad]]) -> Self {
        let lines = |low: usize, high: usize| -> Vec<i128> {
            let mut lines: BTreeSet<_> = layers.iter().copied().flatten().flat_map(|area| [area[low], area[high]]).collect();
            let ends = lines.first().copied().zip(lines.last().copied());
            lines.extend(ends.into_iter().flat_map(|(first, last)| [first - 1, last + 1]));
            lines.into_iter().collect()
        };
        Self { xs: lines(0, 2), ys: lines(1, 3) }
    }

    fn paint(&self, layer: &[Quad]) -> Cells {
        let mut cells = vec![vec![false; self.xs.len().saturating_sub(1)]; self.ys.len().saturating_sub(1)];
        let at = |lines: &[i128], line: i128| lines.binary_search(&line).unwrap();
        for area in layer {
            for row in &mut cells[at(&self.ys, area[1])..at(&self.ys, area[3])] {
                row[at(&self.xs, area[0])..at(&self.xs, area[2])].fill(true);
            }
        }
        cells
    }

    fn quad(&self, (row, column): (usize, usize)) -> Quad {
        [self.xs[column], self.ys[row], self.xs[column + 1], self.ys[row + 1]]
    }
}

/// The covered cells as rows and columns.
fn covered(cells: &Cells) -> impl Iterator<Item = (usize, usize)> {
    let row = |(row, cells): (usize, &Vec<bool>)| (0..cells.len()).filter(|&column| cells[column]).map(|column| (row, column)).collect::<Vec<_>>();
    cells.iter().enumerate().flat_map(row)
}

/// Everything the cells don't cover.
fn inverted(cells: &Cells) -> Cells {
    cells.iter().map(|row| row.iter().map(|full| !full).collect()).collect()
}

/// The shapes: covered cells that are connected through edges.
fn shapes(cells: &Cells) -> Vec<Vec<(usize, usize)>> {
    let mut left = cells.clone();
    let mut shapes = Vec::new();
    for first in covered(cells) {
        let mut pending = vec![first];
        let mut shape = Vec::new();
        while let Some((row, column)) = pending.pop() {
            if std::mem::take(&mut left[row][column]) {
                shape.push((row, column));
                // The empty cells around the shapes keep these in range.
                pending.extend([(row - 1, column), (row + 1, column), (row, column - 1), (row, column + 1)]);
            }
        }
        if !shape.is_empty() {
            shapes.push(shape);
        }
    }
    shapes
}

/// Whether two parallel sides, one of each layer, look towards each other from less than `least` apart. The cells
/// are given in rows along the distance, with the lines between them.
fn facing_sides(lines: &[i128], a: &Cells, b: &Cells, least: i128) -> bool {
    a.iter().zip(b).any(|(a, b)| {
        let ends = |row: &[bool]| (1..row.len()).filter(|&line| row[line - 1] && !row[line]).collect::<Vec<_>>();
        let starts = |row: &[bool]| (1..row.len()).filter(|&line| !row[line - 1] && row[line]).collect::<Vec<_>>();
        let faces = |one: &[bool], two: &[bool]| {
            let (ends, starts) = (ends(one), starts(two));
            ends.iter().any(|&end| starts.iter().any(|&start| end <= start && lines[start] - lines[end] < least))
        };
        faces(a, b) || faces(b, a)
    })
}

/// Whether two opposite outward corners, one of each layer, are less than `least` apart.
fn opposite_corners(table: &Table, a: &Cells, b: &Cells, least: i128) -> bool {
    // The points where a layer covers the quadrant behind the corner and neither of the two beside it. A corner
    // points up if the layer is below it, and right if the layer is left of it.
    let corners = |cells: &Cells, up: bool, right: bool| -> Vec<(usize, usize)> {
        let covers = |row: usize, column: usize, above: bool, beside: bool| cells[row - usize::from(!above)][column - usize::from(!beside)];
        let points = (1..table.ys.len().saturating_sub(1)).flat_map(|row| (1..table.xs.len().saturating_sub(1)).map(move |column| (row, column)));
        points
            .filter(|&(row, column)| covers(row, column, !up, !right) && !covers(row, column, up, !right) && !covers(row, column, !up, right))
            .collect()
    };
    [(a, b), (b, a)].into_iter().any(|(one, two)| {
        // The corner of `one` points up here. If it points down, the other one points up.
        [false, true].into_iter().any(|right| {
            let others = corners(two, false, !right);
            corners(one, true, right).into_iter().any(|(row, column)| {
                others.iter().any(|&(other_row, other_column)| {
                    let (from, to) = if right { (column, other_column) } else { (other_column, column) };
                    row <= other_row && from <= to && shorter(table.xs[to] - table.xs[from], table.ys[other_row] - table.ys[row], least)
                })
            })
        })
    })
}

/// Whether anything of one layer faces anything of the other from less than `least` apart.
fn too_close(table: &Table, a: &Cells, b: &Cells, least: i128) -> bool {
    let turned =
        |cells: &Cells| -> Cells { (0..table.xs.len().saturating_sub(1)).map(|column| cells.iter().map(|row| row[column]).collect()).collect() };
    facing_sides(&table.xs, a, b, least) || facing_sides(&table.ys, &turned(a), &turned(b), least) || opposite_corners(table, a, b, least)
}

/// Whether every shape of `inner`, or every one that shares area with `outer`, lies on `outer` and at least
/// `least` away from everything else.
fn enclosed(inner: &[Quad], outer: &[Quad], least: i128, beside: Permission) -> bool {
    let table = Table::of(&[inner, outer]);
    let on = table.paint(outer);
    // The cells between two lines that can be less than `least` away from a span.
    let near = |lines: &[i128], low: i128, high: i128| {
        lines.partition_point(|&line| line <= low - least).saturating_sub(1)..lines.partition_point(|&line| line < high + least).min(lines.len() - 1)
    };
    shapes(&table.paint(inner)).into_iter().all(|shape| {
        let exempt = beside == Permission::Allowed && shape.iter().all(|&(row, column)| !on[row][column]);
        exempt
            || shape.into_iter().all(|(row, column)| {
                let area = table.quad((row, column));
                let around = || near(&table.ys, area[1], area[3]).flat_map(|row| near(&table.xs, area[0], area[2]).map(move |column| (row, column)));
                on[row][column] && !around().any(|cell| !on[cell.0][cell.1] && closer(&area, &table.quad(cell), least))
            })
    })
}

/// The widest horizontal bands of a layer, joined upwards while they stay the same.
fn bands(layer: &[Quad]) -> Vec<Quad> {
    let table = Table::of(&[layer]);
    let mut bands: Vec<Quad> = Vec::new();
    for (row, cells) in table.paint(layer).iter().enumerate() {
        let mut column = 0;
        while let Some(start) = (column..cells.len()).find(|&column| cells[column]) {
            column = (start..cells.len()).find(|&column| !cells[column]).unwrap();
            let [x0, y0, y1, x1] = [table.xs[start], table.ys[row], table.ys[row + 1], table.xs[column]];
            match bands.iter_mut().find(|band| [band[0], band[2], band[3]] == [x0, x1, y0]) {
                Some(band) => band[3] = y1,
                None => bands.push([x0, y0, x1, y1]),
            }
        }
    }
    bands
}

/// Whether every point of an area is covered, by asking for one point of each cell that the edges cut it into.
fn covers(layer: &[Quad], area: Quad) -> bool {
    if area[0] >= area[2] || area[1] >= area[3] {
        return true;
    }
    let near: Vec<_> = layer.iter().filter(|shape| overlap(shape, &area)).collect();
    let cuts = |low: usize, high: usize| {
        let edges = near.iter().flat_map(|shape| [shape[low], shape[high]]).filter(|&line| line > area[low] && line < area[high]);
        edges.chain([area[low]]).collect::<BTreeSet<_>>()
    };
    let ys = cuts(1, 3);
    let inside = |x: i128, y: i128| near.iter().any(|shape| shape[0] <= x && x < shape[2] && shape[1] <= y && y < shape[3]);
    cuts(0, 2).into_iter().all(|x| ys.iter().all(|&y| inside(x, y)))
}

/// A stricter form of `min_extension` than the page defines: every band of `layer` that lies on a band of `over`
/// passes two opposite sides of it, and passes every side and corner that it reaches by `least`.
fn extends(layer: &[Quad], over: &[Quad], least: i128) -> bool {
    bands(layer).iter().all(|a| {
        bands(over).iter().filter(|b| overlap(a, b)).all(|b| {
            let (x0, x1, y0, y1) = (a[0].max(b[0]), a[2].min(b[2]), a[1].max(b[1]), a[3].min(b[3]));
            let [left, right, bottom, top] = [a[0] <= b[0], a[2] >= b[2], a[1] <= b[1], a[3] >= b[3]];
            let strips = |least: i128| {
                let (west, east, south, north) = (b[0] - least, b[2] + least, b[1] - least, b[3] + least);
                [
                    (left, [west, y0, b[0], y1]),
                    (right, [b[2], y0, east, y1]),
                    (bottom, [x0, south, x1, b[1]]),
                    (top, [x0, b[3], x1, north]),
                    (left && bottom, [west, south, b[0], b[1]]),
                    (right && bottom, [b[2], south, east, b[1]]),
                    (left && top, [west, b[3], b[0], north]),
                    (right && top, [b[2], b[3], east, north]),
                ]
            };
            // Right beyond a side it reaches, `layer` may not leave `over` uncovered. This matters at a limit of 0.
            let ends = |strip: Quad| {
                let shared = |c: &Quad| [c[0].max(strip[0]), c[1].max(strip[1]), c[2].min(strip[2]), c[3].min(strip[3])];
                over.iter().filter(|c| overlap(c, &strip)).any(|c| !covers(layer, shared(c)))
            };
            (left && right || bottom && top)
                && strips(least).into_iter().all(|(reached, strip)| !reached || covers(layer, strip))
                && !strips(1).into_iter().any(|(reached, strip)| reached && ends(strip))
        })
    })
}

pub struct Checker {
    layers: BTreeMap<LayerId, Vec<Quad>>,
}

impl Checker {
    pub fn new(shapes: &[(LayerId, Rect)]) -> Self {
        let mut layers: BTreeMap<LayerId, Vec<Quad>> = BTreeMap::new();
        for (layer, rect) in shapes {
            layers.entry(*layer).or_default().push(quad(rect));
        }
        Self { layers }
    }

    fn layer(&self, layer: LayerId) -> &[Quad] {
        self.layers.get(&layer).map_or(&[], Vec::as_slice)
    }

    pub fn islands(&self, layer: LayerId) -> usize {
        let layer = self.layer(layer);
        shapes(&Table::of(&[layer]).paint(layer)).len()
    }

    /// Whether the shapes meet a rule, or `None` if the rule can't be checked. A layer without shapes breaks nothing
    /// but the rule that something lies on it.
    pub fn meets(&self, rule: &DesignRule) -> Option<bool> {
        Some(match *rule {
            // As wide as the space between two places without the layer.
            DesignRule::MinWidth { layer, width } => {
                let table = Table::of(&[self.layer(layer)]);
                let open = inverted(&table.paint(self.layer(layer)));
                !too_close(&table, &open, &open, width.into())
            }
            DesignRule::MinSpacing { layer, other, overlap: _, spacing } if other.is_none_or(|other| other == layer) => {
                let table = Table::of(&[self.layer(layer)]);
                let cells = table.paint(self.layer(layer));
                !too_close(&table, &cells, &cells, spacing.into())
            }
            DesignRule::MinSpacing { layer, other, overlap: Permission::Forbidden, spacing } => {
                let (a, b) = (self.layer(layer), self.layer(other?));
                a.iter().all(|a| b.iter().all(|b| !overlap(a, b) && !closer(a, b, spacing.into())))
            }
            DesignRule::MinSpacing { layer, other, overlap: Permission::Allowed, spacing } => {
                let (a, b) = (self.layer(layer), self.layer(other?));
                let table = Table::of(&[a, b]);
                !too_close(&table, &table.paint(a), &table.paint(b), spacing.into())
            }
            DesignRule::MinEnclosure { inner, outer, .. } if inner == outer => return None,
            DesignRule::MinEnclosure { inner, outer, inner_beside_outer, enclosure } => {
                enclosed(self.layer(inner), self.layer(outer), enclosure.into(), inner_beside_outer)
            }
            DesignRule::MinExtension { layer, over, .. } if layer == over => return None,
            DesignRule::MinExtension { layer, over, extension } => extends(self.layer(layer), self.layer(over), extension.into()),
            DesignRule::MinArea { layer, area_nm2 } => {
                let table = Table::of(&[self.layer(layer)]);
                let size = |cell| {
                    let [x0, y0, x1, y1] = table.quad(cell);
                    (x1 - x0).saturating_mul(y1 - y0)
                };
                shapes(&table.paint(self.layer(layer))).into_iter().all(|shape| shape.into_iter().map(size).fold(0, i128::saturating_add) >= area_nm2)
            }
            DesignRule::Density { .. } | DesignRule::Unsupported { .. } => return None,
        })
    }
}

/// Everything wrong with a set of shapes: the IDs of broken rules, shapes off the grid, and shapes of
/// one layer that overlap.
pub fn faults(technology: &Technology, shapes: &[(LayerId, Rect)]) -> Vec<String> {
    let checker = Checker::new(shapes);
    let mut faults: Vec<_> =
        technology.rules.iter().filter(|rule| checker.meets(&rule.rule) == Some(false)).map(|rule| format!("rule {}", rule.id)).collect();
    let grid = i128::from(technology.grid);
    for (index, (layer, rect)) in shapes.iter().enumerate() {
        let area = quad(rect);
        if area.iter().any(|value| value.rem_euclid(grid) != 0) || area[0] >= area[2] || area[1] >= area[3] {
            faults.push(format!("{rect:?} is empty or off the grid"));
        }
        if shapes[..index].iter().any(|(other, second)| other == layer && overlap(&quad(second), &area)) {
            faults.push(format!("{rect:?} overlaps another shape on {layer:?}"));
        }
    }
    faults
}
