// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
use super::*;
use sc_sl1cer::{
    contour::{ClosedRing, ContourLayer, Polygon},
    geom2d::Point2D,
    profile::{AaLevel, BuildVolume, LayerSchedule, Mirror, PackingMode, PixelResolution},
};
fn profile() -> SliceProfile {
    SliceProfile::new(
        BuildVolume::new(10.0, 10.0, 10.0).unwrap(),
        PixelResolution::new(100, 100).unwrap(),
        LayerSchedule::uniform(0.1, 0.1, 5).unwrap(),
        Mirror::default(),
        AaLevel::Off,
        PackingMode::None,
    )
}
fn rect(x: f64, y: f64, w: f64, h: f64) -> ClosedRing {
    ClosedRing::new(vec![
        Point2D::new(x, y),
        Point2D::new(x + w, y),
        Point2D::new(x + w, y + h),
        Point2D::new(x, y + h),
    ])
}
fn solid() -> Polygon {
    Polygon::new(rect(-3.0, -3.0, 6.0, 6.0), vec![]).unwrap()
}
fn shell() -> Polygon {
    let mut hole = rect(-2.0, -2.0, 4.0, 4.0);
    hole.reverse();
    Polygon::new(rect(-3.0, -3.0, 6.0, 6.0), vec![hole]).unwrap()
}
fn analyze(polys: Vec<Vec<Polygon>>) -> LayerAnalysis {
    // The topology fixtures use sub-millimetre voids on purpose; the size
    // floor has its own test below.
    analyze_sized(polys, 0.0)
}
fn analyze_sized(polys: Vec<Vec<Polygon>>, minimum_void_mm3: f64) -> LayerAnalysis {
    analyze_layers_with_settings(
        &ContourStack::new_unchecked(
            polys
                .into_iter()
                .enumerate()
                .map(|(i, p)| ContourLayer::new((i as f64 + 0.5) * 0.1, p))
                .collect(),
        ),
        &profile(),
        RiskSettings {
            minimum_void_mm3,
            ..RiskSettings::default()
        },
    )
}
// Regression: every pinhole where a support tip met the hull was reported
// (a supported Benchy listed 44 suction cups, tree supports 200). Voids
// under the default 1 mm^3 floor are dropped; real cups stay.
#[test]
fn pinhole_voids_are_not_reported_but_real_cups_are() {
    let cup = |hole: f64| {
        let mut h = rect(-hole / 2.0, -hole / 2.0, hole, hole);
        h.reverse();
        Polygon::new(rect(-3.0, -3.0, 6.0, 6.0), vec![h]).unwrap()
    };
    let base = Polygon::new(rect(-3.0, -3.0, 6.0, 6.0), vec![]).unwrap();
    let count = |a: &LayerAnalysis| {
        a.risks
            .iter()
            .filter(|r| matches!(r.kind, RiskKind::SuctionCup | RiskKind::TrappedCavity))
            .count()
    };
    let default_floor = RiskSettings::default().minimum_void_mm3;
    // 0.2 mm square pinhole over 3 layers: 0.012 mm^3.
    let pinhole = analyze_sized(
        vec![
            vec![base.clone()],
            vec![cup(0.2)],
            vec![cup(0.2)],
            vec![cup(0.2)],
            vec![base.clone()],
        ],
        default_floor,
    );
    assert_eq!(count(&pinhole), 0);
    // 4 mm square cup over 3 layers: 4.8 mm^3, sealed above -> cup + trapped.
    let real = analyze_sized(
        vec![
            vec![base.clone()],
            vec![cup(4.0)],
            vec![cup(4.0)],
            vec![cup(4.0)],
            vec![base],
        ],
        default_floor,
    );
    assert!(count(&real) >= 1);
}
#[test]
fn clean_cube_has_no_risks() {
    assert!(analyze(vec![vec![solid()]; 5]).risks.is_empty());
}
#[test]
fn naturally_open_top_cup_is_suction_but_not_trapped() {
    let a = analyze(vec![
        vec![solid()],
        vec![shell()],
        vec![shell()],
        vec![shell()],
        vec![shell()],
    ]);
    assert!(
        a.risks
            .iter()
            .any(|r| r.kind == RiskKind::SuctionCup && r.first_layer == 1)
    );
    assert!(!a.risks.iter().any(|r| r.kind == RiskKind::TrappedCavity));
}
#[test]
fn closed_box_traps_resin() {
    let a = analyze(vec![
        vec![solid()],
        vec![shell()],
        vec![shell()],
        vec![solid()],
    ]);
    assert!(
        a.risks
            .iter()
            .any(|r| r.kind == RiskKind::TrappedCavity && r.first_layer == 1 && r.last_layer == 2)
    );
}
#[test]
fn bottom_open_tube_is_vented() {
    let a = analyze(vec![vec![shell()]; 5]);
    assert!(
        !a.risks
            .iter()
            .any(|r| matches!(r.kind, RiskKind::TrappedCavity | RiskKind::SuctionCup))
    );
}
#[test]
fn point_two_mm_fin_disappears_below_default_minimum() {
    let fin = Polygon::new(rect(-2.0, -0.1, 4.0, 0.2), vec![]).unwrap();
    let a = analyze(vec![vec![fin]; 5]);
    assert!(a.risks.iter().any(|r| r.kind == RiskKind::ThinWall));
}
#[test]
fn minimum_is_configurable() {
    let stack = ContourStack::new_unchecked(vec![ContourLayer::new(
        0.05,
        vec![Polygon::new(rect(-2.0, -0.1, 4.0, 0.2), vec![]).unwrap()],
    )]);
    let a = analyze_layers_with_settings(
        &stack,
        &profile(),
        RiskSettings {
            minimum_feature_mm: 0.1,
            ..RiskSettings::default()
        },
    );
    assert!(a.risks.is_empty());
}
#[test]
fn peel_spikes_keep_worst_layer() {
    let mut s = RiskScanner::new(
        &profile(),
        RiskSettings {
            peel_area_mm2: 20.0,
            ..RiskSettings::default()
        },
    );
    use sc_sl1cer::raster::rle::RleRun;
    let r = LayerRaster::new(
        0.05,
        1,
        1,
        vec![RleRun {
            value: 255,
            length: 1,
        }],
    );
    s.push(&r, 21.0);
    s.push(&r, 30.0);
    let risks = s.finish();
    let p = risks
        .iter()
        .find(|r| r.kind == RiskKind::LargePeelArea)
        .unwrap();
    assert_eq!((p.first_layer, p.last_layer, p.worst_layer), (0, 1, 1));
}
#[test]
fn floating_region_is_error() {
    let a = analyze(vec![vec![], vec![solid()]]);
    assert!(
        a.risks
            .iter()
            .any(|r| r.kind == RiskKind::UnsupportedIsland && r.severity == Severity::Error)
    );
}

