// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
use super::*;

#[test]
fn a_parts_tier_is_kept_in_its_comment() {
    let mut scene = sc_scene::Scene::new();
    let mesh = std::sync::Arc::new(sc_mesh_fixtures::unit_cube_mesh());
    let id = scene.add_leaf(None, Default::default(), sc_scene::LeafPayload::Mesh(mesh)).unwrap();
    scene.add_root(id).unwrap();
    assert_eq!(tier_of(&scene, id), 1, "the plate's tier by default");
    let named = sc_scene::SceneMetadata { name: Some("Spacer".into()), comment: Some("from the file".into()) };
    scene.set_node_meta(id, with_tier(Some(&named), 3)).unwrap();
    assert_eq!(tier_of(&scene, id), 3);
    let meta = scene.node(id).unwrap().meta.clone().unwrap();
    assert_eq!(meta.comment.as_deref(), Some("from the file\nsleptic:tier 3"));
    // Moving it again replaces the line; back to tier 1 takes it out.
    assert_eq!(with_tier(Some(&meta), 2).unwrap().comment.as_deref(), Some("from the file\nsleptic:tier 2"));
    assert_eq!(with_tier(Some(&meta), 1), Some(named));
    assert_eq!(with_tier(None, 1), None);
}

/// The triangles of a box from `lo` to `hi`, faces turned outward.
fn cuboid(lo: [f64; 3], hi: [f64; 3]) -> Vec<[Vertex; 3]> {
    let v = |i: usize| {
        Vertex::new([
            (if i & 1 == 0 { lo[0] } else { hi[0] }) as f32,
            (if i & 2 == 0 { lo[1] } else { hi[1] }) as f32,
            (if i & 4 == 0 { lo[2] } else { hi[2] }) as f32,
        ])
    };
    let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    quads.iter().flat_map(|q| [[v(q[0]), v(q[1]), v(q[2])], [v(q[0]), v(q[2]), v(q[3])]]).collect()
}

/// The raft's thickness in the fixtures, mm.
const RAFT: f64 = 1.0;
/// The plate the fixtures stand on, mm.
const PLATE: [f64; 2] = [120.0, 120.0];

/// A piece of a prepared plate: a raft, or something standing on one.
struct Piece {
    raft: bool,
    tris: Vec<[Vertex; 3]>,
}

/// One prepared part, as boxes: a raft 1.5 mm wider than the part all
/// round, four 1 mm pillars 4 mm tall, and the part `size` mm square and
/// `height` mm tall on them, its corner at (x, y).
fn prepared_part(x: f64, y: f64, size: f64, height: f64) -> Vec<Piece> {
    let mut pieces = vec![Piece { raft: true, tris: cuboid([x - 1.5, y - 1.5, 0.0], [x + size + 1.5, y + size + 1.5, RAFT]) }];
    for (px, py) in [(x + 1.0, y + 1.0), (x + size - 2.0, y + 1.0), (x + 1.0, y + size - 2.0), (x + size - 2.0, y + size - 2.0)] {
        pieces.push(Piece { raft: false, tris: cuboid([px, py, RAFT], [px + 1.0, py + 1.0, RAFT + 4.0]) });
    }
    pieces.push(Piece { raft: false, tris: cuboid([x, y, RAFT + 4.0], [x + size, y + size, RAFT + 4.0 + height]) });
    pieces
}

/// A prepared plate: `n` x `m` parts `size` mm square, `aisle` mm apart,
/// centred.
fn prepared_plate(n: usize, m: usize, size: f64, aisle: f64, height: f64) -> Vec<Piece> {
    let pitch = size + aisle;
    let (x0, y0) = (-(n as f64) * pitch / 2.0 + aisle / 2.0, -(m as f64) * pitch / 2.0 + aisle / 2.0);
    (0..n)
        .flat_map(|i| (0..m).map(move |j| (i, j)))
        .flat_map(|(i, j)| prepared_part(x0 + i as f64 * pitch, y0 + j as f64 * pitch, size, height))
        .collect()
}

fn all(pieces: &[Piece]) -> Vec<[Vertex; 3]> {
    pieces.iter().flat_map(|p| p.tris.iter()).copied().collect()
}

fn mesh(tris: &[[Vertex; 3]]) -> IndexedMesh {
    let soup: Vec<sc_mesh_core::Triangle> =
        tris.iter().map(|t| sc_mesh_core::Triangle::new(sc_mesh_core::Normal::new([0.0, 0.0, 1.0]), *t)).collect();
    sc_mesh_core::indexed_mesh_from_soup(None, soup, usize::MAX).unwrap()
}

fn raised(tris: &[[Vertex; 3]], dz: f64) -> Vec<[Vertex; 3]> {
    tris.iter().map(|t| t.map(|v| Vertex::new([v[0], v[1], v[2] + dz as f32]))).collect()
}

/// The plate and its trays: tier 1 whole, each tier above without rafts
/// (its platform takes their place), and the scaffold.
fn stacked(plate: &[Piece], layout: &StackLayout, tiers: u32, s: &ScaffoldSettings) -> Vec<IndexedMesh> {
    let mut meshes: Vec<IndexedMesh> = plate.iter().map(|p| mesh(&p.tris)).collect();
    for t in 2..=tiers {
        meshes.extend(plate.iter().filter(|p| !p.raft).map(|p| mesh(&raised(&p.tris, layout.offset_mm(t)))));
    }
    meshes.extend(layout.meshes(tiers, s).unwrap());
    meshes
}

