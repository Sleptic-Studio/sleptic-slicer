// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use sc_print_primitives::AaLevel;
use sc_sl1cer::contour::{ClosedRing, ContourLayer, ContourStack, Polygon};
use sc_sl1cer::geom2d::Point2D;
use sc_sl1cer::profile::{BuildVolume, LayerSchedule, Mirror, PackingMode, PixelResolution, SliceProfile};

use super::*;

fn ring(points: &[(f64, f64)]) -> ClosedRing {
    ClosedRing::new(points.iter().map(|&(x, y)| Point2D::new(x, y)).collect())
}

/// A circle of `n` vertices, `r` mm across from its centre at (`cx`, `cy`).
fn circle(cx: f64, cy: f64, r: f64, n: usize) -> Vec<(f64, f64)> {
    (0..n)
        .map(|i| {
            let a = i as f64 / n as f64 * std::f64::consts::TAU;
            (cx + r * a.cos(), cy + r * a.sin())
        })
        .collect()
}

fn square(x0: f64, y0: f64, side: f64) -> Polygon {
    Polygon::new(ring(&[(x0, y0), (x0 + side, y0), (x0 + side, y0 + side), (x0, y0 + side)]), vec![]).unwrap()
}

/// Distance from `p` to the closed outline through `outline`.
fn distance_to_outline(p: Point2D, outline: &[Point2D]) -> f64 {
    (0..outline.len())
        .map(|i| {
            let (a, b) = (outline[i], outline[(i + 1) % outline.len()]);
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            let length = dx * dx + dy * dy;
            let t = if length > 0.0 { (((p.x - a.x) * dx + (p.y - a.y) * dy) / length).clamp(0.0, 1.0) } else { 0.0 };
            ((p.x - a.x - t * dx).powi(2) + (p.y - a.y - t * dy).powi(2)).sqrt()
        })
        .fold(f64::INFINITY, f64::min)
}

#[test]
fn an_unsimplified_path_is_the_full_path() {
    let outer = ring(&circle(0.0, 0.0, 8.0, 300));
    let mut hole = ring(&circle(0.0, 0.0, 3.0, 120));
    hole.reverse();
    let layer = ContourLayer::new(0.05, vec![Polygon::new(outer, vec![hole]).unwrap()]);
    assert_eq!(
        simplified_path_commands(&layer, 60.0, 40.0, 0.0),
        crate::slice_cap::layer_path_commands(&layer, 60.0, 40.0)
    );
}

#[test]
fn a_dense_outline_keeps_few_vertices_and_stays_within_the_tolerance() {
    let points = circle(1.0, -2.0, 5.0, 4000);
    let vertices: Vec<Point2D> = points.iter().map(|&(x, y)| Point2D::new(x, y)).collect();
    let tolerance = 0.02;
    let (mut keep, mut kept) = (Vec::new(), Vec::new());
    kept_vertices(&vertices, tolerance, &mut keep, &mut kept);
    // A 5 mm circle within 0.02 mm needs ~56 vertices; it had 4000.
    assert!(kept.len() < 120, "kept {} of 4000", kept.len());
    assert!(kept.windows(2).all(|w| w[0] < w[1]), "vertices stay in ring order");
    let outline: Vec<Point2D> = kept.iter().map(|&k| vertices[k]).collect();
    for &p in &vertices {
        assert!(distance_to_outline(p, &outline) <= tolerance + 1e-12, "a vertex moved more than the tolerance");
    }
}

#[test]
fn a_ring_smaller_than_the_tolerance_is_kept_whole() {
    let tiny: Vec<Point2D> = circle(0.0, 0.0, 0.001, 8).into_iter().map(|(x, y)| Point2D::new(x, y)).collect();
    let (mut keep, mut kept) = (Vec::new(), Vec::new());
    kept_vertices(&tiny, 0.1, &mut keep, &mut kept);
    assert_eq!(kept, (0..8).collect::<Vec<_>>());
}

