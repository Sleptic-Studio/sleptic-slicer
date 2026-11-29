// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
use super::*;
use sc_mesh_core::Vertex;

fn settings() -> AdaptiveLayers {
    AdaptiveLayers {
        height_mm: 0.05,
        min_height_mm: 0.01,
        first_height_mm: 0.05,
        bottom_layers: 0,
        step_mm: crate::adaptive_layers::DEFAULT_STEP_MM,
        smooth_radius: 0,
        keep_min: false,
    }
}

/// A cone 10 mm tall, flat floor, standing from `bottom`.
fn cone(bottom: f32) -> Vec<[Vertex; 3]> {
    (0..64)
        .map(|k| {
            let a = |k: i32| std::f32::consts::TAU * k as f32 / 64.0;
            let p = |k: i32| Vertex::new([10.0 * a(k).cos(), 10.0 * a(k).sin(), bottom]);
            [p(k), p(k + 1), Vertex::new([0.0, 0.0, bottom + 10.0])]
        })
        .collect()
}

#[test]
fn a_curve_survives_its_comment_line() {
    let mut p = LayerProfile::flat(12.345, 0.05);
    p.heights_mm[3] = 0.021;
    p.heights_mm[4] = 0.021;
    let line = p.to_line();
    assert!(line.starts_with("sleptic:layer-profile 12345 50*3 21*2 50*"), "{line}");
    assert_eq!(LayerProfile::from_line(&line), Some(p));
    assert_eq!(LayerProfile::from_line("sleptic:layer-profile 0 50"), None);
    assert_eq!(LayerProfile::from_line("sleptic:layer-profile 100 50*x"), None);
    assert_eq!(LayerProfile::from_line("something else"), None);
}

#[test]
fn setting_a_curve_turns_the_tool_on_and_reset_takes_both_off() {
    let meta = sc_scene::SceneMetadata { name: Some("Goblin".into()), comment: Some("from the file".into()) };
    let p = LayerProfile::flat(5.0, 0.05);
    let on = with_profile(Some(&meta), Some(&p)).unwrap();
    let comment = on.comment.clone().unwrap();
    assert!(comment.starts_with("from the file\nsleptic:variable-layers\nsleptic:layer-profile 5000"), "{comment}");
    // Setting it again replaces the line, never stacks it.
    let again = with_profile(Some(&on), Some(&p)).unwrap();
    assert_eq!(again, on);
    assert_eq!(with_profile(Some(&on), None), Some(meta));
}

#[test]
fn adaptive_follows_the_faces_from_the_models_own_bottom() {
    // The same cone flat on the plate and lifted 5 mm: the same curve.
    let low = adaptive(&cone(0.0), 0.0, 10.0, &settings());
    let high = adaptive(&cone(5.0), 5.0, 15.0, &settings());
    assert_eq!(low.heights_mm.len(), 200);
    assert_eq!(low, high);
    // A 45 degree slope: 0.02 / (0.184 + 0.354) = 0.037 mm.
    assert!(low.heights_mm.iter().all(|&h| (0.036..0.038).contains(&h)), "{:?}", &low.heights_mm[..5]);
}

#[test]
fn painting_moves_only_the_brush_and_stays_in_range() {
    let mut p = LayerProfile::flat(10.0, 0.05);
    for _ in 0..30 {
        p.paint(5.0, 1.0, Paint::Thinner, 0.01, 0.05);
    }
    assert!((p.height_at(5.0) - 0.01).abs() < 1e-12, "middle {}", p.height_at(5.0));
    assert_eq!(p.height_at(3.5), 0.05, "outside the brush");
    assert!(p.height_at(5.9) > 0.01 && p.height_at(5.9) < 0.05, "falloff {}", p.height_at(5.9));
    let before = p.height_at(5.9);
    p.paint(5.9, 0.5, Paint::Thicker, 0.01, 0.05);
    assert!(p.height_at(5.9) > before);
    for _ in 0..3 {
        p.paint(5.0, 2.0, Paint::Reset, 0.01, 0.05);
    }
    assert!(p.height_at(5.0) > 0.0499, "reset puts the middle back: {}", p.height_at(5.0));
    // Smooth pulls a lone dip towards its neighbours.
    let mut q = LayerProfile::flat(10.0, 0.05);
    q.heights_mm[100] = 0.01;
    q.paint(5.025, 0.5, Paint::Smooth, 0.01, 0.05);
    assert!(q.heights_mm[100] > 0.02, "{}", q.heights_mm[100]);
}

