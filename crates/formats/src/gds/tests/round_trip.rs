//! Random hierarchies with every kind of element, written and read back.

use proptest::prelude::*;

use super::*;
use crate::random_layouts::{Range, cells, check_copy, create};

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn every_element_kind_survives_export_and_import(
        cells in cells(&Range { most: i32::MAX.into(), characters: 1..=127, any_lattice: false }),
        suffix in "[!-~]{0,60}",
        pairs in prop::collection::btree_set((any::<u16>(), any::<u16>()), 3),
    ) {
        let (source, top) = create(cells, &suffix)?;
        let gds = pairs.into_iter().map(|(layer, datatype)| GdsLayer { layer, datatype });
        let layer_map: BTreeMap<_, _> = gds.enumerate().map(|(index, pair)| (LayerId(index as u32), pair)).collect();
        let incoming = layer_map.iter().map(|(&native, &gds)| (gds, native)).collect();
        let mut options =
            GdsOptions { library_name: "RANDOM".into(), top_cells: vec![top], db_units_per_user_unit: 1000, layer_map, limits: GdsLimits::Current };
        let bytes = encode_gds(&source, &options)?;

        let mut imported = Database::new()?;
        let destination = imported.create_library("imported")?;
        let report = read_gds(bytes.as_slice(), &mut imported, destination, &incoming)?;
        prop_assert!(report.warnings.is_empty() && report.unsupported.is_empty(), "{:?}", report);
        prop_assert_eq!(report.cells.len(), check_copy(&source, top, &imported, destination, Some)?);

        options.top_cells = vec![imported.find_cell(destination, &source.cell(top)?.name)?];
        prop_assert_eq!(encode_gds(&imported, &options)?, bytes, "a second export has the same bytes");
    }
}
