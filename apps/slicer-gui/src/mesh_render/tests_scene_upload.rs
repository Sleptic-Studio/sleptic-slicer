// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
use std::sync::Arc;

use sc_mesh_core::MeshMetadata;
use sc_mesh_core::primitives::{IndexedTriangle, Normal};
use sc_scene::{LeafPayload, SceneMetadata};

use super::*;

/// A mesh of `points`, with triangles walking round them three at a time.
fn mesh(points: &[[f32; 3]], triangles: usize) -> IndexedMesh {
    let at = |k: usize, j: usize| ((3 * k + j) % points.len()) as u32;
    IndexedMesh {
        meta: None,
        vertices: points.iter().copied().map(Vertex::new).collect(),
        faces: (0..triangles)
            .map(|k| {
                IndexedTriangle::from_raw_indices(
                    Normal::new([0.0, 0.0, 1.0]),
                    [at(k, 0), at(k, 1), at(k, 2)],
                )
            })
            .collect(),
    }
}

const UNIT: [[f32; 3]; 3] = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];

fn moved(x: f64, y: f64, z: f64) -> Transform3D {
    Transform3D::Affine(AffineTransform3D::from_translation([x, y, z]))
}

/// Parts under one group root, as a project opens; returns their ids.
fn scene(parts: Vec<(IndexedMesh, Transform3D)>) -> (Scene, Vec<NodeId>) {
    let mut scene = Scene::new();
    let root = scene.add_group(None, Transform3D::Identity);
    scene.add_root(root).unwrap();
    let ids = parts
        .into_iter()
        .map(|(mesh, transform)| {
            let id = scene
                .add_leaf(None, transform, LeafPayload::Mesh(Arc::new(mesh)))
                .unwrap();
            scene.add_child(root, id).unwrap();
            id
        })
        .collect();
    (scene, ids)
}

/// One unit triangle placed at (x, y, z).
fn triangle_at(x: f64, y: f64, z: f64) -> Scene {
    scene(vec![(mesh(&UNIT, 1), moved(x, y, z))]).0
}

/// 100 x 60 x 80 mm: x -50..50, y -30..30, z 0..80.
fn volume() -> BuildVolume {
    BuildVolume::new(100.0, 60.0, 80.0)
}

#[test]
fn each_part_keeps_its_own_vertices_and_indices() {
    let a = mesh(&[[1.0, -2.0, 3.0], [4.0, 5.0, -6.0], [0.0, 0.0, 0.0]], 1);
    let b = mesh(&[[-7.0, 8.0, 0.5], [0.0, 0.0, 9.0], [2.0, 2.0, 2.0]], 1);
    let (scene, ids) = scene(vec![
        (a, Transform3D::Identity),
        (b, moved(100.0, -50.0, 25.0)),
    ]);
    let mut seen = Vec::new();
    let data = build_gpu_scene_data(&scene, |triangles| seen.push(triangles)).unwrap();
    assert_eq!(seen, [1, 1]);
    // Placement is not baked in, and indices start at 0 for every part.
    assert_eq!(
        data.upload_scene_parts[1]
            .part_vertex_data()
            .iter()
            .map(|v| v.vertex_coordinates)
            .collect::<Vec<_>>(),
        [[-7.0, 8.0, 0.5], [0.0, 0.0, 9.0], [2.0, 2.0, 2.0]]
    );
    assert_eq!(
        (
            data.upload_scene_parts[0].part_index_data().to_vec(),
            data.upload_scene_parts[1].part_index_data().to_vec()
        ),
        (vec![0, 1, 2], vec![0, 1, 2])
    );
    assert_eq!(
        data.upload_scene_parts.iter().map(|o| o.upload_part_node).collect::<Vec<_>>(),
        ids
    );
    // The bounds are in world space, over all parts.
    assert_eq!(
        (data.upload_bounds_min, data.upload_bounds_max),
        (Vec3::new(0.0, -50.0, -6.0), Vec3::new(102.0, 5.0, 34.0))
    );
}

