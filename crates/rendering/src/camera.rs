//! The display camera: screen pixels to world nanometres and back (DESIGN_SPEC.md §13).

use crate::{Camera, Coord, Point, Rect, Refusal, Result};

/// 2^63. Every `i64` coordinate lies between this and its negative.
const COORD_LIMIT: f64 = 9_223_372_036_854_775_808.0;

/// 2^-22, the share of the visible area added on each side to cover pixel positions that round on to
/// the screen. An `f32` pixel is within 2^-24 of its own size, which is 2^-23 of half the screen.
/// The rest is room for the much smaller `f64` errors.
const EDGE_MARGIN: f64 = 1.0 / 4_194_304.0;

/// One axis of a validated camera and viewport. The centre is split into whole nanometres and a
/// fraction, so the distance from the centre to a point is not rounded by the size of either
/// coordinate. Both parts are exact.
struct Axis {
    centre: i128,
    fraction: f64,
    nm_per_pixel: f64,
    half_screen: f64,
}

impl Axis {
    fn new(what: &'static str, centre: f64, nm_per_pixel: f64, size: f32) -> Result<Self> {
        if !nm_per_pixel.is_finite() || nm_per_pixel <= 0.0 {
            return Err(Refusal::invalid(what, format!("the scale must be a positive number of nanometres per pixel, not {nm_per_pixel}")));
        }
        // The error of an `f32` pixel is a share of its size only for normal numbers.
        if !size.is_normal() || size < 0.0 {
            return Err(Refusal::invalid(what, format!("the viewport size must be a positive, normal number of pixels, not {size}")));
        }
        if !centre.is_finite() || centre.abs() > COORD_LIMIT {
            return Err(Refusal::invalid(what, format!("the camera centre {centre} is outside the coordinate range")));
        }
        let whole = centre.round();
        Ok(Self { centre: whole as i128, fraction: centre - whole, nm_per_pixel, half_screen: f64::from(size) / 2.0 })
    }

    /// Pixels from the centre to a world coordinate, positive towards larger coordinates.
    fn pixels_to(&self, world: Coord) -> f64 {
        ((i128::from(world) - self.centre) as f64 - self.fraction) / self.nm_per_pixel
    }

    /// The world coordinate a number of pixels from the centre, made whole by `round`.
    fn world_at(&self, what: &'static str, pixels: f64, round: fn(f64) -> f64) -> Result<Coord> {
        let distance = round(pixels * self.nm_per_pixel + self.fraction);
        // From a centre in range, a longer distance always ends outside the range.
        if !distance.is_finite() || distance.abs() > 4.0 * COORD_LIMIT {
            return Err(Refusal::overflow(what));
        }
        Coord::try_from(self.centre + distance as i128).map_err(|_| Refusal::overflow(what))
    }

    /// The whole coordinates at or beyond both edges of the screen.
    fn visible(&self, what: &'static str) -> Result<(Coord, Coord)> {
        let reach = self.half_screen * (1.0 + EDGE_MARGIN);
        Ok((self.world_at(what, -reach, f64::floor)?, self.world_at(what, reach, f64::ceil)?))
    }
}

impl Camera {
    fn axes(&self, what: &'static str, width: f32, height: f32) -> Result<(Axis, Axis)> {
        Ok((Axis::new(what, self.centre_x, self.nm_per_pixel, width)?, Axis::new(what, self.centre_y, self.nm_per_pixel, height)?))
    }

    /// The world point under a screen position, rounded to a whole nanometre. The `f64` error before
    /// rounding is at most 2^-51 of the distance from the camera centre, so it only shows thousands
    /// of kilometres away. The position may be outside the viewport, for example during a drag. A
    /// world point outside the coordinate range returns [`Refusal::Overflow`].
    pub fn screen_to_world(&self, x: f32, y: f32, width: f32, height: f32) -> Result<Point> {
        const WHAT: &str = "rendering::Camera::screen_to_world";
        let (across, up) = self.axes(WHAT, width, height)?;
        if !x.is_finite() || !y.is_finite() {
            return Err(Refusal::invalid(WHAT, format!("the screen position ({x}, {y}) is not finite")));
        }
        Ok(Point {
            x: across.world_at(WHAT, f64::from(x) - across.half_screen, f64::round)?,
            y: up.world_at(WHAT, up.half_screen - f64::from(y), f64::round)?,
        })
    }

