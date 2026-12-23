//! The pixels of a view, exactly (DESIGN_SPEC.md §13).
//!
//! A tick is 2^-20 nm. Column `c` covers x from `left + c * step` up to but not including
//! `left + (c + 1) * step`. Row `r` covers y from `top - r * step` down to but not including
//! `top - (r + 1) * step`. So every point of the plane is in exactly one pixel, and a pixel owns its left
//! and top edges. The step is even, so the middle of a pixel is a whole tick.

use siliconcraft_layout::WideBox;

use crate::{Coord, Point, Rect, Refusal, Result};

const WHAT: &str = "rendering::PixelGrid";

/// Ticks in a nanometre.
pub const TICKS_PER_NM: i128 = 1 << 20;
/// The most pixels of a canvas.
pub const MAX_CANVAS_PIXELS: u32 = 1 << 24;
/// The most pixels along one side of a canvas.
pub const MAX_CANVAS_SIDE: u32 = 8192;

/// Coordinates are cut to this many nanometres on both sides, which is far off every canvas. It keeps every
/// number of ticks below 2^103.
const FAR_NM: i128 = 1 << 80;
/// Pixel positions are cut to this on both sides.
const FAR_PIXELS: i64 = 1 << 40;
/// The last step of the zoom ladder: 2^60 nm for a pixel.
const LAST_ZOOM: u32 = 280;
/// The step of exactly one nanometre for a pixel.
const ONE_NM: u32 = 40;

/// Ticks for a pixel at a step of the zoom ladder, each about 1.189 times the one before.
fn step(zoom: u32) -> i128 {
    [1024, 1218, 1448, 1722][zoom as usize % 4] << (zoom / 4)
}

/// `value / divisor`, rounded down.
pub(crate) fn floor_div(value: i128, divisor: i128) -> i128 {
    // Two i64 divide much faster.
    match (i64::try_from(value), i64::try_from(divisor)) {
        (Ok(value), Ok(divisor)) => value.div_euclid(divisor).into(),
        _ => value.div_euclid(divisor),
    }
}

/// A rectangle of pixels on a canvas, with its last column and row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PixelBox {
    pub(crate) columns: [u32; 2],
    pub(crate) rows: [u32; 2],
}

/// The pixels of a view and where they are. This is the state of the viewer's camera, and it has no
/// rounding: moving or zooming back restores the picture exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelGrid {
    pub(crate) left: i128,
    pub(crate) top: i128,
    pub(crate) zoom: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

fn check_size(width: u32, height: u32) -> Result<()> {
    if width == 0 || height == 0 {
        return Err(Refusal::invalid(WHAT, format!("a canvas of {width} x {height} pixels")));
    }
    if width > MAX_CANVAS_SIDE || height > MAX_CANVAS_SIDE || width * height > MAX_CANVAS_PIXELS {
        let reason = format!("a canvas of {width} x {height} pixels. The most are {MAX_CANVAS_SIDE} on a side and {MAX_CANVAS_PIXELS} in all");
        return Err(Refusal::unsupported(WHAT, reason));
    }
    Ok(())
}