#[test]
fn off_plate_bounds_are_reported_before_raster_clipping() {
    let stack = ContourStack::new_unchecked(vec![]);
    let m = PlacedModel {
        min_mm: [4.0, 0.0, 0.0],
        max_mm: [6.0, 1.0, 1.0],
        stack: &stack,
    };
    let r = placement_risks(&[m], &profile());
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].kind, RiskKind::OutOfBounds);
    assert_eq!(r[0].severity, Severity::Error);
}
#[test]
fn overlap_is_material_intersection_not_shared_bounds() {
    let a = solid();
    let b = shell();
    assert!(polygons_overlap(&a, &b));
    let inside_hole = Polygon::new(rect(-1.0, -1.0, 2.0, 2.0), vec![]).unwrap();
    assert!(!polygons_overlap(&inside_hole, &b));
    assert!(polygons_overlap(&a, &a));
    let touch = Polygon::new(rect(3.0, -3.0, 2.0, 2.0), vec![]).unwrap();
    assert!(!polygons_overlap(&a, &touch));
}
#[test]
fn two_independent_cups_remain_two_after_both_open_to_exterior() {
    let other = |p: &Polygon| {
        let translate = |r: &ClosedRing| {
            ClosedRing::new(
                r.vertices()
                    .iter()
                    .map(|p| Point2D::new(p.x + 3.5, p.y))
                    .collect(),
            )
        };
        Polygon::new(
            translate(p.outer()),
            p.holes().iter().map(translate).collect(),
        )
        .unwrap()
    };
    let small = Polygon::new(rect(-4.0, -1.0, 2.0, 2.0), vec![]).unwrap();
    let mut h = rect(-3.5, -0.5, 1.0, 1.0);
    h.reverse();
    let cup = Polygon::new(rect(-4.0, -1.0, 2.0, 2.0), vec![h]).unwrap();
    let a = analyze(vec![
        vec![small.clone(), other(&small)],
        vec![cup.clone(), other(&cup)],
        vec![],
    ]);
    assert_eq!(
        a.risks
            .iter()
            .filter(|r| r.kind == RiskKind::SuctionCup)
            .count(),
        2
    );
}
#[test]
fn top_or_side_openings_prevent_trapped_resin() {
    let left = Polygon::new(rect(-3.0, -3.0, 1.0, 6.0), vec![]).unwrap();
    let right = Polygon::new(rect(2.0, -3.0, 1.0, 6.0), vec![]).unwrap();
    let a = analyze(vec![
        vec![solid()],
        vec![shell()],
        vec![left, right],
        vec![solid()],
    ]);
    assert!(!a.risks.iter().any(|r| r.kind == RiskKind::TrappedCavity));
}

