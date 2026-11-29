// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0

use super::loads::{self, Grip, Physics};
use super::*;
use sc_mesh_core::geometry::compute_normal_from_triangle_vertices;
use sc_mesh_core::{IndexedTriangle, Vertex};

/// Closed boxes, each `(lo, hi)`.
fn boxes(parts: &[([f32; 3], [f32; 3])]) -> IndexedMesh {
    let mut vertices = Vec::new();
    let mut faces = Vec::new();
    for (lo, hi) in parts {
        let base = vertices.len() as u32;
        for i in 0..8u32 {
            vertices.push(Vertex::new([
                if i & 1 == 0 { lo[0] } else { hi[0] },
                if i & 2 == 0 { lo[1] } else { hi[1] },
                if i & 4 == 0 { lo[2] } else { hi[2] },
            ]));
        }
        for tri in [
            [0, 2, 1], [1, 2, 3], [4, 5, 6], [5, 7, 6], [0, 1, 4], [1, 5, 4],
            [2, 6, 3], [3, 6, 7], [0, 4, 2], [2, 4, 6], [1, 3, 5], [3, 7, 5],
        ] {
            let ids = tri.map(|i: u32| base + i);
            let normal = compute_normal_from_triangle_vertices(&ids.map(|i| vertices[i as usize])).unwrap();
            faces.push(IndexedTriangle::from_raw_indices(normal, ids));
        }
    }
    IndexedMesh::new(None, vertices, faces)
}

/// A square pyramid standing on its point at `apex` (x, y, z), its square
/// top `half` mm from the axis each way, `height` mm above the point.
fn upside_down_pyramid(apex: [f32; 3], half: f32, height: f32) -> IndexedMesh {
    let [x, y, z] = apex;
    let top = z + height;
    let vertices = vec![
        Vertex::new([x, y, z]),
        Vertex::new([x - half, y - half, top]),
        Vertex::new([x + half, y - half, top]),
        Vertex::new([x + half, y + half, top]),
        Vertex::new([x - half, y + half, top]),
    ];
    let mut faces = Vec::new();
    for tri in [[0, 2, 1], [0, 3, 2], [0, 4, 3], [0, 1, 4], [1, 2, 3], [1, 3, 4]] {
        let normal = compute_normal_from_triangle_vertices(&tri.map(|i: u32| vertices[i as usize])).unwrap();
        faces.push(IndexedTriangle::from_raw_indices(normal, tri));
    }
    IndexedMesh::new(None, vertices, faces)
}

/// 100 x 100 mm, 0.2 mm pixels, 0.1 mm layers up to 30 mm.
fn profile() -> sc_sl1cer::profile::SliceProfile {
    use sc_sl1cer::profile::*;
    SliceProfile::new(
        BuildVolume::new(100.0, 100.0, 40.0).unwrap(),
        PixelResolution::new(500, 500).unwrap(),
        LayerSchedule::uniform(0.1, 0.1, 300).unwrap(),
        Mirror::default(),
        AaLevel::Off,
        PackingMode::None,
    )
}

fn plan(mesh: &IndexedMesh, mode: PrepareMode) -> ModelPlan {
    let settings = SupportSettings::default();
    plan_model(&PlanInput {
        mesh,
        display: None,
        settings: &settings,
        mode,
        profile: &profile(),
        allow_tolerant: false,
        plate: 1.0,
    })
    .unwrap()
}

#[test]
fn peel_grows_with_area_compactness_and_sealed_holes() {
    let p = Physics::default();
    // 314 mm2 as a disc (area / outline 5 mm) and as a star (2.58 mm): the
    // disc pulls about a quarter more (Pan et al.: 6.16 against 4.9 N).
    let disc = p.peel(314.0, 314.0 / 5.0, 0.0);
    let star = p.peel(314.0, 314.0 / 2.58, 0.0);
    assert!((disc / star - 1.26).abs() < 0.05, "disc {disc:.2} N, star {star:.2} N");
    assert!((p.peel(100.0, 40.0, 0.0) - 2.0).abs() < 1e-9, "10 x 10 mm at the reference shape: 20 kPa");
    assert!(p.peel(100.0, 40.0, 50.0) > p.peel(100.0, 40.0, 0.0) + 2.9, "a sealed hole adds 60 kPa");
}

#[test]
fn contacts_share_a_pull_like_bolts_of_a_plate() {
    let p = Physics::default();
    let hold = p.tip_hold(0.4);
    let one = [Grip { x: 0.0, y: 0.0, z: 0.0, hold }];
    let share = loads::utilization(&one, 0.25, [0.0, 0.0], 0.0, 0.2, &p);
    assert!((share - 2.0 * 0.25 / hold).abs() < 1e-9, "one tip carries it all: {share}");
    let two = [Grip { x: -5.0, ..one[0] }, Grip { x: 5.0, ..one[0] }];
    let centred = loads::utilization(&two, 1.0, [0.0, 0.0], 0.0, 0.2, &p);
    assert!((centred - 2.0 * 0.5 / hold).abs() < 1e-9, "an even half each: {centred}");
    let near_one = loads::utilization(&two, 1.0, [4.0, 0.0], 0.0, 0.2, &p);
    assert!(near_one > 1.7 * centred, "a pull near one tip loads it: {near_one} vs {centred}");
    // High above the contacts, the sideways share loads them more.
    let high = loads::utilization(&two, 1.0, [0.0, 0.0], 40.0, 0.2, &p);
    assert!(high > centred, "{high} vs {centred}");
}

/// A tip is loaded hardest at its rim by a pull to one side of it, as a
/// tip in bending (1 + 4 e / r): a pull beside a row of contacts, which no
/// second row steadies, needs far more hold than one between rows.
#[test]
fn a_pull_beside_its_contacts_loads_their_rims() {
    let p = Physics::default();
    let hold = p.tip_hold(0.4);
    let g = |x: f64, y: f64| Grip { x, y, z: 0.0, hold };
    let one = [g(0.0, 0.0)];
    let centred = loads::utilization(&one, 0.1, [0.0, 0.0], 0.0, 0.2, &p);
    let beside = loads::utilization(&one, 0.1, [0.5, 0.0], 0.0, 0.2, &p);
    assert!((beside / centred - (1.0 + 4.0 * 0.5 / 0.2)).abs() < 1e-6, "{beside} vs {centred}");
    let row = [g(-5.0, 0.0), g(0.0, 0.0), g(5.0, 0.0)];
    let square = [g(-5.0, -5.0), g(5.0, -5.0), g(5.0, 5.0), g(-5.0, 5.0)];
    let off_row = loads::utilization(&row, 1.0, [0.0, 2.0], 0.0, 0.2, &p);
    let in_square = loads::utilization(&square, 1.0, [0.0, 2.0], 0.0, 0.2, &p);
    assert!(off_row > 10.0 * in_square, "{off_row} vs {in_square}");
}