#[test]
fn smoothing_evens_the_curve_and_keep_min_never_thickens() {
    let mut p = LayerProfile::flat(10.0, 0.05);
    for h in &mut p.heights_mm[90..110] {
        *h = 0.01;
    }
    let s = p.smoothed(20, false, 0.01, 0.05);
    assert!(s.heights_mm[100] > 0.01 && s.heights_mm[88] < 0.05);
    let k = p.smoothed(20, true, 0.01, 0.05);
    assert!(k.heights_mm.iter().zip(&p.heights_mm).all(|(a, b)| a <= b));
}

/// A drawn curve shapes the plate's layers; a model that grew taller since
/// (turned, scaled) loses it and is shaped by its faces instead.
#[test]
fn the_plate_slices_on_a_models_drawn_curve() {
    let mut p = LayerProfile::flat(10.0, 0.05);
    for h in &mut p.heights_mm[100..140] {
        *h = 0.02; // 5 to 7 mm above the model's bottom
    }
    // The model stands 3 mm up: thin layers between 8 and 10 mm.
    let tops = crate::adaptive_layers::plate_layer_tops(&[], &[(3.0, &p)], 13.0, &settings()).unwrap();
    let heights: Vec<(f64, f64)> = tops
        .iter()
        .enumerate()
        .map(|(i, &t)| (t as f64 / 1e6, (t - if i == 0 { 0 } else { tops[i - 1] }) as f64 / 1e6))
        .collect();
    let at = |z: f64| heights.iter().find(|(t, _)| *t >= z).unwrap().1;
    assert!((at(9.0) - 0.02).abs() < 1e-9, "{}", at(9.0));
    assert!((at(5.0) - 0.05).abs() < 1e-9, "{}", at(5.0));
    assert!((at(12.0) - 0.05).abs() < 1e-9, "{}", at(12.0));
    assert!(p.fits(10.005) && !p.fits(12.0));
}

/// R355: the slice profile follows a model's saved curve, read from its
/// node comment, wherever the model is lifted to.
#[test]
fn slicing_reads_the_curve_saved_on_a_model() {
    use sc_print_primitives::{AaLevel, BuildVolume, Mirror, PixelResolution};
    use sc_sl1cer::profile::{LayerSchedule, PackingMode, SliceProfile};
    let mesh = std::sync::Arc::new(sc_mesh_fixtures::unit_cube_mesh());
    let mut scene = sc_scene::Scene::new();
    // A 1 mm cube stretched to 10 mm tall, its bottom 2 mm up.
    let place = sc_mesh_core::transform::AffineTransform3D::from_translation([0., 0., 7.])
        .compose(&sc_mesh_core::transform::AffineTransform3D::from_non_uniform_scale([1., 1., 10.]));
    let id = scene
        .add_leaf(None, sc_mesh_core::transform::Transform3D::Affine(place), sc_scene::LeafPayload::Mesh(mesh))
        .unwrap();
    scene.add_root(id).unwrap();
    let (lo, hi) = z_extent(&sc_scene::bake_leaf_to_world(&scene, id).unwrap());
    let mut p = LayerProfile::flat(hi - lo, 0.05);
    for h in &mut p.heights_mm[40..60] {
        *h = 0.02;
    }
    scene.set_node_meta(id, with_profile(None, Some(&p))).unwrap();
    assert_eq!(profile_of(&scene, id), Some(p));
    let profile = SliceProfile::new(
        BuildVolume::new(100.0, 100.0, 100.0).unwrap(),
        PixelResolution::new(100, 100).unwrap(),
        LayerSchedule::uniform(0.05, 0.05, 240).unwrap(),
        Mirror::default(),
        AaLevel::Off,
        PackingMode::None,
    );
    let overrides = sc_print_profiles::scene_overrides::SceneOverrides::default();
    let varied = crate::adaptive_layers::with_variable_layers(profile, &scene, &overrides);
    let schedule = varied.layer_schedule();
    let tops: Vec<f64> = schedule.iter_slab_tops().collect();
    let at = |z: f64| {
        let i = tops.iter().position(|&t| t >= z).unwrap();
        schedule.height_mm(i)
    };
    // The curve's thin band is 2 to 3 mm above the cube's bottom: 4 to 5 mm.
    assert!((at(4.5) - 0.02).abs() < 1e-9, "{}", at(4.5));
    assert!((at(8.0) - 0.05).abs() < 1e-9, "{}", at(8.0));
}