#[test]
fn empty_parts_keep_their_place_and_an_empty_scene_is_refused() {
    let empty = IndexedMesh {
        meta: None,
        vertices: vec![],
        faces: vec![],
    };
    let (two, _) = scene(vec![
        (empty, Transform3D::Identity),
        (mesh(&UNIT, 1), Transform3D::Identity),
    ]);
    let data = build_gpu_scene_data(&two, |_| {}).unwrap();
    assert_eq!(
        (data.upload_scene_parts[0].part_index_data().len(), data.upload_scene_parts[1].part_index_data().len()),
        (0, 3)
    );
    assert!(build_gpu_scene_data(&scene(vec![]).0, |_| {}).is_err());
    // A flattening placement is accepted; the GPU draws it flat.
    let flat = AffineTransform3D::from_linear_and_translation(
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0; 3]],
        [0.0; 3],
    );
    assert!(
        build_gpu_scene_data(
            &scene(vec![(mesh(&UNIT, 1), Transform3D::Affine(flat))]).0,
            |_| {}
        )
        .is_ok()
    );
    // Shared mesh resources are followed.
    let mut shared = Scene::new();
    let resource = shared.add_mesh_resource(mesh(&UNIT, 1));
    let id = shared
        .add_leaf(
            None,
            Transform3D::Identity,
            LeafPayload::MeshResource(resource),
        )
        .unwrap();
    shared.add_root(id).unwrap();
    assert_eq!(
        build_gpu_scene_data(&shared, |_| {}).unwrap().upload_scene_parts[0].part_index_data(),
        [0, 1, 2]
    );
}

#[test]
fn bounds_follow_the_true_shape_not_its_turned_box() {
    let tilted = crate::tests_r21::tilted_octahedron();
    let data = build_gpu_scene_data(&tilted, |_| {}).unwrap();
    let exact = tilted.tight_aabb().unwrap().unwrap();
    assert_eq!(
        (data.upload_bounds_min, data.upload_bounds_max),
        (
            Vec3::from(exact.min().coords()),
            Vec3::from(exact.max().coords())
        )
    );
    assert!(tilted.aabb().unwrap().unwrap().max()[2] > data.upload_bounds_max.z + 0.5);
}

#[test]
fn placements_become_glam_matrices_that_move_points_alike() {
    assert_eq!(transform_to_mat4(&Transform3D::Identity), Mat4::IDENTITY);
    assert_eq!(
        transform_to_mat4(&moved(10.0, -5.0, 2.5)).col(3),
        Vec4::new(10.0, -5.0, 2.5, 1.0)
    );
    let turned = AffineTransform3D::from_translation([1.0, 2.0, 3.0]).compose(
        &AffineTransform3D::from_rotation_z(std::f64::consts::FRAC_PI_4)
            .compose(&AffineTransform3D::from_non_uniform_scale([2.0, 3.0, 4.0])),
    );
    for p in UNIT {
        let by_matrix = affine_to_gpu_matrix(&turned).transform_point3(Vec3::from(p));
        assert!(
            by_matrix.distance(Vec3::from(turned.apply_to_vertex(Vertex::new(p)).coords())) < 1e-5
        );
    }
}