#[test]
fn the_cover_goes_round_expensive_spots_and_keeps_the_ones_it_must() {
    // Demand along a line 0..10 mm; candidates every mm. With reach 2.5,
    // candidates at 2 and 7 cover it; make 2 dear: 1 and 3 can stand in.
    let demand: Vec<[f64; 3]> = (0..=20).map(|i| [i as f64 * 0.5, 0.0, 0.0]).collect();
    let reach = vec![2.5; demand.len()];
    let candidates: Vec<[f64; 3]> = (0..=10).map(|i| [i as f64, 0.0, 0.0]).collect();
    let mut cost = vec![1.0; candidates.len()];
    cost[2] = 100.0;
    let (picked, waived) = cover::cover(&cover::Cover {
        demand: &demand,
        reach: &reach,
        candidates: &candidates,
        cost: &cost,
        chosen: &[],
    });
    assert!(waived.is_empty());
    assert!(!picked.contains(&2), "{picked:?}");
    for d in &demand {
        assert!(picked.iter().any(|&c| (candidates[c][0] - d[0]).abs() <= 2.5), "{d:?} uncovered by {picked:?}");
    }
    // A chosen candidate stays, even where others would do.
    let (picked, _) = cover::cover(&cover::Cover {
        demand: &demand,
        reach: &reach,
        candidates: &candidates,
        cost: &cost,
        chosen: &[5],
    });
    assert!(picked.contains(&5));
    // A point nothing usable reaches is reported, not covered.
    let far = [[50.0, 0.0, 0.0]];
    let (_, waived) = cover::cover(&cover::Cover {
        demand: &far,
        reach: &[2.5],
        candidates: &candidates,
        cost: &cost,
        chosen: &[],
    });
    assert_eq!(waived, vec![0]);
}

/// A 20 x 20 mm slab lifted 6 mm: one island (its whole underside), and an
/// underside no farther than the mode's reach from a contact anywhere.
#[test]
fn a_lifted_slab_is_held_everywhere_within_reach_and_not_overloaded() {
    let slab = boxes(&[([-10.0, -10.0, 6.0], [10.0, 10.0, 8.0])]);
    for mode in [PrepareMode::Functional, PrepareMode::Artistic] {
        let plan = plan(&slab, mode);
        let r = &plan.report;
        assert_eq!(r.islands, 1, "{mode:?}");
        assert_eq!(r.island_contacts, 1, "{mode:?}");
        assert_eq!(r.overloaded_layers, 0, "{mode:?}: {r:?}");
        assert!(r.peak_load <= 1.0, "{mode:?}: {r:?}");
        assert!(plan.contacts.iter().all(|c| (c.position[2] - 6.0).abs() < 0.11), "{mode:?}: all on the underside");
        let reach = ModeParams::for_mode(mode).reach_mm;
        // Every underside point not held by an edge is within reach.
        for i in -9..=9 {
            for j in -9..=9 {
                let (x, y) = (i as f64, j as f64);
                let nearest = plan
                    .contacts
                    .iter()
                    .map(|c| ((f64::from(c.position[0]) - x).powi(2) + (f64::from(c.position[1]) - y).powi(2)).sqrt())
                    .fold(f64::INFINITY, f64::min);
                assert!(nearest <= reach + 1e-6, "{mode:?}: ({x}, {y}) is {nearest:.2} mm from a contact");
            }
        }
    }
}

/// Functional: the fewest contacts that hold; Artistic: lighter tips and
/// more of them (each mark smaller), the same safety.
#[test]
fn artistic_holds_with_more_lighter_contacts_than_functional() {
    let slab = boxes(&[([-10.0, -10.0, 6.0], [10.0, 10.0, 8.0])]);
    let functional = plan(&slab, PrepareMode::Functional);
    let artistic = plan(&slab, PrepareMode::Artistic);
    assert!(artistic.contacts.len() > functional.contacts.len(), "{} vs {}", artistic.contacts.len(), functional.contacts.len());
    assert!(artistic.tip_mm < functional.tip_mm, "{} vs {}", artistic.tip_mm, functional.tip_mm);
    assert_eq!(artistic.report.overloaded_layers, 0);
}

/// A pyramid on its point widens to 400 mm2 without overhanging (its sides
/// are 60 degrees from level): the overhang grid gives it one contact, at
/// the point, which no tip could hold the top layers with. The load check
/// spreads contacts over its sides (Lychee's "reinforcement").
#[test]
fn a_part_widening_above_one_island_gets_contacts_for_its_load() {
    let pyramid = upside_down_pyramid([0.0, 0.0, 6.0], 10.0, 17.3);
    let plan = plan(&pyramid, PrepareMode::Functional);
    let r = &plan.report;
    assert_eq!(r.island_contacts, 1, "{r:?}");
    assert!(r.load_contacts >= 3, "{r:?}");
    assert_eq!(r.overloaded_layers, 0, "{r:?}");
    assert!(r.peak_load <= 1.0, "{r:?}");
}

/// The neck check: a pull through a thin section above the contacts that
/// hold the part needs contacts above the section.
#[test]
fn a_thin_section_below_a_heavy_pull_is_the_weakest_way() {
    let physics = Physics::default();
    let g = |hold: f64| Grip { x: 0.0, y: 0.0, z: 0.0, hold };
    // One stretch: a 0.2 mm2 neck at layer 10, a contact at layer 5 below it
    // holding 4 N, and one at layer 20 above it holding 1 N.
    let stretch = Stretch {
        narrows: vec![(10, 0.2), (30, 100.0)],
        branches: vec![],
        grips: vec![(5, g(4.0)), (20, g(1.0))],
        plate: false,
        pool: vec![],
    };
    let (value, at) = weakest(std::slice::from_ref(&stretch), 0, 40, &physics);
    // Through the neck: 0.2 mm2 x 8 MPa + the 1 N contact above it.
    assert!((value - (1.6 + 1.0)).abs() < 1e-9, "{value}");
    assert_eq!(at, Some((0, 10)));
    // A layer below the neck pulls on the low contact alone.
    let (value, _) = weakest(std::slice::from_ref(&stretch), 0, 8, &physics);
    assert!((value - 5.0).abs() < 1e-9, "{value}");
}