/// `meshes` sliced together 0.05 mm at a time on a plate `half` mm either
/// way at 0.05 mm pixels: their islands (as text) and the largest lit area
/// of a layer more than 2 mm up, square mm (lower layers grip the plate and
/// peel no part off it).
fn slice(meshes: &[IndexedMesh], half: f32) -> (Vec<String>, f64) {
    use sc_mesh_core::transform::Transform3D;
    use sc_print_primitives::{AaLevel, BuildVolume, Mirror, PixelResolution};
    use sc_sl1cer::profile::*;
    let mut scene = sc_scene::Scene::new();
    let mut height = 0.0f32;
    for m in meshes {
        height = m.vertices.iter().map(|v| v[2]).fold(height, f32::max);
        let leaf = scene
            .add_leaf(None, Transform3D::Identity, sc_scene::LeafPayload::Mesh(std::sync::Arc::new(m.clone())))
            .unwrap();
        scene.add_root(leaf).unwrap();
    }
    let side = 2.0 * half;
    let pixels = (side / 0.05) as u32;
    let profile = SliceProfile::new(
        BuildVolume::new(f64::from(side), f64::from(side), f64::from(height) + 2.0).unwrap(),
        PixelResolution::new(pixels, pixels).unwrap(),
        LayerSchedule::uniform(0.05, 0.05, (height / 0.05).ceil() as u32 + 2).unwrap(),
        Mirror { x: false, y: false },
        AaLevel::Off,
        PackingMode::None,
    );
    let stack = sc_sl1cer::contour::merge_stacks(
        sc_sl1cer::api::slice_scene(&scene, &profile).unwrap().into_iter().map(|l| l.into_stack()).collect(),
    )
    .unwrap();
    let islands = sc_print_job::find_islands(&stack, &profile).iter().map(|i| format!("{i:?}")).collect();
    let largest = stack
        .layers()
        .iter()
        .skip(40)
        .map(|layer| {
            layer
                .polygons()
                .iter()
                .map(|p| p.outer().signed_area() + p.holes().iter().map(|h| h.signed_area()).sum::<f64>())
                .sum::<f64>()
        })
        .fold(0.0, f64::max);
    (islands, largest)
}

/// Aisles a leg fits down, with the half millimetre the leg search needs.
fn aisle(s: &ScaffoldSettings) -> f64 {
    s.aisle_mm() + 0.5
}

/// Three tiers print as one: no islands anywhere (each tray's platform is
/// held by spokes, every spoke grows out of a leg at no more than 45
/// degrees, every leg out of the plate or the tray below), and no layer up
/// off the plate lights more than the plate's own largest one: a platform
/// is far lighter than the rafts it replaces.
#[test]
fn three_tiers_print_without_islands() {
    let s = ScaffoldSettings::default();
    let plate = prepared_plate(2, 2, 12.0, aisle(&s), 10.0);
    let layout = layout_stack(&all(&plate), &[], RAFT, PLATE, &s).unwrap();
    // The plate alone, its rafts lifted off the plate to be counted too.
    let lifted: Vec<IndexedMesh> = plate.iter().map(|p| mesh(&raised(&p.tris, 3.0))).collect();
    let (_, plate_alone) = slice(&lifted, 30.0);
    let (islands, largest) = slice(&stacked(&plate, &layout, 3, &s), 30.0);
    assert!(islands.is_empty(), "{} islands, first {:?}", islands.len(), islands.first());
    assert!(largest <= plate_alone * 1.05, "largest layer {largest:.0} square mm against the plate's {plate_alone:.0}");
}

/// Every point of a platform is held within 3 mm (a spoke's end or a leg):
/// a platform is a flat overhang, held like one.
#[test]
fn every_platform_is_held_every_few_mm() {
    let s = ScaffoldSettings::default();
    let layout = layout_stack(&all(&prepared_plate(3, 3, 12.0, aisle(&s), 10.0)), &[], RAFT, PLATE, &s).unwrap();
    let held: Vec<[f64; 2]> = layout.points.iter().map(|p| p.0).chain(layout.legs.iter().copied()).collect();
    let nearest = |q: [f64; 2]| held.iter().map(|h| (h[0] - q[0]).hypot(h[1] - q[1])).fold(f64::INFINITY, f64::min);
    let mut samples: Vec<[f64; 2]> = Vec::new();
    for &(c, r) in &layout.pads {
        samples.extend((0..16).map(|k| {
            let a = f64::from(k) * std::f64::consts::TAU / 16.0;
            [c[0] + r * a.cos(), c[1] + r * a.sin()]
        }));
    }
    for &(a, b) in &layout.struts {
        let (pa, pb) = (layout.pads[a].0, layout.pads[b].0);
        let len = (pb[0] - pa[0]).hypot(pb[1] - pa[1]);
        let n = (len / 0.5).ceil().max(1.0) as usize;
        samples.extend((0..=n).map(|k| {
            let t = k as f64 / n as f64;
            [pa[0] + (pb[0] - pa[0]) * t, pa[1] + (pb[1] - pa[1]) * t]
        }));
    }
    for q in samples {
        assert!(nearest(q) <= 3.0, "{q:?} is {:.2} mm from anything holding it", nearest(q));
    }
    // And each point off a leg really has a spoke ending under it, in every
    // tray (the platform touching its legs alone would pass the rest).
    for tier in [2, 3] {
        let bottom = layout.base_mm + layout.offset_mm(tier) + layout.platform_mm[0] + 0.05;
        let ends: Vec<[f64; 2]> = layout
            .tray(tier, &s)
            .unwrap()
            .iter()
            .skip(1 + layout.legs.len())
            .map(|m| {
                let top: Vec<&Vertex> = m.vertices.iter().filter(|v| (f64::from(v[2]) - bottom).abs() < 0.6).collect();
                let n = top.len() as f64;
                [top.iter().map(|v| f64::from(v[0])).sum::<f64>() / n, top.iter().map(|v| f64::from(v[1])).sum::<f64>() / n]
            })
            .collect();
        for &(p, _, r) in &layout.points {
            if r > s.leg_diameter_mm / 2.0 {
                assert!(ends.iter().any(|e| (e[0] - p[0]).hypot(e[1] - p[1]) < 0.1), "tier {tier}: no spoke under {p:?}");
            }
        }
    }
}

