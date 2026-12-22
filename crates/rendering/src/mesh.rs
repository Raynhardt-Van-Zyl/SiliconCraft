//! Triangles for the GPU (DESIGN_SPEC.md §13).

use siliconcraft_database::Geometry;
use siliconcraft_geometry::{Rect, decompose_rectangles};

use crate::{Coord, LayerMesh, Point, Refusal, Result};

const WHAT: &str = "rendering::tessellate";

/// The farthest a vertex may be from its mesh's origin along either axis: 2^24 nm, about 16.8 mm.
/// An `f32` holds every whole number up to this one exactly, and not the next.
pub const MAX_MESH_OFFSET: Coord = 1 << 24;

/// The closed rectangles that make up a shape, with disjoint interiors. An authored rectangle is
/// returned as it is, even without width or height, and a label is its anchor point.
pub(crate) fn filled_rectangles(geometry: &Geometry) -> Result<Vec<Rect>> {
    match geometry {
        Geometry::Rect(_) | Geometry::Label { .. } => Ok(vec![geometry.bounding_box()?]),
        Geometry::Polygon(polygon) => decompose_rectangles(polygon),
        Geometry::Path(path) => decompose_rectangles(&path.to_polygon()?),
    }
}

/// The exact offset from the mesh origin to a coordinate on one axis.
fn offset(origin: Coord, coordinate: Coord) -> Result<f32> {
    let offset = i128::from(coordinate) - i128::from(origin);
    if offset.abs() > i128::from(MAX_MESH_OFFSET) {
        let reason =
            format!("coordinate {coordinate} is more than {MAX_MESH_OFFSET} nm from the mesh origin {origin}, too far for an exact f32 vertex");
        return Err(Refusal::unsupported(WHAT, reason));
    }
    Ok(offset as f32)
}

/// Two counter-clockwise triangles over the four vertices of rectangle number `index`.
fn rectangle_indices(index: usize) -> Result<[u32; 6]> {
    let first = u32::try_from(index).ok().and_then(|index| index.checked_mul(4)).ok_or(Refusal::overflow(WHAT))?;
    // The first of four is a multiple of four, so the other three fit as well.
    Ok([0, 1, 2, 0, 2, 3].map(|corner| first + corner))
}