#[test]
fn entries_carry_placement_selection_and_overhang_per_part() {
    let (two, ids) = scene(vec![
        (mesh(&UNIT, 1), moved(0.0, 0.0, 1.0)),
        (mesh(&UNIT, 1), moved(7.0, 0.0, 1.0)),
    ]);
    let entries = build_part_transform_entries(&two, Some(ids[1]), volume()).unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(
        (entries[0].part_transform[3], entries[1].part_transform[3]),
        ([0.0, 0.0, 1.0, 1.0], [7.0, 0.0, 1.0, 1.0])
    );
    assert_eq!((entries[0].flags[0], entries[1].flags[0]), (0, 1));
    // The group root is not a drawn part: nothing is selected.
    let root = two.roots()[0];
    assert!(
        build_part_transform_entries(&two, Some(root), volume())
            .unwrap()
            .iter()
            .all(|e| e.flags[0] == 0)
    );
    // Sticking out: past a wall, below the floor, half over a wall; resting
    // on the floor is inside.
    for (at, out) in [
        ([0.0, 0.0, 1.0], 0),
        ([60.0, 0.0, 0.0], 1),
        ([0.0, 0.0, -0.5], 1),
        ([49.5, 0.0, 0.0], 1),
        ([0.0; 3], 0),
    ] {
        let entries =
            build_part_transform_entries(&triangle_at(at[0], at[1], at[2]), None, volume()).unwrap();
        assert_eq!(entries[0].flags[1], out, "{at:?}");
    }
}

#[test]
fn supports_and_painted_regions_reach_the_shader() {
    let with = |comment: &str| {
        let mut scene = Scene::new();
        let meta = SceneMetadata {
            name: None,
            comment: Some(comment.into()),
        };
        let id = scene
            .add_leaf(
                Some(meta),
                Transform3D::Identity,
                LeafPayload::Mesh(Arc::new(sc_mesh_fixtures::unit_cube_mesh())),
            )
            .unwrap();
        scene.add_root(id).unwrap();
        build_part_transform_entries(
            &scene,
            None,
            crate::build_volume::FALLBACK_VOLUME,
        )
        .unwrap()
        .remove(0)
    };
    assert_eq!(with("sc-generated-support").flags[2], 1);
    assert_eq!(with("something else").flags[2], 0);
    let painted = with("sc-support-paint 1 2 3 4 1\nsc-support-paint 5 6 7 8 0\n");
    // A region to keep free of supports has a negative radius.
    assert_eq!(
        painted.paint[..3],
        [[1.0, 2.0, 3.0, 4.0], [5.0, 6.0, 7.0, -8.0], [0.0; 4]]
    );
}

#[test]
fn the_wall_mask_lights_each_wall_a_part_crosses() {
    let mask = |x, y, z| build_envelope_warning_mask(&triangle_at(x, y, z), volume()).unwrap();
    assert_eq!(mask(0.0, 0.0, 1.0), 0);
    assert_eq!(mask(60.0, 0.0, 0.0), OUTSIDE_FACE_RIGHT);
    assert_eq!(mask(-60.0, 0.0, 0.0), OUTSIDE_FACE_LEFT);
    assert_eq!(mask(0.0, -40.0, 0.0), OUTSIDE_FACE_FRONT);
    assert_eq!(mask(0.0, 40.0, 0.0), OUTSIDE_FACE_BACK);
    assert_eq!(mask(0.0, 0.0, 90.0), OUTSIDE_FACE_TOP);
    assert_eq!(mask(0.0, 0.0, -1.0), OUTSIDE_FACE_BOTTOM);
    // R51: a rounding error below the floor is not crossing it.
    assert_eq!(mask(0.0, 0.0, -0.000_2), 0);
    assert_eq!(mask(0.0, 0.0, -0.01), OUTSIDE_FACE_BOTTOM);
    // Several parts: the union.
    let (both, _) = scene(vec![
        (mesh(&UNIT, 1), moved(60.0, 0.0, 0.0)),
        (mesh(&UNIT, 1), moved(0.0, -40.0, 0.0)),
    ]);
    assert_eq!(
        build_envelope_warning_mask(&both, volume()).unwrap(),
        OUTSIDE_FACE_RIGHT | OUTSIDE_FACE_FRONT
    );
    // One plate: its mask is the scene's.
    assert_eq!(
        build_plate_warning_masks(&both, volume()).unwrap(),
        [OUTSIDE_FACE_RIGHT | OUTSIDE_FACE_FRONT]
    );
}

