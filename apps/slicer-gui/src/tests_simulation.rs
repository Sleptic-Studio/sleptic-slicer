// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
use super::*;
use sc_sla_formats::native::Stage;

/// Layers 0.05 mm apart: 2 s cure, 1 s light off, 5 mm lift at 60 mm/min
/// (5 s), retract at 300 mm/min, 0.5 s settle.
fn layers(count: usize) -> Vec<NativeLayer> {
    (0..count)
        .map(|i| NativeLayer {
            z_mm: 0.05 * (i + 1) as f32,
            height_mm: 0.05,
            exposure_s: 2.0,
            light_off_s: 1.0,
            lift: [Stage { distance_mm: 5.0, speed_mm_min: 60.0 }, Stage::default()],
            retract: [Stage { distance_mm: 5.0, speed_mm_min: 300.0 }, Stage::default()],
            wait_after_retract_s: 0.5,
            light_pwm: 255,
            ..Default::default()
        })
        .collect()
}

#[test]
fn a_layer_cures_rests_lifts_lowers_and_settles() {
    let timeline = Timeline::new(&layers(2));
    let cure = timeline.at(1.0).unwrap();
    assert_eq!((cure.layer, cure.phase), (0, Phase::Exposing));
    assert!((cure.plate_mm - 0.05).abs() < 1e-6);
    assert_eq!(timeline.at(2.5).unwrap().phase, Phase::Resting);
    // Half way up the 5 s lift.
    let lift = timeline.at(3.0 + 2.5).unwrap();
    assert_eq!(lift.phase, Phase::Lifting);
    assert!((lift.plate_mm - 2.55).abs() < 1e-6, "{lift:?}");
    // Down to the next layer: 5 mm less one layer at 300 mm/min.
    let lower = 4.95 / 300.0 * 60.0;
    let down = timeline.at(8.0 + lower).unwrap();
    assert!(matches!(down.phase, Phase::Settling), "{down:?}");
    assert!((down.plate_mm - 0.10).abs() < 1e-6, "{down:?}");
    let next = timeline.at(8.0 + lower + 0.5 + 0.1).unwrap();
    assert_eq!((next.layer, next.phase), (1, Phase::Exposing));
    assert!((next.printed_mm - 0.10).abs() < 1e-6);
}

#[test]
fn the_clock_adds_every_phase_and_the_last_plate_stays_up() {
    let timeline = Timeline::new(&layers(3));
    let cycle = 2.0 + 1.0 + 5.0 + 4.95 / 300.0 * 60.0 + 0.5;
    let last = 2.0 + 1.0 + 5.0;
    assert!((timeline.total_s() - (2.0 * cycle + last)).abs() < 1e-6, "{}", timeline.total_s());
    let end = timeline.at(timeline.total_s() + 100.0).unwrap();
    assert_eq!((end.layer, end.phase), (2, Phase::Lifting));
    assert!((end.plate_mm - 5.15).abs() < 1e-6);
    assert!((timeline.layer_start_s(1) - cycle).abs() < 1e-6);
    assert_eq!(timeline.layers(), 3);
}

#[test]
fn two_stage_lifts_run_slow_then_fast() {
    let mut two = layers(2);
    for layer in &mut two {
        layer.lift = [Stage { distance_mm: 1.0, speed_mm_min: 30.0 }, Stage { distance_mm: 4.0, speed_mm_min: 240.0 }];
    }
    let timeline = Timeline::new(&two);
    // 1 mm at 30 mm/min takes 2 s, then 4 mm at 240 mm/min takes 1 s.
    let slow = timeline.at(3.0 + 1.0).unwrap();
    assert!((slow.plate_mm - 0.55).abs() < 1e-6, "{slow:?}");
    let fast = timeline.at(3.0 + 2.0 + 0.5).unwrap();
    assert!((fast.plate_mm - 3.05).abs() < 1e-6, "{fast:?}");
}

#[test]
fn an_empty_print_has_no_moment() {
    assert_eq!(Timeline::new(&[]).at(0.0), None);
}

#[test]
fn the_side_outline_closes_each_run_of_layers() {
    let spans = [Some([1.0, 3.0]), Some([0.5, 3.5]), None, Some([2.0, 2.5])];
    let tops = [0.1, 0.2, 0.3, 0.4];
    let path = side_outline(&spans, &tops);
    assert_eq!(path.matches('M').count(), 2, "{path}");
    assert_eq!(path.matches('Z').count(), 2, "{path}");
    assert!(path.starts_with("M 1.000 0.000"), "{path}");
    assert!(path.contains("L 3.500 0.200"), "{path}");
}

#[test]
fn clocks_read_like_a_timer() {
    assert_eq!(clock(5.0), "0:05");
    assert_eq!(clock(125.4), "2:05");
    assert_eq!(clock(3723.0), "1:02:03");
}
