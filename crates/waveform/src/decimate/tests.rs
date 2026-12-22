use proptest::prelude::*;

use super::*;

fn indices(points: &[DisplayPoint]) -> Vec<usize> {
    points.iter().map(|point| point.index).collect()
}

#[test]
fn keeps_the_ends_and_extremes_of_every_bucket() -> Result<()> {
    // Two buckets, below and from 4.5: a spike and a dip in the first, a flat stretch in the second.
    let sweep: Vec<f64> = (0..10).map(f64::from).collect();
    let values = [1.0, 1.0, 9.0, -5.0, 1.0, 2.0, 2.0, 2.0, 2.0, 2.0];
    let kept = decimate(&sweep, &values, 8)?;
    assert_eq!(indices(&kept), [0, 2, 3, 4, 5, 9]);
    assert_eq!(kept[1], DisplayPoint { index: 2, at: 2.0, value: 9.0 });
    // A decreasing sweep keeps its own order.
    let down: Vec<f64> = sweep.iter().map(|at| -at).collect();
    assert_eq!(indices(&decimate(&down, &values, 8)?), [0, 2, 3, 4, 5, 9]);
    Ok(())
}

/// Buckets of equal sample counts would join the spike to the far end with a slope that the signal
/// does not have.
#[test]
fn a_spike_before_a_long_step_keeps_its_foot() -> Result<()> {
    let sweep = [0.0, 1.0, 2.0, 3.0, 4.0, 1000.0, 1001.0, 1002.0, 1003.0];
    let values = [0.0, 0.0, 5.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
    assert_eq!(indices(&decimate(&sweep, &values, 8)?), [0, 2, 4, 5, 8]);
    Ok(())
}

#[test]
fn tiny_point_counts_keep_everything_or_refuse() -> Result<()> {
    assert_eq!(decimate(&[], &[], 0)?, []);
    assert_eq!(indices(&decimate(&[1.0], &[2.0], 1)?), [0]);
    assert_eq!(indices(&decimate(&[1.0, 2.0, 3.0], &[2.0, 0.0, 1.0], 3)?), [0, 1, 2]);
    let (sweep, values) = ([0.0, 1.0, 2.0, 3.0, 4.0], [0.0, 3.0, 1.0, -3.0, 0.0]);
    for points in 0..4 {
        assert!(matches!(decimate(&sweep, &values, points), Err(Refusal::Invalid { .. })), "{points}");
    }
    assert_eq!(indices(&decimate(&sweep, &values, 4)?), [0, 1, 3, 4]);
    assert_eq!(indices(&decimate(&sweep, &values, usize::MAX)?), [0, 1, 2, 3, 4]);
    assert!(matches!(decimate(&[0.0], &[1.0], 0), Err(Refusal::Invalid { .. })));
    Ok(())
}

#[test]
fn refuses_what_has_no_place_on_an_axis() {
    for (sweep, values) in [
        (&[0.0, 1.0][..], &[0.0][..]),
        (&[0.0, 0.0], &[0.0, 1.0]),
        (&[0.0, 2.0, 1.0], &[0.0, 1.0, 2.0]),
        (&[f64::NEG_INFINITY, 1.0], &[0.0, 1.0]),
        (&[0.0, 1.0], &[0.0, f64::NAN]),
        (&[0.0, 1.0], &[f64::INFINITY, 1.0]),
    ] {
        assert!(matches!(decimate(sweep, values, 100), Err(Refusal::Invalid { .. })), "{sweep:?} {values:?}");
    }
}

#[test]
fn the_whole_finite_range_is_safe() -> Result<()> {
    let sweep = [-f64::MAX, -1.0, 0.0, 1.0, f64::MAX];
    let values = [f64::MAX, -f64::MAX, 0.0, f64::MAX, -f64::MAX];
    assert_eq!(indices(&decimate(&sweep, &values, 4)?), [0, 1, 4]);
    Ok(())
}

proptest! {
    #[test]
    fn every_bucket_keeps_its_extremes(
        samples in prop::collection::vec((1_i64..50, -9_i32..9), 1..80),
        points in 4_usize..40,
        down in any::<bool>(),
    ) {
        let mut at = 0;
        let ticks: Vec<i64> = samples.iter().map(|(step, _)| { at += step; at }).collect();
        let sweep: Vec<f64> = ticks.iter().map(|&at| if down { -at as f64 } else { at as f64 }).collect();
        let values: Vec<f64> = samples.iter().map(|&(_, value)| f64::from(value)).collect();
        let kept = decimate(&sweep, &values, points)?;
        prop_assert!(kept.len() <= points);
        prop_assert!(kept.is_sorted_by(|a, b| a.index < b.index));
        for point in &kept {
            prop_assert_eq!((point.at, point.value), (sweep[point.index], values[point.index]));
        }
        prop_assert_eq!(kept.first().map(|point| point.index), Some(0));
        prop_assert_eq!(kept.last().map(|point| point.index), Some(values.len() - 1));
        if values.len() <= points {
            prop_assert_eq!(kept.len(), values.len());
            return Ok(());
        }
        // Assign the buckets again, exactly. A sample on a boundary may round into the bucket below.
        let buckets = (points / 4) as i64;
        let extent = ticks[ticks.len() - 1] - ticks[0];
        for bucket in 0..buckets {
            let inside: Vec<usize> = (0..ticks.len())
                .filter(|&index| {
                    let scaled = (ticks[index] - ticks[0]) * buckets;
                    scaled > bucket * extent && scaled < (bucket + 1) * extent
                })
                .collect();
            for &index in &inside {
                let near = |point: &&DisplayPoint| {
                    let scaled = (ticks[point.index] - ticks[0]) * buckets;
                    scaled >= bucket * extent && scaled <= (bucket + 1) * extent
                };
                prop_assert!(kept.iter().filter(near).any(|point| point.value <= values[index]));
                prop_assert!(kept.iter().filter(near).any(|point| point.value >= values[index]));
            }
        }
    }
}