impl PixelGrid {
    /// The smallest step of the zoom ladder that shows the whole box, with a margin of up to 8 pixels. The box
    /// is in the middle. A box that is one point, and none, are shown at 1 nm for a pixel, and no box is at
    /// (0, 0).
    pub fn fit(bounds: Option<&Rect>, width: u32, height: u32) -> Result<Self> {
        check_size(width, height)?;
        let origin = Rect { min: Point::default(), max: Point::default() };
        let Rect { min, max } = bounds.unwrap_or(&origin);
        let sides = [(min.x, max.x, width), (min.y, max.y, height)];
        if let Some((low, high, _)) = sides.iter().find(|(low, high, _)| low > high) {
            return Err(Refusal::invalid(WHAT, format!("a box from {low} to {high}")));
        }
        let fits = |zoom: u32| {
            sides.iter().all(|&(low, high, side)| {
                let room = side - 2 * (side / 4).min(8);
                (i128::from(high) - i128::from(low)) * TICKS_PER_NM <= i128::from(room) * step(zoom)
            })
        };
        let zoom = if min == max { ONE_NM } else { (0..LAST_ZOOM).find(|&zoom| fits(zoom)).unwrap_or(LAST_ZOOM) };
        let doubled = |low: Coord, high: Coord| (i128::from(low) + i128::from(high)) * TICKS_PER_NM;
        let left = floor_div(doubled(min.x, max.x) - i128::from(width) * step(zoom), 2);
        let top = floor_div(doubled(min.y, max.y) + i128::from(height) * step(zoom), 2);
        Ok(Self { left, top, zoom, width, height })
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    #[cfg(test)]
    pub(crate) fn at_zoom(zoom: u32, width: u32, height: u32) -> Self {
        Self { left: 0, top: 0, zoom, width, height }
    }

    pub(crate) fn step(&self) -> i128 {
        step(self.zoom)
    }

    /// Nanometres for a pixel, for text only.
    pub fn nm_per_pixel(&self) -> f64 {
        self.step() as f64 / TICKS_PER_NM as f64
    }

    /// Move the picture by whole pixels, to the right and down. The middle of the view stays in the
    /// coordinate range.
    pub fn pan(&mut self, columns: i64, rows: i64) {
        self.left = self.left.saturating_sub(self.step().saturating_mul(columns.into()));
        self.top = self.top.saturating_add(self.step().saturating_mul(rows.into()));
        self.keep_in_range();
    }

    /// Zoom in by steps of the ladder, or out with a negative number. The point in the middle of a pixel stays
    /// there. As many steps back restore the view exactly, unless an end of the ladder or of the
    /// coordinate range was reached.
    pub fn zoom_about(&mut self, column: i64, row: i64, notches: i32) {
        let before = self.step();
        self.zoom = (i64::from(self.zoom) - i64::from(notches)).clamp(0, LAST_ZOOM.into()) as u32;
        // Twice the distance from the corner of the view to the middle of the pixel, in pixels.
        let from_corner = |position: i64| 2 * i128::from(position.clamp(-FAR_PIXELS, FAR_PIXELS)) + 1;
        let half_change = (before - self.step()) / 2;
        self.left += from_corner(column) * half_change;
        self.top -= from_corner(row) * half_change;
        self.keep_in_range();
    }

    /// Change the size of the canvas and keep what is in the middle.
    pub fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        check_size(width, height)?;
        let half = self.step() / 2;
        self.left += (i128::from(self.width) - i128::from(width)) * half;
        self.top -= (i128::from(self.height) - i128::from(height)) * half;
        (self.width, self.height) = (width, height);
        Ok(())
    }

    fn keep_in_range(&mut self) {
        let half = self.step() / 2;
        let (across, down) = (i128::from(self.width) * half, i128::from(self.height) * half);
        let (low, high) = (i128::from(Coord::MIN) * TICKS_PER_NM, i128::from(Coord::MAX) * TICKS_PER_NM);
        self.left = self.left.saturating_add(across).clamp(low, high) - across;
        self.top = self.top.saturating_sub(down).clamp(low, high) + down;
    }

    /// The point in the middle of a pixel, to the nearest nanometre with halves up. The pixel can be outside the
    /// canvas. `None` outside the coordinate range.
    pub fn point_at(&self, column: i64, row: i64) -> Option<Point> {
        let half = self.step() / 2;
        let from_corner = |position: i64| half.checked_mul(2 * i128::from(position) + 1);
        let nearest = |ticks: i128| Coord::try_from((ticks.checked_add(TICKS_PER_NM / 2)?).div_euclid(TICKS_PER_NM)).ok();
        Some(Point { x: nearest(self.left.checked_add(from_corner(column)?)?)?, y: nearest(self.top.checked_sub(from_corner(row)?)?)? })
    }

    /// A closed box around every point that a pixel of the canvas owns.
    pub fn area(&self) -> WideBox {
        let (right, bottom) = (self.left + i128::from(self.width) * self.step(), self.top - i128::from(self.height) * self.step());
        let (down, up) = (|ticks: i128| ticks.div_euclid(TICKS_PER_NM), |ticks: i128| ticks.div_euclid(TICKS_PER_NM) + 1);
        WideBox { min: [down(self.left), down(bottom)], max: [up(right), up(self.top)] }
    }

    /// The same pixels seen through a small window whose middle is a pixel of this grid.
    pub(crate) fn window(&self, column: u32, row: u32, reach: u32) -> Self {
        let from_corner = |position: u32| (i128::from(position) - i128::from(reach)) * self.step();
        Self { left: self.left + from_corner(column), top: self.top - from_corner(row), width: 2 * reach + 1, height: 2 * reach + 1, ..*self }
    }