#[test]
fn every_drawn_part_is_counted_however_deep() {
    assert_eq!(count_renderable_parts(&Scene::new()).unwrap(), 0);
    let (mut nested, ids) = scene(vec![(mesh(&UNIT, 1), Transform3D::Identity)]);
    assert_eq!(count_renderable_parts(&scene(vec![]).0).unwrap(), 0);
    let group = nested.add_group(None, Transform3D::Identity);
    nested.add_child(nested.roots()[0], group).unwrap();
    for _ in 0..2 {
        let id = nested
            .add_leaf(
                None,
                Transform3D::Identity,
                LeafPayload::Mesh(Arc::new(mesh(&UNIT, 1))),
            )
            .unwrap();
        nested.add_child(group, id).unwrap();
    }
    assert_eq!(count_renderable_parts(&nested).unwrap(), 3);
    nested.remove_leaf(ids[0]).unwrap();
    assert_eq!(count_renderable_parts(&nested).unwrap(), 2);
    // A part that is itself a root, as a mesh file opens.
    let mut lone = Scene::new();
    let id = lone
        .add_leaf(
            None,
            Transform3D::Identity,
            LeafPayload::Mesh(Arc::new(mesh(&UNIT, 1))),
        )
        .unwrap();
    lone.add_root(id).unwrap();
    assert_eq!(count_renderable_parts(&lone).unwrap(), 1);
    lone.remove_leaf(id).unwrap();
    assert_eq!(count_renderable_parts(&lone).unwrap(), 0);
}

#[test]
fn offsets_round_up_to_the_alignment() {
    assert_eq!(
        [
            round_buffer_size_up(80, 256),
            round_buffer_size_up(257, 256),
            round_buffer_size_up(256, 256),
            round_buffer_size_up(512, 256)
        ],
        [256, 512, 256, 512]
    );
    assert_eq!([round_buffer_size_up(1, 1), round_buffer_size_up(80, 1)], [1, 80]);
}

/// Buffers over 1 KiB are refused in these tests.
const LIMIT: u64 = 1024;

/// Root parts: (vertex count, triangles, mesh name, part name).
fn sized(parts: &[(usize, usize, Option<&str>, Option<&str>)]) -> (Scene, Vec<NodeId>) {
    let mut scene = Scene::new();
    let mut ids = Vec::new();
    for &(points, triangles, mesh_name, part_name) in parts {
        let points: Vec<[f32; 3]> = (0..points).map(|i| [i as f32, 0.0, 0.0]).collect();
        let mut m = mesh(&points, triangles);
        m.meta = mesh_name.map(|name| MeshMetadata {
            name: Some(name.into()),
            header_comment: None,
        });
        let meta = part_name.map(|name| SceneMetadata {
            name: Some(name.into()),
            comment: None,
        });
        let id = scene
            .add_leaf(meta, Transform3D::Identity, LeafPayload::Mesh(Arc::new(m)))
            .unwrap();
        scene.add_root(id).unwrap();
        ids.push(id);
    }
    (scene, ids)
}

fn fits(scene: &Scene) -> std::result::Result<(), PartBufferOverLimit> {
    check_part_buffer_limits(&build_gpu_scene_data(scene, |_| {}).unwrap().upload_scene_parts, LIMIT)
}

