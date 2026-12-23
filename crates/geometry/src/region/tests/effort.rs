//! How the work grows with the input and the result, counted in looks at spans and tree nodes.

use super::*;
use crate::effort::looks;

/// The work of merging and of all booleans has to stay below this many looks for each rectangle of the
/// input and of the result, times the number of bits in that count.
const LOOKS: u64 = 6;

fn check(name: &str, parts: usize, (looks, result): (u64, usize)) {
    let size = (parts + result) as u64;
    let allowed = LOOKS * size * u64::from(size.ilog2() + 1);
    assert!(looks <= allowed, "{name}: {looks} looks for {parts} rectangles in and {result} out, more than {allowed}");
}

fn merging(name: &str, shapes: &[Rect]) -> Result<Region> {
    let (looks, region) = looks(|| Region::from_rectangles(shapes.to_vec()));
    let region = region?;
    check(name, shapes.len(), (looks, region.rectangles.len()));
    Ok(region)
}

/// Upright wires side by side. Every one ends at a height of its own, in no order.
fn wires(count: Coord) -> Vec<Rect> {
    (0..count).map(|index| rect(4 * index, index * 37 % count, 4 * index + 2, count + index * 61 % count)).collect()
}

#[test]
fn merging_looks_only_at_what_changes() -> Result<()> {
    let count = 1_000;
    assert_eq!(merging("wires", &wires(count))?.rectangles.len(), 1_000);
    let posts: Vec<_> = (0..count).map(|index| rect(4 * index, 0, 4 * index + 2, 4 * count)).collect();
    // Every wide shape covers every gap between the posts, and each ends a little above the last.
    let covers: Vec<_> = (0..count).map(|index| rect(0, index, 4 * count, count + index)).collect();
    assert_eq!(merging("covers over posts", &[posts.clone(), covers].concat())?.rectangles.len(), 1_001);
    // The same shape again and again, each time a little higher and a little wider.
    let shifted: Vec<_> = (0..count).map(|index| rect(count - index, index, 2 * count + index, 2 * count + index)).collect();
    merging("shifted copies", &shifted)?;
    // At every height one wide shape ends where the next one starts.
    let stacked: Vec<_> = (0..count).map(|index| rect(0, index, 4 * count, index + 1)).collect();
    assert_eq!(merging("a stack over posts", &[posts, stacked].concat())?.rectangles.len(), 1_001);
    // Narrow shapes that touch cover the line together, so a wide one on top of them changes nothing.
    let floor = (0..count).map(|index| rect(index, 0, index + 1, 2 * count));
    let on_top = (0..count).map(|index| rect(0, 2 * index, count, 2 * index + 1));
    assert_eq!(merging("wide shapes over a floor", &floor.chain(on_top).collect::<Vec<_>>())?.rectangles.len(), 1);
    let squares: Vec<_> = (0..40).flat_map(|row| (0..40).map(move |column| rect(4 * column, 4 * row, 4 * column + 2, 4 * row + 2))).collect();
    let long: Vec<_> = (0..10).map(|row| rect(0, 16 * row, 160, 16 * row + 11)).collect();
    merging("long shapes over squares", &[squares, long].concat())?;
    let across: Vec<_> = (0..60).map(|row| rect(0, 4 * row, 240, 4 * row + 2)).collect();
    let up: Vec<_> = (0..60).map(|column| rect(4 * column, 0, 4 * column + 2, 240)).collect();
    merging("a crossing grid", &[across, up].concat())?;
    Ok(())
}

#[test]
fn booleans_look_only_at_what_changes() -> Result<()> {
    let count = 1_000;
    let posts = Region::from_rectangles((0..count).map(|index| rect(4 * index, 0, 4 * index + 2, 4 * count)).collect())?;
    let wires = Region::from_rectangles(wires(count))?;
    // Every step is a little narrower than the one below, so it leaves nearly every post as it was.
    let pyramid = Region::from_rectangles((0..count).map(|index| rect(index, index, 4 * count - index, index + 1)).collect())?;
    let whole = one(0, 0, 4 * count, 4 * count)?;
    let regions = [("posts", &posts), ("wires", &wires), ("a pyramid", &pyramid), ("one square", &whole)];
    for (name, a) in regions {
        for (other, b) in regions {
            for (operation, apply) in
                [("or", union as fn(&Region, &Region) -> Result<Region>), ("and", intersection), ("without", difference), ("xor", xor)]
            {
                let (looks, result) = looks(|| apply(a, b));
                check(&format!("{name} {operation} {other}"), a.rectangles.len() + b.rectangles.len(), (looks, result?.rectangles.len()));
            }
        }
    }
    Ok(())
}
