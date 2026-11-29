// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
use super::*;

/// A UV sphere of `radius` resting on the plate, as world triangles.
fn sphere(radius: f32) -> Vec<[Vertex; 3]> {
    let (rings, sides) = (90, 90);
    let point = |i: usize, j: usize| {
        let theta = std::f32::consts::PI * i as f32 / rings as f32;
        let phi = std::f32::consts::TAU * j as f32 / sides as f32;
        Vertex::new([
            radius * theta.sin() * phi.cos(),
            radius * theta.sin() * phi.sin(),
            radius - radius * theta.cos(),
        ])
    };
    let mut out = Vec::new();
    for i in 0..rings {
        for j in 0..sides {
            let (a, b, c, d) = (point(i, j), point(i + 1, j), point(i + 1, j + 1), point(i, j + 1));
            out.push([a, b, c]);
            out.push([a, c, d]);
        }
    }
    out
}

fn settings() -> AdaptiveLayers {
    AdaptiveLayers {
        height_mm: 0.05,
        min_height_mm: 0.01,
        first_height_mm: 0.05,
        bottom_layers: 0,
        step_mm: 0.005,
        smooth_radius: 0,
        keep_min: false,
    }
}

fn heights(tops: &[i64]) -> Vec<f64> {
    tops.iter()
        .enumerate()
        .map(|(i, &t)| (t - if i == 0 { 0 } else { tops[i - 1] }) as f64 / 1e6)
        .collect()
}

/// The owner's example: a sphere's top and bottom, nearly flat, get fine
/// layers; its middle, nearly vertical, the print's own height. Far fewer
/// layers than printing it all fine.
#[test]
fn a_sphere_is_fine_at_its_poles_and_coarse_at_its_middle() {
    let tops = layer_tops(&sphere(10.0), 20.0, &AdaptiveLayers { step_mm: DEFAULT_STEP_MM, ..settings() }).unwrap();
    let h = heights(&tops);
    let at = |z: f64| {
        let i = tops.iter().position(|&t| t as f64 / 1e6 >= z).unwrap();
        h[i]
    };
    // Near flat: 0.02 / (0.184 + 0.5) = 0.029 mm.
    assert!(at(19.9) <= 0.03, "top {}", at(19.9));
    assert!(at(0.2) <= 0.035, "bottom {}", at(0.2));
    assert!((at(10.0) - 0.05).abs() < 1e-9, "middle {}", at(10.0));
    assert!(*tops.last().unwrap() as f64 / 1e6 >= 20.0 - 1e-6);
    // Uniform 0.05 mm would be 400 layers, all fine (0.01 mm) 2000.
    assert!(tops.len() > 400 && tops.len() < 700, "{} layers", tops.len());
    // Never thicker than the print's height, never thinner than the least.
    assert!(h.iter().all(|&x| (0.01 - 1e-9..=0.05 + 1e-9).contains(&x)), "{h:?}");
    // Heights grow back gradually.
    assert!(h.windows(2).all(|w| w[1] <= w[0] * MAX_GROWTH + 1e-6));
}

/// R354: a surface sloped at 45 degrees the whole way up (an organic model
/// has a slope like it at nearly every height) is thinned a little, never
/// printed all at the thinnest layer. The old cusp measure with its 0.01 mm
/// default put every layer at 0.014 mm, nearly four times the layers.
#[test]
fn a_slope_everywhere_is_not_printed_all_fine() {
    let (r, height, sides) = (10.0f32, 10.0f32, 64);
    let cone: Vec<[Vertex; 3]> = (0..sides)
        .map(|k| {
            let a = |k: i32| std::f32::consts::TAU * k as f32 / sides as f32;
            let p = |k: i32| Vertex::new([r * a(k).cos(), r * a(k).sin(), 0.0]);
            [p(k), p(k + 1), Vertex::new([0.0, 0.0, height])]
        })
        .collect();
    let tops = layer_tops(&cone, f64::from(height), &AdaptiveLayers { step_mm: DEFAULT_STEP_MM, ..settings() }).unwrap();
    let h = heights(&tops);
    let mut sorted = h[1..].to_vec();
    sorted.sort_by(f64::total_cmp);
    let median = sorted[sorted.len() / 2];
    // 0.02 / (0.184 + 0.354) = 0.037 mm.
    assert!((0.035..=0.04).contains(&median), "median {median}");
    assert!(tops.len() < 300, "{} layers (uniform: 200)", tops.len());
}