#[test]
fn a_part_too_big_for_one_buffer_is_named_and_measured() {
    assert_eq!(check_part_buffer_limits(&[], LIMIT), Ok(()));
    // 85 triangles: 1020 index bytes, just inside.
    assert_eq!(fits(&sized(&[(3, 85, None, None)]).0), Ok(()));
    let (one_over, ids) = sized(&[(3, 86, None, None)]);
    let refusal = PartBufferOverLimit {
        upload_part_node: ids[0],
        oversized_part_name: None,
        oversized_buffer_kind: PartBufferCategory::IndexData,
        oversized_element_count: 86,
        upload_buffer_byte_count: 1032,
        device_buffer_limit: LIMIT,
    };
    assert_eq!(fits(&one_over), Err(refusal));
    // 45 drawn vertices of 28 bytes (R316: position, normal, cavity): 1260.
    let (vertices, _) = sized(&[(45, 15, None, Some("shell"))]);
    let err = fits(&vertices).unwrap_err();
    assert_eq!(
        (err.oversized_buffer_kind, err.oversized_element_count, err.upload_buffer_byte_count),
        (PartBufferCategory::VertexData, 45, 1260)
    );
    assert_eq!(
        err.to_string(),
        "Object 'shell' has more vertices (45) than this graphics device can hold in one buffer"
    );
    // Both over: the vertex buffer is named.
    assert_eq!(
        fits(&sized(&[(86, 86, None, None)]).0)
            .unwrap_err()
            .oversized_buffer_kind,
        PartBufferCategory::VertexData
    );
    // The first part over, in drawing order.
    let (three, ids) = sized(&[
        (3, 10, None, None),
        (3, 86, None, None),
        (3, 90, None, None),
    ]);
    assert_eq!(fits(&three).unwrap_err().upload_part_node, ids[1]);
}

#[test]
fn a_refused_part_goes_by_its_name_its_meshs_or_none() {
    let name = |mesh_name, part_name| fits(&sized(&[(3, 86, mesh_name, part_name)]).0).unwrap_err();
    let named = name(Some("mesh-name"), Some("hull"));
    assert_eq!(
        named.to_string(),
        "Object 'hull' has more triangles (86) than this graphics device can hold in one buffer"
    );
    assert_eq!(name(Some("part"), None).oversized_part_name.as_deref(), Some("part"));
    assert_eq!(
        name(None, None).to_string(),
        "An object has more triangles (86) than this graphics device can hold in one buffer"
    );
    assert_eq!(
        part_buffer("index buffer", Some("hull")),
        "index buffer of object 'hull'"
    );
    assert_eq!(
        part_buffer("vertex buffer", None),
        "vertex buffer of an object"
    );
}

#[test]
fn a_refused_buffer_says_what_it_was_for_and_its_size() {
    let refusal = SceneBufferRefused {
        refused_buffer_description: "index buffer of object 'hull'".into(),
        upload_buffer_byte_count: 4096,
        upload_error_source: wgpu::Error::Validation {
            source: Box::new(std::io::Error::other("too large")),
            description: "too large".into(),
        },
    };
    assert_eq!(
        refusal.to_string(),
        "The graphics device refused the index buffer of object 'hull' (4096 bytes)"
    );
}