/// The trays come apart: where a tray meets the one below, it is only by
/// its legs' necks (each the neck's width, on a pad of the platform below),
/// so it snaps off and lifts away whole. The second tier's legs stand on
/// the plate with wide feet. A neck is the narrowest place between two
/// trays, so a tray breaks off right at the pad (R364): the pad under it is
/// wider, and the leg is its full width just above.
#[test]
fn trays_meet_the_tray_below_only_at_leg_necks() {
    let s = ScaffoldSettings::default();
    let layout = layout_stack(&all(&prepared_plate(2, 2, 12.0, aisle(&s), 10.0)), &[], RAFT, PLATE, &s).unwrap();
    for tier in 2..=4u32 {
        let below = if tier == 2 { layout.base_mm } else { layout.base_mm + layout.offset_mm(tier - 1) + layout.platform_mm[1] };
        let mut feet = 0;
        for m in layout.tray(tier, &s).unwrap() {
            let low = m.vertices.iter().map(|v| f64::from(v[2])).fold(f64::INFINITY, f64::min);
            if low > below + 1e-3 {
                continue;
            }
            feet += 1;
            assert!((low - below).abs() < 1e-3, "tier {tier}: reaches {low:.3} under {below:.3}");
            let bottom: Vec<[f64; 2]> =
                m.vertices.iter().filter(|v| f64::from(v[2]) < below + 1e-3).map(|v| [f64::from(v[0]), f64::from(v[1])]).collect();
            let width = if tier == 2 { s.foot_diameter_mm } else { s.neck_diameter_mm } / 2.0;
            let leg = layout.legs.iter().find(|c| bottom.iter().all(|p| ((p[0] - c[0]).hypot(p[1] - c[1]) - width).abs() < 1e-3));
            let Some(c) = leg else {
                panic!("tier {tier}: something but a leg's {width} mm foot touches below");
            };
            if tier > 2 {
                assert!(s.neck_diameter_mm < s.leg_diameter_mm, "a neck is narrower than its leg");
                let pad = layout.pads.iter().find(|(p, _)| (p[0] - c[0]).hypot(p[1] - c[1]) < 1e-9).map(|p| p.1);
                assert!(pad.is_some_and(|r| r >= width + 1.0), "tier {tier}: the neck stands on a wider pad");
                let above = m
                    .vertices
                    .iter()
                    .filter(|v| f64::from(v[2]) > below + 1.0)
                    .map(|v| (f64::from(v[0]) - c[0]).hypot(f64::from(v[1]) - c[1]))
                    .fold(f64::INFINITY, f64::min);
                assert!(above >= s.leg_diameter_mm / 2.0 - 1e-3, "tier {tier}: the leg narrows to {above:.2} mm above its neck");
            }
        }
        assert_eq!(feet, layout.legs.len(), "tier {tier}");
    }
}

/// The legs stand in the aisles, clear of every part and support by the
/// clearance (rafts may be stood on); every spoke passes over the tier below
/// with the clearance to spare; and the tiers stand a tier's height, the
/// clearance and the longest spoke apart.
#[test]
fn the_scaffold_keeps_clear_of_every_tier() {
    let s = ScaffoldSettings::default();
    let tier = all(&prepared_plate(3, 3, 12.0, aisle(&s), 10.0));
    let layout = layout_stack(&tier, &[], RAFT, PLATE, &s).unwrap();
    let obstacles = Obstacles::new(&tier, RAFT);
    let room = s.foot_diameter_mm / 2.0 + s.clearance_mm;
    for c in &layout.legs {
        assert!(obstacles.clear(*c, room - 1e-6), "leg at {c:?} too close to a part");
    }
    // The tier's own height, from its triangles (not the layout's word).
    let zs = || tier.iter().flatten().map(|v| f64::from(v[2]));
    let height = zs().fold(f64::NEG_INFINITY, f64::max) - zs().fold(f64::INFINITY, f64::min);
    assert!((layout.top_mm - layout.base_mm - height).abs() < 1e-6);
    let reach = layout.leg_reach.iter().copied().fold(0.0, f64::max);
    let sag = s.spoke_diameter_mm / 2.0 * std::f64::consts::SQRT_2;
    assert!((layout.step_mm - (height - layout.platform_mm[0] + s.clearance_mm + sag + reach)).abs() < 1e-9);
    for m in layout.meshes(3, &s).unwrap() {
        for v in &m.vertices {
            let p = [f64::from(v[0]), f64::from(v[1])];
            if obstacles.clear(p, s.clearance_mm - 0.01) {
                continue;
            }
            // Over a part or support: only above its tier's top (a spoke), or
            // within the platform of the tier above.
            let local = (f64::from(v[2]) - layout.base_mm).rem_euclid(layout.step_mm);
            assert!(
                local >= height + s.clearance_mm - 0.01 || local <= RAFT + 0.06,
                "scaffold at {v:?} crowds a part ({local:.2} mm into its tier)"
            );
        }
    }
}

