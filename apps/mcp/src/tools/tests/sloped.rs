//! Layouts with sloped edges: the tools say what the CLI says, with a box for each shape.

use super::labels::{alone, assert_same_comparison, assert_same_nets, inverter, with_other};
use super::*;

const VIA1: LayerId = LayerId(12);
const METAL1: LayerId = LayerId(11);

fn outline(points: &[(i64, i64)]) -> Geometry {
    Geometry::Polygon(Polygon { points: points.iter().map(|&(x, y)| p(x, y)).collect() })
}

/// The inverter of the other tests with octagons for its contacts and its metal. Its view, and the shapes that `more` adds.
fn sloped(more: &[(LayerId, Geometry)]) -> (Scratch, ViewId, Vec<ShapeId>) {
    let (shapes, labels) = inverter();
    let (scratch, mut database, view) = alone(&[], &[], &labels);
    for (layer, [x0, y0, x1, y1]) in shapes {
        let cut = match layer {
            10 => 6,
            11 => 8,
            _ => 0,
        };
        let geometry = if cut == 0 {
            rect(x0, y0, x1, y1)
        } else {
            let (left, right, low, high) = (x0 + cut, x1 - cut, y0 + cut, y1 - cut);
            outline(&[(left, y0), (right, y0), (x1, low), (x1, high), (right, y1), (left, y1), (x0, high), (x0, low)])
        };
        database.insert_shape(view, LayerId(layer), geometry).unwrap();
    }
    let added = more.iter().map(|(layer, geometry)| database.insert_shape(view, *layer, geometry.clone()).unwrap()).collect();
    scratch.save(&database);
    (scratch, view, added)
}

#[test]
fn a_layout_with_sloped_edges_has_the_same_answers_as_in_the_cli() {
    let (scratch, view, _) = sloped(&[]);
    assert_same_nets(&scratch, view);
    assert_same_comparison(&scratch, view);
    let client = scratch.serve(Permission::ReadOnly);
    assert_eq!(client.nets(view)["dangling_cut_count"], json!(0));

    // A bridge from the output to the supply at 45 degrees, and a cut on nothing.
    let bridge = outline(&[(290, 3600), (300, 3600), (400, 3700), (390, 3700)]);
    let cut = outline(&[(5000, 0), (5020, 10), (5000, 20)]);
    let (scratch, view, added) = sloped(&[(METAL1, bridge), (VIA1, cut)]);
    assert_same_nets(&scratch, view);
    assert_same_comparison(&scratch, view);
    let answer = scratch.serve(Permission::ReadOnly).nets(view);
    let problems = answer["problems"].as_array().unwrap();
    let short = problems.iter().find(|problem| problem["problem"] == "short").unwrap();
    let chain = short["chain"].as_array().unwrap();
    let bounds = |min: [i64; 2], max: [i64; 2]| json!({"min_nm": min, "max_nm": max});
    let through = chain.iter().find(|shape| shape["shape_id"] == json!(added[0].0)).unwrap();
    assert_eq!(through["bounds"], bounds([290, 3600], [400, 3700]));
    assert!(chain.iter().all(|shape| shape.get("bounds").is_some() && shape.get("bounds_refused").is_none()), "{chain:?}");
    let loose = problems.iter().find(|problem| problem["problem"] == "dangling_cut").unwrap();
    assert_eq!((&loose["shape"]["shape_id"], &loose["shape"]["bounds"]), (&json!(added[1].0), &bounds([5000, 0], [5020, 20])));
}

#[test]
fn a_sloped_wire_is_refused_with_its_shape_and_what_to_do() {
    let (scratch, view, added) = sloped(&[(METAL1, wire(vec![p(5000, 0), p(5100, 100)], 40, PathEnd::Flush))]);
    let client = scratch.serve(Permission::ReadOnly);
    for (tool, arguments) in [("verification.extract_nets", json!({"view_id": view.0})), ("verification.run_lvs", with_other(view))] {
        let (kind, message) = client.refused(tool, arguments);
        assert_eq!(kind, "unsupported", "{message}");
        assert!(message.contains(&added[0].0.to_string()) && message.contains("draw it as a polygon"), "{message}");
    }
}
