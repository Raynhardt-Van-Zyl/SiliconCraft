//! A second rule checker, written from the rule meanings in docs/pdk-package-format.md. It shares no
//! code with the generator, its final measurement or `geometry::Region`: it paints each layer into a
//! table of cells between the layer's own coordinates and reads everything from there.

use std::collections::{BTreeMap, BTreeSet};

use siliconcraft_geometry::Rect;
use siliconcraft_pdk::{DesignRule, LayerId, Technology};

/// Left, bottom, right, top.
type Quad = [i128; 4];

fn quad(rect: &Rect) -> Quad {
    [rect.min.x, rect.min.y, rect.max.x, rect.max.y].map(i128::from)
}

/// The painted cells of one layer.
struct Painted {
    raw: Vec<Quad>,
    /// Maximal horizontal runs, joined upwards while the run stays the same, with their island.
    runs: Vec<(Quad, usize)>,
    islands: usize,
}

fn paint(raw: Vec<Quad>) -> Painted {
    let distinct = |low: usize, high: usize| raw.iter().flat_map(|r| [r[low], r[high]]).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>();
    let (xs, ys) = (distinct(0, 2), distinct(1, 3));
    let (columns, rows) = (xs.len() - 1, ys.len() - 1);
    let mut full = vec![vec![false; columns]; rows];
    for r in &raw {
        let at = |list: &[i128], value: i128| list.binary_search(&value).unwrap();
        for line in &mut full[at(&ys, r[1])..at(&ys, r[3])] {
            line[at(&xs, r[0])..at(&xs, r[2])].fill(true);
        }
    }

    let mut island = vec![vec![usize::MAX; columns]; rows];
    let mut islands = 0;
    for row in 0..rows {
        for column in 0..columns {
            if !full[row][column] || island[row][column] != usize::MAX {
                continue;
            }
            let mut pending = vec![(row, column)];
            island[row][column] = islands;
            while let Some((r, c)) = pending.pop() {
                let next = [(r.wrapping_sub(1), c), (r + 1, c), (r, c.wrapping_sub(1)), (r, c + 1)];
                for (r, c) in next.into_iter().filter(|&(r, c)| r < rows && c < columns) {
                    if full[r][c] && island[r][c] == usize::MAX {
                        island[r][c] = islands;
                        pending.push((r, c));
                    }
                }
            }
            islands += 1;
        }
    }

    let mut runs = Vec::new();
    let mut open: BTreeMap<(usize, usize), (i128, usize)> = BTreeMap::new();
    for row in 0..=rows {
        let mut now = BTreeMap::new();
        let mut column = 0;
        while row < rows && column < columns {
            if !full[row][column] {
                column += 1;
                continue;
            }
            let start = column;
            while column < columns && full[row][column] {
                column += 1;
            }
            let key = (start, column);
            now.insert(key, open.remove(&key).unwrap_or((ys[row], island[row][start])));
        }
        for ((start, end), (bottom, island)) in std::mem::replace(&mut open, now) {
            runs.push(([xs[start], bottom, xs[end], ys[row]], island));
        }
    }
    Painted { raw, runs, islands }
}

impl Painted {
    fn island(&self, island: usize) -> impl Iterator<Item = &Quad> {
        self.runs.iter().filter(move |(_, id)| *id == island).map(|(run, _)| run)
    }

    /// Whether every point of an area is painted, by asking for one point of each cell that the
    /// layer's edges cut it into.
    fn covers(&self, area: Quad) -> bool {
        if area[0] >= area[2] || area[1] >= area[3] {
            return true;
        }
        let near: Vec<_> = self.raw.iter().filter(|r| overlap(r, &area)).collect();
        let cuts = |low: usize, high: usize| {
            let edges = near.iter().flat_map(|r| [r[low], r[high]]).filter(|&v| v > area[low] && v < area[high]);
            edges.chain([area[low]]).collect::<BTreeSet<_>>()
        };
        let ys = cuts(1, 3);
        cuts(0, 2).into_iter().all(|x| ys.iter().all(|&y| near.iter().any(|r| r[0] <= x && x < r[2] && r[1] <= y && y < r[3])))
    }
}

fn overlap(a: &Quad, b: &Quad) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// The larger of the gaps along x and along y.
fn distance(a: &Quad, b: &Quad) -> i128 {
    [b[0] - a[2], a[0] - b[2], b[1] - a[3], a[1] - b[3], 0].into_iter().max().unwrap()
}

/// How much of an edge two runs of one layer share. Runs only meet along horizontal edges.
fn joint(a: &Quad, b: &Quad) -> i128 {
    if a[3] == b[1] || b[3] == a[1] { (a[2].min(b[2]) - a[0].max(b[0])).max(0) } else { 0 }
}

fn grown(a: &Quad, by: i128) -> Quad {
    [a[0] - by, a[1] - by, a[2] + by, a[3] + by]
}

