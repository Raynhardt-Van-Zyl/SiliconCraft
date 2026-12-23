//! How long merging, the booleans and the polygon operations take on large input.
//!
//! The ignored tests print times. Run them in one thread and by hand:
//!
//! ```sh
//! SCALE=100000 cargo test --profile ci -p siliconcraft-geometry --test scale -- --ignored --nocapture --test-threads 1
//! ```
//!
//! With `ONLY=wires` only the steps with that word in their name run. `SLOW=1` adds triangulation, which
//! takes half a minute for a polygon.

use std::time::Instant;

use siliconcraft_geometry::{
    CornerStyle, Point, Polygon, Rect, Region, Result, decompose_rectangles, decompose_trapezoids, difference, intersection, size, triangulate,
    union, xor,
};

fn scale() -> i64 {
    std::env::var("SCALE").ok().and_then(|text| text.parse().ok()).unwrap_or(100_000)
}

/// Run a step, and print how long it took and how many parts it gave or why it was refused.
fn timed<T>(what: &str, count: impl Fn(&T) -> usize, step: impl FnOnce() -> Result<T>) -> Option<T> {
    if std::env::var("ONLY").is_ok_and(|part| !what.contains(&part)) {
        return None;
    }
    let start = Instant::now();
    let result = step();
    let time = start.elapsed().as_secs_f64() * 1e3;
    match result {
        Ok(result) => {
            println!("{time:>9.1} ms  {what}: {} parts", count(&result));
            Some(result)
        }
        Err(refusal) => {
            println!("{time:>9.1} ms  {what}: {refusal}");
            None
        }
    }
}

fn merged(what: &str, step: impl FnOnce() -> Result<Region>) -> Region {
    timed(what, |region: &Region| region.rectangles().len(), step).unwrap_or_default()
}

fn rect(left: i64, bottom: i64, right: i64, top: i64) -> Rect {
    Rect { min: Point { x: left, y: bottom }, max: Point { x: right, y: top } }
}

/// Numbers without a pattern, the same every time.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: i64) -> i64 {
        self.0 = self.0.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
        (self.0 >> 33) as i64 % limit
    }

    fn shuffled<T>(&mut self, mut items: Vec<T>) -> Vec<T> {
        for last in (1..items.len()).rev() {
            items.swap(last, self.below(last as i64 + 1) as usize);
        }
        items
    }
}

/// Upright wires side by side that start and end at random heights.
fn wires(count: i64, random: &mut Random) -> Vec<Rect> {
    let wire = |index| {
        let bottom = random.below(100 * count);
        rect(4 * index, bottom, 4 * index + 2, bottom + 1 + random.below(100 * count))
    };
    (0..count).map(wire).collect()
}

fn across(count: i64) -> Vec<Rect> {
    (0..count).map(|row| rect(0, 4 * row, 4 * count, 4 * row + 2)).collect()
}

fn upright(count: i64) -> Vec<Rect> {
    (0..count).map(|column| rect(4 * column, 0, 4 * column + 2, 4 * count)).collect()
}

/// Separate small squares in rows and columns.
fn squares(side: i64) -> Vec<Rect> {
    (0..side).flat_map(|row| (0..side).map(move |column| rect(4 * column, 4 * row, 4 * column + 2, 4 * row + 2))).collect()
}

#[test]
#[ignore = "prints times"]
fn merging() {
    let count = scale();
    let mut random = Random(1);
    let side = (10 * count).isqrt();
    println!("{count} wires, a {side} x {side} crossing grid, {} squares", side * side);
    let side_by_side = wires(count, &mut random);
    let shuffled = random.shuffled(side_by_side.clone());
    merged("wires side by side", || Region::from_rectangles(side_by_side));
    merged("the same in no order", || Region::from_rectangles(shuffled));
    merged("a crossing grid", || Region::from_rectangles([across(side), upright(side)].concat()));
    merged("separate squares in rows", || Region::from_rectangles(squares(side)));
    let polygons: Vec<_> = squares(side).iter().filter_map(|square| square.to_polygon().ok()).collect();
    merged("the same as polygons", || Region::from_polygons(polygons));
    let far = 10 * side;
    let scattered = |random: &mut Random| {
        let (x, y) = (random.below(4 * far), random.below(4 * far));
        rect(x, y, x + 2, y + 2)
    };
    let scattered: Vec<_> = (0..side * side).map(|_| scattered(&mut random)).collect();
    merged("scattered squares", || Region::from_rectangles(scattered));
    let long = (0..10).map(|row| rect(0, row * side / 3, 4 * side, row * side / 3 + side / 5));
    merged("long shapes over squares", || Region::from_rectangles(squares(side).into_iter().chain(long).collect()));
    let overlapping = |random: &mut Random| {
        let (x, y) = (random.below(1_000 * count), random.below(1_000 * count));
        rect(x, y, x + 1 + random.below(1_000 * count), y + 1 + random.below(1_000 * count))
    };
    let overlapping: Vec<_> = (0..count).map(|_| overlapping(&mut random)).collect();
    merged("large shapes on top of each other", || Region::from_rectangles(overlapping));
    // Every wide shape covers every gap between the posts, and each ends a little above the last.
    let covers = (0..count / 2).map(|index| rect(0, index, 4 * count, count + index));
    let posts = (0..count / 2).map(|index| rect(4 * index, 0, 4 * index + 2, 3 * count));
    merged("covers over posts", || Region::from_rectangles(posts.chain(covers).collect()));
}