#[test]
fn grayscale_edges_are_one_solid_span_for_thin_features() {
    use sc_sl1cer::raster::rle::RleRun;
    let raster = LayerRaster::new(
        0.05,
        5,
        1,
        vec![
            RleRun {
                value: 128,
                length: 1,
            },
            RleRun {
                value: 255,
                length: 3,
            },
            RleRun {
                value: 128,
                length: 1,
            },
        ],
    );
    let spans = Spans::from_raster(&raster);
    assert_eq!(spans.spans, vec![(0, 0, 5)]);
    assert!(thin_spans(&spans, 1, 0).is_empty());
}

#[test]
fn island_positions_are_world_coordinates_under_all_mirrors() {
    let stack = ContourStack::new_unchecked(vec![
        ContourLayer::new(0.05, vec![]),
        ContourLayer::new(
            0.15,
            vec![Polygon::new(rect(1.0, 2.0, 1.0, 1.0), vec![]).unwrap()],
        ),
    ]);
    for x in [false, true] {
        for y in [false, true] {
            let mut p = profile();
            p = SliceProfile::new(
                *p.build_volume(),
                *p.pixel_resolution(),
                p.layer_schedule().clone(),
                Mirror { x, y },
                AaLevel::Off,
                PackingMode::None,
            );
            let a = crate::analyze_layers(&stack, &p);
            let r = a
                .risks
                .iter()
                .find(|r| r.kind == RiskKind::UnsupportedIsland)
                .unwrap();
            assert!((r.position_mm.0 - 1.5).abs() < 0.1);
            assert!((r.position_mm.1 - 2.5).abs() < 0.1);
        }
    }
}

#[test]
fn a_vented_large_cup_does_not_promote_a_later_pinhole() {
    let mut hole = rect(-2.8, 0.0, 0.2, 0.2);
    hole.reverse();
    let pinhole = Polygon::new(rect(-3., -3., 6., 6.), vec![hole]).unwrap();
    let left_wall = Polygon::new(rect(-3., -3., 1., 6.), vec![]).unwrap();
    let analysis = analyze_sized(
        vec![
            vec![solid()],
            vec![shell()],
            vec![left_wall],
            vec![pinhole],
            vec![],
        ],
        1.0,
    );
    let cups: Vec<_> = analysis
        .risks
        .iter()
        .filter(|r| r.kind == RiskKind::SuctionCup)
        .collect();
    assert_eq!(cups.len(), 1, "{cups:?}");
    assert_eq!(cups[0].first_layer, 1);
    assert!((cups[0].measured - 1.6).abs() < 1e-9);
}

#[test]
fn thin_reconstruction_matches_independent_pixel_opening() {
    use sc_sl1cer::raster::rle::{LayerRaster, RleRunAccumulator};
    for seed in 0..20 {
        let (w, h) = (24usize, 18usize);
        let pixels: Vec<bool> = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                (x > 2 && x < 20 && y > 2 && y < 15 && (x + seed) % 7 != 0)
                    || (y == 8 && x > 1 && x < 23)
            })
            .collect();
        let mut runs = RleRunAccumulator::new();
        for &lit in &pixels {
            runs.push(if lit { 255 } else { 0 }, 1);
        }
        let raster = LayerRaster::new(0.1, w as u32, h as u32, runs.into_runs());
        let spans = Spans::from_raster(&raster);
        for (rx, ry) in [(1, 1), (2, 1), (0, 2), (2, 0)] {
            let mut eroded = vec![false; w * h];
            for y in ry..h - ry {
                for x in rx..w - rx {
                    eroded[y * w + x] =
                        (y - ry..=y + ry).all(|j| (x - rx..=x + rx).all(|i| pixels[j * w + i]));
                }
            }
            let expected: Vec<_> = (0..w * h)
                .map(|i| {
                    let (x, y) = (i % w, i / w);
                    pixels[i]
                        && !(y.saturating_sub(ry)..=(y + ry).min(h - 1)).any(|j| {
                            (x.saturating_sub(rx)..=(x + rx).min(w - 1)).any(|k| eroded[j * w + k])
                        })
                })
                .collect();
            let mut actual = vec![false; w * h];
            for (y, a, b) in thin_spans(&spans, rx as u32, ry as u32) {
                for x in a..b {
                    actual[y as usize * w + x as usize] = true;
                }
            }
            assert_eq!(actual, expected, "seed={seed} radius={rx},{ry}");
        }
    }
}