/// The maintainer: Auto prepare as fast as PreForm. Each part is smoothed
/// once while its geometry stays the same: a scene uploaded again (supports
/// added, the plate laid out, parts moved) gets exactly the vertices and
/// indices smoothing them afresh gives, part for part and in drawing order,
/// and a part whose geometry changed is smoothed again.
#[test]
fn parts_smoothed_before_upload_the_same_data_again() {
    let grid: Vec<[f32; 3]> = (0..60).flat_map(|i| (0..60).map(move |j| [i as f32 * 0.5, j as f32 * 0.5, ((i * j) % 7) as f32 * 0.1])).collect();
    let big = mesh(&grid, 1100);
    let fresh = |m: &IndexedMesh| {
        let positions: Vec<[f32; 3]> = m.vertices.iter().map(|v| v.coords()).collect();
        let triangles: Vec<[u32; 3]> = m.faces.iter().map(|f| f.vertices.map(u32::from)).collect();
        let (smooth, indices) = crate::mesh_render::smooth_normals::smooth_vertices(&positions, &triangles, crate::mesh_render::smooth_normals::MODEL_CREASE_DEG);
        (smooth.into_iter().map(|(p, n, c)| (p, n, c.to_bits())).collect::<Vec<_>>(), indices)
    };
    let got = |data: &PreparedSceneData, k: usize| {
        let part = &data.upload_scene_parts[k];
        (
            part.part_vertex_data().iter().map(|v| (v.vertex_coordinates, v.normal, v.cavity.to_bits())).collect::<Vec<_>>(),
            part.part_index_data().to_vec(),
        )
    };
    let first = scene(vec![(big.clone(), moved(0.0, 0.0, 0.0)), (mesh(&UNIT, 1), moved(5.0, 0.0, 0.0))]).0;
    let a = build_gpu_scene_data(&first, |_| {}).unwrap();
    // The same parts moved, and a third: the first two come from before.
    let second = scene(vec![(big.clone(), moved(3.0, 1.0, 0.0)), (mesh(&UNIT, 1), moved(9.0, 0.0, 0.0)), (mesh(&grid[..30], 9), moved(0.0, 9.0, 0.0))]).0;
    let b = build_gpu_scene_data(&second, |_| {}).unwrap();
    assert_eq!(got(&a, 0), fresh(&big));
    assert_eq!(got(&b, 0), fresh(&big));
    assert_eq!(got(&b, 1), got(&a, 1));
    assert_eq!(got(&b, 2), fresh(&mesh(&grid[..30], 9)));
    // A changed mesh is smoothed again, not taken from before.
    let mut bent = big.clone();
    bent.vertices[0] = Vertex::new([0.0, 0.0, 3.0]);
    let c = build_gpu_scene_data(&scene(vec![(bent.clone(), moved(0.0, 0.0, 0.0))]).0, |_| {}).unwrap();
    assert_eq!(got(&c, 0), fresh(&bent));
    assert_ne!(got(&c, 0), fresh(&big));
}

/// Parts sharing one mesh (Fill plate copies, a stack's tiers: 306 Benchies)
/// share one smoothed copy of it, made once, and so one pair of GPU buffers;
/// each part held and uploaded its own copy (gigabytes, seconds of a frozen
/// window after Stack tiers).
#[test]
fn parts_sharing_a_mesh_share_its_smoothed_copy() {
    let shared = Arc::new(mesh(&UNIT, 1));
    let mut graph = Scene::new();
    for x in 0..5 {
        let id = graph
            .add_leaf(
                None,
                Transform3D::Affine(AffineTransform3D::from_translation([f64::from(x) * 3.0, 0.0, 0.0])),
                LeafPayload::Mesh(shared.clone()),
            )
            .unwrap();
        graph.add_root(id).unwrap();
    }
    let data = build_gpu_scene_data(&graph, |_| {}).unwrap();
    let first = data.upload_scene_parts[0].part_mesh.as_ref().unwrap();
    for part in &data.upload_scene_parts {
        let (key, smoothed) = part.part_mesh.as_ref().unwrap();
        assert_eq!(*key, first.0);
        assert!(Arc::ptr_eq(smoothed, &first.1), "a copy per part");
    }
}