#[test]
#[ignore = "prints times"]
fn combining() {
    let count = scale();
    let mut random = Random(2);
    let side = (10 * count).isqrt();
    let region = |rectangles: Vec<Rect>| merged("(merging an operand)", || Region::from_rectangles(rectangles));
    let wide = region(wires(count, &mut random));
    let posts = region((0..count).map(|index| rect(4 * index, 0, 4 * index + 2, 200 * count)).collect());
    let steps = region((0..count).map(|index| rect(index, 100 * index, 4 * count - index, 100 * index + 100)).collect());
    let (rows, columns) = (region(across(side)), region(upright(side)));
    let (dots, shifted) =
        (region(squares(side)), region(squares(side).iter().map(|r| rect(r.min.x + 1, r.min.y + 1, r.max.x + 1, r.max.y + 1)).collect()));
    for (what, a, b) in [
        ("wires and posts", &wide, &posts),
        ("a pyramid of steps and posts", &steps, &posts),
        ("a crossing grid", &rows, &columns),
        ("squares and shifted squares", &dots, &shifted),
    ] {
        merged(&format!("{what}, union"), || union(a, b));
        merged(&format!("{what}, intersection"), || intersection(a, b));
        merged(&format!("{what}, difference"), || difference(a, b));
        merged(&format!("{what}, xor"), || xor(a, b));
    }
    merged("growing wires", || size(&wide, 1, CornerStyle::Square));
}

fn polygon(points: impl IntoIterator<Item = (i64, i64)>) -> Polygon {
    Polygon { points: points.into_iter().map(|(x, y)| Point { x, y }).collect() }
}

/// Upright teeth of random heights on a common base.
fn comb(corners: i64, random: &mut Random) -> Vec<(i64, i64)> {
    let teeth = corners / 4;
    let mut points = vec![(0, 0), (4 * teeth, 0), (4 * teeth, 1)];
    for tooth in (0..teeth).rev() {
        let top = 2 + random.below(1_000 * teeth);
        points.extend([(4 * tooth + 3, 1), (4 * tooth + 3, top), (4 * tooth + 1, top), (4 * tooth + 1, 1)]);
    }
    points.push((0, 1));
    points
}

/// A wire of width 2 that winds inwards with a gap of 2 between its turns.
fn spiral(corners: i64) -> Vec<(i64, i64)> {
    const DIRECTIONS: [(i64, i64); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];
    let legs = corners / 2 - 1;
    let (mut x, mut y) = (0, 0);
    let mut left = vec![(0, 1)];
    let mut right = vec![(0, -1)];
    for leg in 0..legs {
        let (dx, dy) = DIRECTIONS[leg as usize % 4];
        // The first three legs are the longest, and then every second one is a pitch shorter.
        let length = 2 * legs + 8 - 4 * ((leg - 1).max(0) / 2);
        (x, y) = (x + dx * length, y + dy * length);
        // The normals of the two legs that meet here, or of the last one alone.
        let next = if leg + 1 < legs { DIRECTIONS[(leg as usize + 1) % 4] } else { (0, 0) };
        let (nx, ny) = (-dy - next.1, dx + next.0);
        left.push((x + nx, y + ny));
        right.push((x - nx, y - ny));
    }
    right.into_iter().chain(left.into_iter().rev()).collect()
}

fn staircase(corners: i64) -> Vec<(i64, i64)> {
    let steps = corners / 2;
    (0..steps).flat_map(|step| [(step, step), (step + 1, step)]).chain([(steps, steps), (0, steps)]).collect()
}

/// A star with thin arms, whose edges all slope.
fn star(corners: i64) -> Vec<(i64, i64)> {
    let arms = corners / 2;
    let around = |index: i64, of: i64, radius: f64| {
        let angle = std::f64::consts::TAU * index as f64 / of as f64;
        ((radius * angle.cos()).round() as i64, (radius * angle.sin()).round() as i64)
    };
    (0..arms).flat_map(|arm| [around(2 * arm, 2 * arms, 1e12), around(2 * arm + 1, 2 * arms, 5e11)]).collect()
}

#[test]
#[ignore = "prints times"]
fn polygons() {
    let corners = scale();
    println!("polygons with about {corners} corners");
    let upright = comb(corners, &mut Random(3));
    let lying: Vec<_> = upright.iter().map(|&(x, y)| (y, x)).collect();
    // The heights shear the comb, so that no edge is level or upright.
    let sloped: Vec<_> = upright.iter().map(|&(x, y)| (3 * x + y, y + 2 * x)).collect();
    for (what, points) in [
        ("comb", upright),
        ("comb on its side", lying),
        ("sheared comb", sloped),
        ("spiral", spiral(corners)),
        ("staircase", staircase(corners)),
        ("star", star(corners)),
    ] {
        let polygon = polygon(points);
        let simple = timed(&format!("{what}, is_simple"), |_| polygon.points.len(), || polygon.is_simple());
        assert_ne!(simple, Some(false), "{what}");
        timed(&format!("{what}, decompose_rectangles"), Vec::len, || decompose_rectangles(&polygon));
        timed(&format!("{what}, decompose_trapezoids"), Vec::len, || decompose_trapezoids(&polygon));
        if std::env::var_os("SLOW").is_some() {
            timed(&format!("{what}, triangulate"), Vec::len, || triangulate(&polygon));
        }
    }
}
