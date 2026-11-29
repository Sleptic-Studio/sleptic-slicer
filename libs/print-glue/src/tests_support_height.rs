// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
use super::*;

#[test]
fn indexed_clearance_matches_the_full_triangle_scan_at_edges_and_interiors() {
    let tris: Vec<_> = (0..1000)
        .map(|i| {
            let x = (i % 40) as f32 * 10.;
            let y = (i / 40) as f32 * 10.;
            [
                Vertex::new([x, y, i as f32]),
                Vertex::new([x + 4., y, i as f32 + 1.]),
                Vertex::new([x, y + 4., i as f32 + 2.]),
            ]
        })
        .collect();
    let tree = HeightTree::new(&tris);
    for i in 0..1000 {
        for (dx, dy) in [
            (0., 0.),
            (1., 1.),
            (2., 2.),
            (4., 0.),
            (-1e-9, 0.),
            (9., 9.),
        ] {
            let x = (i % 40) as f64 * 10. + dx;
            let y = (i / 40) as f64 * 10. + dy;
            let predicate = |z: f64| z > i as f64 + 0.1;
            assert_eq!(
                tree.any(&tris, x, y, &predicate),
                tris.iter()
                    .filter_map(|t| height_at(t, x, y))
                    .any(predicate)
            );
        }
    }
}

#[test]
fn shared_ray_index_matches_independent_axis_queries_after_rotation() {
    use glam::{DQuat, DVec3};
    let mut mesh = sc_mesh_fixtures::unit_cube_mesh();
    for vertex in &mut mesh.vertices {
        let [x, y, z] = vertex.coords();
        *vertex = Vertex::new([x * 12.0, y * 8.0, z * 6.0]);
    }
    let tree = crate::hollow::Tree::from_mesh(&mesh);
    for rotation in [
        DQuat::IDENTITY,
        DQuat::from_rotation_x(0.31) * DQuat::from_rotation_y(0.57),
        DQuat::from_rotation_z(0.82),
    ] {
        let mut placed = mesh.clone();
        for vertex in &mut placed.vertices {
            let p = rotation * DVec3::from_array(vertex.coords().map(f64::from));
            *vertex = Vertex::new(p.to_array().map(|v| v as f32));
        }
        let tris = triangles(&placed).unwrap();
        for axis in 0..3 {
            let permute = |p: [f32; 3]| [p[(axis + 1) % 3], p[(axis + 2) % 3], p[axis]];
            let projected: Vec<_> = tris
                .iter()
                .map(|t| t.map(|v| Vertex::new(permute(v.coords()))))
                .collect();
            let heights = HeightTree::new(&projected);
            for i in -10..=10 {
                for j in -10..=10 {
                    let mut origin = DVec3::splat(0.0);
                    origin[(axis + 1) % 3] = f64::from(i) * 0.731 + 0.13;
                    origin[(axis + 2) % 3] = f64::from(j) * 0.647 + 0.17;
                    origin[axis] = 15.0;
                    let direction = -DVec3::AXES[axis];
                    let expected = heights.any(
                        &projected,
                        origin[(axis + 1) % 3],
                        origin[(axis + 2) % 3],
                        &|z| (origin[axis] - z) > 1e-4 && (origin[axis] - z) < 30.0,
                    );
                    assert_eq!(
                        tree.ray_any(
                            rotation.inverse() * origin,
                            rotation.inverse() * direction,
                            1e-4,
                            30.0
                        ),
                        expected
                    );
                }
            }
        }
    }
}

#[test]
fn generated_contact_access_uses_the_raster_surface_tolerance() {
    let mut mesh = sc_mesh_fixtures::unit_cube_mesh();
    for vertex in &mut mesh.vertices {
        let [x, y, z] = vertex.coords();
        *vertex = Vertex::new([x, y, z + 5.0]);
    }
    let contacts = [SupportPoint {
        position: [0.0, 0.0, 4.53],
        normal: [0.0, 0.0, -1.0],
    }];
    assert_eq!(analyze_contact_access(&mesh, &contacts, 1e-4).unwrap().0, 1);
    assert_eq!(
        analyze_contact_access(&mesh, &contacts, 0.0501).unwrap().0,
        0
    );
    let shadowed = [SupportPoint {
        position: [0.0, 0.0, 6.0],
        normal: [0.0, 0.0, -1.0],
    }];
    assert_eq!(
        analyze_contact_access(&mesh, &shadowed, 0.0501).unwrap().0,
        1
    );
}