/// Specks too small for a tip are reported, not supported; a pin that grows
/// past a tip's reach is supported.
#[test]
fn a_speck_too_small_for_a_tip_is_reported_not_supported() {
    use sc_print_job::{Component, LayerModel, ModelLayer};
    let c = |area: f64, below: Vec<u32>| Component {
        area_mm2: area,
        perimeter_mm: 1.0,
        centroid_mm: [0.0, 0.0],
        min_mm: [0.0, 0.0],
        max_mm: [0.0, 0.0],
        below,
        sealed_mm2: 0.0,
        anchors_mm: Vec::new(),
    };
    let layer = |z: f64, components: Vec<Component>| ModelLayer { z_mm: z, components };
    // A speck (component 1 of layer 1) that joins the body two layers up.
    let speck = LayerModel {
        layers: vec![
            layer(0.05, vec![c(50.0, vec![])]),
            layer(0.15, vec![c(50.0, vec![0]), c(0.004, vec![])]),
            layer(0.25, vec![c(50.0, vec![0]), c(0.01, vec![1])]),
            layer(0.35, vec![c(51.0, vec![0, 1])]),
        ],
        islands: vec![],
        island_components: vec![],
        queries: vec![],
    };
    assert!(too_small(&speck, 1, 1));
    // The same start growing past a tip's size before it joins: a real pin.
    let mut pin = speck.clone();
    pin.layers[2].components[1].area_mm2 = 0.3;
    assert!(!too_small(&pin, 1, 1));
}

fn scene_of(mesh: IndexedMesh) -> sc_scene::Scene {
    let mut scene = sc_scene::Scene::new();
    let id = scene
        .add_leaf(
            None,
            sc_mesh_core::transform::Transform3D::Identity,
            sc_scene::LeafPayload::Mesh(std::sync::Arc::new(mesh)),
        )
        .unwrap();
    scene.add_root(id).unwrap();
    scene
}

/// End to end through the support pass: Auto prepare's planned engine
/// supports a table printed upside down (its top lifted on supports, legs
/// up), a part widening over one point and a T standing on the plate with
/// overhanging arms, and the final island scan finds nothing left, in every
/// mode.
#[test]
fn the_planned_pass_leaves_no_islands() {
    let table = boxes(&[
        ([-10.0, -10.0, 4.0], [10.0, 10.0, 6.0]),
        ([-9.0, -9.0, 6.0], [-7.0, -7.0, 16.0]),
        ([7.0, -9.0, 6.0], [9.0, -7.0, 16.0]),
        ([7.0, 7.0, 6.0], [9.0, 9.0, 16.0]),
        ([-9.0, 7.0, 6.0], [-7.0, 9.0, 16.0]),
    ]);
    let pyramid = upside_down_pyramid([0.0, 0.0, 0.0], 8.0, 13.9);
    let t = boxes(&[([-2.0, -2.0, 0.0], [2.0, 2.0, 10.0]), ([-12.0, -2.0, 10.0], [12.0, 2.0, 12.0])]);
    for (name, mesh, lifted) in [("table", table, true), ("pyramid", pyramid, true), ("t", t, false)] {
        for mode in [PrepareMode::Functional, PrepareMode::Hybrid, PrepareMode::Artistic] {
            let settings = SupportSettings {
                planned: Some(mode),
                ..SupportSettings::default()
            };
            let (scene, structure, analysis) = crate::supports::auto_supported_scene_analyzed_with_fallback(
                &scene_of(mesh.clone()),
                &settings,
                &profile(),
                false,
            )
            .unwrap();
            assert!(analysis.islands.is_empty(), "{name} {mode:?}: {:?}", analysis.islands);
            let report = structure.plan_report().expect("planned");
            if lifted {
                assert!(report.island_contacts >= 1, "{name} {mode:?}: {report:?}");
            } else {
                assert_eq!(report.islands, 0, "{name} {mode:?}: stands on the plate");
            }
            assert_eq!(report.overloaded_layers, 0, "{name} {mode:?}: {report:?}");
            assert!(!structure.columns.is_empty(), "{name} {mode:?}");
            assert!(scene.merge_meshes().unwrap().is_some());
        }
    }
}

/// Decision 1 (docs/SUPPORT_REBUILD_PLAN.md): an island over the part with
/// no way to the plate (a tooth over the other jaw) is held by a support
/// standing on the part below it, rather than left to print as loose flakes.
#[test]
fn an_island_nothing_can_reach_from_the_plate_stands_on_the_part() {
    // A floating block 3 mm over the middle of a slab: no straight drop,
    // no 45 degree arm past the slab's edge, no support below to branch from.
    let mesh = boxes(&[
        ([-10.0, -10.0, 6.0], [10.0, 10.0, 8.0]),
        ([-1.0, -1.0, 11.0], [1.0, 1.0, 13.0]),
    ]);
    let settings = SupportSettings {
        planned: Some(PrepareMode::Functional),
        ..SupportSettings::default()
    };
    let (_, structure, analysis) =
        crate::supports::auto_supported_scene_analyzed_with_fallback(&scene_of(mesh), &settings, &profile(), false)
            .unwrap();
    let report = structure.plan_report().expect("planned");
    assert!(analysis.islands.is_empty(), "{:?} {report:?}", analysis.islands);
    assert!(report.on_part >= 1, "{report:?}");
}

