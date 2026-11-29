// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0

//! Speed work on support building answers exactly as before (the
//! maintainer: Auto prepare twice as fast, the same result).

use super::*;

/// Which model each point belongs to, as [`support_owners`] found it before
/// it filed the points in plan cells: every point over a model's footprint
/// against every face of it.
fn owners_testing_every_face(scene: &sc_scene::Scene, points: &[SupportPoint]) -> Vec<Option<sc_scene::NodeId>> {
    let mut owners = vec![None; points.len()];
    let mut distances = vec![f64::INFINITY; points.len()];
    for id in scene.reachable_leaves(sc_scene::CsgPolicy::Descend, sc_scene::ReferencePolicy::Skip).unwrap() {
        let mesh = sc_scene::bake::bake_leaf_to_world(scene, id).unwrap();
        let (mut lo, mut hi) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
        for v in &mesh.vertices {
            for axis in 0..2 {
                lo[axis] = lo[axis].min(v[axis]);
                hi[axis] = hi[axis].max(v[axis]);
            }
        }
        let over: Vec<usize> = (0..points.len())
            .filter(|&i| (0..2).all(|axis| points[i].position[axis] >= lo[axis] - 1e-3 && points[i].position[axis] <= hi[axis] + 1e-3))
            .collect();
        for face in &mesh.faces {
            let [a, b, c] = face.vertices.map(|v| mesh.vertices[usize::from(v)].coords().map(f64::from));
            let det = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            if det.abs() < 1e-15 {
                continue;
            }
            for &i in &over {
                let [x, y, z] = points[i].position.map(f64::from);
                let u = ((x - a[0]) * (c[1] - a[1]) - (y - a[1]) * (c[0] - a[0])) / det;
                let v = ((b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0])) / det;
                if u < -1e-5 || v < -1e-5 || u + v > 1.00001 {
                    continue;
                }
                let distance = (a[2] + u * (b[2] - a[2]) + v * (c[2] - a[2]) - z).abs();
                if distance < distances[i] {
                    distances[i] = distance;
                    owners[i] = Some(id);
                }
            }
        }
    }
    owners
}

/// Points filed in plan cells meet the faces they pass, in order, as when
/// each met every face: on two overlapping detailed spheres (their walls
/// nearly vertical faces, each sliver still tested against every point),
/// points at the vertices themselves (on edges and corners), between them,
/// and off both.
#[test]
fn support_owners_find_the_owners_testing_every_face_found() {
    use sc_mesh_core::transform::{AffineTransform3D, Transform3D};
    use sc_scene::{LeafPayload, Scene};
    let mesh = std::sync::Arc::new(crate::hollow::speed_tests::bumpy_sphere(130, 260));
    let mut scene = Scene::new();
    for x in [0.0, 17.0] {
        let id = scene
            .add_leaf(
                None,
                Transform3D::Affine(AffineTransform3D::from_translation([x, 3.0, 0.0])),
                LeafPayload::Mesh(mesh.clone()),
            )
            .unwrap();
        scene.add_root(id).unwrap();
    }
    let placed = sc_scene::bake::bake_leaf_to_world(&scene, scene.roots()[0]).unwrap();
    let mut points = Vec::new();
    for v in placed.vertices.iter().step_by(11) {
        for dz in [-0.4f32, 0.0, 0.3] {
            points.push(SupportPoint { position: [v[0], v[1], v[2] + dz], normal: [0.0, 0.0, -1.0] });
        }
    }
    for i in 0..90 {
        for j in 0..60 {
            points.push(SupportPoint {
                position: [5.0 + i as f32 * 0.61, -33.0 + j as f32 * 0.79, 10.0 + (i * j % 23) as f32],
                normal: [0.0, 0.0, -1.0],
            });
        }
    }
    let owners = support_owners(&scene, &points);
    assert!(owners.iter().filter(|o| o.is_some()).count() > 5000, "few points on the parts");
    assert!(owners.iter().any(Option::is_none), "no point off the parts");
    assert_eq!(owners, owners_testing_every_face(&scene, &points));
}