/// R78: a rigid resin holds a one-pixel step per layer (45 degrees); a
/// flexible resin needing supports under 70 degree overhangs holds none.
#[test]
fn a_flexible_resin_reaches_less_far_sideways() {
    assert_eq!(crate::self_supporting_reach_px(&profile()), 1);
    let flexible = profile().with_support_overhang_angle(70.0);
    assert_eq!(crate::self_supporting_reach_px(&flexible), 0);
}

/// R290, from review: on variable layers a thin layer reaches no farther
/// sideways than its own height allows; the nominal height gave it the
/// thick layers' reach (0.1 mm pixels: 1 pixel at 0.1 mm, 0 at 0.05 mm).
#[test]
fn thin_variable_layers_reach_less_far_sideways() {
    use sc_print_primitives::PositiveFiniteMm;
    let tops: Vec<i64> = [100_000, 200_000, 250_000, 300_000, 400_000].to_vec();
    let variable = sc_sl1cer::profile::VariableSchedule::new(tops, PositiveFiniteMm::new(0.1).unwrap()).unwrap();
    let thin = profile().with_schedule(LayerSchedule::Variable(variable));
    assert_eq!(crate::self_supporting_reach_px(&profile()), 1);
    assert_eq!(crate::self_supporting_reach_px(&thin), 0);
}

/// The overlap test as it was before bounds pruning, kept as the reference
/// the faster one must agree with.
fn reference_overlap(a: &Polygon, b: &Polygon) -> bool {
    fn cross(a: Point2D, b: Point2D, c: Point2D) -> f64 {
        (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
    }
    fn edges(r: &ClosedRing) -> impl Iterator<Item = (Point2D, Point2D)> + '_ {
        let v = r.vertices();
        v.iter().copied().zip(v.iter().copied().cycle().skip(1)).take(v.len())
    }
    fn inside(r: &ClosedRing, p: Point2D) -> Option<bool> {
        let mut yes = false;
        for (a, b) in edges(r) {
            if cross(a, b, p).abs() < 1e-9
                && p.x >= a.x.min(b.x) - 1e-9
                && p.x <= a.x.max(b.x) + 1e-9
                && p.y >= a.y.min(b.y) - 1e-9
                && p.y <= a.y.max(b.y) + 1e-9
            {
                return None;
            }
            if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
                yes = !yes;
            }
        }
        Some(yes)
    }
    fn material(poly: &Polygon, p: Point2D) -> bool {
        inside(poly.outer(), p) == Some(true) && poly.holes().iter().all(|h| inside(h, p) == Some(false))
    }
    for (x, y) in [(a, b), (b, a)] {
        for (u, v) in edges(x.outer()) {
            if material(y, u) || material(y, Point2D::new((u.x + v.x) / 2.0, (u.y + v.y) / 2.0)) {
                return true;
            }
        }
    }
    for ra in std::iter::once(a.outer()).chain(a.holes()) {
        for rb in std::iter::once(b.outer()).chain(b.holes()) {
            for (u, v) in edges(ra) {
                for (x, y) in edges(rb) {
                    if cross(u, v, x) * cross(u, v, y) < -1e-12 && cross(x, y, u) * cross(x, y, v) < -1e-12 {
                        return true;
                    }
                }
            }
        }
    }
    for (u, v) in edges(a.outer()) {
        let d = ((v.x - u.x).powi(2) + (v.y - u.y).powi(2)).sqrt();
        if d > 0.0 {
            let q = Point2D::new(
                (u.x + v.x) / 2.0 - (v.y - u.y) / d * 1e-6,
                (u.y + v.y) / 2.0 + (v.x - u.x) / d * 1e-6,
            );
            if material(a, q) && material(b, q) {
                return true;
            }
        }
    }
    false
}