/// R354: walls within a few degrees of vertical never thin a layer, even at
/// the finest detail, where the measure's constant term alone would.
#[test]
fn near_vertical_walls_keep_the_height_at_the_finest_detail() {
    let tilt = 0.05f32; // 3 degrees off vertical
    let wall = [Vertex::new([0.0, 0.0, 0.0]), Vertex::new([10.0, 0.0, 0.0]), Vertex::new([0.0, tilt * 10.0, 10.0])];
    let tops = layer_tops(&[wall], 10.0, &AdaptiveLayers { step_mm: 0.0068, ..settings() }).unwrap();
    assert!(heights(&tops).iter().all(|&h| (h - 0.05).abs() < 1e-9));
}

/// Straight walls and a flat top leave no steps: every layer keeps the
/// print's height.
#[test]
fn a_box_keeps_the_prints_own_height() {
    let cube = |x: f32, y: f32, z: f32| Vertex::new([x * 10.0, y * 10.0, z * 10.0]);
    let mut tris = Vec::new();
    for (a, b, c, d) in [
        ([0., 0., 0.], [1., 0., 0.], [1., 0., 1.], [0., 0., 1.]),
        ([1., 0., 0.], [1., 1., 0.], [1., 1., 1.], [1., 0., 1.]),
        ([0., 0., 1.], [1., 0., 1.], [1., 1., 1.], [0., 1., 1.]),
        ([0., 0., 0.], [0., 1., 0.], [1., 1., 0.], [1., 0., 0.]),
    ] {
        let v = |p: [f32; 3]| cube(p[0], p[1], p[2]);
        tris.push([v(a), v(b), v(c)]);
        tris.push([v(a), v(c), v(d)]);
    }
    let tops = layer_tops(&tris, 10.0, &settings()).unwrap();
    assert_eq!(tops.len(), 200);
    assert!(heights(&tops).iter().all(|&h| (h - 0.05).abs() < 1e-9));
}

/// The first layer and the bottom layers keep their heights whatever the
/// model's shape there.
#[test]
fn bottom_layers_keep_their_height() {
    let s = AdaptiveLayers { first_height_mm: 0.1, bottom_layers: 4, ..settings() };
    let tops = layer_tops(&sphere(10.0), 20.0, &s).unwrap();
    let h = heights(&tops);
    assert!((h[0] - 0.1).abs() < 1e-9);
    assert!(h[1..=4].iter().all(|&x| (x - 0.05).abs() < 1e-9), "{:?}", &h[..6]);
}

#[test]
fn nonsense_settings_are_refused() {
    let tris = sphere(5.0);
    assert!(layer_tops(&tris, 10.0, &AdaptiveLayers { min_height_mm: 0.1, ..settings() }).is_none());
    assert!(layer_tops(&tris, 10.0, &AdaptiveLayers { step_mm: 0.0, ..settings() }).is_none());
    assert!(layer_tops(&tris, f64::NAN, &settings()).is_none());
}

