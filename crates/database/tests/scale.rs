//! How long the database takes to build and read large designs.
//!
//! The ignored tests print times. Run them in one thread and by hand:
//!
//! ```sh
//! SCALE=100000 cargo test --profile ci -p siliconcraft-database --test scale -- --ignored --nocapture --test-threads 1
//! ```

use std::time::Instant;

use siliconcraft_database::{CellId, Database, Geometry, LibraryId, PortDirection, Result, Shape, ViewId, ViewKind};
use siliconcraft_geometry::{Point, Rect, Transform};
use siliconcraft_pdk::LayerId;

const METAL: LayerId = LayerId(1);

fn scale() -> usize {
    scale_or(100_000)
}

fn scale_or(usual: usize) -> usize {
    std::env::var("SCALE").ok().and_then(|text| text.parse().ok()).unwrap_or(usual)
}

/// Run a step and print how long it took.
fn timed<T>(what: &str, step: impl FnOnce() -> Result<T>) -> Result<T> {
    let start = Instant::now();
    let result = step()?;
    println!("{:>9.1} ms  {what}", start.elapsed().as_secs_f64() * 1e3);
    Ok(result)
}

/// Run a step three times, each on a fresh input, and print the shortest time.
fn fastest<S, T>(what: &str, mut input: impl FnMut() -> Result<S>, mut step: impl FnMut(S) -> Result<T>) -> Result<T> {
    let mut run = || -> Result<(f64, T)> {
        let input = input()?;
        let start = Instant::now();
        let result = step(input)?;
        Ok((start.elapsed().as_secs_f64(), result))
    };
    let mut shortest = run()?.0.min(run()?.0);
    let (last, result) = run()?;
    shortest = shortest.min(last);
    println!("{:>9.3} ms  {what}", shortest * 1e3);
    Ok(result)
}

fn unit() -> Geometry {
    Geometry::Rect(Rect { min: Point { x: 0, y: 0 }, max: Point { x: 10, y: 10 } })
}

fn cells(database: &mut Database, library: LibraryId, count: usize) -> Result<Vec<(CellId, ViewId)>> {
    (0..count)
        .map(|index| {
            let cell = database.create_cell(library, &format!("cell_{index}"))?;
            Ok((cell, database.add_view(cell, ViewKind::Layout)?))
        })
        .collect()
}

/// The numbers below `count` in an order without a pattern, the same every time.
fn shuffled(count: usize) -> Vec<usize> {
    let mut order: Vec<_> = (0..count).collect();
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    for last in (1..count).rev() {
        state = state.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
        order.swap(last, (state >> 33) as usize % (last + 1));
    }
    order
}

/// Place each `(parent, master)` pair of cells, by position.
fn place(database: &mut Database, cells: &[(CellId, ViewId)], pairs: impl Iterator<Item = (usize, usize)>) -> Result<()> {
    for (index, (parent, master)) in pairs.enumerate() {
        database.place_instance(cells[parent].1, cells[master].0, &format!("reference_{index}"), Transform::default())?;
    }
    Ok(())
}