/// The wall warnings read each placed part's box, kept between frames: the
/// same answers as testing every vertex (the warnings ran over every vertex
/// of every part three times a frame; a 306-part stack lagged the window).
#[test]
fn wall_warnings_from_kept_boxes_are_the_vertex_answers() {
    // Every vertex, as before.
    fn reference(mesh: &IndexedMesh, transform: &Transform3D, (lo, hi): (Vec3, Vec3)) -> u32 {
        let matrix = transform_to_mat4(transform);
        let mut bits = 0;
        for v in mesh.vertices() {
            let p = matrix.transform_point3(Vec3::from(v.coords()));
            for (out, bit) in [
                (p.x < lo.x, OUTSIDE_FACE_LEFT),
                (p.x > hi.x, OUTSIDE_FACE_RIGHT),
                (p.y < lo.y, OUTSIDE_FACE_FRONT),
                (p.y > hi.y, OUTSIDE_FACE_BACK),
                (p.z < lo.z, OUTSIDE_FACE_BOTTOM),
                (p.z > hi.z, OUTSIDE_FACE_TOP),
            ] {
                if out {
                    bits |= bit;
                }
            }
        }
        bits
    }
    let volume = BuildVolume::new(60.0, 40.0, 50.0);
    let walls = walls(volume);
    let cube = sc_mesh_fixtures::unit_cube_mesh();
    let place = |t: [f64; 3], turn: f64, scale: f64| {
        Transform3D::Affine(AffineTransform3D::from_translation(t))
            .compose(&Transform3D::Affine(AffineTransform3D::from_rotation_z(turn)))
            .compose(&Transform3D::Affine(AffineTransform3D::from_uniform_scale(scale)))
    };
    forget_placed_bounds();
    for t in [[0.0, 0.0, 5.0], [29.6, 0.0, 5.0], [-30.2, 19.8, 0.3], [0.0, 0.0, 49.9], [0.0, 0.0, -0.2]] {
        for turn in [0.0, 0.4, std::f64::consts::FRAC_PI_2] {
            for scale in [1.0, 3.0] {
                let transform = place(t, turn, scale);
                assert_eq!(walls_crossed(&cube, &transform, walls), reference(&cube, &transform, walls), "{t:?} {turn} {scale}");
                let out = reference(&cube, &transform, walls) != 0;
                assert_eq!(sticks_out(&cube, &transform, &volume), out, "{t:?} {turn} {scale}");
            }
        }
    }
    // A second frame asks again and finds them kept.
    let kept = PLACED_BOUNDS.with(|c| c.borrow().len());
    let transform = place([0.0, 0.0, 5.0], 0.4, 3.0);
    let _ = walls_crossed(&cube, &transform, walls);
    assert_eq!(PLACED_BOUNDS.with(|c| c.borrow().len()), kept, "worked out again");
    forget_placed_bounds();
    assert_eq!(PLACED_BOUNDS.with(|c| c.borrow().len()), 0);
}

/// An upload after another (a layout or stack edit uploads every part
/// again) takes each kept mesh's geometry key from the one before instead
/// of copying and hashing the mesh again, and prepares the same parts.
#[test]
fn a_second_upload_reuses_the_meshes_geometry_keys() {
    let shared = Arc::new(mesh(&UNIT, 1));
    let other = Arc::new(mesh(&UNIT, 2));
    let mut graph = Scene::new();
    for (x, m) in [(0.0, &shared), (3.0, &shared), (6.0, &other)] {
        let id = graph
            .add_leaf(None, Transform3D::Affine(AffineTransform3D::from_translation([x, 0.0, 0.0])), LeafPayload::Mesh(m.clone()))
            .unwrap();
        graph.add_root(id).unwrap();
    }
    GEOMETRY_HASHED.with(|n| n.set(0));
    let first = build_gpu_scene_data(&graph, |_| {}).unwrap();
    assert_eq!(GEOMETRY_HASHED.with(|n| n.get()), 2, "two meshes, each hashed once");
    let again = build_gpu_scene_data(&graph, |_| {}).unwrap();
    assert_eq!(GEOMETRY_HASHED.with(|n| n.get()), 2, "the second upload hashed the meshes again");
    let parts = |d: &PreparedSceneData| -> Vec<(u64, Vec<u8>, Vec<u32>)> {
        d.upload_scene_parts
            .iter()
            .map(|p| {
                let (key, m) = p.part_mesh.as_ref().unwrap();
                (*key, bytemuck::cast_slice::<SceneUploadVertex, u8>(&m.0).to_vec(), m.1.clone())
            })
            .collect()
    };
    assert!(parts(&first) == parts(&again), "the second upload prepared other parts");
    // A mesh edited in place is a new mesh (copy on write): hashed afresh.
    let mut edited = (*other).clone();
    edited.vertices[0] = Vertex::new([0.25, 0.0, 0.0]);
    let id = graph.add_leaf(None, Transform3D::Identity, LeafPayload::Mesh(Arc::new(edited))).unwrap();
    graph.add_root(id).unwrap();
    build_gpu_scene_data(&graph, |_| {}).unwrap();
    assert_eq!(GEOMETRY_HASHED.with(|n| n.get()), 3);
}