/// An island whose middle has the part just under it (too close for a
/// column to stand on it, too wide for an arm to lean past) is held from
/// another point of its first layer: a thin bar over a block, its ends out
/// over the plate. The contact nearest its middle cannot be built, so the
/// pass moves it to the nearest point a support can be built for alone.
#[test]
fn an_island_whose_middle_has_no_way_down_is_held_from_its_ends() {
    // A bar 20 mm long and 0.4 mm wide, 0.1 mm over an 8 mm wide block.
    let mesh = boxes(&[
        ([-4.0, -5.0, 6.0], [4.0, 5.0, 9.9]),
        ([-10.0, -0.2, 10.0], [10.0, 0.2, 11.0]),
    ]);
    let settings = SupportSettings {
        planned: Some(PrepareMode::Functional),
        ..SupportSettings::default()
    };
    let (_, structure, analysis) =
        crate::supports::auto_supported_scene_analyzed_with_fallback(&scene_of(mesh), &settings, &profile(), false)
            .unwrap();
    let report = structure.plan_report().expect("planned");
    assert!(analysis.islands.is_empty(), "{:?} {report:?}", analysis.islands);
    let on_bar: Vec<[f32; 3]> = structure.points.iter().map(|p| p.position).filter(|p| p[2] > 9.95).collect();
    assert!(on_bar.iter().any(|p| p[0].abs() > 4.5), "{on_bar:?}");
}

/// A plan only counts on contacts the structure can build: a slab lifted
/// over a block 0.4 mm below its middle (no pillar, arm or branch fits in
/// between) gets no contact over the block, every contact it was planned
/// is built, and what the block hides is reported as out of reach.
#[test]
fn every_planned_contact_is_one_the_structure_can_build() {
    // A 30 mm slab 8 mm up; a 12 mm wide block under its middle, 0.4 mm short of it.
    let mesh = boxes(&[
        ([-15.0, -15.0, 8.0], [15.0, 15.0, 10.0]),
        ([-6.0, -15.0, 4.0], [6.0, 15.0, 7.6]),
    ]);
    let settings = SupportSettings {
        planned: Some(PrepareMode::Functional),
        ..SupportSettings::default()
    };
    let (_, structure, analysis) =
        crate::supports::auto_supported_scene_analyzed_with_fallback(&scene_of(mesh), &settings, &profile(), false)
            .unwrap();
    let report = structure.plan_report().expect("planned");
    assert!(analysis.islands.is_empty(), "{:?} {report:?}", analysis.islands);
    let planned = report.island_contacts + report.overhang_contacts + report.load_contacts + report.neck_contacts;
    assert_eq!(structure.points.len(), planned, "{report:?}");
    let over_block: Vec<[f32; 3]> = structure
        .points
        .iter()
        .map(|p| p.position)
        .filter(|p| (p[2] - 8.0).abs() < 0.2 && p[0].abs() < 5.5)
        .collect();
    // The slab's own island contact too: from its ends, over the plate,
    // not standing on the block (decision 1).
    assert!(over_block.is_empty(), "contacts over the block: {over_block:?}");
    assert_eq!(report.on_part, 0, "{report:?}");
    assert!(report.unreached > 0, "{report:?}");
}

/// An island is held from the plate before a support stands on the part
/// (decision 1): a 40 mm bar 6 mm over a 24 mm wide block, its middle (where
/// its contact is planned) out of reach of any arm, room enough for a column
/// on the block, its ends over the plate. It is held from its ends, nothing
/// stands on the block, and every contact planned for it is built. (Before,
/// the contact over the block was dropped, the island check found the bar
/// still loose and its repair stood a column on the block, uncounted.)
#[test]
fn an_island_reaches_the_plate_before_standing_on_the_part() {
    let mesh = boxes(&[
        ([-20.0, -3.0, 12.0], [20.0, 3.0, 14.0]),
        ([-12.0, -15.0, 4.0], [12.0, 15.0, 6.0]),
    ]);
    let settings = SupportSettings {
        planned: Some(PrepareMode::Functional),
        ..SupportSettings::default()
    };
    let (_, structure, analysis) =
        crate::supports::auto_supported_scene_analyzed_with_fallback(&scene_of(mesh), &settings, &profile(), false)
            .unwrap();
    let report = structure.plan_report().expect("planned");
    assert!(analysis.islands.is_empty(), "{:?} {report:?}", analysis.islands);
    assert_eq!(report.on_part, 0, "{report:?}");
    let planned = report.island_contacts + report.overhang_contacts + report.load_contacts + report.neck_contacts;
    assert_eq!(structure.points.len(), planned, "{report:?}");
    // The part stands lifted: the block's top is at 6 mm plus the lift.
    let top = 6.0 + settings.lift_mm as f32;
    let on_block = structure
        .columns
        .iter()
        .flat_map(|m| m.vertices.iter().map(|v| v.coords()))
        .filter(|[x, y, z]| (z - top).abs() < 0.3 && x.abs() < 11.5 && y.abs() < 14.5)
        .count();
    assert_eq!(on_block, 0, "{report:?}");
    let on_bar: Vec<[f32; 3]> = structure.points.iter().map(|p| p.position).filter(|p| p[2] > top + 1.0).collect();
    assert!(on_bar.iter().all(|p| p[0].abs() > 6.0), "{on_bar:?}");
}

/// Every support leaf records the part it holds (`owner`): Supports follow
/// their model when it is dragged, and a part's trash icon removes its own.
/// Trees hold several contacts per column, listed after the columns' own,
/// so the second part's columns must not take the first part's extra
/// contacts as theirs.
#[test]
fn every_support_on_a_plate_of_two_parts_records_its_own_part() {
    use sc_mesh_core::transform::{AffineTransform3D, Transform3D};
    for planned in [None, Some(PrepareMode::Functional)] {
        let mut scene = sc_scene::Scene::new();
        let mut parts = Vec::new();
        for x in [-20.0, 20.0] {
            let id = scene
                .add_leaf(
                    None,
                    Transform3D::Affine(AffineTransform3D::from_translation([x, 0.0, 0.0])),
                    sc_scene::LeafPayload::Mesh(std::sync::Arc::new(boxes(&[([-8.0, -8.0, 6.0], [8.0, 8.0, 8.0])]))),
                )
                .unwrap();
            scene.add_root(id).unwrap();
            parts.push((id, x));
        }
        let settings = SupportSettings {
            planned,
            ..SupportSettings::default()
        };
        let (supported, _, _) =
            crate::supports::auto_supported_scene_analyzed_with_fallback(&scene, &settings, &profile(), false)
                .unwrap();
        let mut checked = 0;
        for id in supported
            .reachable_leaves(sc_scene::CsgPolicy::Descend, sc_scene::ReferencePolicy::Skip)
            .unwrap()
        {
            let Some(comment) = supported.node(id).and_then(|n| n.meta.as_ref()).and_then(|m| m.comment.clone()) else {
                continue;
            };
            if !comment.starts_with("sc-generated-support\n") {
                continue;
            }
            let owner = comment
                .lines()
                .find_map(|l| l.strip_prefix("owner = ")?.parse::<u32>().ok())
                .unwrap();
            let column = sc_scene::bake_leaf_to_world(&supported, id).unwrap();
            let x = column.vertices.iter().map(|v| f64::from(v[0])).sum::<f64>() / column.vertices.len() as f64;
            let (part, _) = parts.iter().min_by(|a, b| (a.1 - x).abs().total_cmp(&(b.1 - x).abs())).unwrap();
            assert_eq!(owner, part.get(), "{planned:?}: a column at x = {x:.1} says it holds part {owner}");
            checked += 1;
        }
        assert!(checked > 4, "{planned:?}: {checked}");
    }
}