#[test]
#[ignore = "prints times"]
fn building_one_object_at_a_time() -> Result<()> {
    let count = scale();
    println!("{count} objects of each kind");
    let mut database = Database::new()?;
    let library = database.create_library("lib")?;
    let cells = timed("create cells and views", || cells(&mut database, library, count))?;
    let (_, top) = cells[count - 1];
    timed("insert shapes in one view", || {
        for _ in 0..count {
            database.insert_shape(top, METAL, unit())?;
        }
        Ok(())
    })?;
    timed("place one master in one view", || place(&mut database, &cells, (0..count).map(|_| (count - 1, 0))))?;
    let (_, second) = cells[count - 2];
    timed("place distinct masters in one view", || {
        for (index, &(master, _)) in cells[..count - 2].iter().enumerate() {
            database.place_instance(second, master, &format!("reference_{index}"), Transform::default())?;
        }
        Ok(())
    })?;
    let nets =
        timed("create nets in one view", || (0..count).map(|index| database.create_net(top, &format!("n{index}"))).collect::<Result<Vec<_>>>())?;
    timed("create ports in one view", || {
        for (index, &net) in nets.iter().enumerate() {
            database.create_port(top, &format!("p{index}"), net, PortDirection::InOut)?;
        }
        Ok(())
    })?;
    timed("find cells by name", || {
        for index in 0..count {
            database.find_cell(library, &format!("cell_{index}"))?;
        }
        Ok(())
    })?;
    let copy = timed("clone", || Ok(database.clone()))?;
    let equal = timed("compare", || Ok(copy == database))?;
    assert!(equal);
    timed("one edit after a clone", || database.insert_shape(top, METAL, unit()))?;
    let parts = timed("to_parts", || Ok(copy.to_parts()))?;
    let loaded = timed("from_parts", || Database::from_parts(parts))?;
    assert!(loaded == copy);
    timed("hierarchy", || database.hierarchy(top))?;
    timed("bounding box", || database.bounding_box(top))?;
    timed("flatten", || database.flatten(top))?;
    timed("drop", || {
        drop(database);
        Ok(())
    })
}

/// A layout with this many separate squares, a thousand in a row.
fn squares(count: usize) -> Result<(Database, ViewId)> {
    let mut database = Database::new()?;
    let library = database.create_library("lib")?;
    let cell = database.create_cell(library, "squares")?;
    let view = database.add_view(cell, ViewKind::Layout)?;
    for index in 0..count {
        let min = Point { x: (index % 1000) as i64 * 20, y: (index / 1000) as i64 * 20 };
        database.insert_shape(view, METAL, Geometry::Rect(Rect { min, max: Point { x: min.x + 10, y: min.y + 10 } }))?;
    }
    Ok((database, view))
}

/// The shortest of three times for each step, on one view of a million rectangles unless `SCALE` says
/// otherwise.
#[test]
#[ignore = "prints times"]
fn one_view_full_of_rectangles() -> Result<()> {
    let count = scale_or(1_000_000);
    println!("{count} rectangles in one view, {} bytes each", size_of::<Shape>());
    let nothing = || Ok(());
    let (database, view) = fastest("insert", nothing, |()| squares(count))?;
    let (again, _) = squares(count)?;
    let ids: Vec<_> = database.view(view)?.shapes.keys().copied().collect();
    let order: Vec<_> = shuffled(count).into_iter().map(|index| ids[index]).collect();
    let left = |shape: &Shape| if let Geometry::Rect(rect) = &shape.geometry { rect.min.x } else { 0 };
    let total: i64 = (0..count).map(|index| (index % 1000) as i64 * 20).sum();
    let found = fastest("look up every shape in no order", nothing, |()| {
        let shapes = &database.view(view)?.shapes;
        Ok(order.iter().filter_map(|id| shapes.get(id)).map(left).sum::<i64>())
    })?;
    let read = fastest("read every shape", nothing, |()| Ok(database.view(view)?.shapes.values().map(left).sum::<i64>()))?;
    assert_eq!((found, read), (total, total));
    let copy = fastest("clone", nothing, |()| Ok(database.clone()))?;
    let moved = Geometry::Rect(Rect { min: Point { x: 0, y: 0 }, max: Point { x: 5, y: 5 } });
    fastest(
        "move one shape after a clone",
        || Ok(copy.clone()),
        |mut copy| {
            copy.set_shape_geometry(view, ids[count / 2], moved.clone())?;
            Ok(copy)
        },
    )?;
    fastest("flatten", nothing, |()| database.flatten(view))?;
    fastest("bounding box", nothing, |()| database.bounding_box(view))?;
    fastest("to_parts", nothing, |()| Ok(database.to_parts()))?;
    fastest("from_parts", || Ok(database.to_parts()), Database::from_parts)?;
    let equal = fastest("compare with a design made in the same way", nothing, |()| Ok(again == database))?;
    assert!(equal);
    drop((copy, database));
    timed("drop", || {
        drop(again);
        Ok(())
    })
}

