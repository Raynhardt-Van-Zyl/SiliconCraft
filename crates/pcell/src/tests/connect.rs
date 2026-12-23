//! What the shapes of a generated cell connect, found by flood fill from the shapes alone.

use siliconcraft_geometry::Rect;
use siliconcraft_pdk::LayerId;

use super::rectangles;
use crate::GeneratedCell;

/// The conducting pieces of a cell and which of them are connected.
pub struct Nets {
    pieces: Vec<(LayerId, Rect)>,
    net: Vec<usize>,
}

fn overlap(a: &Rect, b: &Rect) -> bool {
    a.min.x < b.max.x && b.min.x < a.max.x && a.min.y < b.max.y && b.min.y < a.max.y
}

/// Sharing an area or an edge connects two shapes. A corner alone doesn't.
fn joined(a: &Rect, b: &Rect) -> bool {
    let x = a.max.x.min(b.max.x) - a.min.x.max(b.min.x);
    let y = a.max.y.min(b.max.y) - a.min.y.max(b.min.y);
    x >= 0 && y >= 0 && x + y > 0
}

/// Cut a diffusion at every gate that crosses it from bottom to top.
fn cut_at_gates(diffusion: Rect, gates: &[Rect]) -> Vec<Rect> {
    let mut crossing: Vec<_> = gates.iter().filter(|gate| overlap(gate, &diffusion)).collect();
    crossing.sort_by_key(|gate| gate.min.x);
    let mut pieces = Vec::new();
    let mut left = diffusion.min.x;
    for gate in crossing {
        assert!(gate.min.y < diffusion.min.y && gate.max.y > diffusion.max.y, "the gate at {gate:?} doesn't cross {diffusion:?}");
        pieces.push(super::rect(left, diffusion.min.y, gate.min.x, diffusion.max.y));
        left = gate.max.x;
    }
    pieces.push(super::rect(left, diffusion.min.y, diffusion.max.x, diffusion.max.y));
    pieces
}

impl Nets {
    /// `diffusions` are the device's active and tap layers. Every cut connects all it touches.
    pub fn of(cell: &GeneratedCell, diffusions: &[LayerId], gate: LayerId, metal: LayerId, cuts: &[LayerId]) -> Self {
        let shapes = rectangles(cell);
        let gates: Vec<_> = shapes.iter().filter(|(layer, _)| *layer == gate).map(|(_, rect)| *rect).collect();
        let mut pieces = Vec::new();
        for &(layer, rect) in &shapes {
            if diffusions.contains(&layer) {
                pieces.extend(cut_at_gates(rect, &gates).into_iter().map(|piece| (layer, piece)));
            } else if layer == gate || layer == metal {
                pieces.push((layer, rect));
            }
        }
        let mut nets = Self { net: (0..pieces.len()).collect(), pieces };
        for a in 0..nets.pieces.len() {
            for b in 0..a {
                if nets.pieces[a].0 == nets.pieces[b].0 && joined(&nets.pieces[a].1, &nets.pieces[b].1) {
                    nets.join(a, b);
                }
            }
        }
        for (_, cut) in shapes.iter().filter(|(layer, _)| cuts.contains(layer)) {
            let touched: Vec<_> = (0..nets.pieces.len()).filter(|&piece| overlap(&nets.pieces[piece].1, cut)).collect();
            assert!(touched.len() >= 2, "the cut at {cut:?} connects nothing");
            for &piece in &touched {
                nets.join(piece, touched[0]);
            }
        }
        nets
    }

    fn join(&mut self, a: usize, b: usize) {
        let (from, to) = (self.net[a], self.net[b]);
        self.net.iter_mut().filter(|net| **net == from).for_each(|net| *net = to);
    }

    /// The net of the piece on a layer that holds this area.
    pub fn at(&self, layer: LayerId, area: &Rect) -> usize {
        let index = self.pieces.iter().position(|(id, piece)| *id == layer && overlap(piece, area));
        self.net[index.unwrap_or_else(|| panic!("nothing on {layer:?} at {area:?}"))]
    }

    /// How many separate nets there are.
    pub fn count(&self) -> usize {
        self.net.iter().collect::<std::collections::BTreeSet<_>>().len()
    }
}
