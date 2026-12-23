use super::*;

/// Outputs published with other implementations of the algorithm: seed 1234567 is the Rosetta Code
/// example, and seed 0 is the usual check for seeding the xoshiro generators.
#[test]
fn outputs_match_published_reference_values() {
    let mut random = SplitMix64::new(1_234_567);
    let expected = [6_457_827_717_110_365_317, 3_203_168_211_198_807_973, 9_817_491_932_198_370_423, 4_593_380_528_125_082_431];
    assert_eq!([(); 4].map(|()| random.next()), expected);
    let mut random = SplitMix64::new(0);
    assert_eq!([(); 3].map(|()| random.next()), [0xE220_A839_7B1D_CDAF, 0x6E78_9E6A_A1B9_65F4, 0x06C4_5D18_8009_454F]);
}

#[test]
fn draws_are_in_range_and_evenly_spread() {
    let mut random = SplitMix64::new(42);
    let units: Vec<f64> = (0..100_000).map(|_| random.unit()).collect();
    assert!(units.iter().all(|unit| (0.0..1.0).contains(unit)));
    let mean = units.iter().sum::<f64>() / 1e5;
    let variance = units.iter().map(|unit| (unit - mean) * (unit - mean)).sum::<f64>() / 1e5;
    assert!((mean - 0.5).abs() < 0.005 && (variance - 1.0 / 12.0).abs() < 0.002, "mean {mean}, variance {variance}");

    let mut counts = [0_u32; 7];
    for _ in 0..70_000 {
        counts[random.below(7)] += 1;
    }
    assert!(counts.iter().all(|&count| count.abs_diff(10_000) < 500), "{counts:?}");
    assert_eq!((random.below(1), random.below(0)), (0, 0));
}