/// Legs stand on the plate between the parts: parts packed edge to edge
/// over the whole plate leave nowhere; a part too wide for any spoke to
/// reach its middle is out of reach.
#[test]
fn stacking_needs_room_for_legs_within_reach() {
    let s = ScaffoldSettings::default();
    let packed = all(&prepared_plate(3, 3, 12.0, 0.5, 10.0));
    // 3 x 12.5 mm with the rafts' 1.5 mm: a 40 mm plate holds nothing more.
    assert_eq!(layout_stack(&packed, &[], RAFT, [40.0, 40.0], &s).unwrap_err(), ScaffoldError::NoRoomForPosts);
    let ringed = layout_stack(&packed, &[], RAFT, PLATE, &s).unwrap();
    for p in &ringed.legs {
        assert!(p[0].abs().max(p[1].abs()) > 18.0, "a leg among packed parts at {p:?}");
        assert!(p[0].abs() + s.foot_diameter_mm / 2.0 <= PLATE[0] / 2.0, "leg {p:?} off the plate");
    }
    // One 60 mm part standing on a pillar in its middle, 30+ mm from any
    // leg (a part's corners alone are within reach of the aisle).
    let mut wide = cuboid([-31.5, -31.5, 0.0], [31.5, 31.5, RAFT]);
    wide.extend(cuboid([-0.5, -0.5, RAFT], [0.5, 0.5, RAFT + 4.0]));
    wide.extend(cuboid([-30.0, -30.0, RAFT + 4.0], [30.0, 30.0, RAFT + 14.0]));
    match layout_stack(&wide, &[], RAFT, [120.0, 120.0], &s) {
        Err(ScaffoldError::OutOfReach { needed_mm }) => assert!(needed_mm > s.max_reach_mm, "{needed_mm}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(layout_stack(&[], &[], RAFT, PLATE, &s).unwrap_err(), ScaffoldError::InvalidInput);
}

/// Legs and spokes never hang flatter than 45 degrees (R91); the platform's
/// underside is a flat overhang held every few mm (the test above).
#[test]
fn legs_and_spokes_never_hang_flatter_than_45_degrees() {
    let s = ScaffoldSettings::default();
    let layout = layout_stack(&all(&prepared_plate(2, 2, 12.0, aisle(&s), 10.0)), &[], RAFT, PLATE, &s).unwrap();
    for tier in [2, 3] {
        let foot = if tier == 2 { layout.base_mm } else { layout.base_mm + layout.offset_mm(tier - 1) + RAFT };
        // The first mesh of a tray is its platform.
        let inside_a_leg = |t: &[[f64; 3]; 3]| {
            layout.legs.iter().any(|c| t.iter().all(|p| (p[0] - c[0]).hypot(p[1] - c[1]) <= s.leg_diameter_mm / 2.0 + 1e-3))
        };
        for m in layout.tray(tier, &s).unwrap().iter().skip(1) {
            for f in &m.faces {
                let [a, b, c] = f.vertices.map(|i| m.vertices[usize::from(i)].coords().map(f64::from));
                if inside_a_leg(&[a, b, c]) {
                    continue; // a spoke's end, buried in its leg
                }
                let (u, v) = ([b[0] - a[0], b[1] - a[1], b[2] - a[2]], [c[0] - a[0], c[1] - a[1], c[2] - a[2]]);
                let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
                let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
                let lowest = a[2].min(b[2]).min(c[2]);
                let flat_on_foot = (lowest - foot).abs() < 1e-3 && (a[2] - b[2]).abs() + (b[2] - c[2]).abs() < 1e-6;
                if len < 1e-12 || flat_on_foot {
                    continue; // a leg's bottom face, on what it stands on
                }
                assert!(n[2] / len >= -0.72, "tier {tier}: a face hangs flat at z {lowest:.2}: {a:?} {b:?} {c:?}");
            }
        }
    }
}

/// The maintainer: it must work on every printer. For every bundled
/// printer, a plate filled with prepared 15 mm parts stacks, at least two
/// tiers deep on any printer taller than two tiers, with every leg on the
/// plate and the top tier under the printer's height.
#[test]
fn every_printer_stacks_a_full_plate() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/profiles");
    let s = ScaffoldSettings::default();
    let ids = sc_print_profiles::library::list_printer_ids(&root).unwrap();
    assert!(ids.len() > 10, "{} printers", ids.len());
    let gap = aisle(&s);
    let pitch = 15.0 + gap;
    for id in ids {
        let printer = sc_print_profiles::load_printer_profile_from_library(&root, &id).unwrap();
        let volume = printer.hardware.build_volume();
        let (w, d, h) = (volume.x_mm(), volume.y_mm(), volume.z_mm());
        let (n, m) = (((w - gap) / pitch).floor() as usize, ((d - gap) / pitch).floor() as usize);
        assert!(n >= 1 && m >= 1, "{id}: no 15 mm part fits");
        let layout =
            layout_stack(&all(&prepared_plate(n, m, 15.0, gap, 12.0)), &[], RAFT, [w, d], &s).unwrap_or_else(|e| panic!("{id}: {e}"));
        let tiers = layout.tiers_that_fit(h);
        if h >= layout.top_mm + layout.step_mm {
            assert!(tiers >= 2, "{id}: {tiers} tiers in {h} mm");
        }
        assert!(layout.top_mm + layout.offset_mm(tiers) <= h, "{id}: {tiers} tiers overflow {h} mm");
        for c in &layout.legs {
            assert!(c[0].abs() <= w / 2.0 && c[1].abs() <= d / 2.0, "{id}: leg {c:?} off the plate");
        }
    }
}

/// On a scene: the tier-1 leaves but the rafts are copied up a step per
/// tier, as many tiers as fit; leaves already raised and an earlier
/// scaffold are left out, so planning again gives the same stack.
#[test]
fn a_plate_stacks_its_own_leaves() {
    let s = ScaffoldSettings::default();
    let mut scene = sc_scene::Scene::new();
    let mut add = |tris: &[[Vertex; 3]], comment: Option<&str>| {
        let meta = comment.map(|c| sc_scene::SceneMetadata { name: None, comment: Some(c.into()) });
        let id = scene
            .add_leaf(meta, Default::default(), sc_scene::LeafPayload::Mesh(std::sync::Arc::new(mesh(tris))))
            .unwrap();
        scene.add_root(id).unwrap();
        id
    };
    let plate = prepared_plate(2, 2, 12.0, aisle(&s), 10.0);
    let mut above = 0;
    for (k, piece) in plate.iter().enumerate() {
        // Every sixth box is a part, the rest its raft and pillars.
        add(&piece.tris, (k % 6 != 5).then_some("sc-generated-support"));
        above += usize::from(!piece.raft);
    }
    let volume = [PLATE[0], PLATE[1], 80.0];
    let plan = plan_stack(&scene, RAFT, volume, None, &s).unwrap();
    let fit = plan.layout.tiers_that_fit(80.0);
    assert!(fit >= 2);
    assert_eq!(plan.tiers, fit);
    assert_eq!(plan.copies.len(), above * (fit as usize - 1), "rafts are not copied");
    assert!(plan.copies.iter().all(|&(_, t, dz)| (dz - plan.layout.offset_mm(t)).abs() < 1e-9 && t >= 2));
    assert_eq!(plan.trays.iter().map(|t| t.0).collect::<Vec<_>>(), (2..=fit).collect::<Vec<_>>(), "one mesh per tray");
    assert_eq!(plan.parts_per_tier, 4);
    // A copy already raised and an earlier scaffold change nothing.
    let mut again = scene.clone();
    for meta in [with_tier(None, 2), Some(sc_scene::SceneMetadata { name: None, comment: Some(SCAFFOLD_TAG.into()) })] {
        let id = again
            .add_leaf(meta, Default::default(), sc_scene::LeafPayload::Mesh(std::sync::Arc::new(mesh(&cuboid([0.0; 3], [1.0; 3])))))
            .unwrap();
        again.add_root(id).unwrap();
    }
    let replanned = plan_stack(&again, RAFT, volume, Some(2), &s).unwrap();
    assert_eq!(replanned.tiers, 2);
    assert_eq!(replanned.copies.len(), above);
    assert!((replanned.layout.step_mm - plan.layout.step_mm).abs() < 1e-9);
}

/// The spokes may reach a little past what the aisles force, so a leg
/// serves a stretch of aisle: aiming only for the forced reach put a leg
/// every few mm beside the parts. On 20 half-size Benchys (M7 Pro) the
/// trays took 73 legs each with no slack, 29 with 4 mm, 25 with 8 mm (and
/// more resin in longer spokes, the stack 16 mm taller): 4 mm it is. These
/// boxes stand on pillars at their corners, close to the aisles, so the
/// slack saves less: 27 legs to 24.
#[test]
fn a_little_more_reach_means_fewer_legs() {
    let s = ScaffoldSettings::default();
    let tier = all(&prepared_plate(3, 3, 15.0, aisle(&s), 12.0));
    let slack = layout_stack(&tier, &[], RAFT, PLATE, &s).unwrap();
    let tight = layout_stack(&tier, &[], RAFT, PLATE, &ScaffoldSettings { reach_slack_mm: 0.0, ..s }).unwrap();
    assert!(slack.legs.len() < tight.legs.len(), "{} legs with slack, {} without", slack.legs.len(), tight.legs.len());
    assert!(slack.step_mm - tight.step_mm <= s.reach_slack_mm + 1e-9);
}

/// An upright wall has no area in plan; a point in line with it but well
/// away is not inside it (it read as 0 mm away, R360).
#[test]
fn a_wall_seen_from_above_is_only_its_edge() {
    let wall = [[13.6, 25.6], [25.6, 25.6], [25.6, 25.6]];
    assert!((distance_to_triangle([29.1, 25.6], &wall) - 3.5).abs() < 1e-9);
    assert!(distance_to_triangle([20.0, 25.6], &wall) < 1e-9);
    let flat = [[0.0, 0.0], [4.0, 0.0], [0.0, 4.0]];
    assert_eq!(distance_to_triangle([1.0, 1.0], &flat), 0.0);
    assert!((distance_to_triangle([-2.0, 1.0], &flat) - 2.0).abs() < 1e-9);
}

/// Reads a binary STL's triangles.
fn read_stl(path: &std::path::Path) -> Vec<[Vertex; 3]> {
    let data = std::fs::read(path).unwrap();
    let count = u32::from_le_bytes(data[80..84].try_into().unwrap()) as usize;
    (0..count)
        .map(|k| {
            let at = 84 + k * 50 + 12;
            let f = |i: usize| f32::from_le_bytes(data[at + 4 * i..at + 4 * i + 4].try_into().unwrap());
            [0, 1, 2].map(|v| Vertex::new([f(3 * v), f(3 * v + 1), f(3 * v + 2)]))
        })
        .collect()
}

fn write_stl(path: &std::path::Path, tris: &mut dyn Iterator<Item = [Vertex; 3]>) {
    let tris: Vec<[Vertex; 3]> = tris.collect();
    let mut out = vec![0u8; 80];
    out.extend((tris.len() as u32).to_le_bytes());
    for t in tris {
        out.extend([0u8; 12]);
        for p in t {
            for c in p.coords() {
                out.extend(c.to_le_bytes());
            }
        }
        out.extend([0u8; 2]);
    }
    std::fs::write(path, out).unwrap();
}

fn volume_ml(tris: &mut dyn Iterator<Item = [Vertex; 3]>) -> f64 {
    tris.map(|t| {
        let [a, b, c] = t.map(|v| v.coords().map(f64::from));
        (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0]) + a[2] * (b[0] * c[1] - b[1] * c[0])) / 6.0
    })
    .sum::<f64>()
        / 1000.0
}