    /// The screen position of a world point, which may be outside the viewport. A position too far
    /// away for a finite `f32` is refused.
    ///
    /// The accuracy depends on the distance from the camera centre, not on the size of the world
    /// coordinates. Passing the result to [`Camera::screen_to_world`] gives the point back within
    /// `1/2 + nm_per_pixel * m * 2^-23` nanometres on each axis, where `m` is the larger of the
    /// viewport size and the pixel position. A point on the screen therefore comes back exactly
    /// when the view is less than 2^22 nm (about 4.2 mm) across. Where that error leads past the end
    /// of the coordinate range, the way back returns [`Refusal::Overflow`].
    pub fn world_to_screen(&self, point: Point, width: f32, height: f32) -> Result<(f32, f32)> {
        const WHAT: &str = "rendering::Camera::world_to_screen";
        let (across, up) = self.axes(WHAT, width, height)?;
        let x = (across.half_screen + across.pixels_to(point.x)) as f32;
        let y = (up.half_screen - up.pixels_to(point.y)) as f32;
        if !x.is_finite() || !y.is_finite() {
            return Err(Refusal::unsupported(WHAT, format!("{point:?} is too many pixels from the screen for a 32-bit position")));
        }
        Ok((x, y))
    }

    /// The world area on the screen, rounded outwards. It contains every world point that
    /// [`Camera::world_to_screen`] puts on the screen, edges included, and every point
    /// [`Camera::screen_to_world`] finds under one of its pixels. Each side is at most 1 nm plus
    /// 2^-22 of the view's size beyond the exact edge. An area that leaves the coordinate range
    /// returns [`Refusal::Overflow`].
    pub fn visible_area(&self, width: f32, height: f32) -> Result<Rect> {
        const WHAT: &str = "rendering::Camera::visible_area";
        let (across, up) = self.axes(WHAT, width, height)?;
        let ((left, right), (bottom, top)) = (across.visible(WHAT)?, up.visible(WHAT)?);
        Ok(Rect { min: Point { x: left, y: bottom }, max: Point { x: right, y: top } })
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn p(x: Coord, y: Coord) -> Point {
        Point { x, y }
    }

    fn camera(centre_x: f64, centre_y: f64, nm_per_pixel: f64) -> Camera {
        Camera { centre_x, centre_y, nm_per_pixel }
    }

    #[test]
    fn screen_y_grows_down_and_world_y_grows_up() -> Result<()> {
        let view = camera(1000.0, -500.0, 10.0);
        assert_eq!(view.world_to_screen(p(1000, -500), 800.0, 600.0)?, (400.0, 300.0));
        assert_eq!(view.world_to_screen(p(1100, -300), 800.0, 600.0)?, (410.0, 280.0));
        assert_eq!(view.screen_to_world(0.0, 0.0, 800.0, 600.0)?, p(-3000, 2500), "top left");
        assert_eq!(view.screen_to_world(800.0, 600.0, 800.0, 600.0)?, p(5000, -3500), "bottom right");
        // Positions outside the viewport follow the same scale.
        assert_eq!(view.screen_to_world(-100.0, 700.0, 800.0, 600.0)?, p(-4000, -4500));
        Ok(())
    }

    #[test]
    fn positions_round_to_the_nearest_nanometre() -> Result<()> {
        let view = camera(0.25, -0.25, 0.5);
        assert_eq!(view.screen_to_world(5.0, 5.0, 10.0, 10.0)?, p(0, 0));
        assert_eq!(view.screen_to_world(6.0, 6.0, 10.0, 10.0)?, p(1, -1));
        assert_eq!(view.world_to_screen(p(1, -1), 10.0, 10.0)?, (6.5, 6.5));
        Ok(())
    }

    #[test]
    fn single_nanometres_stay_apart_at_the_ends_of_the_coordinate_range() -> Result<()> {
        // Converting these coordinates to f64 one by one would round them by up to 512 nm.
        let low = camera(Coord::MIN as f64, Coord::MIN as f64, 1.0);
        assert_eq!(low.world_to_screen(p(Coord::MIN + 3, Coord::MIN + 1), 100.0, 100.0)?, (53.0, 49.0));
        assert_eq!(low.screen_to_world(53.0, 49.0, 100.0, 100.0)?, p(Coord::MIN + 3, Coord::MIN + 1));
        // The nearest f64 to i64::MAX is 2^63, one nanometre beyond it.
        let high = camera(Coord::MAX as f64, 0.0, 0.125);
        assert_eq!(high.world_to_screen(p(Coord::MAX, 0), 100.0, 100.0)?, (42.0, 50.0));
        assert_eq!(high.screen_to_world(42.0, 50.0, 100.0, 100.0)?, p(Coord::MAX, 0));
        // The farthest possible distance from the centre.
        let across = camera(COORD_LIMIT, 0.0, 1.0).world_to_screen(p(Coord::MIN, 0), 2.0, 2.0)?;
        assert_eq!(across, (-18_446_744_073_709_551_616.0, 1.0));
        Ok(())
    }

    #[test]
    fn unusable_cameras_viewports_and_positions_are_refused() {
        let good = camera(0.0, 0.0, 1.0);
        let mut cases = Vec::new();
        for bad in [f64::NAN, f64::INFINITY, 0.0, -1.0] {
            cases.push((camera(0.0, 0.0, bad), 10.0, 10.0));
        }
        for bad in [f64::NAN, f64::NEG_INFINITY, 1e19] {
            cases.push((camera(bad, 0.0, 1.0), 10.0, 10.0));
            cases.push((camera(0.0, bad, 1.0), 10.0, 10.0));
        }
        for bad in [f32::NAN, f32::INFINITY, 0.0, -10.0, f32::from_bits(1)] {
            cases.push((good, bad, 10.0));
            cases.push((good, 10.0, bad));
        }
        for (view, width, height) in cases {
            let message = format!("{view:?} {width}x{height}");
            assert!(matches!(view.screen_to_world(1.0, 1.0, width, height), Err(Refusal::Invalid { .. })), "{message}");
            assert!(matches!(view.world_to_screen(p(0, 0), width, height), Err(Refusal::Invalid { .. })), "{message}");
            assert!(matches!(view.visible_area(width, height), Err(Refusal::Invalid { .. })), "{message}");
        }
        for (x, y) in [(f32::NAN, 0.0), (0.0, f32::INFINITY)] {
            assert!(matches!(good.screen_to_world(x, y, 10.0, 10.0), Err(Refusal::Invalid { .. })));
        }
    }

    #[test]
    fn results_outside_the_range_are_refused() -> Result<()> {
        let edge = camera(Coord::MIN as f64, 0.0, 1.0);
        assert_eq!(edge.screen_to_world(5.0, 5.0, 10.0, 10.0)?, p(Coord::MIN, 0));
        assert_eq!(edge.screen_to_world(4.0, 5.0, 10.0, 10.0), Err(Refusal::overflow("rendering::Camera::screen_to_world")));
        assert_eq!(edge.visible_area(10.0, 10.0), Err(Refusal::overflow("rendering::Camera::visible_area")));
        let far = camera(0.0, 0.0, f64::MAX);
        assert!(matches!(far.screen_to_world(0.0, 0.0, 1e9, 1e9), Err(Refusal::Overflow { .. })));
        assert!(matches!(far.visible_area(1e9, 1e9), Err(Refusal::Overflow { .. })));
        // The point under the centre still has a position at that scale, and none far from a tiny one.
        assert_eq!(far.world_to_screen(p(5, 5), 10.0, 10.0)?, (5.0, 5.0));
        let tiny = camera(0.0, 0.0, 1e-300);
        assert!(matches!(tiny.world_to_screen(p(0, 1), 10.0, 10.0), Err(Refusal::Unsupported { .. })));
        assert_eq!(tiny.world_to_screen(p(0, 0), 10.0, 10.0)?, (5.0, 5.0));
        Ok(())
    }

    #[test]
    fn a_round_trip_that_leaves_the_range_is_refused() -> Result<()> {
        let view = camera(0.0, 0.0, 1.0001e12);
        let (x, y) = view.world_to_screen(p(Coord::MAX, 0), 1000.0, 1000.0)?;
        assert_eq!(view.screen_to_world(x, y, 1000.0, 1000.0), Err(Refusal::overflow("rendering::Camera::screen_to_world")));
        Ok(())
    }

    #[test]
    fn the_visible_area_rounds_outwards() -> Result<()> {
        let view = camera(100.0, 0.0, 1.0);
        let area = view.visible_area(10.0, 21.0)?;
        assert_eq!(area, Rect { min: p(94, -11), max: p(106, 11) });
        // A view narrower than a nanometre still covers the points around it.
        assert_eq!(camera(0.5, 0.0, 1e-6).visible_area(10.0, 10.0)?, Rect { min: p(0, -1), max: p(1, 1) });
        Ok(())
    }

    /// A camera anywhere in the coordinate range, a viewport, and scales from deep zoom to a view
    /// many metres across.
    fn views() -> impl Strategy<Value = (Camera, f32, f32)> {
        let centre = || prop_oneof![-1e3..1e3, -1e9..1e9, -9e18..9e18, Just(9e18), Just(-9e18)];
        (centre(), centre(), -12.0..24.0, 1.0f32..8192.0, 1.0f32..8192.0)
            .prop_map(|(x, y, zoom, width, height)| (camera(x, y, f64::exp2(zoom)), width, height))
    }

    proptest! {
        #[test]
        fn a_point_survives_the_round_trip_within_the_stated_error(
            (view, width, height) in views(),
            across in -2.0f32..3.0,
            down in -2.0f32..3.0,
        ) {
            let point = view.screen_to_world(across * width, down * height, width, height)?;
            let (x, y) = view.world_to_screen(point, width, height)?;
            let back = view.screen_to_world(x, y, width, height)?;
            for (before, after, pixel, size) in [(point.x, back.x, x, width), (point.y, back.y, y, height)] {
                let error = before.abs_diff(after) as f64;
                let bound = 0.5 + view.nm_per_pixel * f64::from(pixel.abs().max(size)) * f64::exp2(-23.0);
                prop_assert!(error <= bound, "{} nm is over {}", error, bound);
                if (0.0..=size).contains(&pixel) && view.nm_per_pixel * f64::from(size) < f64::exp2(22.0) {
                    prop_assert_eq!(before, after);
                }
            }
        }

        #[test]
        fn any_point_in_the_range_comes_back_within_the_stated_error_or_is_refused(
            (centre, x, y) in (any::<Coord>(), any::<Coord>(), any::<Coord>()),
            zoom in -30.0..64.0,
            size in 1.0f32..8192.0,
        ) {
            let view = camera(centre as f64, centre as f64, f64::exp2(zoom));
            let (across, down) = view.world_to_screen(p(x, y), size, size)?;
            let bound = |pixel: f32| 0.5 + view.nm_per_pixel * f64::from(pixel.abs().max(size)) * f64::exp2(-23.0);
            match view.screen_to_world(across, down, size, size) {
                Ok(back) => {
                    prop_assert!(x.abs_diff(back.x) as f64 <= bound(across), "{} came back as {}", x, back.x);
                    prop_assert!(y.abs_diff(back.y) as f64 <= bound(down), "{} came back as {}", y, back.y);
                }
                // Only a point this close to an end of the range can land outside it.
                Err(refusal) => {
                    prop_assert_eq!(refusal, Refusal::overflow("rendering::Camera::screen_to_world"));
                    let to_the_end = |coordinate: Coord| COORD_LIMIT - coordinate.unsigned_abs() as f64;
                    prop_assert!(to_the_end(x) <= bound(across) || to_the_end(y) <= bound(down));
                }
            }
        }

        #[test]
        fn pixel_positions_match_exact_fixed_point_arithmetic(
            step in -4_000_000i64..4_000_000,
            distance in -1_000_000i64..1_000_000,
            shift in 0u32..12,
            size in 1u16..8192,
        ) {
            // Multiples of 2^40 up to about 2^62 are exact as f64, and so is the scale 2^-shift.
            let centre = step << 40;
            let view = camera(centre as f64, centre as f64, 1.0 / f64::from(1u32 << shift));
            let position = view.world_to_screen(p(centre + distance, centre + distance), f32::from(size), f32::from(size))?;
            // Doubled pixels are whole numbers below 2^34. Converting one to f32 rounds only once.
            let exact = |doubled: i64| doubled as f32 / 2.0;
            let doubled_offset = (2 * distance) << shift;
            prop_assert_eq!(position, (exact(i64::from(size) + doubled_offset), exact(i64::from(size) - doubled_offset)));
        }

        #[test]
        fn the_visible_area_holds_everything_on_the_screen(
            (view, width, height) in views(),
            across in 0.0f32..=1.0,
            down in 0.0f32..=1.0,
            nudge_x in -3i64..=3,
            nudge_y in -3i64..=3,
        ) {
            let area = view.visible_area(width, height)?;
            let under = view.screen_to_world(across * width, down * height, width, height)?;
            prop_assert!(area.contains(under)?);
            // Points at and just past each corner are on the screen only if the area holds them.
            for corner in [area.min, area.max, p(area.min.x, area.max.y), p(area.max.x, area.min.y)] {
                let near = p(corner.x + nudge_x, corner.y + nudge_y);
                let (x, y) = view.world_to_screen(near, width, height)?;
                if (0.0..=width).contains(&x) && (0.0..=height).contains(&y) {
                    prop_assert!(area.contains(near)?, "{near:?} is on the screen but not in {area:?}");
                }
            }
            // The area is not padded beyond the stated amount.
            for (extent, size) in [(area.min.x.abs_diff(area.max.x), width), (area.min.y.abs_diff(area.max.y), height)] {
                let exact = view.nm_per_pixel * f64::from(size);
                prop_assert!(extent as f64 <= exact * (1.0 + f64::exp2(-21.0)) + 2.0);
            }
        }
    }
}
