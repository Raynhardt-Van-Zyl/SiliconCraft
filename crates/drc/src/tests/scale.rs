//! Layouts with 100,000 rectangles on a layer. The tests bound the counted steps instead of the time.

use crate::extension::find_extension;
use crate::facing::{find_crossing_spacing, find_enclosure, find_enclosure_where_met, find_spacing, find_spacing_between, find_width};
use crate::places::{Search, Step};
use crate::test_cells::*;
use crate::*;

const COUNT: Coord = 100_000;

/// 400 by 250 plates of about 50 by 50 with small offsets, so that few edges line up.
fn grid() -> Vec<Rect> {
    let plate = |i: Coord| {
        let (x, y) = (100 * (i % 400) + 7 * i % 11, 100 * (i / 400) + 5 * i % 13);
        rect(x, y, x + 40 + 3 * i % 10, y + 40 + i % 9)
    };
    (0..COUNT).map(plate).collect()
}

/// Wires on top of each other that all start and end at different places.
fn wires() -> Vec<Rect> {
    (0..COUNT).map(|i| rect(-i * 7919 % 1_000_003, 100 * i, 2_000_000 + i * 6007 % 1_000_003, 100 * i + 40)).collect()
}

/// Run a check on merged layers and expect exactly the planted places, within a number of steps that grows
/// with n log n.
fn expect_places(layers: &[&[Rect]], places: &[Place], check: impl Fn(&[&[Rect]], &mut Search) -> Step) -> Result<()> {
    let merged = layers.iter().map(|layer| region(layer)).collect::<Result<Vec<_>>>()?;
    let rectangles: Vec<_> = merged.iter().map(Region::rectangles).collect();
    let count: usize = rectangles.iter().map(|layer| layer.len()).sum();
    let mut search = Search::new("scale", MAX_MARKERS);
    let started = std::time::Instant::now();
    let outcome = check(&rectangles, &mut search);
    let steps = search.steps();
    let found = search.finish(outcome)?;
    eprintln!("{count} rectangles: {steps} steps, {:?}", started.elapsed());
    assert_eq!(found, Findings { places: places.to_vec(), truncated: false });
    assert!(steps <= 40 * count * count.ilog2() as usize, "{steps} steps for {count} rectangles");
    Ok(())
}

/// The layer with every rectangle grown on each side by `x` and `y`.
fn grown(layer: &[Rect], x: Coord, y: Coord) -> Vec<Rect> {
    layer.iter().map(|shape| rect(shape.min.x - x, shape.min.y - y, shape.max.x + x, shape.max.y + y)).collect()
}

/// Three rectangles, one of them the last.
const PLANTED: [usize; 3] = [12_345, 60_001, 99_999];

#[test]
fn width_of_many_shapes() -> Result<()> {
    for mut layer in [grid(), wires()] {
        let check = |layers: &[&[Rect]], search: &mut Search| find_width(layers[0], 40, search);
        let mut places = Vec::new();
        for index in PLANTED {
            layer[index].max.y = layer[index].min.y + 39;
            places.push(gap(0, 39, &[layer[index]]));
        }
        expect_places(&[&layer], &places, check)?;
    }
    Ok(())
}

#[test]
fn spacing_of_many_shapes() -> Result<()> {
    for mut layer in [grid(), wires()] {
        // All other shapes are at least 38 nm apart.
        let mut places = Vec::new();
        for index in PLANTED {
            // A sliver 3 nm above a shape.
            let below = layer[index];
            layer.push(rect(below.min.x, below.max.y + 3, below.max.x, below.max.y + 4));
            places.push(gap(0, 3, &[rect(below.min.x, below.max.y, below.max.x, below.max.y + 3)]));
        }
        let mut near = layer.split_off(COUNT as usize);
        let between = |layers: &[&[Rect]], search: &mut Search| find_spacing_between(layers[0], layers[1], 38, search);
        expect_places(&[&layer, &near], &places, between)?;
        layer.append(&mut near);
        expect_places(&[&layer], &places, |layers, search| find_spacing(layers[0], 38, search))?;
    }
    Ok(())
}

#[test]
fn crossing_spacing_of_many_shapes() -> Result<()> {
    for plates in [grid(), wires()] {
        // Each shape is crossed from left to right, and the next bar or shape is at least 21 nm away.
        let mut bars = grown(&plates, 20, -10);
        let mut places = Vec::new();
        for index in PLANTED {
            // A sliver 3 nm above a shape.
            let below = plates[index];
            bars.push(rect(below.min.x, below.max.y + 3, below.max.x, below.max.y + 4));
            places.push(gap(0, 3, &[rect(below.min.x, below.max.y, below.max.x, below.max.y + 3)]));
        }
        for layers in [[&plates[..], &bars], [&bars, &plates]] {
            expect_places(&layers, &places, |layers, search| find_crossing_spacing(layers[0], layers[1], 20, search))?;
        }
    }
    Ok(())
}