#[test]
#[ignore = "prints times"]
fn building_a_deep_chain_in_different_orders() -> Result<()> {
    let count = scale();
    println!("a chain of {count} cells, each placing the next");
    let links = count - 1;
    let middle_out: Vec<_> = (0..links).map(|index| if index % 2 == 0 { links / 2 + index / 2 } else { links / 2 - index / 2 - 1 }).collect();
    let orders: [(&str, Vec<usize>); 5] = [
        ("masters first", (0..links).rev().collect()),
        ("top first", (0..links).collect()),
        ("from the middle out", middle_out),
        ("every other link, then the rest", (0..links).step_by(2).chain((1..links).step_by(2)).collect()),
        ("no order", shuffled(links)),
    ];
    for reversed in [false, true] {
        for (name, order) in &orders {
            let mut database = Database::new()?;
            let library = database.create_library("lib")?;
            let cells = cells(&mut database, library, count)?;
            // The chain follows the order the cells were created in, or runs against it.
            let position = |index: usize| if reversed { links - index } else { index };
            let label = format!("{name}{}", if reversed { ", against the order of creation" } else { "" });
            timed(&label, || place(&mut database, &cells, order.iter().map(|&link| (position(link), position(link + 1)))))?;
            if *name == "masters first" {
                let parts = database.to_parts();
                timed("from_parts", || Database::from_parts(parts))?;
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "prints times"]
fn building_wide_hierarchies_in_different_orders() -> Result<()> {
    let count = scale();
    println!("{count} cells");
    // Half the cells sit between a chain above and a chain below them.
    let quarter = count / 4;
    let hourglass: Vec<_> = (0..quarter - 1)
        .map(|index| (index, index + 1))
        .chain((quarter..2 * quarter - 1).map(|index| (index, index + 1)))
        .chain((2 * quarter..count).map(|middle| (middle, quarter)))
        .chain((2 * quarter..count).map(|middle| (quarter - 1, middle)))
        .collect();
    // Each cell places ten cells from anywhere below it.
    let mut state = 1u64;
    let mut random = |below: usize| {
        state = state.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
        (state >> 33) as usize % below
    };
    let tangled: Vec<_> = (0..count - 1).flat_map(|parent| [parent; 10]).map(|parent| (parent, parent + 1 + random(count - 1 - parent))).collect();
    let mixed: Vec<_> = shuffled(tangled.len()).into_iter().map(|index| tangled[index]).collect();
    // Seven levels, each cell placing cells of the next level, in stream order of the parents.
    let level = count.div_ceil(7);
    let levels: Vec<_> = (0..count - level)
        .flat_map(|parent| [parent; 10])
        .map(|parent| (parent, ((parent / level + 1) * level + random(level)).min(count - 1)))
        .collect();
    let parents = shuffled(count);
    let mut by_parent = levels.clone();
    by_parent.sort_by_key(|&(parent, _)| parents[parent]);
    // Chains above one long chain, each long enough to need a level of its own, linked from the top.
    let (half, length) = (count / 2, 258);
    let group = |index: usize| half + index * length;
    let groups = half / length;
    let raising: Vec<_> = (0..half - 1)
        .map(|index| (index, index + 1))
        .chain((0..groups).flat_map(|index| (group(index)..group(index + 1) - 1).map(|cell| (cell, cell + 1))))
        .chain((0..groups - 1).flat_map(|index| [(group(index + 1) - 1, 0), (group(index + 1) - 1, group(index + 1))]))
        .collect();
    for (name, pairs) in [
        ("a chain above and below many cells", hourglass),
        ("chains that push one chain up", raising),
        ("ten random masters each, top first", tangled),
        ("the same in no order", mixed),
        ("seven levels", levels),
        ("seven levels, parents in no order", by_parent),
    ] {
        let mut database = Database::new()?;
        let library = database.create_library("lib")?;
        let cells = cells(&mut database, library, count)?;
        timed(&format!("{name}: {} placements", pairs.len()), || place(&mut database, &cells, pairs.iter().copied()))?;
    }
    Ok(())
}