fn faces(meshes: &[IndexedMesh]) -> impl Iterator<Item = [Vertex; 3]> + '_ {
    meshes.iter().flat_map(|m| m.faces.iter().map(|f| f.vertices.map(|i| m.vertices[usize::from(i)])))
}

/// A plate of a supported model stacked, for a look: reads the model,
/// columns and raft exported by the prepare benchmark (`SLEPTIC_BENCH_EXPORT`,
/// files `<variant>_model_<name>`, `_columns_`, `_raft_`) from
/// `SLEPTIC_STACK_IN` (`dir|variant|name`), fills a plate `SLEPTIC_STACK_PLATE`
/// (`w,d,h` mm) with copies in a grid leaving leg-wide aisles, stacks as many
/// tiers as fit, and writes parts.stl, supports.stl and scaffold.stl into
/// `SLEPTIC_SCAFFOLD_OUT`, with the resin each takes. `SLEPTIC_STACK_EXPLODE`
/// (mm) lifts each tier that much more than the one below, to show the
/// trays apart.
#[test]
#[ignore = "writes files for a look by eye"]
fn write_a_stacked_model_for_a_look() {
    let (Ok(input), Ok(out), Ok(plate)) =
        (std::env::var("SLEPTIC_STACK_IN"), std::env::var("SLEPTIC_SCAFFOLD_OUT"), std::env::var("SLEPTIC_STACK_PLATE"))
    else {
        return;
    };
    let parts: Vec<&str> = input.split('|').collect();
    let [dir, variant, name] = [parts[0], parts[1], parts[2]];
    let volume: Vec<f64> = plate.split(',').map(|v| v.parse().unwrap()).collect();
    let file = |tag: &str| std::path::Path::new(dir).join(format!("{variant}_{tag}{name}"));
    let model = read_stl(&file("model_"));
    let columns = read_stl(&file("columns_"));
    let raft = read_stl(&file("raft_"));
    // The raft's top: the platform takes its place in the trays.
    let floor = raft.iter().flatten().map(|v| f64::from(v[2])).fold(0.0, f64::max);
    let unit: Vec<[Vertex; 3]> = model.iter().chain(&columns).chain(&raft).copied().collect();
    let (lo, hi) = unit.iter().flatten().fold(([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]), |(lo, hi), v| {
        ([lo[0].min(f64::from(v[0])), lo[1].min(f64::from(v[1]))], [hi[0].max(f64::from(v[0])), hi[1].max(f64::from(v[1]))])
    });
    let s = ScaffoldSettings::default();
    let gap = aisle(&s);
    let size = [hi[0] - lo[0], hi[1] - lo[1]];
    let (n, m) = (((volume[0] - gap) / (size[0] + gap)).floor() as usize, ((volume[1] - gap) / (size[1] + gap)).floor() as usize);
    let shift = |tris: &[[Vertex; 3]], d: [f64; 3]| -> Vec<[Vertex; 3]> {
        tris.iter()
            .map(|t| t.map(|v| Vertex::new([v[0] + d[0] as f32, v[1] + d[1] as f32, v[2] + d[2] as f32])))
            .collect()
    };
    let mut cells = Vec::new();
    for i in 0..n {
        for j in 0..m {
            let x = -(n as f64) * (size[0] + gap) / 2.0 + gap / 2.0 + i as f64 * (size[0] + gap) - lo[0];
            let y = -(m as f64) * (size[1] + gap) / 2.0 + gap / 2.0 + j as f64 * (size[1] + gap) - lo[1];
            cells.push([x, y]);
        }
    }
    let held: Vec<[Vertex; 3]> = columns.iter().chain(&raft).copied().collect();
    let tier_supports: Vec<[Vertex; 3]> = cells.iter().flat_map(|c| shift(&held, [c[0], c[1], 0.0])).collect();
    let tier_parts: Vec<[Vertex; 3]> = cells.iter().flat_map(|c| shift(&model, [c[0], c[1], 0.0])).collect();
    let layout = layout_stack(&tier_supports, &tier_parts, floor, [volume[0], volume[1]], &s).unwrap();
    let tiers = layout.tiers_that_fit(volume[2]);
    let scaffold = layout.meshes(tiers, &s).unwrap();
    let explode: f64 = std::env::var("SLEPTIC_STACK_EXPLODE").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let lift = |t: u32| f64::from(t - 1) * explode;
    let every = |tris: &[[Vertex; 3]], to: u32| -> Vec<[Vertex; 3]> {
        let mut out = Vec::new();
        for t in 1..=to {
            for c in &cells {
                out.extend(shift(tris, [c[0], c[1], layout.offset_mm(t) + lift(t)]));
            }
        }
        out
    };
    let trays: Vec<[Vertex; 3]> = (2..=tiers)
        .flat_map(|t| {
            let meshes = layout.tray(t, &s).unwrap();
            shift(&faces(&meshes).collect::<Vec<_>>(), [0.0, 0.0, lift(t)])
        })
        .collect();
    let path = std::path::Path::new(&out);
    // Rafts in tier 1 only: the trays stand on their platforms.
    let supports: Vec<[Vertex; 3]> = every(&columns, tiers).into_iter().chain(every(&raft, 1)).collect();
    write_stl(&path.join("parts.stl"), &mut every(&model, tiers).into_iter());
    write_stl(&path.join("supports.stl"), &mut supports.into_iter());
    write_stl(&path.join("scaffold.stl"), &mut trays.into_iter());
    let count = (n * m) as f64 * f64::from(tiers);
    eprintln!(
        "resin: parts {:.0} mL, their supports {:.0} mL and tier-1 rafts {:.0} mL, trays {:.0} mL (platforms {:.0}, legs and spokes {:.0})",
        volume_ml(&mut model.iter().copied()) * count,
        volume_ml(&mut columns.iter().copied()) * count,
        volume_ml(&mut raft.iter().copied()) * (n * m) as f64,
        volume_ml(&mut faces(&scaffold)),
        (2..=tiers).map(|t| volume_ml(&mut faces(&layout.tray(t, &s).unwrap()[..1]))).sum::<f64>(),
        (2..=tiers).map(|t| volume_ml(&mut faces(&layout.tray(t, &s).unwrap()[1..]))).sum::<f64>(),
    );
    eprintln!(
        "{n} x {m} per tier, {tiers} tiers = {} parts; tier {:.1} mm, step {:.1} mm, top {:.1} of {} mm; legs per tray {}, spokes per tray {}, longest spoke reach {:.1} mm, floor {floor:.2}, tips per part {}",
        n * m * tiers as usize,
        layout.top_mm - layout.base_mm,
        layout.step_mm,
        layout.top_mm + layout.offset_mm(tiers),
        volume[2],
        layout.legs.len(),
        layout.points.iter().filter(|p| p.2 > s.leg_diameter_mm / 2.0).count(),
        layout.leg_reach.iter().copied().fold(0.0, f64::max),
        layout.tips.len() / (n * m),
    );
}