/// A few long bars of one layer over a few of the other cross in a million places. Those are no reason to take long.
#[test]
fn crossing_spacing_of_a_grid_of_bars() -> Result<()> {
    let bars = |start: Coord| (0..1000).map(move |i| rect(100 * i, start, 100 * i + 40, 100_100)).collect::<Vec<_>>();
    let turned = |bars: Vec<Rect>| bars.into_iter().map(|bar| rect(bar.min.y, bar.min.x, bar.max.y, bar.max.x)).collect::<Vec<_>>();
    let (gates, mut rows) = (bars(-100), turned(bars(-100)));
    // The last row is cut 3 nm to the right of a gate.
    let last = rows.len() - 1;
    rows.push(rect(50_043, rows[last].min.y, rows[last].max.x, rows[last].max.y));
    rows[last].max.x = 50_020;
    let places = [gap(3, 0, &[rect(50_040, rows[last].min.y, 50_043, rows[last].max.y)])];
    for layers in [[&gates[..], &rows], [&rows, &gates]] {
        expect_places(&layers, &places, |layers, search| find_crossing_spacing(layers[0], layers[1], 20, search))?;
    }
    Ok(())
}

#[test]
fn enclosure_where_many_shapes_meet() -> Result<()> {
    for inner in [grid(), wires()] {
        // Every other shape has nothing around it.
        let mut outer = grown(&inner, 10, 10);
        let mut places = Vec::new();
        for index in PLANTED {
            outer[index].min.x += 1;
            places.push(gap(9, 0, &[rect(outer[index].min.x, inner[index].min.y, inner[index].min.x, inner[index].max.y)]));
        }
        let outer: Vec<_> =
            outer.into_iter().enumerate().filter(|(index, _)| index % 2 == 1 || PLANTED.contains(index)).map(|(_, shape)| shape).collect();
        expect_places(&[&inner, &outer], &places, |layers, search| find_enclosure_where_met(&region(layers[0])?, &region(layers[1])?, 10, search))?;
    }
    Ok(())
}

#[test]
fn enclosure_of_many_shapes() -> Result<()> {
    for inner in [grid(), wires()] {
        let mut outer = grown(&inner, 10, 10);
        let check = |layers: &[&[Rect]], search: &mut Search| find_enclosure(layers[0], layers[1], 10, search);
        let mut places = Vec::new();
        for index in PLANTED {
            outer[index].min.x += 1;
            places.push(gap(9, 0, &[rect(outer[index].min.x, inner[index].min.y, inner[index].min.x, inner[index].max.y)]));
        }
        expect_places(&[&inner, &outer], &places, check)?;
    }
    Ok(())
}

/// A limit that reaches across thousands of other shapes on one of the layers, but is kept.
#[test]
fn a_limit_much_longer_than_the_pitch_of_a_dense_layer() -> Result<()> {
    let contacts: Vec<_> = (0..90_000).map(|i| (100 * (i % 300), 100 * (i / 300))).map(|(x, y)| rect(x, y, x + 50, y + 50)).collect();
    let plate = [rect(-5_000, -5_000, 35_000, 35_000)];
    expect_places(&[&contacts, &plate], &[], |layers, search| find_enclosure(layers[0], layers[1], 5_000, search))?;
    let far = [rect(-5_100, 0, -5_000, 30_000), rect(33_000, 34_000, 34_000, 35_000)];
    for layers in [[&contacts[..], &far], [&far, &contacts]] {
        expect_places(&layers, &[], |layers, search| find_spacing_between(layers[0], layers[1], 5_000, search))?;
    }
    for other in [&plate[..], &far] {
        for layers in [[&contacts[..], other], [other, &contacts]] {
            expect_places(&layers, &[], |layers, search| find_crossing_spacing(layers[0], layers[1], 5_000, search))?;
        }
    }
    Ok(())
}

#[test]
fn extension_of_many_shapes() -> Result<()> {
    for over in [grid(), wires()] {
        // Each shape is crossed from left to right.
        let mut layer = grown(&over, 20, -10);
        let check = |layers: &[&[Rect]], search: &mut Search| find_extension(layers[0], layers[1], 20, search);
        let mut places = Vec::new();
        for index in PLANTED {
            layer[index].max.x -= 1;
            places.push(gap(19, 0, &[rect(over[index].max.x, layer[index].min.y, layer[index].max.x, layer[index].max.y)]));
        }
        expect_places(&[&layer, &over], &places, check)?;
    }
    Ok(())
}

/// Boxes between tabs on four sides of an opening cross each other. Joined into a region, 62 of them would
/// need more than a thousand rectangles.
#[test]
fn crossing_markers_are_listed_once_each() -> Result<()> {
    let tabs = 200;
    let side = 4 * tabs + 2;
    let mut layer = Vec::new();
    for at in (0..tabs).map(|i| 4 * i) {
        layer.extend([rect(-3, at + 1, 0, at + 2), rect(side, at + 3, side + 3, at + 4)]);
        layer.extend([rect(at + 1, -3, at + 2, 0), rect(at + 3, side, at + 4, side + 3)]);
    }
    let found = check_spacing(&region(&layer)?, None, side + 2)?;
    let markers: Vec<_> = found.places.iter().flat_map(|place| &place.markers).collect();
    let across = markers.iter().filter(|marker| marker.max.x - marker.min.x == side || marker.max.y - marker.min.y == side).count();
    assert!(across >= 2 * tabs as usize && !found.truncated, "{across}");
    assert!(markers.len() < 20 * tabs as usize, "{} markers for {} tabs", markers.len(), 4 * tabs);
    Ok(())
}