#[test]
fn zoom_buckets_round_up_to_powers_of_two() {
    for (zoom, bucket) in [(0.25, 1), (1.0, 1), (1.15, 2), (2.0, 2), (2.1, 4), (7.9, 8), (12.0, 16), (f32::NAN, 1)] {
        assert_eq!(zoom_bucket(zoom), bucket, "zoom {zoom}");
    }
    assert!(display_tolerance_mm(200.0, 1000, 1) > display_tolerance_mm(200.0, 1000, 8));
    assert_eq!(display_tolerance_mm(200.0, 0, 1), 0.0);
}

#[test]
fn the_worker_makes_only_the_newest_waiting_job() {
    let (started, starts) = mpsc::channel::<u32>();
    let (release, releases) = mpsc::channel::<()>();
    let (done, dones) = mpsc::channel::<u32>();
    let releases = Mutex::new(releases);
    let worker = LatestWorker::new("test layer view", move |job: u32| {
        started.send(job).unwrap();
        releases.lock().unwrap().recv().unwrap();
        done.send(job).unwrap();
    });
    worker.submit(1);
    assert_eq!(starts.recv_timeout(Duration::from_secs(5)).unwrap(), 1, "the first job starts");
    // While it runs, two more arrive: the second replaces the first of them.
    worker.submit(2);
    worker.submit(3);
    release.send(()).unwrap();
    assert_eq!(starts.recv_timeout(Duration::from_secs(5)).unwrap(), 3, "the newest job is next");
    release.send(()).unwrap();
    assert_eq!(dones.recv_timeout(Duration::from_secs(5)).unwrap(), 1);
    assert_eq!(dones.recv_timeout(Duration::from_secs(5)).unwrap(), 3);
    assert!(starts.recv_timeout(Duration::from_millis(200)).is_err(), "job 2 was never made");
}

#[test]
fn the_workers_overlay_is_the_window_threads_overlay() {
    // Layer 1 holds a square that nothing below holds up: an island.
    let schedule = LayerSchedule::uniform(0.05, 0.05, 2).unwrap();
    let profile = SliceProfile::new(
        BuildVolume::new(60.0, 40.0, 100.0).unwrap(),
        PixelResolution::new(1920, 1280).unwrap(),
        schedule,
        Mirror::default(),
        AaLevel::Off,
        PackingMode::None,
    );
    let stack = Arc::new(
        ContourStack::new(vec![
            ContourLayer::new(0.025, vec![square(-20.0, -10.0, 8.0)]),
            ContourLayer::new(0.075, vec![square(-20.0, -10.0, 8.0), square(6.0, 2.0, 5.0)]),
        ])
        .unwrap(),
    );
    let volume = crate::build_volume::BuildVolume::new(60.0, 40.0, 100.0);
    let cap = crate::slice_cap::cap_size(&volume);
    let view = layer_view(&LayerViewJob {
        stack: stack.clone(),
        profile: profile.clone(),
        layer: 1,
        plate_w: 60.0,
        plate_h: 40.0,
        tolerance: 0.0,
        cap,
    });
    // What the window thread made: the display cap drawn, the spans scaled
    // onto it, the overlay painted.
    let raster = crate::slice_cap::build_cap_accurate(
        &stack.layers()[1],
        &volume,
        profile.accuracy(),
        profile.aa_level(),
        1,
    )
    .unwrap();
    let (spans, w, h) = crate::scene_document::island_spans_of(&stack, &profile, 1).unwrap();
    assert!(!spans.is_empty(), "the test layer has an island");
    let islands = crate::slice_cap::scale_spans(&spans, (w, h), (raster.width, raster.height));
    let before = crate::slice_cap::island_overlay_rgba(&raster, &islands);
    let after = view.overlay.expect("an island shows");
    assert_eq!((after.width(), after.height()), (before.width(), before.height()));
    assert!(after.as_bytes() == before.as_bytes(), "the same red texels");
    assert_eq!(view.path, crate::slice_cap::layer_path_commands(&stack.layers()[1], 60.0, 40.0));
    // Layer 0 stands on the plate: no island, no overlay to draw.
    let ground = layer_view(&LayerViewJob { stack, profile, layer: 0, plate_w: 60.0, plate_h: 40.0, tolerance: 0.0, cap });
    assert!(ground.overlay.is_none());
}
