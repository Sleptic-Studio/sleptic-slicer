// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0

//! The solid tree's speed work answers exactly as before (the maintainer:
//! Auto prepare twice as fast, the same result): the tree a big mesh builds
//! half at a time on several threads is node for node the one built on one,
//! its f32 storage widens to the same values, and the inside test that skips
//! what lies left of a point counts the same crossings.

use super::*;

/// A closed sphere of `rings` x `segments` with bumps, radius about 20 mm,
/// placed off the origin: over [`PARALLEL_BUILD_MIN`] faces from 130 x 260.
pub(crate) fn bumpy_sphere(rings: u32, segments: u32) -> IndexedMesh {
    use std::f64::consts::{PI, TAU};
    let at = |i: u32, j: u32| -> [f32; 3] {
        let (t, f) = (PI * f64::from(i) / f64::from(rings), TAU * f64::from(j) / f64::from(segments));
        let r = 20.0 + 0.6 * (5.0 * t).sin() * (7.0 * f).cos();
        [(31.0 + r * t.sin() * f.cos()) as f32, (-12.0 + r * t.sin() * f.sin()) as f32, (24.0 + r * t.cos()) as f32]
    };
    let mut vertices = vec![Vertex::new(at(0, 0))];
    for i in 1..rings {
        for j in 0..segments {
            vertices.push(Vertex::new(at(i, j)));
        }
    }
    vertices.push(Vertex::new(at(rings, 0)));
    let bottom = vertices.len() as u32 - 1;
    let ring = |i: u32, j: u32| 1 + (i - 1) * segments + j % segments;
    let mut ids: Vec<[u32; 3]> = Vec::new();
    for j in 0..segments {
        ids.push([0, ring(1, j + 1), ring(1, j)]);
        ids.push([bottom, ring(rings - 1, j), ring(rings - 1, j + 1)]);
    }
    for i in 1..rings - 1 {
        for j in 0..segments {
            ids.push([ring(i, j), ring(i, j + 1), ring(i + 1, j)]);
            ids.push([ring(i, j + 1), ring(i + 1, j + 1), ring(i + 1, j)]);
        }
    }
    let faces = ids
        .into_iter()
        .map(|v| {
            let n = sc_mesh_core::geometry::compute_normal_from_triangle_vertices(&v.map(|i| vertices[i as usize]))
                .unwrap_or_else(|_| Normal::new([0.0, 0.0, 1.0]));
            IndexedTriangle::from_raw_indices(n, v)
        })
        .collect();
    IndexedMesh::new(None, vertices, faces)
}

/// The tree as it was built before (one half after the other, nodes pushed
/// as they were made): nodes and the triangles' order.
fn built_one_half_at_a_time(mut triangles: Vec<Triangle>) -> (Vec<Node>, Vec<[DVec3; 3]>) {
    fn build(triangles: &mut [Triangle], offset: usize, nodes: &mut Vec<Node>) -> u32 {
        let min = triangles.iter().fold(DVec3::splat(f64::INFINITY), |a, t| a.min(t.min()));
        let max = triangles.iter().fold(DVec3::splat(f64::NEG_INFINITY), |a, t| a.max(t.max()));
        let index = nodes.len() as u32;
        if triangles.len() <= 8 {
            nodes.push(Node {
                min: Point32::new(min),
                max: Point32::new(max),
                a: offset as u32,
                b: (offset + triangles.len()) as u32,
                leaf: true,
            });
            return index;
        }
        nodes.push(Node { min: Point32::new(min), max: Point32::new(max), a: 0, b: 0, leaf: false });
        let size = max - min;
        let axis = if size.x >= size.y && size.x >= size.z {
            0
        } else if size.y >= size.z {
            1
        } else {
            2
        };
        let middle = triangles.len() / 2;
        triangles.select_nth_unstable_by(middle, |a, b| {
            (a.min()[axis] + a.max()[axis]).total_cmp(&(b.min()[axis] + b.max()[axis]))
        });
        let (low, high) = triangles.split_at_mut(middle);
        let a = build(low, offset, nodes);
        let b = build(high, offset + middle, nodes);
        let node = &mut nodes[index as usize];
        node.a = a;
        node.b = b;
        index
    }
    let mut nodes = Vec::new();
    build(&mut triangles, 0, &mut nodes);
    (nodes, triangles.iter().map(Triangle::p).collect())
}

