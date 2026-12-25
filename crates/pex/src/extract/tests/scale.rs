//! How long a large layout takes, and how much memory. Run it by hand, in release mode and with a number of rectangles up to
//! 1,700,000, because the search for the nets refuses more than 2^21 with each cut counted twice:
//!
//! ```sh
//! SCALE=1000000 cargo test --release -p siliconcraft-pex --lib scale -- --ignored --nocapture
//! ```

use std::time::Instant;

use super::*;

/// Run a step and print how long it took.
fn timed<T>(what: &str, step: impl FnOnce() -> Result<T>) -> Result<T> {
    let start = Instant::now();
    let result = step()?;
    println!("{:>9.1} ms  {what}", start.elapsed().as_secs_f64() * 1e3);
    Ok(result)
}

/// The most memory that this process has held, where the system tells it.
fn peak() -> Option<String> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    status.lines().find_map(|line| line.strip_prefix("VmHWM:")).map(|size| size.trim().to_owned())
}

/// Two fifths of the rectangles are one supply net in columns, with no two columns at the same height up to 5,000,000
/// rectangles. The others are nets of two lines on metal1 and metal2 with a via between them.
#[test]
#[ignore = "prints times"]
fn a_million_rectangles_in_seconds() -> Result<()> {
    let count: usize = std::env::var("SCALE").ok().and_then(|text| text.parse().ok()).unwrap_or(100_000);
    let side = (count * 2 / 5).isqrt() as i64;
    let mut shapes = vec![(METAL1, rect([0, -200, side * 1000, 0]))];
    for column in 0..side {
        // Pieces of 100 by 2000 and 200 by 2000 in turn.
        let (x, y) = (column * 1000, column);
        shapes.push((METAL1, rect([x, 0, x + 100, y + 2000])));
        shapes.extend((1..side).map(|row| (METAL1, rect([x, y + row * 2000, x + 100 * (1 + row % 2), y + (row + 1) * 2000]))));
    }
    let nets = (count * 3 / 5 / 3) as i64;
    let across = nets.isqrt();
    for net in 0..nets {
        let (x, y) = (side * 1000 + 1000 + net % across * 1000, net / across * 1000);
        shapes.push((METAL1, rect([x, y, x + 500, y + 100])));
        shapes.push((VIA1, rect([x + 25, y + 25, x + 75, y + 75])));
        shapes.push((METAL2, rect([x, y, x + 100, y + 500])));
    }
    println!("{} rectangles, {side} columns, {nets} nets of three rectangles", shapes.len());
    let mut design = Design::new()?;
    let (_, view) = timed("draw", || design.cell("top", &shapes))?;
    drop(shapes);
    let connectivity = timed("find the nets", || design.nets(view))?;
    println!("memory so far: {}", peak().unwrap_or_default());
    let wires = timed("extract the wires", || extract(&design.database, &connectivity, &design.technology, Mode::CapacitanceOnly))?;
    println!("memory at most: {}", peak().unwrap_or_default());

    assert_eq!(wires.nets.len() as i64, nets + 1);
    let supply = wires.nets.iter().find(|net| net.layers.len() == 1).ok_or(Refusal::overflow("test"))?;
    // Each column is as high as its offset and `side` pieces, and every other piece has another 100 by 2000 beside it.
    let heights: i64 = (0..side).map(|column| column + side * 2000).sum();
    let wide = side * (side / 2);
    assert_eq!(supply.layers[0].area_nm2, i128::from(side * 1000 * 200 + heights * 100 + wide * 200_000));
    // The rail has 200 at its ends. A column adds its two sides, and each wide piece another 200 below and above.
    let jogs = wide * 200;
    assert_eq!(supply.layers[0].edge_nm, i128::from(2 * (side * 1000 + 200) + 2 * heights + jogs));
    // Both lines have 50,000 nm2 and 1,200 nm: 2 and 48 aF on metal1, and 1 and 36 aF on metal2.
    let others = wires.nets.iter().filter(|net| net.layers.len() == 2);
    assert_eq!(others.filter(|net| net.femtofarads.as_deref() == Some("0.087")).count() as i64, nets);
    assert_eq!(supply.layers[0].overlapped_nm2, Some(0));
    Ok(())
}