/// A scaffold tray's layer: a `size` mm plate at (`x`, `y`) with `n` x `n`
/// square gaps.
fn lattice_at(x: f64, y: f64, size: f64, n: usize) -> Polygon {
    let pitch = size / n as f64;
    let mut holes = Vec::new();
    for i in 0..n {
        for j in 0..n {
            let mut h = rect(x + pitch * (i as f64 + 0.25), y + pitch * (j as f64 + 0.25), pitch / 2.0, pitch / 2.0);
            h.reverse();
            holes.push(h);
        }
    }
    Polygon::new(rect(x, y, size, size), holes).unwrap()
}

// The bounds-pruned overlap test answers as the old one on shapes that
// overlap, touch, nest in holes, share edges and lie apart.
#[test]
fn pruned_overlap_agrees_with_the_reference() {
    let tray = lattice_at(-3.0, -3.0, 6.0, 6);
    let mut shapes = vec![solid(), shell(), tray.clone()];
    // Squares on a 0.25 mm grid of positions and three sizes: inside gaps,
    // across bars, on shared edges and corners, and clear of everything.
    for i in 0..30 {
        for j in 0..30 {
            for size in [0.2, 0.5, 1.0] {
                shapes.push(Polygon::new(rect(-3.75 + 0.25 * f64::from(i), -3.75 + 0.25 * f64::from(j), size, size), vec![]).unwrap());
            }
        }
    }
    let (mut yes, mut no) = (0, 0);
    for a in &shapes[..3] {
        for b in &shapes {
            let expected = reference_overlap(a, b);
            assert_eq!(polygons_overlap(a, b), expected, "{:?} vs {:?}", a.outer(), b.outer());
            assert_eq!(polygons_overlap(b, a), reference_overlap(b, a));
            if expected { yes += 1 } else { no += 1 }
        }
    }
    // Both answers are exercised.
    assert!(yes > 500 && no > 500, "{yes} overlapping, {no} apart");
}

// Regression (stacked Benchy plate, 2026-11-28): the placement check ran for
// over ten minutes and the app's slice never finished. Each scaffold tray
// layer is one polygon with thousands of holes, and every polygon near it
// was tested against each of its edges. Same tray and posts here: quick.
#[test]
fn placement_check_on_a_lattice_tray_is_quick() {
    let n = 60;
    let tray = lattice_at(-30.0, -30.0, 60.0, n);
    // Posts standing in a row of the tray's gaps, as another model.
    let pitch = 60.0 / n as f64;
    let posts: Vec<Polygon> = (0..n)
        .map(|i| Polygon::new(rect(-30.0 + pitch * (i as f64 + 0.4), -30.0 + pitch * 0.4, pitch / 5.0, pitch / 5.0), vec![]).unwrap())
        .collect();
    let layers = 40;
    let tray_stack = ContourStack::new_unchecked((0..layers).map(|i| ContourLayer::new((i as f64 + 0.5) * 0.1, vec![tray.clone()])).collect());
    let post_stack = ContourStack::new_unchecked((0..layers).map(|i| ContourLayer::new((i as f64 + 0.5) * 0.1, posts.clone())).collect());
    let models = [
        PlacedModel { min_mm: [-30.0, -30.0, 0.0], max_mm: [30.0, 30.0, 4.0], stack: &tray_stack },
        PlacedModel { min_mm: [-30.0, -30.0, 0.0], max_mm: [30.0, -29.0, 4.0], stack: &post_stack },
    ];
    let wide = SliceProfile::new(
        BuildVolume::new(64.0, 64.0, 10.0).unwrap(),
        PixelResolution::new(640, 640).unwrap(),
        LayerSchedule::uniform(0.1, 0.1, layers).unwrap(),
        Mirror::default(),
        AaLevel::Off,
        PackingMode::None,
    );
    let started = std::time::Instant::now();
    let risks = placement_risks(&models, &wide);
    let took = started.elapsed();
    // The posts stand in the gaps without touching the bars.
    assert!(risks.iter().all(|r| r.kind != RiskKind::Overlap), "{risks:?}");
    // Before the fix: about a minute in a debug build.
    assert!(took.as_secs_f64() < 5.0, "placement check took {took:?}");
}