/// A part scaled more one way than another is still looked at level: only
/// its turn counts. (With the scale in, a 40 x 20 x 4 plaque's views were
/// squashed toward eye level and bunched toward its long side.)
#[test]
fn a_stretched_part_is_looked_at_level() {
    use glam::{DMat3, DVec3};
    let turn = DMat3::from_rotation_y(0.5) * DMat3::from_rotation_x(std::f64::consts::PI);
    let plain = surface::views(turn);
    let stretched = surface::views(turn * DMat3::from_diagonal(DVec3::new(40.0, 20.0, 4.0)));
    assert_eq!(plain.len(), stretched.len());
    for ((a, wa), (b, wb)) in plain.iter().zip(&stretched) {
        assert!((*a - *b).length() < 1e-9, "{a} {b}");
        assert_eq!(wa, wb);
    }
}

/// The viewing rings are staggered: eye level and 30 degrees up look from
/// 16 sides between them, not the same 8 twice.
#[test]
fn viewing_rings_look_from_different_sides() {
    let views = surface::views(glam::DMat3::IDENTITY);
    let ring = |degrees: f64| -> Vec<f64> {
        views
            .iter()
            .filter(|(u, _)| (u.z - degrees.to_radians().sin()).abs() < 1e-9)
            .map(|(u, _)| u.y.atan2(u.x))
            .collect()
    };
    let (level, up) = (ring(0.0), ring(30.0));
    assert_eq!((level.len(), up.len()), (8, 8));
    let tau = std::f64::consts::TAU;
    for a in &up {
        for b in &level {
            let d = (a - b).rem_euclid(tau);
            assert!(d.min(tau - d) > 0.3, "{a} {b}");
        }
    }
}

/// R346: Artistic holds a small part's narrow ledges. Its "prints on its own"
/// limits (a strip under 1 mm wide, 1 mm from a wall, a patch under 1 mm2)
/// were fixed sizes, so on a small model they covered nearly every
/// overhang (butterfly wings at a quarter size: 133 to 227 contacts to
/// none). Functional keeps them: a lip under 1 mm prints.
#[test]
fn artistic_holds_a_small_parts_narrow_ledge() {
    // A post standing on the plate with a ledge 0.9 mm wide and 6 mm long.
    let part = boxes(&[([-0.5, -3.0, 1.0], [0.5, 3.0, 9.0]), ([0.5, -3.0, 6.0], [1.4, 3.0, 6.5])]);
    let on_ledge = |plan: &ModelPlan| {
        plan.contacts
            .iter()
            .filter(|c| (c.position[2] - 6.0).abs() < 0.11 && c.position[0] > 0.5 && c.position[0] < 1.4)
            .count()
    };
    let artistic = plan(&part, PrepareMode::Artistic);
    assert!(on_ledge(&artistic) >= 2, "Artistic: {} contacts on the ledge, {:?}", on_ledge(&artistic), artistic.report);
    assert_eq!(on_ledge(&plan(&part, PrepareMode::Functional)), 0, "Functional leaves a lip under 1 mm");
}

/// R347: an island's contact with a wall right beside its straight way down
/// leans onto the part instead of being left out (hard models' boxed-in
/// islands: the straight column standing on the part touched a wall on the
/// way, and nothing else was tried). The column touches the part only at its
/// two tips and stands on the block's top.
#[test]
fn an_island_beside_a_wall_leans_onto_the_part() {
    let mesh = boxes(&[([-20.0, -20.0, 0.0], [20.0, 20.0, 4.0]), ([-5.0, 0.35, 4.0], [5.0, 0.95, 9.0])]);
    let index = crate::supports::ModelIndex::new(&mesh).unwrap();
    let settings = SupportSettings::default();
    let point = SupportPoint { position: [0.0, 0.0, 10.0], normal: [0.0, 0.0, -1.0] };
    let mut structure = crate::supports::SupportStructure::default();
    let stood = crate::supports::stand_on_part(&mut structure, &[point], &crate::supports::ContactTips::new(), &index, &settings, 0.0, None).unwrap();
    assert_eq!(stood, 1, "held, standing on the part");
    assert_eq!(structure.columns.len(), 1);
    let low = structure.columns[0].vertices.iter().map(|v| v[2]).fold(f32::INFINITY, f32::min);
    assert!((3.8..4.0).contains(&low), "its foot tip is in the block's top: {low}");
}

/// R347: orientation's estimate of the planner's contacts is the planner's own
/// count within 30%, for undersides and for a part that only needs contacts
/// for its peel, in every mode (it counted on the Classic grid: a fifth of
/// what Artistic placed on Body9 laid flat, and nothing for the peel).
#[test]
fn orientation_counts_the_contacts_the_planner_places() {
    // Shape, its overhang's plan area and its largest layer, mm2.
    let shapes = [
        ("slab 20", boxes(&[([-10.0, -10.0, 6.0], [10.0, 10.0, 8.0])]), 400.0, 400.0),
        ("slab 40", boxes(&[([-20.0, -20.0, 6.0], [20.0, 20.0, 8.0])]), 1600.0, 1600.0),
        ("strip", boxes(&[([-20.0, -3.0, 6.0], [20.0, 3.0, 8.0])]), 240.0, 240.0),
        ("pyramid", upside_down_pyramid([0.0, 0.0, 6.0], 10.0, 12.0), 0.0, 400.0),
    ];
    for (name, mesh, overhang, peak) in shapes {
        for mode in [PrepareMode::Functional, PrepareMode::Hybrid, PrepareMode::Artistic] {
            let r = plan(&mesh, mode).report;
            let placed = (r.overhang_contacts + r.island_contacts + r.load_contacts) as f64;
            let counted = crate::orient::planned_contacts(overhang, peak, mode);
            assert!(
                (counted / placed - 1.0).abs() <= 0.3,
                "{name}, {mode:?}: counted {counted:.0}, the planner placed {placed}"
            );
        }
    }
}