    fn column(&self, x: i128) -> i128 {
        floor_div(x.clamp(-FAR_NM, FAR_NM) * TICKS_PER_NM - self.left, self.step())
    }

    fn row(&self, y: i128) -> i128 {
        floor_div(self.top - y.clamp(-FAR_NM, FAR_NM) * TICKS_PER_NM, self.step())
    }

    /// The part of a range of columns and rows that is on the canvas.
    pub(crate) fn clip(&self, [first_column, last_column]: [i128; 2], [first_row, last_row]: [i128; 2]) -> Option<PixelBox> {
        let range = |first: i128, last: i128, size: u32| {
            let (first, last) = (first.max(0), last.min(i128::from(size) - 1));
            (first <= last).then_some([first as u32, last as u32])
        };
        Some(PixelBox { columns: range(first_column, last_column, self.width)?, rows: range(first_row, last_row, self.height)? })
    }

    /// The pixels on the canvas that hold a point of a closed box.
    pub(crate) fn touched(&self, bounds: &WideBox) -> Option<PixelBox> {
        let WideBox { min, max } = bounds;
        self.clip([self.column(min[0]), self.column(max[0])], [self.row(max[1]), self.row(min[1])])
    }

    /// The pixels on the canvas that a rectangle lights: those it covers some area of, or, if it has no area,
    /// those that hold a point of it.
    pub(crate) fn covered(&self, bounds: &WideBox) -> Option<PixelBox> {
        let WideBox { min, max } = bounds;
        if min[0] == max[0] || min[1] == max[1] {
            return self.touched(bounds);
        }
        // A pixel that starts where the rectangle ends has only the edge.
        let last = |ticks: i128| -floor_div(-ticks, self.step()) - 1;
        let right = max[0].clamp(-FAR_NM, FAR_NM) * TICKS_PER_NM - self.left;
        let bottom = self.top - min[1].clamp(-FAR_NM, FAR_NM) * TICKS_PER_NM;
        self.clip([self.column(min[0]), last(right)], [self.row(max[1]), last(bottom)])
    }