/// The maintainer: Auto prepare twice as fast, the same result. A big
/// mesh's height tree, built half at a time on several threads with f32
/// bounds and u32 indices, is node for node the tree built on one thread
/// with f64 bounds and usize indices before.
#[test]
fn a_big_mesh_builds_the_same_height_tree_on_several_threads() {
    let mesh = crate::hollow::speed_tests::bumpy_sphere(130, 260);
    assert!(mesh.faces.len() >= crate::hollow::PARALLEL_BUILD_MIN);
    let tris = triangles(&mesh).unwrap();
    let tree = HeightTree::new(&tris);
    type Old = ([f64; 2], [f64; 2], u32, u32, bool);
    fn build(tris: &[[Vertex; 3]], centres: &[[f32; 2]], indices: &mut [usize], offset: usize, nodes: &mut Vec<Old>) -> u32 {
        let mut lo = [f64::INFINITY; 2];
        let mut hi = [f64::NEG_INFINITY; 2];
        for &i in indices.iter() {
            for v in &tris[i] {
                for axis in 0..2 {
                    lo[axis] = lo[axis].min(f64::from(v[axis]));
                    hi[axis] = hi[axis].max(f64::from(v[axis]));
                }
            }
        }
        let index = nodes.len() as u32;
        if indices.len() <= 8 {
            nodes.push((lo, hi, offset as u32, (offset + indices.len()) as u32, true));
            return index;
        }
        nodes.push((lo, hi, 0, 0, false));
        let axis = usize::from(hi[1] - lo[1] > hi[0] - lo[0]);
        let middle = indices.len() / 2;
        indices.select_nth_unstable_by(middle, |&a, &b| centres[a][axis].total_cmp(&centres[b][axis]).then(a.cmp(&b)));
        let (low, high) = indices.split_at_mut(middle);
        let a = build(tris, centres, low, offset, nodes);
        let b = build(tris, centres, high, offset + middle, nodes);
        nodes[index as usize].2 = a;
        nodes[index as usize].3 = b;
        index
    }
    let centres: Vec<[f32; 2]> = tris.iter().map(|t| [0, 1].map(|axis| t.iter().map(|v| v[axis]).sum::<f32>())).collect();
    let mut indices: Vec<usize> = (0..tris.len()).collect();
    let mut nodes = Vec::new();
    build(&tris, &centres, &mut indices, 0, &mut nodes);
    assert_eq!(tree.nodes.len(), nodes.len());
    for (k, (new, old)) in tree.nodes.iter().zip(&nodes).enumerate() {
        assert_eq!((new.lo.map(f64::from), new.hi.map(f64::from), new.a, new.b, new.leaf), *old, "node {k}");
    }
    assert!(tree.indices.iter().map(|&i| i as usize).eq(indices.into_iter()), "the triangles' order differs");
}

/// The interval test that skips nodes above or below the interval answers
/// as the full walk does: through a detailed sphere, at its vertices (on
/// edges and corners) and between, with intervals ending just at, above and
/// below its faces' heights.
#[test]
fn any_between_answers_as_the_full_walk() {
    let mesh = crate::hollow::speed_tests::bumpy_sphere(130, 260);
    let tris = triangles(&mesh).unwrap();
    let tree = HeightTree::new(&tris);
    let (mut yes, mut no) = (0, 0);
    for (k, v) in mesh.vertices.iter().enumerate().step_by(13) {
        let (x, y, z) = (f64::from(v[0]), f64::from(v[1]), f64::from(v[2]));
        for (dx, dy) in [(0.0, 0.0), (0.13, -0.07), (1e-7, 0.0)] {
            for (lo, hi) in [(z - 1e-5, z + 1e-5), (z, z + 30.0), (z - 30.0, z), (-1e9, 1e9), (z + 1e-4, z + 2.0), (z - (k % 7) as f64, z - 1e-3)] {
                let full = tree.any(&tris, x + dx, y + dy, &|h| h > lo && h < hi);
                assert_eq!(tree.any_between(&tris, x + dx, y + dy, lo, hi), full, "({x}, {y}) between {lo} and {hi}");
                if full { yes += 1 } else { no += 1 }
            }
        }
    }
    assert!(yes > 500 && no > 500, "{yes} found, {no} not");
}