/// Parts standing right on the plate (a Benchy upright on its flat bottom,
/// Functional's pose for it) are not printed onto their trays: each copy
/// stands on breakaway tips a tip's height above the platform, so it snaps
/// off; the supports' feet stand on stilts at the same height; and three
/// tiers still print with no islands.
#[test]
fn parts_on_the_plate_stand_on_tips_in_their_trays() {
    let s = ScaffoldSettings::default();
    let gap = aisle(&s);
    let pitch = 12.0 + gap;
    // 2 x 2 blocks right on the plate, each with a pillar support beside it
    // holding a ledge (a support standing on the plate, no raft).
    // Each box is a mesh of its own: block and ledge share an edge.
    let mut plate: Vec<Piece> = Vec::new();
    let (mut parts, mut supports) = (Vec::new(), Vec::new());
    for i in 0..2 {
        for j in 0..2 {
            let (x, y) = (-pitch + gap / 2.0 + i as f64 * pitch, -pitch + gap / 2.0 + j as f64 * pitch);
            for tris in [cuboid([x, y, 0.0], [x + 10.0, y + 12.0, 10.0]), cuboid([x + 10.0, y, 8.0], [x + 12.0, y + 12.0, 10.0])] {
                parts.extend(tris.iter().copied());
                plate.push(Piece { raft: false, tris });
            }
            let tris = cuboid([x + 10.5, y + 5.5, 0.0], [x + 11.5, y + 6.5, 8.0]);
            supports.extend(tris.iter().copied());
            plate.push(Piece { raft: false, tris });
        }
    }
    let layout = layout_stack(&supports, &parts, 0.0, PLATE, &s).unwrap();
    assert_eq!(layout.lift_mm, s.tip_height_mm);
    assert!((layout.platform_mm[1] - (-s.tip_height_mm)).abs() < 1e-9, "{:?}", layout.platform_mm);
    assert_eq!(layout.part_pads.len(), 4);
    assert_eq!(layout.stilts.len(), 4, "one under each support's foot");
    // A tip in the middle of each cell of at most 4 x 4 mm on a 10 x 12 mm
    // bottom: 3 x 3 under every copy alike, none on the bottom's edge, and
    // every point of a bottom within half a cell's diagonal of a tip.
    assert_eq!(layout.tips.len(), 4 * 9, "{:?}", layout.tips);
    for i in 0..2 {
        for j in 0..2 {
            let (x, y) = (-pitch + gap / 2.0 + i as f64 * pitch, -pitch + gap / 2.0 + j as f64 * pitch);
            let under: Vec<&[f64; 2]> =
                layout.tips.iter().filter(|t| t[0] > x && t[0] < x + 10.0 && t[1] > y && t[1] < y + 12.0).collect();
            assert_eq!(under.len(), 9);
            assert!(under.iter().all(|t| t[0] - x >= 0.5 && x + 10.0 - t[0] >= 0.5 && t[1] - y >= 0.5 && y + 12.0 - t[1] >= 0.5));
            for a in 0..=20 {
                for b in 0..=24 {
                    let p = [x + f64::from(a) * 0.5, y + f64::from(b) * 0.5];
                    let near = under.iter().map(|t| (t[0] - p[0]).hypot(t[1] - p[1])).fold(f64::INFINITY, f64::min);
                    assert!(near <= s.tip_spacing_mm / std::f64::consts::SQRT_2 + 1e-9, "{p:?} is {near:.2} mm from a tip");
                }
            }
        }
    }
    // Where a copy's bottom stands, nothing but tips touches it.
    for tier in [2, 3] {
        let stand = layout.base_mm + layout.offset_mm(tier);
        for m in layout.tray(tier, &s).unwrap() {
            for v in m.vertices.iter().filter(|v| (f64::from(v[2]) - stand).abs() < 0.2) {
                let p = [f64::from(v[0]), f64::from(v[1])];
                let on_tip = layout.tips.iter().any(|t| (t[0] - p[0]).hypot(t[1] - p[1]) <= s.tip_contact_diameter_mm / 2.0 + 1e-3);
                let on_stilt = layout.stilts.iter().any(|(c, r)| (c[0] - p[0]).hypot(c[1] - p[1]) <= r + 1e-3);
                assert!(on_tip || on_stilt, "tier {tier}: {v:?} touches a part's bottom");
            }
        }
    }
    let (islands, _) = slice(&stacked(&plate, &layout, 3, &s), 30.0);
    assert!(islands.is_empty(), "{} islands, first {:?}", islands.len(), islands.first());
}