/// The slice profile takes variable layers only for models the tool is on
/// for, from those models alone (a support's tip cone would thin every layer).
#[test]
fn the_profile_takes_variable_layers_when_asked() {
    use sc_print_primitives::{AaLevel, BuildVolume, Mirror, PixelResolution, PositiveFiniteMm};
    use sc_sl1cer::profile::{LayerSchedule, PackingMode, SliceProfile};
    let mesh = |tris: Vec<[Vertex; 3]>| {
        let soup: Vec<sc_mesh_core::Triangle> = tris
            .into_iter()
            .map(|t| sc_mesh_core::Triangle::new(sc_mesh_core::Normal::new([0.0, 0.0, 1.0]), t))
            .collect();
        std::sync::Arc::new(sc_mesh_core::indexed_mesh_from_soup(None, soup, usize::MAX).unwrap())
    };
    let mut scene = sc_scene::Scene::new();
    let ball = scene
        .add_leaf(None, Default::default(), sc_scene::LeafPayload::Mesh(mesh(sphere(10.0))))
        .unwrap();
    scene.add_root(ball).unwrap();
    // A cone standing beside it, tagged as a support: it must not count.
    let cone: Vec<[Vertex; 3]> = (0..32)
        .map(|k| {
            let a = |k: i32| std::f32::consts::TAU * k as f32 / 32.0;
            let p = |k: i32| Vertex::new([30.0 + 3.0 * a(k).cos(), 3.0 * a(k).sin(), 0.0]);
            [p(k), p(k + 1), Vertex::new([30.0, 0.0, 20.0])]
        })
        .collect();
    let support = scene
        .add_leaf(
            Some(sc_scene::SceneMetadata { name: None, comment: Some(format!("sc-generated-support\nowner = {}\n", ball.get())) }),
            Default::default(),
            sc_scene::LeafPayload::Mesh(mesh(cone)),
        )
        .unwrap();
    scene.add_root(support).unwrap();
    let profile = SliceProfile::new(
        BuildVolume::new(100.0, 100.0, 100.0).unwrap(),
        PixelResolution::new(100, 100).unwrap(),
        LayerSchedule::uniform(0.05, 0.05, 400).unwrap(),
        Mirror::default(),
        AaLevel::Off,
        PackingMode::None,
    );
    let mut overrides = sc_print_profiles::scene_overrides::SceneOverrides::default();
    let same = with_variable_layers(profile.clone(), &scene, &overrides);
    assert_eq!(same, profile);
    overrides.variable_layer_step_mm = Some(PositiveFiniteMm::new(0.01).unwrap());
    // R287: a step alone changes nothing; the tool must be on for a model.
    assert_eq!(with_variable_layers(profile.clone(), &scene, &overrides), profile);
    scene.set_node_meta(ball, marked_meta(None, true)).unwrap();
    assert!(is_marked(&scene, ball) && !is_marked(&scene, support));
    let varied = with_variable_layers(profile, &scene, &overrides);
    let schedule = varied.layer_schedule();
    assert!(matches!(schedule, LayerSchedule::Variable(_)));
    // As the sphere alone: the cone's slope would have thinned its middle.
    let tops = layer_tops(&sphere(10.0), 20.0, &AdaptiveLayers { step_mm: 0.01, min_height_mm: 0.01, ..settings() }).unwrap();
    assert_eq!(schedule.total_layers() as usize, tops.len());
    assert!((schedule.nominal_height_mm() - 0.05).abs() < 1e-12);
}

/// R287: switching the tool on or off touches only its own line of a node's
/// comment, so a name or another tag in it survives.
#[test]
fn the_tool_mark_keeps_the_rest_of_the_comment() {
    let meta = sc_scene::SceneMetadata { name: Some("Goblin".into()), comment: Some("from the file".into()) };
    let on = marked_meta(Some(&meta), true).unwrap();
    assert_eq!(on.comment.as_deref(), Some("from the file
sleptic:variable-layers"));
    assert_eq!(marked_meta(Some(&on), true), Some(on.clone()), "on twice is still one line");
    assert_eq!(marked_meta(Some(&on), false), Some(meta));
    assert_eq!(marked_meta(None, true).unwrap().comment.as_deref(), Some(VARIABLE_LAYERS_TAG));
    assert_eq!(marked_meta(marked_meta(None, true).as_ref(), false), None);
}

/// R291, as Orca's Smooth: a radius blurs the heights, so neighbouring
/// layers differ less; Keep min never thickens a layer, so it keeps at least
/// as many layers as the plain adaptive pass.
#[test]
fn smoothing_evens_out_layer_heights() {
    let base = AdaptiveLayers { step_mm: 0.01, ..settings() };
    let jump = |tops: &[i64]| {
        heights(tops).windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0f64, f64::max)
    };
    let plain = layer_tops(&sphere(10.0), 20.0, &base).unwrap();
    let smooth = layer_tops(&sphere(10.0), 20.0, &AdaptiveLayers { smooth_radius: 8, ..base }).unwrap();
    assert!(jump(&smooth) < jump(&plain), "{} vs {}", jump(&smooth), jump(&plain));
    let kept = layer_tops(&sphere(10.0), 20.0, &AdaptiveLayers { smooth_radius: 8, keep_min: true, ..base }).unwrap();
    assert!(kept.len() >= plain.len(), "{} < {}", kept.len(), plain.len());
    assert!(smooth.len() <= kept.len());
    // Every layer still within the print's limits.
    assert!(heights(&smooth).iter().all(|&h| (0.0099..=0.0501).contains(&h)));
}