/// The first frame after stacking or filling a plate works out every new
/// copy's placed box at once, on all cores, not one by one on the window's
/// thread (a 306-part stack: 170 million vertices); the warnings are the
/// ones each box gives worked out alone.
#[test]
fn new_placed_boxes_are_worked_out_at_once() {
    let shared = Arc::new(sc_mesh_fixtures::unit_cube_mesh());
    let mut graph = Scene::new();
    for i in 0..12 {
        let place = Transform3D::Affine(AffineTransform3D::from_translation([i as f64 * 7.0 - 40.0, 0.0, 5.0]))
            .compose(&Transform3D::Affine(AffineTransform3D::from_rotation_z(0.1 * i as f64)));
        let id = graph.add_leaf(None, place, LeafPayload::Mesh(shared.clone())).unwrap();
        graph.add_root(id).unwrap();
    }
    let volume = BuildVolume::new(60.0, 40.0, 50.0);
    forget_placed_bounds();
    BOXES_ON_THREAD.with(|n| n.set(0));
    let entries = build_part_transform_entries(&graph, None, volume).unwrap();
    let mask = build_envelope_warning_mask(&graph, volume).unwrap();
    assert_eq!(BOXES_ON_THREAD.with(|n| n.get()), 0, "boxes were worked out one by one");
    forget_placed_bounds();
    let mut alone = 0;
    let mut out = Vec::new();
    each_part(&graph, |_, transform, mesh| {
        alone |= walls_crossed(mesh, transform, walls(volume));
        out.push(sticks_out(mesh, transform, &volume));
    })
    .unwrap();
    assert_eq!(mask, alone);
    assert_eq!(entries.iter().map(|e| e.flags[1] != 0).collect::<Vec<_>>(), out);
    assert!(out.iter().any(|&o| o) && out.iter().any(|&o| !o));
}

/// A part smoothed ahead (a stack's trays, on the stack worker) is not
/// smoothed again by its upload, and uploads the same vertices.
#[test]
fn a_part_smoothed_ahead_is_not_smoothed_again() {
    let tray = mesh(&UNIT, 7);
    let mut graph = Scene::new();
    let id = graph.add_leaf(None, Transform3D::Identity, LeafPayload::Mesh(Arc::new(tray.clone()))).unwrap();
    graph.add_root(id).unwrap();
    let fresh = build_gpu_scene_data(&graph, |_| {}).unwrap();
    let fresh = bytemuck::cast_slice::<SceneUploadVertex, u8>(&fresh.upload_scene_parts[0].part_mesh.as_ref().unwrap().1.0).to_vec();
    // The cache is shared with uploads other tests make meanwhile; one of a
    // few tries runs undisturbed.
    let reused = (0..5).any(|_| {
        smoothed_cache().lock().unwrap().clear();
        smooth_ahead(&tray, false);
        let ahead = smoothed_cache().lock().unwrap().values().next().cloned();
        let again = build_gpu_scene_data(&graph, |_| {}).unwrap();
        let (_, uploaded) = again.upload_scene_parts[0].part_mesh.as_ref().unwrap();
        assert_eq!(bytemuck::cast_slice::<SceneUploadVertex, u8>(&uploaded.0).to_vec(), fresh);
        ahead.is_some_and(|ahead| Arc::ptr_eq(uploaded, &ahead))
    });
    assert!(reused, "the upload smoothed it again");
}