/// Triangles that cover a shape's filled area exactly once.
///
/// Every vertex is exact: `origin` plus the vertex is a whole-nanometre corner of the shape's
/// rectangle decomposition, with no rounding. An `f32` cannot hold chip coordinates that precisely,
/// so choose an origin near the shape, such as the centre of its cell. A shape that reaches more than
/// [`MAX_MESH_OFFSET`] from the origin on either axis is refused. Meshes with the same origin can
/// be drawn together.
///
/// Triangles are counter-clockwise with y up and never degenerate. A rectangle without width or
/// height has no area and gives an empty mesh. Labels, diagonal edges, boundaries that are not
/// simple and paths without an exact outline are refused. More vertices than a `u32` index can
/// count return [`Refusal::Overflow`].
pub fn tessellate(geometry: &Geometry, origin: Point) -> Result<LayerMesh> {
    if matches!(geometry, Geometry::Label { .. }) {
        return Err(Refusal::unsupported(WHAT, "a label has no filled area, only an anchor and text"));
    }
    let mut mesh = LayerMesh { origin, ..LayerMesh::default() };
    let rectangles = filled_rectangles(geometry)?.into_iter().filter(|rect| rect.min.x < rect.max.x && rect.min.y < rect.max.y);
    for (index, Rect { min, max }) in rectangles.enumerate() {
        let (left, right) = (offset(origin.x, min.x)?, offset(origin.x, max.x)?);
        let (bottom, top) = (offset(origin.y, min.y)?, offset(origin.y, max.y)?);
        mesh.indices.extend(rectangle_indices(index)?);
        mesh.vertices.extend([[left, bottom], [right, bottom], [right, top], [left, top]]);
    }
    Ok(mesh)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use siliconcraft_geometry::{Path, PathEnd, Polygon};

    use super::*;

    fn p(x: Coord, y: Coord) -> Point {
        Point { x, y }
    }

    fn rect(x0: Coord, y0: Coord, x1: Coord, y1: Coord) -> Geometry {
        Geometry::Rect(Rect { min: p(x0, y0), max: p(x1, y1) })
    }

    fn polygon(points: &[(Coord, Coord)]) -> Geometry {
        Geometry::Polygon(Polygon { points: points.iter().map(|&(x, y)| p(x, y)).collect() })
    }

    fn path(points: &[(Coord, Coord)], width: Coord, end: PathEnd) -> Geometry {
        Geometry::Path(Path { points: points.iter().map(|&(x, y)| p(x, y)).collect(), width, end })
    }

    /// The mesh's triangles, back in world coordinates.
    fn triangles(mesh: &LayerMesh) -> Vec<[Point; 3]> {
        let world = |index: u32| {
            let [x, y] = mesh.vertices[index as usize];
            assert_eq!((x.fract(), y.fract()), (0.0, 0.0));
            p(mesh.origin.x + x as Coord, mesh.origin.y + y as Coord)
        };
        assert_eq!(mesh.indices.len() % 3, 0);
        mesh.indices.chunks(3).map(|corners| [world(corners[0]), world(corners[1]), world(corners[2])]).collect()
    }

    /// Twice the signed area: positive for counter-clockwise corners.
    fn turn([a, b, c]: [Point; 3]) -> i128 {
        let delta = |to: Coord, from: Coord| i128::from(to) - i128::from(from);
        delta(b.x, a.x) * delta(c.y, a.y) - delta(b.y, a.y) * delta(c.x, a.x)
    }

    #[test]
    fn a_rectangle_is_two_counter_clockwise_triangles() -> Result<()> {
        let mesh = tessellate(&rect(100, 200, 140, 230), p(120, 200))?;
        assert_eq!(mesh.origin, p(120, 200));
        assert_eq!(mesh.vertices, [[-20.0, 0.0], [20.0, 0.0], [20.0, 30.0], [-20.0, 30.0]]);
        assert_eq!(mesh.indices, [0, 1, 2, 0, 2, 3]);
        assert!(triangles(&mesh).into_iter().all(|triangle| turn(triangle) == 40 * 30));
        Ok(())
    }

    #[test]
    fn polygons_and_paths_use_their_exact_decomposition() -> Result<()> {
        let ell = tessellate(&polygon(&[(0, 0), (4, 0), (4, 2), (2, 2), (2, 4), (0, 4)]), p(0, 0))?;
        assert_eq!(ell.vertices, [[0.0, 0.0], [4.0, 0.0], [4.0, 2.0], [0.0, 2.0], [0.0, 2.0], [2.0, 2.0], [2.0, 4.0], [0.0, 4.0]]);
        assert_eq!(ell.indices, [0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7]);
        // A bend, with a half-width end on each side.
        let wire = tessellate(&path(&[(0, 0), (10, 0), (10, 8)], 4, PathEnd::HalfWidth), p(5, 5))?;
        assert_eq!(triangles(&wire).into_iter().map(turn).sum::<i128>(), 2 * 4 * (18 + 4));
        Ok(())
    }

    #[test]
    fn vertices_are_exact_up_to_the_offset_limit_anywhere_in_the_range() -> Result<()> {
        let far = MAX_MESH_OFFSET;
        for origin in [p(0, 0), p(Coord::MIN + far, Coord::MAX - far)] {
            let corners = [p(origin.x - far, origin.y - far), p(origin.x + far, origin.y - far + 1), p(origin.x + far, origin.y + far)];
            let mesh = tessellate(&rect(corners[0].x, corners[1].y, corners[2].x, corners[2].y), origin)?;
            assert_eq!(triangles(&mesh)[0], [p(corners[0].x, corners[1].y), corners[1], corners[2]]);
        }
        // One nanometre more has no exact f32, so it is refused instead of moved.
        assert_eq!((far + 1) as f32 as Coord, far);
        for shape in [rect(0, 0, far + 1, 1), rect(-far - 1, 0, 0, 1), rect(0, 0, 1, far + 1), rect(0, -far - 1, 1, 0)] {
            assert!(matches!(tessellate(&shape, p(0, 0)), Err(Refusal::Unsupported { .. })), "{shape:?}");
        }
        let whole = rect(Coord::MIN, Coord::MIN, Coord::MAX, Coord::MAX);
        for origin in [p(Coord::MIN, Coord::MIN), p(0, 0), p(Coord::MAX, Coord::MAX)] {
            assert!(matches!(tessellate(&whole, origin), Err(Refusal::Unsupported { .. })));
        }
        Ok(())
    }

    #[test]
    fn rectangles_without_area_make_no_triangles() -> Result<()> {
        for shape in [rect(3, 3, 3, 9), rect(3, 3, 9, 3), rect(3, 3, 3, 3)] {
            assert_eq!(tessellate(&shape, p(1, 1))?, LayerMesh { origin: p(1, 1), ..LayerMesh::default() });
        }
        Ok(())
    }

    #[test]
    fn shapes_without_an_exact_manhattan_area_are_refused() {
        let unsupported = [
            Geometry::Label { at: p(0, 0), text: "vdd".into() },
            polygon(&[(0, 0), (4, 0), (0, 4)]),
            path(&[(0, 0), (4, 4)], 2, PathEnd::Flush),
            path(&[(0, 0), (4, 0)], 2, PathEnd::Round),
            path(&[(0, 0), (4, 0)], 3, PathEnd::Flush),
        ];
        for shape in unsupported {
            assert!(matches!(tessellate(&shape, p(0, 0)), Err(Refusal::Unsupported { .. })), "{shape:?}");
        }
        for shape in [rect(5, 0, 0, 5), polygon(&[(0, 0), (6, 0), (6, 6), (2, 6), (2, -2), (8, -2), (8, 4), (0, 4)])] {
            assert!(matches!(tessellate(&shape, p(0, 0)), Err(Refusal::Invalid { .. })), "{shape:?}");
        }
    }

    #[test]
    fn indices_stop_at_the_u32_limit() -> Result<()> {
        let last = (1 << 30) - 1;
        assert_eq!(rectangle_indices(last)?[5], u32::MAX);
        for beyond in [last + 1, usize::MAX] {
            assert_eq!(rectangle_indices(beyond), Err(Refusal::overflow("rendering::tessellate")));
        }
        Ok(())
    }

    proptest! {
        #[test]
        fn triangles_cover_every_square_of_the_shape_once(
            columns in prop::collection::vec((1i64..=5, 1i64..=8), 1..8),
            at_x in prop_oneof![Just(Coord::MIN), -1000i64..1000, Just(Coord::MAX - 40)],
            at_y in prop_oneof![Just(Coord::MIN), -1000i64..1000, Just(Coord::MAX - 40)],
        ) {
            // A skyline of columns, traced counter-clockwise from its lower left corner.
            let width: Coord = columns.iter().map(|&(width, _)| width).sum();
            let mut right = width;
            let mut points = vec![(at_x, at_y), (at_x + right, at_y)];
            for &(column, height) in columns.iter().rev() {
                points.push((at_x + right, at_y + height));
                right -= column;
                points.push((at_x + right, at_y + height));
            }
            let mesh = tessellate(&polygon(&points), p(at_x + 20, at_y + 20))?;
            let triangles = triangles(&mesh);
            prop_assert!(triangles.iter().all(|&triangle| turn(triangle) > 0));

            let heights: Vec<Coord> = columns.iter().flat_map(|&(width, height)| (0..width).map(move |_| height)).collect();
            for (x, &height) in (0..).zip(&heights) {
                for y in 0..8 {
                    // Test each unit square at its centre, in doubled coordinates from the corner.
                    // A centre on the diagonal shared by two triangles counts half for each.
                    let centre = p(2 * x + 1, 2 * y + 1);
                    let halves: i32 = triangles.iter().map(|&triangle| {
                        let [a, b, c] = triangle.map(|corner| p(2 * (corner.x - at_x), 2 * (corner.y - at_y)));
                        match turn([a, b, centre]).min(turn([b, c, centre])).min(turn([c, a, centre])) {
                            ..0 => 0,
                            0 => 1,
                            1.. => 2,
                        }
                    }).sum();
                    prop_assert_eq!(halves, if y < height { 2 } else { 0 });
                }
            }
        }
    }
}