/// R347: a column counts as standing on the part when its lowest point is a
/// tip sunk into the part above the floor, however it got there (the island
/// repair's columns started on the part were not counted); one on the floor
/// or ending on another support does not.
#[test]
fn columns_standing_on_the_part_are_counted_from_their_geometry() {
    let block = boxes(&[([-20.0, -20.0, 1.0], [20.0, 20.0, 4.0])]);
    let index = crate::supports::ModelIndex::new(&block).unwrap();
    let rod = |from: [f64; 3], to: [f64; 3]| {
        crate::supports::standard::tube(glam::DVec3::from_array(from), 0.3, glam::DVec3::from_array(to), 0.3).unwrap()
    };
    let columns = [
        rod([0.0, 0.0, 3.9], [0.0, 0.0, 9.0]),
        rod([30.0, 0.0, 1.0], [30.0, 0.0, 9.0]),
        rod([5.0, 5.0, 7.0], [5.0, 5.0, 9.0]),
    ];
    assert_eq!(crate::supports::columns_on_parts(&columns, &index, 1.0), 1);
}

/// R347: a tip per contact. In the looks modes a contact whose mark shows
/// (a seen surface, or detail) takes the mode's lightest tip and a hidden
/// one the plan's tip; Functional keeps one tip for every contact.
#[test]
fn contacts_whose_marks_show_take_the_lightest_tip() {
    let spot = |visible: f64, detail: f64| Spot {
        position: [0.0, 0.0, 5.0],
        normal: [0.0, 0.0, -1.0],
        slope_deg: 0.0,
        overhang: true,
        by_wall: false,
        reachable: true,
        blocked: false,
        detail,
        visible,
    };
    let artistic = ModeParams::for_mode(PrepareMode::Artistic);
    let light = artistic.tips_mm.iter().copied().fold(f64::INFINITY, f64::min);
    assert_eq!(contact_tip_mm(Some(&spot(0.4, 0.0)), 0.45, &artistic), light, "seen");
    assert_eq!(contact_tip_mm(Some(&spot(0.06, 1.0)), 0.45, &artistic), light, "on detail");
    assert_eq!(contact_tip_mm(Some(&spot(0.02, 0.0)), 0.45, &artistic), 0.45, "hidden");
    assert_eq!(contact_tip_mm(None, 0.45, &artistic), 0.45, "an island's");
    let functional = ModeParams::for_mode(PrepareMode::Functional);
    assert_eq!(contact_tip_mm(Some(&spot(0.4, 1.0)), 0.65, &functional), 0.65);
    // A plan's tips line up with its contacts and are one of the two.
    let slab = boxes(&[([-10.0, -10.0, 6.0], [10.0, 10.0, 8.0])]);
    let plan = plan(&slab, PrepareMode::Artistic);
    assert_eq!(plan.tips.len(), plan.contacts.len());
    assert!(plan.tips.iter().all(|&t| t == plan.tip_mm || t == light), "{:?}", plan.tips);
}

/// R347, end to end: a slab tilted 40 degrees shows its underside from the
/// side, so in Artistic its contacts there take the light tip, the built
/// supports carry those tips, and nothing is left unsupported.
#[test]
fn artistic_builds_light_tips_where_marks_show() {
    let mut mesh = boxes(&[([-8.0, -8.0, -1.0], [8.0, 8.0, 1.0])]);
    let turn = glam::DQuat::from_rotation_x(40f64.to_radians());
    for v in &mut mesh.vertices {
        let p = turn * glam::DVec3::from_array(v.coords().map(f64::from)) + glam::DVec3::new(0.0, 0.0, 14.0);
        *v = Vertex::new(p.to_array().map(|c| c as f32));
    }
    for face in &mut mesh.faces {
        let ids = face.vertices.map(|i| mesh.vertices[usize::from(i)]);
        face.normal = compute_normal_from_triangle_vertices(&ids).unwrap();
    }
    let settings = SupportSettings { planned: Some(PrepareMode::Artistic), ..SupportSettings::default() };
    let (_, structure, analysis) =
        crate::supports::auto_supported_scene_analyzed_with_fallback(&scene_of(mesh), &settings, &profile(), false)
            .unwrap();
    assert!(analysis.islands.is_empty(), "{:?}", analysis.islands);
    let light: Vec<f64> = structure.points.iter().filter_map(|p| structure.contact_tip_mm(p)).collect();
    assert!(!light.is_empty(), "no contact took the light tip");
    assert!(light.iter().all(|&t| t == 0.25), "{light:?}");
}

/// R348 (the maintainer marked a gap where a leaning support met its tip): a
/// leaning column is round along its leaning stretch, as wide as it should
/// be square to its axis. Level rings up the lean made it oval (its width
/// times the cosine of the lean across one way) and cut its top level, so
/// the tip's cone met it at an angle with a wedge-shaped gap.
#[test]
fn a_leaning_column_is_round_up_to_its_tip() {
    let mesh = boxes(&[([-20.0, -20.0, 0.0], [20.0, 20.0, 4.0]), ([-5.0, 0.35, 4.0], [5.0, 0.95, 9.0])]);
    let index = crate::supports::ModelIndex::new(&mesh).unwrap();
    let settings = SupportSettings::default();
    let lean = crate::supports::lean_route(
        &index.solid,
        &index.heights,
        &index.tris,
        [0.0, 0.0, 10.0],
        glam::DVec3::NEG_Z,
        &[1.2, 0.8],
        &settings,
        0.0,
        None,
        crate::supports::Onto::Part,
        true,
    )
    .expect("a lean onto the block");
    let (column, _) = crate::supports::lean_column(&lean, [0.0, 0.0, 10.0], glam::DVec3::NEG_Z, &index.solid, &settings, 0.0).unwrap();
    let (knee, top) = (glam::DVec3::from_array(lean.knee), glam::DVec3::from_array(lean.top));
    let axis = (top - knee).normalize();
    assert!(axis.z < 0.999, "the fixture must lean");
    let end = crate::supports::tip_end_radius(&settings, lean.tip_length, lean.diameter / 2.0);
    // Its top is a ring square to its axis, as the cone's base is (a level
    // ring there met the cone at an angle).
    let square = column
        .vertices
        .iter()
        .map(|v| glam::DVec3::from_array(v.coords().map(f64::from)) - top)
        .filter(|d| (d.length() - end).abs() < 2e-3 && d.dot(axis).abs() < 2e-3)
        .count();
    assert!(square >= 8, "{square} vertices of a square ring round the leaning stretch's top");
}