fn mesh_triangles(mesh: &IndexedMesh) -> Vec<Triangle> {
    mesh.faces
        .iter()
        .map(|f| Triangle::new(f.vertices.map(|i| DVec3::from_array(mesh.vertices[usize::from(i)].coords().map(f64::from)))))
        .collect()
}

#[test]
fn subtree_nodes_counts_the_nodes_of_a_halved_tree() {
    fn counted(n: usize) -> usize {
        if n <= 8 { 1 } else { 1 + counted(n / 2) + counted(n - n / 2) }
    }
    for n in (0..3000).chain([32_767, 32_768, 32_769, 67_600, 595_914, 2_792_185]) {
        assert_eq!(subtree_nodes(n), counted(n), "{n} triangles");
    }
}

#[test]
fn a_big_mesh_builds_the_same_tree_on_several_threads() {
    let mesh = bumpy_sphere(130, 260);
    assert!(mesh.faces.len() >= PARALLEL_BUILD_MIN, "{} faces", mesh.faces.len());
    let tree = Tree::from_mesh(&mesh);
    let (nodes, order) = built_one_half_at_a_time(mesh_triangles(&mesh));
    assert_eq!(tree.nodes.len(), nodes.len());
    assert!(tree.nodes == nodes, "the nodes differ");
    assert!(tree.triangles.iter().map(Triangle::p).eq(order.into_iter()), "the triangles' order differs");
}

#[test]
fn the_tree_keeps_its_points_exactly() {
    let mesh = bumpy_sphere(40, 80);
    let tree = Tree::from_mesh(&mesh);
    let mut corners: Vec<[u64; 3]> = mesh.vertices.iter().map(|v| v.coords().map(|c| f64::from(c).to_bits())).collect();
    corners.sort_unstable();
    for t in &tree.triangles {
        for p in t.p() {
            assert!(corners.binary_search(&p.to_array().map(f64::to_bits)).is_ok(), "{p:?} is not a vertex");
        }
        let [a, b, c] = t.p();
        assert_eq!(t.min(), a.min(b).min(c));
        assert_eq!(t.max(), a.max(b).max(c));
    }
}

#[test]
fn inside_counts_the_same_crossings_as_the_whole_line() {
    let mesh = bumpy_sphere(130, 260);
    let tree = Tree::from_mesh(&mesh);
    let by_whole_line = |p: DVec3| {
        let mut hits = Vec::new();
        tree.crossings(p.y, p.z, &mut hits);
        let winding: f64 = hits.iter().filter(|(x, _)| *x > p.x).map(|(_, sign)| *sign).sum();
        winding.abs() > 0.5
    };
    let mut points = Vec::new();
    // Through the vertices themselves (rays along edges and corners), just
    // left and right of them, and a grid through and round the sphere.
    for v in mesh.vertices.iter().step_by(7) {
        let p = DVec3::from_array(v.coords().map(f64::from));
        for dx in [-1e-3, -1e-7, 0.0, 1e-7, 1e-3, 5.0, -5.0] {
            points.push(p + DVec3::new(dx, 0.0, 0.0));
        }
    }
    for i in 0..40 {
        for j in 0..40 {
            for k in 0..12 {
                points.push(DVec3::new(8.0 + f64::from(k) * 4.1, -36.0 + f64::from(i) * 1.21, f64::from(j) * 1.23));
            }
        }
    }
    let (mut inside, mut outside) = (0, 0);
    for p in points {
        let expected = by_whole_line(p);
        assert_eq!(tree.inside(p), expected, "at {p:?}");
        if expected {
            inside += 1;
        } else {
            outside += 1;
        }
    }
    assert!(inside > 1000 && outside > 1000, "{inside} in, {outside} out");
}
