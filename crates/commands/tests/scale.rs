//! How long edits of a large design take, and what their undo steps hold.
//!
//! The ignored test prints times and bytes. Run it by hand. It needs about 2 GB:
//!
//! ```sh
//! SCALE=1000000 cargo test --profile ci -p siliconcraft-commands --test scale -- --ignored --nocapture
//! ```

use std::time::Instant;

use siliconcraft_commands::{Command, History, Origin, Result, Transaction, UNDO_BYTES, UNDO_LIMIT};
use siliconcraft_database::{Database, Geometry, Shape, ShapeId, ViewId, ViewKind};
use siliconcraft_geometry::{Point, Rect};
use siliconcraft_pdk::LayerId;

/// A square of its own for each index, `by` further to the right.
fn square(index: usize, by: i64) -> Geometry {
    let min = Point { x: (index % 1000) as i64 * 20 + by, y: (index / 1000) as i64 * 20 };
    Geometry::Rect(Rect { min, max: Point { x: min.x + 10, y: min.y + 10 } })
}

/// A view of squares, its history, and how far each square has moved, in a list that shares nothing with it.
struct Work {
    database: Database,
    history: History,
    view: ViewId,
    shapes: Vec<ShapeId>,
    moved: Vec<i64>,
}

impl Work {
    /// Move some squares in one transaction, and return the milliseconds that takes.
    fn commit(&mut self, moves: impl Iterator<Item = (usize, i64)>) -> Result<f64> {
        let mut commands = Vec::new();
        for (index, by) in moves {
            self.moved[index] = by;
            commands.push(Command::SetShapeGeometry { view: self.view, shape: self.shapes[index], geometry: square(index, by) });
        }
        let transaction = Transaction { label: "move".into(), origin: Origin::Person, base: self.database.revision()?, commands };
        let start = Instant::now();
        self.history.commit(&mut self.database, transaction)?;
        Ok(start.elapsed().as_secs_f64() * 1e3)
    }

    /// Undo or redo everything, and return the milliseconds that each step takes.
    fn travel(&mut self, undo: bool) -> Result<Vec<f64>> {
        let mut times = Vec::new();
        loop {
            let start = Instant::now();
            let step = if undo { &mut History::undo } else { &mut History::redo as &mut dyn FnMut(&mut _, &mut _, _) -> _ };
            if step(&mut self.history, &mut self.database, Origin::Person)?.is_none() {
                return Ok(times);
            }
            times.push(start.elapsed().as_secs_f64() * 1e3);
        }
    }

    fn assert_moved(&self, moved: &[i64]) -> Result<()> {
        let shapes = &self.database.view(self.view)?.shapes;
        assert_eq!(shapes.len(), moved.len());
        let same = |(shape, (index, &by)): (&Shape, (usize, &i64))| shape.geometry == square(index, by);
        assert!(shapes.values().zip(moved.iter().enumerate()).all(same));
        Ok(())
    }
}

/// Print times, and return one that nineteen of twenty are not above. The slowest of many short steps is often one
/// that waited for another program.
fn report(what: &str, mut times: Vec<f64>) -> f64 {
    times.sort_by(f64::total_cmp);
    println!("{:>9.3} ms  {what}, on average", times.iter().sum::<f64>() / times.len() as f64);
    println!("{:>9.3} ms  {what}, the slowest", times[times.len() - 1]);
    times[(times.len() - 1) * 19 / 20]
}

#[test]
#[ignore = "prints times"]
fn editing_one_view_full_of_rectangles() -> Result<()> {
    let count = std::env::var("SCALE").ok().and_then(|text| text.parse().ok()).unwrap_or(1_000_000);
    println!("{count} rectangles in one view");
    let mut database = Database::new()?;
    let library = database.create_library("lib")?;
    let cell = database.create_cell(library, "squares")?;
    let view = database.add_view(cell, ViewKind::Layout)?;
    let shapes = (0..count).map(|index| database.insert_shape(view, LayerId(1), square(index, 0))).collect::<Result<Vec<_>>>()?;
    println!("{:>9} KB  the design", database.bytes_beside(&Database::new()?) / 1000);
    let mut work = Work { database, history: History::new()?, view, shapes, moved: vec![0; count] };

    // 7919 is prime, so the moves are spread over the view.
    let mut largest = 0;
    let mut commits = Vec::new();
    for step in 0..UNDO_LIMIT {
        let before = work.history.reach().undo_bytes;
        commits.push(work.commit([((step + 1) * 7919 % count, 1)].into_iter())?);
        largest = largest.max(work.history.reach().undo_bytes - before);
    }
    let reach = work.history.reach();
    println!("{largest:>9} B   the largest of {} steps of one move, {} KB together", reach.undo_steps, reach.undo_bytes / 1000);
    assert_eq!((reach.undo_steps, reach.explanation()), (UNDO_LIMIT, None));
    assert!(largest < 1_000_000 && reach.undo_bytes < 10_000_000);
    work.assert_moved(&work.moved)?;
    let undos = work.travel(true)?;
    work.assert_moved(&vec![0; count])?;
    let redos = work.travel(false)?;
    work.assert_moved(&work.moved)?;
    assert_eq!((undos.len(), redos.len()), (UNDO_LIMIT, UNDO_LIMIT));
    let usual = [report("one move", commits), report("undo", undos), report("redo", redos)];
    assert!(usual.iter().all(|&time| time < 10.0), "{usual:?} ms");

    let scattered = |step: usize| (0..500).map(move |index| ((step * 500 + index) * 7919 % count, 2 + step as i64));
    let commits = (0..UNDO_LIMIT).map(|step| work.commit(scattered(step))).collect::<Result<Vec<_>>>()?;
    let reach = work.history.reach();
    println!("{:>9} KB  {} steps of 500 moves in no order", reach.undo_bytes / 1000, reach.undo_steps);
    assert_eq!((reach.undo_steps, reach.dropped_by_size), (UNDO_LIMIT, 0));
    report("500 moves", commits);

    let commits = (0..12).map(|step| work.commit((0..count).map(|index| (index, 1000 + step)))).collect::<Result<Vec<_>>>()?;
    let reach = work.history.reach();
    println!("{:>9} KB  {} steps that move everything are kept of 12", reach.undo_bytes / 1000, reach.undo_steps);
    println!("              {}", reach.explanation().unwrap_or_default());
    assert!(reach.undo_bytes <= UNDO_BYTES);
    report("moving everything", commits);
    let start = Instant::now();
    work.history = History::new()?;
    println!("{:>9.3} ms  drop the history", start.elapsed().as_secs_f64() * 1e3);
    work.assert_moved(&work.moved)
}
