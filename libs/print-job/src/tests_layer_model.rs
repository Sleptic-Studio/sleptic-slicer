// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
use super::*;
use sc_sl1cer::contour::{ClosedRing, ContourLayer, Polygon};
use sc_sl1cer::profile::{AaLevel, BuildVolume, LayerSchedule, Mirror, PackingMode, PixelResolution};

/// A 20 x 20 mm screen of 0.1 mm pixels, 0.1 mm layers.
fn profile(layers: u32) -> SliceProfile {
    SliceProfile::new(
        BuildVolume::new(20.0, 20.0, 20.0).unwrap(),
        PixelResolution::new(200, 200).unwrap(),
        LayerSchedule::uniform(0.1, 0.1, layers).unwrap(),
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

/// A square of side `s` centred at (`x`, `y`).
fn square(x: f64, y: f64, s: f64) -> Polygon {
    Polygon::new(rect(x - s / 2.0, y - s / 2.0, s, s), vec![]).unwrap()
}

/// A square ring: side `s` outside, `hole` inside.
fn ring(s: f64, hole: f64) -> Polygon {
    let mut inner = rect(-hole / 2.0, -hole / 2.0, hole, hole);
    inner.reverse();
    Polygon::new(rect(-s / 2.0, -s / 2.0, s, s), vec![inner]).unwrap()
}

/// A stack from each layer's polygons, cut at the slab middles.
fn stack(layers: Vec<Vec<Polygon>>) -> ContourStack {
    ContourStack::new_unchecked(
        layers
            .into_iter()
            .enumerate()
            .map(|(i, p)| ContourLayer::new((i as f64 + 0.5) * 0.1, p))
            .collect(),
    )
}

/// `count` layers, each with what `at` gives for its index.
fn build(count: usize, at: impl Fn(usize) -> Vec<Polygon>) -> ContourStack {
    stack((0..count).map(at).collect())
}

#[test]
fn components_carry_area_outline_centre_and_what_holds_them() {
    // A 4 mm square block from 1 to 2 mm, off centre.
    let s = build(30, |k| if (10..20).contains(&k) { vec![square(2.0, -1.0, 4.0)] } else { vec![] });
    let model = layer_model(&s, &profile(30), &[]);
    assert!(model.layers[5].components.is_empty());
    let first = &model.layers[10].components;
    assert_eq!(first.len(), 1);
    let c = &first[0];
    assert!((c.area_mm2 - 16.0).abs() < 1e-9, "area {}", c.area_mm2);
    assert!((c.perimeter_mm - 16.0).abs() < 1e-9, "outline from the contour: {}", c.perimeter_mm);
    assert!((c.centroid_mm[0] - 2.0).abs() < 1e-6 && (c.centroid_mm[1] + 1.0).abs() < 1e-6, "{:?}", c.centroid_mm);
    assert!(c.below.is_empty(), "its first layer stands on nothing");
    assert_eq!(model.layers[11].components[0].below, vec![0], "the next layer stands on it");
    assert_eq!(c.sealed_mm2, 0.0);
}

/// The outline of a diagonal square comes from the contour: pixel edges
/// would make it 41% long.
#[test]
fn a_diagonal_outline_is_measured_from_the_contour_not_its_pixel_steps() {
    let diamond = Polygon::new(
        ClosedRing::new(vec![
            Point2D::new(0.0, -3.0),
            Point2D::new(3.0, 0.0),
            Point2D::new(0.0, 3.0),
            Point2D::new(-3.0, 0.0),
        ]),
        vec![],
    )
    .unwrap();
    let s = build(12, |k| if k >= 5 { vec![diamond.clone()] } else { vec![] });
    let model = layer_model(&s, &profile(12), &[]);
    let c = &model.layers[6].components[0];
    let exact = 4.0 * 18f64.sqrt();
    assert!((c.perimeter_mm - exact).abs() < 1e-6, "{} vs {exact}", c.perimeter_mm);
}

/// The planner and the final check must agree on what is an island: the
/// layer model's islands are the island scan's, and each points at the
/// component it is.
#[test]
fn islands_are_exactly_the_island_scans() {
    // A block, a separate one starting higher (an island), and a ledge
    // stepping out from the first (another island, past the reach).
    let s = build(40, |k| {
        let mut p = Vec::new();
        if (5..30).contains(&k) {
            p.push(square(-4.0, 0.0, 3.0));
        }
        if (12..30).contains(&k) {
            p.push(square(4.0, 4.0, 2.0));
        }
        if (20..30).contains(&k) {
            p.push(square(-4.0, 3.5, 3.0));
        }
        p
    });
    let profile = profile(40);
    let model = layer_model(&s, &profile, &[]);
    let scan = crate::analyze_islands(&s, &profile);
    assert_eq!(model.islands, scan.islands);
    assert!(!model.islands.is_empty());
    assert_eq!(model.island_components.len(), model.islands.len());
    let map = profile.pixel_map();
    for (island, &c) in model.islands.iter().zip(&model.island_components) {
        let component = model.component(island.layer as u32, c);
        let p = map.pixel_to_mm(island.contact_px);
        assert!(
            p.x >= component.min_mm[0] - 1e-6
                && p.x <= component.max_mm[0] + 1e-6
                && p.y >= component.min_mm[1] - 1e-6
                && p.y <= component.max_mm[1] + 1e-6,
            "island at {p:?} is not in its component {component:?}"
        );
        assert!(component.below.is_empty(), "an island stands on nothing");
    }
}

#[test]
fn a_layer_joining_two_regions_links_to_both() {
    let s = build(20, |k| match k {
        3..=8 => vec![square(-3.0, 0.0, 2.0), square(3.0, 0.0, 2.0)],
        9..=12 => vec![Polygon::new(rect(-4.0, -1.0, 8.0, 2.0), vec![]).unwrap()],
        _ => vec![],
    });
    let model = layer_model(&s, &profile(20), &[]);
    assert_eq!(model.layers[8].components.len(), 2);
    let bridge = &model.layers[9].components;
    assert_eq!(bridge.len(), 1);
    assert_eq!(bridge[0].below, vec![0, 1]);
}

/// A ring on a solid floor traps resin in its hole: sealed, it pulls as the
/// layer peels. The same ring with no floor is open to the vat through the
/// layers below.
#[test]
fn a_floor_under_a_ring_seals_its_hole() {
    let cup = build(25, |k| match k {
        5..=7 => vec![square(0.0, 0.0, 6.0)],
        8..=20 => vec![ring(6.0, 4.0)],
        _ => vec![],
    });
    let model = layer_model(&cup, &profile(25), &[]);
    let sealed = model.layers[12].components[0].sealed_mm2;
    assert!((sealed - 16.0).abs() < 1e-9, "the 4 x 4 mm hole: {sealed}");
    assert_eq!(model.layers[6].components[0].sealed_mm2, 0.0);
    let tube = build(25, |k| if (5..=20).contains(&k) { vec![ring(6.0, 4.0)] } else { vec![] });
    let model = layer_model(&tube, &profile(25), &[]);
    assert_eq!(model.layers[12].components[0].sealed_mm2, 0.0, "open below");
}

#[test]
fn a_point_on_the_underside_finds_the_region_above_it() {
    let s = build(30, |k| match k {
        10..=19 => vec![square(-3.0, 0.0, 4.0), square(4.0, 0.0, 2.0)],
        _ => vec![],
    });
    let queries = [[-3.0, 0.5, 1.0], [4.2, -0.3, 1.02], [8.0, 8.0, 1.0], [-3.0, 0.0, 0.2]];
    let model = layer_model(&s, &profile(30), &queries);
    assert_eq!(model.queries[0], Some((10, 0)));
    assert_eq!(model.queries[1], Some((10, 1)));
    assert_eq!(model.queries[2], None, "nothing there");
    assert_eq!(model.queries[3], None, "far below the part");
}
