//! The check behind a match. It reads the two circuits and the proposed images, and nothing that the
//! refinement or the search computed.

use crate::circuit::{ends, parameter_differences};
use crate::problem::Problem;

/// Whether sending each layout device and net to its image makes the two circuits equal:
///
/// - every schematic device and every schematic net is the image of exactly one of the layout;
/// - each device has the element, terminal count and model of its image and, in one orientation that its
///   ends allow, every parameter within tolerance and every terminal on the image of its net;
/// - each port and global net has the name of its image, and is a port on both sides or on neither.
pub(crate) fn is_isomorphism(problem: &Problem<'_>, devices: &[u32], nets: &[u32]) -> bool {
    let [layout, schematic] = &problem.circuits;
    if !is_permutation(devices, layout.devices.len(), schematic.devices.len()) || !is_permutation(nets, layout.nets.len(), schematic.nets.len()) {
        return false;
    }
    let devices_agree = devices.iter().zip(0..).all(|(&image, device)| {
        let (kind, other) = (problem.kind(0, device), problem.kind(1, image));
        if (kind.element, kind.terminals) != (other.element, other.terminals) || !kind.same_model(other) {
            return false;
        }
        let expected: Vec<u32> = problem.nets(0, device).iter().map(|&net| nets[net as usize]).collect();
        let actual = problem.nets(1, image);
        let agrees = |turned: bool| {
            let mut expected = expected.clone();
            if let Some([a, b]) = ends(kind.element).filter(|_| turned) {
                expected.swap(a, b);
            }
            expected == actual && parameter_differences(kind, other, turned, &problem.rules).is_empty()
        };
        agrees(false) || (kind.turnable && other.turnable && agrees(true))
    });
    let names_agree = layout.named.len() == schematic.named.len()
        && layout.named.iter().all(|(name, named)| {
            let other = schematic.named.get(name);
            other.is_some_and(|other| other.port == named.port && other.net == nets[named.net as usize])
        });
    devices_agree && names_agree
}

fn is_permutation(images: &[u32], from: usize, to: usize) -> bool {
    let mut reached = vec![false; to];
    let distinct = images.iter().all(|&image| reached.get_mut(image as usize).is_some_and(|reached| !std::mem::replace(reached, true)));
    distinct && images.len() == from && from == to
}

#[cfg(test)]
mod tests;