    /// Whether a box is at most one pixel wide and high, so that it touches at most two columns and two rows.
    pub(crate) fn is_small(&self, sides: [u128; 2]) -> bool {
        let whole = (self.step() / TICKS_PER_NM) as u128;
        sides.iter().all(|&side| side <= whole)
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    pub(crate) fn p(x: Coord, y: Coord) -> Point {
        Point { x, y }
    }

    fn rect(x0: Coord, y0: Coord, x1: Coord, y1: Coord) -> Rect {
        Rect { min: p(x0, y0), max: p(x1, y1) }
    }

    /// 10 nm for a pixel, which is not a step of the ladder, with the top left corner at (0, 100).
    fn covered(x0: i128, y0: i128, x1: i128, y1: i128) -> (Option<PixelBox>, Option<PixelBox>) {
        // The ladder has 8 nm: scale the example by 8 / 10 with coordinates in fifths.
        let grid = PixelGrid { left: 0, top: 80 * TICKS_PER_NM, zoom: 52, width: 30, height: 10 };
        assert_eq!(grid.step(), 8 * TICKS_PER_NM);
        let bounds = WideBox { min: [x0, y0], max: [x1, y1] };
        (grid.covered(&bounds), grid.touched(&bounds))
    }

    fn pixels(columns: [u32; 2], rows: [u32; 2]) -> Option<PixelBox> {
        Some(PixelBox { columns, rows })
    }

    #[test]
    fn a_pixel_owns_its_left_and_top_edges() {
        assert_eq!(covered(8, 0, 8, 0).0, None, "y = 0 is the bottom edge of the last row");
        assert_eq!(covered(8, 8, 8, 8).0, pixels([1, 1], [9, 9]));
        assert_eq!(covered(8, 80, 8, 80).0, pixels([1, 1], [0, 0]));
        assert_eq!(covered(8, 81, 8, 81).0, None);
    }

    #[test]
    fn a_rectangle_with_area_lights_the_pixels_it_covers_some_of() {
        assert_eq!(covered(0, 0, 8, 8), (pixels([0, 0], [9, 9]), pixels([0, 1], [9, 9])));
        assert_eq!(covered(4, 4, 12, 12), (pixels([0, 1], [8, 9]), pixels([0, 1], [8, 9])));
        assert_eq!(covered(3, 3, 4, 4).0, pixels([0, 0], [9, 9]));
        // The closed box also touches the pixels that start where it ends.
        assert_eq!(covered(8, 8, 16, 16), (pixels([1, 1], [8, 8]), pixels([1, 2], [8, 9])));
        assert_eq!(covered(2, 2, 8, 5), (pixels([0, 0], [9, 9]), pixels([0, 1], [9, 9])));
    }

    #[test]
    fn a_rectangle_without_area_lights_the_pixels_that_hold_a_point_of_it() {
        assert_eq!(covered(8, 8, 8, 24).0, pixels([1, 1], [7, 9]));
        assert_eq!(covered(8, 8, 24, 8).0, pixels([1, 3], [9, 9]));
        assert_eq!(covered(-5, 30, 500, 30).0, pixels([0, 29], [6, 6]), "cut to the canvas");
    }

    #[test]
    fn the_ladder_goes_from_a_thousandth_of_a_nanometre_to_2_to_the_60() {
        assert_eq!((step(0), step(ONE_NM), step(LAST_ZOOM)), (1024, TICKS_PER_NM, TICKS_PER_NM << 60));
        for zoom in 0..LAST_ZOOM {
            let ratio = step(zoom + 1) as f64 / step(zoom) as f64;
            assert!((1.18..1.20).contains(&ratio), "{zoom}: {ratio}");
            assert_eq!(step(zoom) % 2, 0);
        }
    }

    #[test]
    fn fit_takes_the_first_step_that_shows_all_of_it() -> Result<()> {
        // 10,000 nm on 1024 less 16 pixels need 9.92 nm for a pixel.
        let grid = PixelGrid::fit(Some(&rect(0, 0, 10_000, 4_000)), 1024, 768)?;
        assert_eq!(grid.step(), 1448 << 13);
        assert_eq!(grid.nm_per_pixel(), 11.3125);
        assert_eq!(grid.point_at(512, 384), Some(p(5_006, 1_994)), "half a pixel right of and below the middle");
        assert_eq!(grid.left, 5_000 * TICKS_PER_NM - 512 * grid.step());
        // No size at all.
        for bounds in [None, Some(rect(0, 0, 0, 0))] {
            let grid = PixelGrid::fit(bounds.as_ref(), 10, 10)?;
            assert_eq!((grid.nm_per_pixel(), grid.left, grid.top), (1.0, -5 * TICKS_PER_NM, 5 * TICKS_PER_NM));
        }
        // More than the last step can show on one pixel.
        let all = rect(Coord::MIN, Coord::MIN, Coord::MAX, Coord::MAX);
        assert_eq!(PixelGrid::fit(Some(&all), 1, 1)?.zoom, LAST_ZOOM);
        assert!(PixelGrid::fit(Some(&all), 100, 100)?.zoom < LAST_ZOOM);
        assert!(matches!(PixelGrid::fit(Some(&rect(1, 0, 0, 0)), 9, 9), Err(Refusal::Invalid { .. })));
        Ok(())
    }

    #[test]
    fn a_small_cell_at_the_end_of_the_range_is_on_the_canvas() -> Result<()> {
        let far = 9_223_372_036_854_775_000;
        let cell = rect(far, far, far + 100, far + 100);
        let grid = PixelGrid::fit(Some(&cell), 100, 100)?;
        let shown = grid.covered(&cell.into()).ok_or_else(|| Refusal::invalid("test", "off the canvas"))?;
        assert!(shown.columns[0] >= 8 && shown.columns[1] < 92 && shown.columns[1] - shown.columns[0] > 60, "{shown:?}");
        Ok(())
    }

    #[test]
    fn canvas_sizes_have_a_limit() -> Result<()> {
        assert!(matches!(PixelGrid::fit(None, 0, 5), Err(Refusal::Invalid { .. })));
        assert!(matches!(PixelGrid::fit(None, 8193, 1), Err(Refusal::Unsupported { .. })));
        assert!(matches!(PixelGrid::fit(None, 8192, 2049), Err(Refusal::Unsupported { .. })));
        let mut grid = PixelGrid::fit(None, 8192, 2048)?;
        let before = grid;
        assert!(grid.resize(u32::MAX, u32::MAX).is_err());
        assert_eq!(grid, before);
        Ok(())
    }

    #[test]
    fn zooming_keeps_the_middle_of_the_pixel() {
        // From 2 nm to 1 nm for a pixel about column 100.
        let mut grid = PixelGrid { left: 0, top: 0, zoom: ONE_NM + 4, width: 200, height: 200 };
        assert_eq!(grid.point_at(100, 0).map(|point| point.x), Some(201));
        grid.zoom_about(100, 0, 4);
        assert_eq!((grid.left * 2, grid.nm_per_pixel()), (201 * TICKS_PER_NM, 1.0), "the left edge is at 100.5 nm");
        assert_eq!(grid.point_at(100, 0).map(|point| point.x), Some(201));
    }

    fn grids() -> impl Strategy<Value = PixelGrid> {
        let side = prop_oneof![1u32..40, 1u32..4000];
        let position = prop_oneof![-1000i64..1000, any::<i64>()];
        (position.clone(), position, 0u32..=LAST_ZOOM, side.clone(), side, 0i128..TICKS_PER_NM).prop_map(|(x, y, zoom, width, height, ticks)| {
            let mut grid = PixelGrid { left: i128::from(x) * TICKS_PER_NM + ticks, top: i128::from(y) * TICKS_PER_NM - ticks, zoom, width, height };
            grid.keep_in_range();
            grid
        })
    }

    proptest! {
        #[test]
        fn moving_and_zooming_back_restores_the_view(
            grid in grids(), columns in -5000i64..5000, rows in -5000i64..5000, notches in -20i32..20,
        ) {
            let mut moved = grid;
            moved.pan(columns, rows);
            let (x, y) = (grid.left - i128::from(columns) * grid.step(), grid.top + i128::from(rows) * grid.step());
            if (moved.left, moved.top) == (x, y) {
                moved.pan(-columns, -rows);
                prop_assert_eq!(moved, grid);
            }
            let mut zoomed = grid;
            zoomed.zoom_about(columns, rows, notches);
            // Unless something was cut off, the middle of the pixel stays on the tick.
            let middle = |grid: &PixelGrid| (2 * grid.left + (2 * i128::from(columns) + 1) * grid.step(), 2 * grid.top - (2 * i128::from(rows) + 1) * grid.step());
            if middle(&zoomed) == middle(&grid) && i64::from(zoomed.zoom) == i64::from(grid.zoom) - i64::from(notches) {
                zoomed.zoom_about(columns, rows, -notches);
                prop_assert_eq!(zoomed, grid);
            }
        }

        #[test]
        fn no_position_is_too_far(grid in grids(), columns in any::<i64>(), rows in any::<i64>(), notches in any::<i32>(), width in 1u32..8192) {
            let mut grid = grid;
            grid.pan(columns, rows);
            grid.zoom_about(columns, rows, notches);
            grid.zoom_about(rows, columns, notches.wrapping_neg());
            prop_assert!(grid.resize(width, 1).is_ok());
            let _ = grid.point_at(columns, rows);
            let all = Rect { min: p(Coord::MIN, Coord::MIN), max: p(Coord::MAX, Coord::MAX) };
            // The middle of the view never leaves the range, so all of it is always on the canvas.
            prop_assert!(grid.covered(&all.into()).is_some());
            let wide = WideBox { min: [i128::MIN, i128::MIN], max: [i128::MAX, i128::MAX] };
            prop_assert_eq!(grid.touched(&wide), Some(PixelBox { columns: [0, width - 1], rows: [0, 0] }));
        }

        #[test]
        fn a_point_is_in_the_pixel_it_was_read_from(grid in grids(), column in 0i64..4000, row in 0i64..4000) {
            prop_assume!(grid.step() >= 2 * TICKS_PER_NM);
            let Some(point) = grid.point_at(column, row) else { return Ok(()) };
            prop_assert_eq!((grid.column(point.x.into()), grid.row(point.y.into())), (column.into(), row.into()));
            let (width, height) = grid.size();
            if column < width.into() && row < height.into() {
                let at = [point.x.into(), point.y.into()];
                let point = WideBox { min: at, max: at };
                prop_assert!(grid.area().touches(&point));
            }
        }
    }
}