// A 306-part plate starts hundreds of pockets on one layer among tens of
// thousands of empty spans; each new pocket looked through all of them for
// its contact point. Now each looks at its own spans only.
#[test]
fn new_pockets_place_their_contacts_from_their_own_spans() {
    let mut holes = Vec::new();
    for i in 0..10 {
        for j in 0..10 {
            let mut hole = rect(-4.4 + 0.8 * i as f64, -4.4 + 0.8 * j as f64, 0.3, 0.3);
            hole.reverse();
            holes.push(hole);
        }
    }
    let base = Polygon::new(rect(-4.8, -4.8, 9.6, 9.6), vec![]).unwrap();
    let cups = Polygon::new(rect(-4.8, -4.8, 9.6, 9.6), holes).unwrap();
    CONTACT_SPANS.with(|n| n.set(0));
    let a = analyze(vec![vec![base], vec![cups], vec![]]);
    let visited = CONTACT_SPANS.with(|n| n.get());
    let cups: Vec<_> = a.risks.iter().filter(|r| r.kind == RiskKind::SuctionCup).collect();
    assert_eq!(cups.len(), 100);
    // 100 pockets of at most 4 rows each.
    assert!((100..=400).contains(&visited), "looked at {visited} spans for 100 pockets");
}

// The analysis scans a batch of layers while the next batch is rasterized
// and labelled: made one after the other, all but one core sat idle through
// every scan (a 306-part plate's 4,910 layers took 28 s). The answer is the
// one a layer-by-layer reading gives, across batch edges.
#[test]
fn layers_are_made_ready_while_the_batch_before_is_scanned() {
    let layers = 2 * crate::islands::RASTER_BATCH + 10;
    let profile = SliceProfile::new(
        BuildVolume::new(10.0, 10.0, 30.0).unwrap(),
        PixelResolution::new(100, 100).unwrap(),
        LayerSchedule::uniform(0.1, 0.1, layers as u32).unwrap(),
        Mirror::default(),
        AaLevel::Off,
        PackingMode::None,
    );
    // A 2 mm column on the plate, and from one layer past the second batch's
    // start a floating 1 mm square beside it, apart from everything below.
    let starts = crate::islands::RASTER_BATCH + 3;
    let column = Polygon::new(rect(-4.0, -4.0, 2.0, 2.0), vec![]).unwrap();
    let floating = Polygon::new(rect(2.0, 2.0, 1.0, 1.0), vec![]).unwrap();
    let stack = ContourStack::new_unchecked(
        (0..layers)
            .map(|i| {
                let mut polygons = vec![column.clone()];
                if i >= starts {
                    polygons.push(floating.clone());
                }
                ContourLayer::new((i as f64 + 0.5) * 0.1, polygons)
            })
            .collect(),
    );
    crate::islands::OVERLAPPED_BATCHES.with(|n| n.set(0));
    let analysis = analyze_layers_with_settings(&stack, &profile, RiskSettings::default());
    assert_eq!(crate::islands::OVERLAPPED_BATCHES.with(|n| n.get()), 2, "the batches were made ready one after the other");
    assert_eq!(analysis.islands.len(), 1);
    assert_eq!(analysis.islands[0].layer, starts);
    let expected_mm3 = (4.0 * layers as f64 + 1.0 * (layers - starts) as f64) * 0.1;
    assert!((analysis.volume_ml * 1000.0 - expected_mm3).abs() < 1e-6, "volume {}", analysis.volume_ml);
    assert!(crate::has_islands(&stack, &profile));
}

// The thin-wall check made a new list for every neighbouring row of every
// row (150 million allocations on a 306-part plate, the threads queueing
// for the heap); it now works in two rows it reuses.
#[test]
fn the_thin_wall_check_reuses_its_working_rows() {
    use sc_sl1cer::raster::rle::{LayerRaster, RleRunAccumulator};
    let (w, h) = (64usize, 48usize);
    let mut runs = RleRunAccumulator::new();
    for i in 0..w * h {
        let (x, y) = (i % w, i / w);
        runs.push(if (4..60).contains(&x) && (4..44).contains(&y) && x % 9 != 0 { 255 } else { 0 }, 1);
    }
    let raster = LayerRaster::new(0.1, w as u32, h as u32, runs.into_runs());
    let spans = Spans::from_raster(&raster);
    THIN_BUFFERS.with(|n| n.set(0));
    let thin = thin_spans(&spans, 5, 3);
    // Two working rows at most, and none at all once the thread has them.
    assert!(THIN_BUFFERS.with(|n| n.get()) <= 2);
    THIN_BUFFERS.with(|n| n.set(0));
    assert_eq!(thin_spans(&spans, 5, 3), thin);
    assert_eq!(THIN_BUFFERS.with(|n| n.get()), 0, "a second layer made its working rows again");
    assert!(!thin.is_empty(), "the one-pixel gaps leave thin walls");
}
