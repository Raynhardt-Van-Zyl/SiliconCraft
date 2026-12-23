use super::*;
use crate::gds::UNITS;

fn record(user: u64, metres: u64) -> Record {
    Record { offset: 44, code: UNITS, payload: [user.to_be_bytes(), metres.to_be_bytes()].concat() }
}

fn scale(user: u64, metres: u64) -> Result<(i64, i64, bool)> {
    read_units(&record(user, metres)).map(|units| (units.scale.multiply, units.scale.divide, units.user_unit_is_micrometre))
}

/// The nearest codes to decimal values, worked out with exact fractions outside this crate.
const MILLI: u64 = 0x3e41_8937_4bc6_a7f0;
const NANO: u64 = 0x3944_b82f_a09b_5a53;

#[test]
fn reads_whole_nanometres_and_whole_fractions_of_one() -> Result<()> {
    let cases = [
        (MILLI, NANO, (1, 1, true)),
        (0x3f14_7ae1_47ae_147b, 0x3a15_798e_e230_8c3a, (5, 1, true)),  // 0.005 and 5e-9
        (0x3d68_db8b_ac71_0cb3, 0x386d_f37f_675e_f6eb, (1, 10, true)), // 0.0001 and 1e-10
        (0x3e20_c49b_a5e3_53f8, 0x3922_5c17_d04d_ad29, (1, 2, true)),  // 0.0005 and 5e-10
        (0x3e15_d867_c3ec_e2a5, 0x3916_e80f_e033_c8c6, (1, 3, true)),  // 1/3000 and 1e-9/3
        (0x4110_0000_0000_0000, 0x3a1e_1094_d643_f784, (7, 1, false)), // 1 user unit, 7e-9
        (MILLI, 0x4110_0000_0000_0000, (1_000_000_000, 1, false)),     // one metre
        (MILLI, 0x3448_0ebe_7b9d_5856, (1, 1_000_000, false)),         // 1e-15
    ];
    for (user, metres, expected) in cases {
        assert_eq!(scale(user, metres)?, expected, "{metres:#x}");
    }
    Ok(())
}

#[test]
fn accepts_rounding_and_refuses_a_different_unit() -> Result<()> {
    // 2^-40 of these values is 2^14 to 2^15 steps of the last of 56 bits.
    for step in [-10_000i64, -5, -2, -1, 1, 2, 5, 10_000] {
        assert_eq!(scale(MILLI.wrapping_add_signed(step), NANO.wrapping_add_signed(step))?, (1, 1, true), "{step}");
    }
    assert_eq!(scale(MILLI + (1 << 20), NANO)?, (1, 1, false));
    // Each refusal shows the unit it found, which was worked out outside this crate.
    let refused = [
        (NANO - 18_000, "9.999999999990695e-10 m"), // just outside the tolerance
        (NANO + 18_000, "1.0000000000009306e-9 m"),
        (0x3944_b830_0000_0000, "1.000000082740371e-9 m"), // 1e-9 rounded to single precision
        (0x39ab_cc77_1184_61cf, "2.5e-9 m"),
        (0x391b_7cdf_d9d7_bdbb, "4e-10 m"),
        (0x3424_075f_3dce_ac2b, "5e-16 m"),
        (0x4120_0000_0000_0000, "2e0 m"),
        (0x0010_0000_0000_0000, "5.397605346934028e-79 m"), // the smallest and the largest number
        (0x7fff_ffff_ffff_ffff, "7.237005577332262e75 m"),
    ];
    for (metres, shown) in refused {
        let result = scale(MILLI, metres);
        let expected = |reason: &str| reason.contains("at byte 44, UNITS other than") && reason.ends_with(&format!("; this one is about {shown}"));
        assert!(matches!(&result, Err(crate::Refusal::Unsupported { reason, .. }) if expected(reason)), "{result:?}");
    }
    for (user, metres) in [(MILLI, 0), (0, NANO), (MILLI | 1 << 63, NANO), (MILLI, NANO | 1 << 63), (MILLI, 0x3904_b82f_a09b_5a53)] {
        let result = scale(user, metres);
        assert!(matches!(&result, Err(crate::Refusal::Invalid { reason, .. }) if reason.contains("positive, normalized Real8")), "{result:?}");
    }
    Ok(())
}

#[test]
fn conversion_never_rounds_or_overflows() {
    let metre = Scale { multiply: 1_000_000_000, divide: 1 };
    assert_eq!(metre.nanometres(i32::MIN), Some(-2_147_483_648_000_000_000));
    let tenth = Scale { multiply: 1, divide: 10 };
    assert_eq!([-20, -15, 0, 9, 10].map(|value| tenth.nanometres(value)), [Some(-2), None, Some(0), None, Some(1)]);
}