/// Narrow overhang regions found from a sorted edge list are the ones the map
/// of edges found (whose outline sums came in a random order each run): on a
/// tilted detailed sphere, whose underside holds both wide and narrow
/// regions at these widths.
#[test]
fn narrow_overhang_faces_match_the_map_of_edges() {
    use std::collections::HashMap;
    fn by_map(mesh: &IndexedMesh, threshold: f64, width: f64) -> Vec<bool> {
        let n = mesh.faces.len();
        let corners = |f: usize| mesh.faces[f].vertices.map(|i| i.get());
        let over: Vec<bool> = (0..n)
            .map(|f| {
                let t = corners(f).map(|i| mesh.vertices[i as usize]);
                compute_normal_from_triangle_vertices(&t).is_ok_and(|nm| f64::from(-nm[2]) >= threshold)
            })
            .collect();
        let mut edges: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
        for f in (0..n).filter(|&f| over[f]) {
            let [a, b, c] = corners(f);
            for (u, v) in [(a, b), (b, c), (c, a)] {
                edges.entry((u.min(v), u.max(v))).or_default().push(f);
            }
        }
        let mut parent: Vec<usize> = (0..n).collect();
        fn find(parent: &mut [usize], mut i: usize) -> usize {
            while parent[i] != i {
                parent[i] = parent[parent[i]];
                i = parent[i];
            }
            i
        }
        for faces in edges.values() {
            for pair in faces.windows(2) {
                let (a, b) = (find(&mut parent, pair[0]), find(&mut parent, pair[1]));
                if a != b {
                    parent[a.max(b)] = a.min(b);
                }
            }
        }
        let xy = |i: u32| [f64::from(mesh.vertices[i as usize][0]), f64::from(mesh.vertices[i as usize][1])];
        let mut area: HashMap<usize, f64> = HashMap::new();
        let mut outline: HashMap<usize, f64> = HashMap::new();
        for f in (0..n).filter(|&f| over[f]) {
            let [a, b, c] = corners(f).map(xy);
            let root = find(&mut parent, f);
            *area.entry(root).or_default() += ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs() / 2.0;
        }
        for (&(u, v), faces) in &edges {
            if faces.len() == 1 {
                let (a, b) = (xy(u), xy(v));
                let root = find(&mut parent, faces[0]);
                *outline.entry(root).or_default() += (b[0] - a[0]).hypot(b[1] - a[1]);
            }
        }
        (0..n)
            .map(|f| {
                over[f] && {
                    let root = find(&mut parent, f);
                    let p = outline.get(&root).copied().unwrap_or(0.0);
                    p > 0.0 && 2.0 * area.get(&root).copied().unwrap_or(0.0) / p < width
                }
            })
            .collect()
    }
    let mesh = crate::hollow::speed_tests::bumpy_sphere(130, 260);
    for (threshold, width) in [(0.7, 0.5), (0.7, 3.0), (0.9, 1.5), (0.98, 40.0)] {
        let new = narrow_overhang_faces_within(&mesh, threshold, width);
        assert_eq!(new, by_map(&mesh, threshold, width), "threshold {threshold}, width {width}");
    }
}

/// Wall edges filed in the cells they pass through, looked up round a point,
/// find a segment within reach exactly when one is: against every filed
/// segment, at points on, beside and between the segments of a tilted
/// detailed sphere's overhang rim, with several reaches.
#[test]
fn wall_edges_near_finds_every_segment_within_reach() {
    use glam::DVec3;
    let mesh = crate::hollow::speed_tests::bumpy_sphere(90, 180);
    for reach in [0.35, 1.41, 3.0] {
        let walls = WallEdges::new(&mesh, 0.5, reach, None);
        let mut segments: Vec<(DVec3, DVec3)> = walls.cells.values().flatten().copied().collect();
        segments.sort_by(|x, y| x.0.to_array().partial_cmp(&y.0.to_array()).unwrap().then(x.1.to_array().partial_cmp(&y.1.to_array()).unwrap()));
        segments.dedup();
        assert!(segments.len() > 50, "{} segments", segments.len());
        let within = |p: DVec3| {
            segments.iter().any(|&(a, b)| {
                let d = b - a;
                let t = ((p - a).dot(d) / d.length_squared().max(1e-18)).clamp(0.0, 1.0);
                (a + d * t).distance(p) <= reach
            })
        };
        let (mut yes, mut no) = (0, 0);
        for (k, &(a, b)) in segments.iter().enumerate().step_by(3) {
            for t in [0.0, 0.5, 1.0] {
                for off in [DVec3::ZERO, DVec3::new(reach * 0.99, 0.0, 0.0), DVec3::new(0.0, reach * 1.01, 0.0), DVec3::new(0.3, -0.7, 0.9) * reach * (k % 3) as f64, DVec3::new(0.0, 0.0, -2.5 * reach), DVec3::new(1.9, 1.9, 0.0) * reach] {
                    let p = a + (b - a) * t + off;
                    let expected = within(p);
                    assert_eq!(walls.near(p.to_array()), expected, "reach {reach} at {p:?}");
                    if expected { yes += 1 } else { no += 1 }
                }
            }
        }
        assert!(yes > 100 && no > 20, "reach {reach}: {yes} near, {no} not");
    }
}
