use proptest::prelude::*;

use super::deck::*;
use super::rect;
use crate::{GeneratedCell, MosParams, Refusal, nmos, pmos};
use siliconcraft_database::Geometry;
use siliconcraft_geometry::Point;
use siliconcraft_pdk::Technology;

fn name(technology: &Technology, params: &MosParams) -> TestResult<String> {
    let cell = if params.device.starts_with('p') { pmos(technology, params)? } else { nmos(technology, params)? };
    Ok(cell.content_name(params)?)
}

type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

/// The digits were worked out by another program, from the shapes that `cells.rs` has for this transistor. They are for version 1
/// of the generator. Projects hold cells of this name, so another name for the same cell needs another version.
#[test]
fn the_name_of_a_known_transistor_stays() -> TestResult {
    assert_eq!(name(&page_deck(), &nmos_params(300, 100, 1, 1, true))?, "nmos_core_2359b8bb00547b49");
    Ok(())
}

#[test]
fn everything_that_makes_a_cell_what_it_is_changes_its_name() -> TestResult {
    let technology = page_deck();
    let params = nmos_params(300, 100, 2, 2, true);
    let cell = nmos(&technology, &params)?;
    let first = cell.content_name(&params)?;
    assert_eq!(nmos(&technology, &params)?.content_name(&params)?, first);

    let with = |change: &dyn Fn(&mut GeneratedCell)| {
        let mut other = cell.clone();
        change(&mut other);
        other.content_name(&params)
    };
    let mut others = vec![
        with(&|cell| cell.source.version += 1)?,
        with(&|cell| cell.source.generator.push('x'))?,
        with(&|cell| cell.source.pdk.name.push('x'))?,
        with(&|cell| cell.source.pdk.version.push('x'))?,
        with(&|cell| cell.source.pdk.sha256.replace_range(..1, "1"))?,
        // The end of one text is not the start of the next.
        with(&|cell| {
            cell.source.pdk.name = "example1".into();
            cell.source.pdk.version = ".0.0".into();
        })?,
        with(&|cell| cell.shapes[0].0 = METAL2)?,
        with(&|cell| cell.shapes[0].1 = Geometry::Rect(rect(-140, 0, 240, 301)))?,
        with(&|cell| drop(cell.shapes.pop()))?,
        with(&|cell| cell.shapes.swap(0, 1))?,
    ];
    for other in [
        nmos_params(305, 100, 2, 2, true),
        nmos_params(300, 105, 2, 2, true),
        nmos_params(300, 100, 1, 2, true),
        nmos_params(300, 100, 2, 1, true),
        nmos_params(300, 100, 2, 2, false),
        MosParams { device: "nmos_cord".into(), ..params.clone() },
    ] {
        others.push(cell.content_name(&other)?);
    }
    others.push(first.clone());
    let count = others.len();
    others.sort();
    others.dedup();
    assert_eq!(others.len(), count);
    // One package, written in two ways.
    let lower = with(&|cell| cell.source.pdk.sha256 = "ab".repeat(32))?;
    assert_eq!(with(&|cell| cell.source.pdk.sha256 = "AB".repeat(32))?, lower);

    let drawn = with(&|cell| cell.shapes.push((METAL1, Geometry::Label { at: Point { x: 0, y: 0 }, text: "d".into() })));
    assert!(matches!(drawn, Err(Refusal::Unsupported { .. })), "{drawn:?}");
    Ok(())
}

proptest! {
    #[test]
    fn a_name_fits_everywhere_with_a_number_behind_it(device in ".{1,40}") {
        let technology = page_deck();
        let params = nmos_params(300, 100, 1, 1, true);
        let cell = nmos(&technology, &params)?;
        let name = cell.content_name(&MosParams { device: device.clone(), ..params })?;
        // GDSII Release 6 takes 32 letters, digits and `_`.
        prop_assert!(name.len() + "_99".len() <= 32);
        prop_assert!(name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_'));
        let (start, digits) = name.rsplit_once('_').unwrap();
        prop_assert_eq!((start.chars().count(), digits.len()), (device.chars().count().min(12), 16));
    }
}