pub struct Checker {
    layers: BTreeMap<LayerId, Painted>,
}

impl Checker {
    pub fn new(shapes: &[(LayerId, Rect)]) -> Self {
        let mut raw: BTreeMap<LayerId, Vec<Quad>> = BTreeMap::new();
        for (layer, rect) in shapes {
            raw.entry(*layer).or_default().push(quad(rect));
        }
        Self { layers: raw.into_iter().map(|(layer, raw)| (layer, paint(raw))).collect() }
    }

    pub fn islands(&self, layer: LayerId) -> usize {
        self.layers.get(&layer).map_or(0, |layer| layer.islands)
    }

    /// Whether the shapes meet a rule, or `None` if the rule can't be checked or names an empty layer.
    pub fn meets(&self, rule: &DesignRule) -> Option<bool> {
        let layer = |id: LayerId| self.layers.get(&id);
        Some(match *rule {
            DesignRule::MinWidth { layer: id, width } => wide(layer(id)?, i128::from(width)),
            DesignRule::MinSpacing { layer: id, other, spacing } if other.is_none_or(|other| other == id) => apart(layer(id)?, i128::from(spacing)),
            DesignRule::MinSpacing { layer: id, other, spacing } => clear(layer(id)?, layer(other?)?, i128::from(spacing)),
            DesignRule::MinEnclosure { inner, outer, enclosure } => enclosed(layer(inner)?, layer(outer)?, i128::from(enclosure)),
            DesignRule::MinExtension { layer: id, over, extension } => extends(layer(id)?, layer(over)?, i128::from(extension)),
            DesignRule::MinArea { layer: id, area_nm2 } => {
                let layer = layer(id)?;
                let area = |island| layer.island(island).map(|r| (r[2] - r[0]) * (r[3] - r[1])).sum::<i128>();
                (0..layer.islands).all(|island| area(island) >= area_nm2)
            }
            DesignRule::Density { .. } | DesignRule::Unsupported { .. } => return None,
        })
    }
}

fn wide(layer: &Painted, least: i128) -> bool {
    let sides = layer.runs.iter().all(|(r, _)| r[2] - r[0] >= least && r[3] - r[1] >= least);
    let joints = layer.runs.iter().enumerate().all(|(i, (a, _))| layer.runs[..i].iter().map(|(b, _)| joint(a, b)).all(|j| j == 0 || j >= least));
    sides && joints
}

fn apart(layer: &Painted, least: i128) -> bool {
    let runs = layer.runs.iter().enumerate();
    runs.into_iter().all(|(i, (a, _))| layer.runs[..i].iter().all(|(b, _)| joint(a, b) > 0 || distance(a, b) >= least))
}

fn clear(a: &Painted, b: &Painted, least: i128) -> bool {
    let too_close = |one: usize, two: usize| a.island(one).any(|x| b.island(two).any(|y| !overlap(x, y) && distance(x, y) < least));
    let nested = |one: usize, two: usize| a.island(one).all(|x| inside(x, b, two)) || b.island(two).all(|y| inside(y, a, one));
    (0..a.islands).all(|one| (0..b.islands).all(|two| !too_close(one, two) || nested(one, two)))
}

/// Whether an area lies wholly inside one island. An area that another island only touches is covered by
/// neither, because islands of one layer never overlap.
fn inside(area: &Quad, layer: &Painted, island: usize) -> bool {
    layer.covers(*area) && layer.runs.iter().filter(|(run, _)| overlap(run, area)).all(|(_, id)| *id == island)
}

fn enclosed(inner: &Painted, outer: &Painted, least: i128) -> bool {
    (0..inner.islands).all(|island| {
        let touches = inner.island(island).any(|r| outer.raw.iter().any(|o| overlap(r, o)));
        !touches || inner.island(island).all(|r| outer.covers(grown(r, least)))
    })
}

fn extends(layer: &Painted, over: &Painted, least: i128) -> bool {
    layer.runs.iter().all(|(a, _)| {
        over.runs.iter().filter(|(b, _)| overlap(a, b)).all(|(b, _)| {
            let (x0, x1, y0, y1) = (a[0].max(b[0]), a[2].min(b[2]), a[1].max(b[1]), a[3].min(b[3]));
            // Side reached, and the strip that has to be painted beyond it.
            let left = (a[0] <= b[0], [b[0] - least, y0, b[0], y1]);
            let right = (a[2] >= b[2], [b[2], y0, b[2] + least, y1]);
            let bottom = (a[1] <= b[1], [x0, b[1] - least, x1, b[1]]);
            let top = (a[3] >= b[3], [x0, b[3], x1, b[3] + least]);
            let crosses = left.0 && right.0 || bottom.0 && top.0;
            crosses && [left, right, bottom, top].into_iter().all(|(reached, strip)| !reached || layer.covers(strip))
        })
    })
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
