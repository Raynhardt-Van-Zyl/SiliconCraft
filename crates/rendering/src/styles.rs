//! Default layer colours and fills (DESIGN_SPEC.md §13).

use std::array;
use std::collections::BTreeSet;

use siliconcraft_pdk::{LayerPurpose, Technology};

use crate::{Fill, LayerStyle, Refusal, Result};

const WHAT: &str = "rendering::default_styles";

/// Hues in one sequence, 30 degrees apart.
const HUES: usize = 12;

/// The lowest and highest channel value of the vivid, muted, pale, deep and light tones. They keep
/// any two colours of the sequence at least 56 apart in RGB space.
const TONES: [(usize, usize); 5] = [(16, 240), (72, 192), (128, 248), (16, 184), (72, 248)];

/// Clearly different colours before the sequence starts again. The hue and tone counts share no
/// factor, so taking the next of each at every step meets all of their combinations.
const SEQUENCE: usize = HUES * TONES.len();

/// The low three bits of each channel number the repeats of the sequence.
const MAX_LAYERS: usize = SEQUENCE << 9;

/// Lets layers underneath show through a solid fill. The other fills leave gaps of their own.
const SOLID_ALPHA: u8 = 160;

/// The colour for a position below [`MAX_LAYERS`].
fn colour(position: usize) -> [u8; 3] {
    let (low, high) = TONES[position % TONES.len()];
    // Six sectors of 256 steps, in each of which one channel changes.
    let hue = position % HUES * (6 * 256) / HUES;
    let (sector, rising) = (hue / 256, hue % 256);
    let falling = 255 - rising;
    let channels = match sector {
        0 => [255, rising, 0],
        1 => [falling, 255, 0],
        2 => [0, 255, rising],
        3 => [0, falling, 255],
        4 => [rising, 0, 255],
        _ => [255, 0, falling],
    };
    let repeat = position / SEQUENCE;
    // Every channel stays at or below 255.
    array::from_fn(|i| ((low + (high - low) * channels[i] / 255) & !7 | (repeat >> (3 * i)) & 7) as u8)
}

fn fill(purpose: LayerPurpose) -> Fill {
    match purpose {
        LayerPurpose::Drawing => Fill::Solid,
        LayerPurpose::Pin => Fill::CrossHatched,
        LayerPurpose::Blockage => Fill::Hatched,
        LayerPurpose::Fill => Fill::Dotted,
        LayerPurpose::Label | LayerPurpose::Marker => Fill::Outline,
    }
}

/// One style per layer, in the technology's layer order, with every layer visible and selectable.
///
/// The colour depends only on the layer's position, so a package always gets the same colours and
/// adding layers at the end changes none of the others. No two layers get the same colour. The
/// first 60 are clearly different. After that the sequence repeats with shifts that are hard to see.
/// The fill follows the layer's purpose.
///
/// Repeated layer IDs are refused, and so are technologies with more than 30,720 layers.
pub fn default_styles(technology: &Technology) -> Result<Vec<LayerStyle>> {
    let layers = &technology.layers;
    if layers.len() > MAX_LAYERS {
        return Err(Refusal::unsupported(WHAT, format!("{} layers, when only {MAX_LAYERS} can have a colour of their own", layers.len())));
    }
    let mut ids = BTreeSet::new();
    layers
        .iter()
        .enumerate()
        .map(|(position, layer)| {
            if !ids.insert(layer.id) {
                return Err(Refusal::invalid(WHAT, format!("the technology has two layers with ID {}", layer.id.0)));
            }
            let fill = fill(layer.purpose);
            let [red, green, blue] = colour(position);
            let alpha = if fill == Fill::Solid { SOLID_ALPHA } else { u8::MAX };
            Ok(LayerStyle { layer: layer.id, rgba: [red, green, blue, alpha], fill, visible: true, selectable: true })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use siliconcraft_pdk::{GdsLayer, LayerDef, LayerId, PdkLock, Qualification};

    use super::*;

    fn layer(id: u32, purpose: LayerPurpose) -> LayerDef {
        let gds = GdsLayer { layer: 1, datatype: 0 };
        LayerDef { id: LayerId(id), name: format!("layer{id}"), gds, purpose, conducting: false, conductor: None }
    }

    fn technology(layers: Vec<LayerDef>) -> Technology {
        Technology {
            name: "synthetic".into(),
            process: "none".into(),
            lock: PdkLock { name: "synthetic".into(), version: "1".into(), sha256: String::new() },
            qualification: Qualification::Experimental,
            grid: 1,
            layers,
            vias: Vec::new(),
            rules: Vec::new(),
            devices: Vec::new(),
            corners: Vec::new(),
        }
    }

    fn drawing_layers(count: usize) -> Technology {
        technology((0..count).map(|id| layer(id as u32, LayerPurpose::Drawing)).collect())
    }

    #[test]
    fn styles_follow_package_order_and_layer_purpose() -> Result<()> {
        use LayerPurpose::{Blockage, Drawing, Fill as Dummy, Label, Marker, Pin};
        let expected = [
            (40, Drawing, Fill::Solid),
            (7, Pin, Fill::CrossHatched),
            (99, Label, Fill::Outline),
            (8, Blockage, Fill::Hatched),
            (1, Dummy, Fill::Dotted),
            (3, Marker, Fill::Outline),
        ];
        let styles = default_styles(&technology(expected.map(|(id, purpose, _)| layer(id, purpose)).to_vec()))?;
        assert_eq!(styles.iter().map(|style| (style.layer.0, style.fill)).collect::<Vec<_>>(), expected.map(|(id, _, fill)| (id, fill)));
        assert!(styles.iter().all(|style| style.visible && style.selectable));
        assert!(styles.iter().all(|style| (style.rgba[3] == 255) == (style.fill != Fill::Solid)));
        assert_eq!(default_styles(&technology(Vec::new()))?, []);
        Ok(())
    }

    #[test]
    fn the_first_colours_are_far_apart_and_visible_on_black() -> Result<()> {
        let styles = default_styles(&drawing_layers(60))?;
        for (i, a) in styles.iter().enumerate() {
            assert!(a.rgba[..3].iter().any(|&channel| channel >= 144), "{a:?} is too dark");
            for b in &styles[..i] {
                let distance: u32 = (0..3).map(|channel| u32::from(a.rgba[channel].abs_diff(b.rgba[channel])).pow(2)).sum();
                assert!(distance >= 56 * 56, "{a:?} and {b:?} look alike");
            }
        }
        Ok(())
    }

    #[test]
    fn colours_are_unique_and_do_not_move_when_layers_are_added() -> Result<()> {
        let all = default_styles(&drawing_layers(MAX_LAYERS))?;
        assert_eq!(all.iter().map(|style| style.rgba).collect::<BTreeSet<_>>().len(), MAX_LAYERS);
        assert_eq!(default_styles(&drawing_layers(100))?, all[..100]);
        assert_eq!(MAX_LAYERS, 30_720, "the documented limit");
        assert!(matches!(default_styles(&drawing_layers(MAX_LAYERS + 1)), Err(Refusal::Unsupported { .. })));
        Ok(())
    }

    #[test]
    fn a_repeated_layer_id_is_refused() {
        let repeated = technology(vec![layer(4, LayerPurpose::Drawing), layer(4, LayerPurpose::Pin)]);
        assert!(matches!(default_styles(&repeated), Err(Refusal::Invalid { .. })));
    }
}