/// A tray is stiffer than the raft it replaces (R364): at least
/// `platform_thickness_mm` (2 mm) thick where the raft was 1 mm, grown
/// downward so the parts still stand where their rafts held them.
#[test]
fn a_tray_is_thicker_than_a_thin_raft() {
    let s = ScaffoldSettings::default();
    assert!(s.platform_thickness_mm >= 2.0);
    let layout = layout_stack(&all(&prepared_plate(2, 2, 12.0, aisle(&s), 10.0)), &[], RAFT, PLATE, &s).unwrap();
    assert!((layout.platform_mm[1] - RAFT).abs() < 1e-9, "{:?}", layout.platform_mm);
    assert!(layout.platform_mm[1] - layout.platform_mm[0] >= s.platform_thickness_mm - 1e-9, "{:?}", layout.platform_mm);
    // A raft thicker than that sets the tray's thickness.
    let thick = layout_stack(&all(&prepared_plate(2, 2, 12.0, aisle(&s), 10.0)), &[], RAFT, PLATE, &ScaffoldSettings { platform_thickness_mm: 0.5, ..s }).unwrap();
    assert_eq!(thick.platform_mm, [0.0, RAFT]);
}

/// A part on a raised tier stands on the scaffold's tips, a hair into it as
/// on support tips. That is no collision (it was one false "overlapping
/// models" error per part on every raised tier); two parts that do overlap
/// still are.
#[test]
fn a_part_on_its_scaffold_is_not_an_overlap() {
    let mut scene = sc_scene::Scene::new();
    let mut add = |tris: &[[Vertex; 3]], comment: Option<&str>| {
        let meta = comment.map(|c| sc_scene::SceneMetadata { name: None, comment: Some(c.into()) });
        let id = scene
            .add_leaf(meta, Default::default(), sc_scene::LeafPayload::Mesh(std::sync::Arc::new(mesh(tris))))
            .unwrap();
        scene.add_root(id).unwrap();
    };
    // A tray up to z 2.05 and a part from z 2.0, both 0.05 mm into each other.
    add(&cuboid([-10.0, -10.0, 1.0], [10.0, 10.0, 2.05]), Some(SCAFFOLD_TAG));
    add(&cuboid([-5.0, -5.0, 2.0], [5.0, 5.0, 6.0]), Some("sleptic:tier 2"));
    let profile = sc_sl1cer::profile::SliceProfile::new(
        sc_print_primitives::BuildVolume::new(40.0, 40.0, 10.0).unwrap(),
        sc_print_primitives::PixelResolution::new(400, 400).unwrap(),
        sc_sl1cer::profile::LayerSchedule::uniform(0.05, 0.05, 200).unwrap(),
        Default::default(),
        sc_print_primitives::AaLevel::Off,
        sc_sl1cer::profile::PackingMode::None,
    );
    let overlaps = |scene: &sc_scene::Scene| {
        let leaves = sc_sl1cer::api::slice_scene(scene, &profile).unwrap();
        crate::risks::scene_placement_risks(scene, &leaves, &profile)
            .unwrap()
            .iter()
            .filter(|r| r.kind == sc_print_job::RiskKind::Overlap)
            .count()
    };
    assert_eq!(overlaps(&scene), 0);
    // The same box as a part instead of scaffold: a real overlap.
    let mut parts = sc_scene::Scene::new();
    for (tris, comment) in [(cuboid([-10.0, -10.0, 1.0], [10.0, 10.0, 2.05]), None), (cuboid([-5.0, -5.0, 2.0], [5.0, 5.0, 6.0]), None)] {
        let meta: Option<sc_scene::SceneMetadata> = comment;
        let id = parts.add_leaf(meta, Default::default(), sc_scene::LeafPayload::Mesh(std::sync::Arc::new(mesh(&tris)))).unwrap();
        parts.add_root(id).unwrap();
    }
    assert_eq!(overlaps(&parts), 1);
}