/// The maintainer: Auto prepare twice as fast, the same result. The planner
/// takes the cheapest and the farthest spots for an added contact from the
/// first few of an order without sorting the whole pool: exactly the first
/// `k` a full sort gives, ties (equal costs) settled by the spot as before.
#[test]
fn first_sorted_is_the_start_of_a_full_sort() {
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for n in [0usize, 1, 2, 7, 47, 48, 49, 50, 300, 5000] {
        // Costs from a few values, so many tie; spots are unique.
        let items: Vec<(f64, usize)> = (0..n).map(|spot| ((next() % 9) as f64 * 0.25, spot)).rev().collect();
        let order = |a: &(f64, usize), b: &(f64, usize)| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1));
        for k in [0usize, 1, 3, 48, 49, 6000] {
            let mut full = items.clone();
            full.sort_by(order);
            full.truncate(k);
            assert_eq!(first_sorted(&mut items.clone(), k, order), &full[..], "{n} items, first {k}");
        }
    }
}

/// A Fill plate copy sits elsewhere on the pixel grid and can print an island
/// its part does not: a bar 0.6 pixels wide lights no pixel centre on the part
/// and a column of them on its copy, half a pixel over. The copy takes its
/// part's supports, so the island is held on the part, where the copy gets
/// it too (a filled plate of Benchies said "Some islands remain" once its
/// copies were recognized as copies).
#[test]
fn an_island_only_a_fill_copy_prints_is_held_on_every_copy() {
    use sc_mesh_core::transform::{AffineTransform3D, Transform3D};
    // Pixels are 0.2 mm, their centres on odd multiples of 0.1 mm.
    let mesh = std::sync::Arc::new(boxes(&[
        ([-5.0, -5.0, 6.0], [5.0, 5.0, 8.0]),
        ([6.12, -2.0, 9.0], [6.24, 2.0, 11.0]),
    ]));
    let offset = [0.1, 30.0];
    let mut scene = sc_scene::Scene::new();
    let part = scene
        .add_leaf(None, Transform3D::Identity, sc_scene::LeafPayload::Mesh(mesh.clone()))
        .unwrap();
    scene.add_root(part).unwrap();
    let copy = scene
        .add_leaf(
            Some(sc_scene::SceneMetadata {
                name: None,
                comment: Some(format!("sc-fill-copy-of = {}\n", part.get())),
            }),
            Transform3D::Affine(AffineTransform3D::from_translation([offset[0], offset[1], 0.0])),
            sc_scene::LeafPayload::Mesh(mesh),
        )
        .unwrap();
    scene.add_root(copy).unwrap();
    assert_eq!(crate::supports::fill_copies(&scene).len(), 1);
    let settings = SupportSettings {
        planned: Some(PrepareMode::Functional),
        ..SupportSettings::default()
    };
    let (scene, structure, analysis) =
        crate::supports::auto_supported_scene_analyzed_with_fallback(&scene, &settings, &profile(), false).unwrap();
    assert!(analysis.islands.is_empty(), "{:?}", analysis.islands);
    let owners = crate::supports::support_owners(&scene, &structure.points);
    let of = |model: sc_scene::NodeId, d: [f64; 2]| {
        let mut points: Vec<[i64; 3]> = structure
            .points
            .iter()
            .zip(&owners)
            .filter(|(_, o)| **o == Some(model))
            .map(|(p, _)| {
                [
                    ((f64::from(p.position[0]) - d[0]) * 100.0).round() as i64,
                    ((f64::from(p.position[1]) - d[1]) * 100.0).round() as i64,
                    (f64::from(p.position[2]) * 100.0).round() as i64,
                ]
            })
            .collect();
        points.sort();
        points
    };
    let on_part = of(part, [0.0, 0.0]);
    assert!(on_part.iter().any(|p| p[0] > 600), "the bar is held: {on_part:?}");
    assert_eq!(of(copy, offset), on_part, "the copy takes its part's supports");
}

/// An identical copy that is not a Fill plate copy (Fill turns a row a
/// quarter: that row's first part is planned, the others take its contacts)
/// has its first's specks too, lit where it sits on the pixel grid: a speck
/// of one pixel on the part lights two on a copy half a pixel over. It is a
/// speck (reported, not repaired), not an island left (a filled plate of
/// Benchies: three specks on the turned row said "Some islands remain").
#[test]
fn a_copys_speck_is_its_parts_speck() {
    use sc_mesh_core::transform::{AffineTransform3D, Transform3D};
    use sc_sl1cer::profile::*;
    // Pixels 0.1 mm, centres on odd multiples of 0.05 mm: the speck holds
    // one centre on the part, two on the copy.
    let profile = SliceProfile::new(
        BuildVolume::new(100.0, 100.0, 40.0).unwrap(),
        PixelResolution::new(1000, 1000).unwrap(),
        LayerSchedule::uniform(0.1, 0.1, 300).unwrap(),
        Mirror::default(),
        AaLevel::Off,
        PackingMode::None,
    );
    let mesh = std::sync::Arc::new(boxes(&[
        ([-5.0, -5.0, 6.0], [5.0, 5.0, 8.0]),
        ([6.99, 0.99, 10.0], [7.11, 1.11, 10.3]),
    ]));
    let offset = [0.05, 30.0];
    let mut scene = sc_scene::Scene::new();
    let ids: Vec<sc_scene::NodeId> = [[0.0, 0.0], offset]
        .iter()
        .map(|d| {
            let id = scene
                .add_leaf(
                    None,
                    Transform3D::Affine(AffineTransform3D::from_translation([d[0], d[1], 0.0])),
                    sc_scene::LeafPayload::Mesh(mesh.clone()),
                )
                .unwrap();
            scene.add_root(id).unwrap();
            id
        })
        .collect();
    let settings = SupportSettings {
        planned: Some(PrepareMode::Functional),
        ..SupportSettings::default()
    };
    let (scene, structure, analysis) =
        crate::supports::auto_supported_scene_analyzed_with_fallback(&scene, &settings, &profile, false).unwrap();
    let report = structure.plan_report().expect("planned");
    assert!(report.too_small >= 1, "the part's speck is found: {report:?}");
    assert!(analysis.islands.is_empty(), "{:?} {report:?}", analysis.islands);
    // Neither speck is supported: the copy holds exactly its part's contacts.
    let owners = crate::supports::support_owners(&scene, &structure.points);
    let of = |model: sc_scene::NodeId, d: [f64; 2]| {
        let mut points: Vec<[i64; 3]> = structure
            .points
            .iter()
            .zip(&owners)
            .filter(|(_, o)| **o == Some(model))
            .map(|(p, _)| {
                [
                    ((f64::from(p.position[0]) - d[0]) * 100.0).round() as i64,
                    ((f64::from(p.position[1]) - d[1]) * 100.0).round() as i64,
                    (f64::from(p.position[2]) * 100.0).round() as i64,
                ]
            })
            .collect();
        points.sort();
        points
    };
    let (copy, part) = (of(ids[1], offset), of(ids[0], [0.0, 0.0]));
    let same = copy.len() == part.len()
        && copy.iter().zip(&part).all(|(a, b)| (0..3).all(|i| (a[i] - b[i]).abs() <= 1));
    assert!(same, "{copy:?} vs {part:?}");
    // Nor on the part: a contact for the copy's speck was pasted onto it.
    let at_speck = part.iter().filter(|p| (p[0] - 705).abs() <= 30 && (p[1] - 105).abs() <= 30).count();
    assert_eq!(at_speck, 0, "a speck got a support: {part:?}");
}