/// A dense part, as a stack's small parts are: an `n` x `n` sheet of tiny
/// triangles over `size` mm, standing `height` mm up.
fn dense_sheet(origin: [f64; 2], size: f64, n: usize, height: f64) -> Vec<[Vertex; 3]> {
    let step = size / n as f64;
    let mut out = Vec::new();
    for i in 0..n {
        for j in 0..n {
            let (x, y) = (origin[0] + i as f64 * step, origin[1] + j as f64 * step);
            let v = |dx: f64, dy: f64| Vertex::new([(x + dx) as f32, (y + dy) as f32, height as f32]);
            out.push([v(0.0, 0.0), v(step, 0.0), v(step, step)]);
            out.push([v(0.0, 0.0), v(step, step), v(0.0, step)]);
        }
    }
    out
}

/// `Obstacles::clear` before the bounds check: the exact distance to every
/// triangle in the buckets near `p`.
fn clear_reference(o: &Obstacles, p: [f64; 2], radius: f64, measured: &mut u64) -> bool {
    let (lo, hi) = ([p[0] - radius, p[1] - radius], [p[0] + radius, p[1] + radius]);
    for i in (lo[0] / BUCKET_MM).floor() as i64..=(hi[0] / BUCKET_MM).floor() as i64 {
        for j in (lo[1] / BUCKET_MM).floor() as i64..=(hi[1] / BUCKET_MM).floor() as i64 {
            for &t in o.buckets.get(&(i, j)).into_iter().flatten() {
                *measured += 1;
                if distance_to_triangle(p, &o.tris[t]) < radius {
                    return false;
                }
            }
        }
    }
    true
}

/// The legs' room check skips a triangle whose bounds are out of reach: the
/// same answer as measuring every one, in a fraction of the time (306
/// Benchies stacked: the leg search went from 7.4 s to 0.12 s).
#[test]
fn the_room_check_skips_far_triangles_and_answers_the_same() {
    let mut tris = dense_sheet([0.0, 0.0], 12.0, 120, 5.0);
    tris.extend(dense_sheet([20.0, 3.0], 6.0, 60, 5.0));
    let o = Obstacles::new(&tris, 0.0);
    let spots: Vec<[f64; 2]> = (0..80).flat_map(|i| (0..40).map(move |j| [i as f64 * 0.37 - 3.0, j as f64 * 0.41 - 3.0])).collect();
    let radius = 1.3;
    EXACT_DISTANCES.with(|n| n.set(0));
    let ours: Vec<bool> = spots.iter().map(|&p| o.clear(p, radius)).collect();
    let fast = EXACT_DISTANCES.with(std::cell::Cell::get);
    let mut slow = 0;
    let reference: Vec<bool> = spots.iter().map(|&p| clear_reference(&o, p, radius, &mut slow)).collect();
    assert_eq!(ours, reference);
    assert!(ours.iter().any(|c| *c) && ours.iter().any(|c| !*c), "both answers occur");
    // Counted, not timed: the same on any machine and under any load.
    assert!(fast * 10 < slow, "{fast} exact distances with the bounds first, {slow} without");
}

/// The placement check reads each part's placed box from its vertices, all
/// parts at once, instead of baking every part whole one after another
/// (seconds on a 306-part plate): the risks are the ones the baked parts
/// give, moved, turned or mirrored.
#[test]
fn placement_boxes_from_placed_vertices_are_the_baked_parts_boxes() {
    use sc_mesh_core::transform::{AffineTransform3D, Transform3D};
    let shared = std::sync::Arc::new(mesh(&cuboid([-2.0, -1.0, 0.0], [2.0, 1.0, 3.0])));
    let mut scene = sc_scene::Scene::new();
    let places = [
        Transform3D::Identity,
        Transform3D::Affine(AffineTransform3D::from_translation([3.0, 0.5, 0.0])),
        Transform3D::Affine(AffineTransform3D::from_translation([-6.0, 4.0, 0.0]).compose(&AffineTransform3D::from_rotation_z(0.7))),
        Transform3D::Affine(AffineTransform3D::from_translation([8.0, -5.0, 0.0]).compose(&AffineTransform3D::from_non_uniform_scale([-1.0, 1.0, 1.0]))),
    ];
    for place in places {
        let id = scene.add_leaf(None, place, sc_scene::LeafPayload::Mesh(shared.clone())).unwrap();
        scene.add_root(id).unwrap();
    }
    let profile = sc_sl1cer::profile::SliceProfile::new(
        sc_print_primitives::BuildVolume::new(40.0, 40.0, 10.0).unwrap(),
        sc_print_primitives::PixelResolution::new(400, 400).unwrap(),
        sc_sl1cer::profile::LayerSchedule::uniform(0.05, 0.05, 80).unwrap(),
        Default::default(),
        sc_print_primitives::AaLevel::Off,
        sc_sl1cer::profile::PackingMode::None,
    );
    let leaves = sc_sl1cer::api::slice_scene(&scene, &profile).unwrap();
    let baked: Vec<_> = leaves
        .iter()
        .map(|leaf| {
            let mesh = sc_scene::bake::bake_leaf_to_world(&scene, leaf.leaf()).unwrap();
            let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
            for v in &mesh.vertices {
                for a in 0..3 {
                    lo[a] = lo[a].min(f64::from(v.coords()[a]));
                    hi[a] = hi[a].max(f64::from(v.coords()[a]));
                }
            }
            sc_print_job::risks::PlacedModel { min_mm: lo, max_mm: hi, stack: leaf.stack() }
        })
        .collect();
    let reference = sc_print_job::risks::placement_risks(&baked, &profile);
    let before = crate::risks::PLACED_BOXES.load(std::sync::atomic::Ordering::Relaxed);
    let risks = crate::risks::scene_placement_risks(&scene, &leaves, &profile).unwrap();
    assert!(crate::risks::PLACED_BOXES.load(std::sync::atomic::Ordering::Relaxed) >= before + 4);
    assert_eq!(risks, reference);
    assert!(risks.iter().any(|r| r.kind == sc_print_job::RiskKind::Overlap), "the first two overlap");
}