/// A region on the plate's outermost pixels is cut off by the plate's edge
/// (a filled plate of Benchies: the supports pasted onto the copies in the
/// row at the edge, a row the layout then left out); one pixel in, it is an
/// island like any other.
#[test]
fn a_region_on_the_plates_last_pixels_is_cut_by_its_edge() {
    use sc_sl1cer::profile::*;
    // 1000 x 500 pixels over 100 x 50 mm: pixel centres every 0.1 mm.
    let profile = SliceProfile::new(
        BuildVolume::new(100.0, 50.0, 40.0).unwrap(),
        PixelResolution::new(1000, 500).unwrap(),
        LayerSchedule::uniform(0.1, 0.1, 300).unwrap(),
        Mirror::default(),
        AaLevel::Off,
        PackingMode::None,
    );
    let map = profile.pixel_map();
    let island = |x: f64, y: f64| {
        let px = map.mm_to_pixel(sc_sl1cer::geom2d::Point2D::new(x, y));
        sc_print_job::Island { layer: 10, area_mm2: 0.01, centroid_px: px, contact_px: px }
    };
    let cut = |x, y| crate::supports::cut_by_plate_edge(&profile, &island(x, y));
    assert!(cut(10.0, 24.95), "the last row");
    assert!(cut(10.0, -24.95), "the first row");
    assert!(cut(49.95, 0.0) && cut(-49.95, 0.0), "the first and last columns");
    assert!(!cut(10.0, 24.85), "one pixel in");
    assert!(!cut(49.85, 0.0) && !cut(0.0, 0.0));
}

/// Sleptic: on a filled plate, the row Fill plate turns a quarter was planned
/// on its own and held by other supports than the rest (a Benchy at 37.45%:
/// 7 supports on 40 copies, 5 on the 11 turned). A copy turned about the
/// build axis takes its part's supports, turned with it.
#[test]
fn a_copy_turned_a_quarter_takes_its_parts_supports() {
    use sc_mesh_core::transform::{AffineTransform3D, Transform3D};
    // A slab tilted 0.6 rad: it needs supports.
    let mesh = std::sync::Arc::new(boxes(&[([-6.0, -4.0, 0.0], [6.0, 4.0, 1.5])]));
    let tilt = Transform3D::Affine(AffineTransform3D::from_rotation_y(0.6));
    let at = |x: f64, y: f64, quarter: bool| {
        let turn = Transform3D::Affine(AffineTransform3D::from_rotation_z(if quarter { std::f64::consts::FRAC_PI_2 } else { 0.0 }));
        Transform3D::Affine(AffineTransform3D::from_translation([x, y, 8.0])).compose(&turn).compose(&tilt)
    };
    let mut scene = sc_scene::Scene::new();
    let part = scene.add_leaf(None, at(-20.0, 0.0, false), sc_scene::LeafPayload::Mesh(mesh.clone())).unwrap();
    scene.add_root(part).unwrap();
    let copy = scene
        .add_leaf(
            Some(sc_scene::SceneMetadata { name: None, comment: Some(format!("sc-fill-copy-of = {}\n", part.get())) }),
            at(20.0, 5.0, true),
            sc_scene::LeafPayload::Mesh(mesh),
        )
        .unwrap();
    scene.add_root(copy).unwrap();
    let fills = crate::supports::fill_copies(&scene);
    let (of, place) = fills.get(&copy).copied().expect("a copy turned a quarter is a copy");
    assert_eq!(of, part);
    assert!(!place.moved_only());
    let settings = SupportSettings {
        planned: Some(PrepareMode::Functional),
        ..SupportSettings::default()
    };
    let (scene, structure, analysis) =
        crate::supports::auto_supported_scene_analyzed_with_fallback(&scene, &settings, &profile(), false).unwrap();
    assert!(analysis.islands.is_empty(), "{:?}", analysis.islands);
    let owners = crate::supports::support_owners(&scene, &structure.points);
    let points = |model| -> Vec<[f64; 3]> {
        structure.points.iter().zip(&owners).filter(|(_, o)| **o == Some(model)).map(|(p, _)| p.position.map(f64::from)).collect()
    };
    let (on_part, on_copy) = (points(part), points(copy));
    assert!(!on_part.is_empty());
    assert_eq!(on_copy.len(), on_part.len(), "the copy is held by as many supports");
    for p in &on_part {
        // The part was lifted with the copy: the same turn and move apply.
        let q = place.apply(*p);
        assert!(
            on_copy.iter().any(|c| (0..3).all(|k| (c[k] - q[k]).abs() < 1e-3)),
            "no support on the copy where the part has one at {p:?}"
        );
    }
}
