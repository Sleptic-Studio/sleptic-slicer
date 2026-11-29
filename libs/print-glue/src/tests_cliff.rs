// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
use super::*;

fn square(x0: f64, y0: f64, side: f64) -> Ring {
    vec![[x0, y0], [x0 + side, y0], [x0 + side, y0 + side], [x0, y0 + side]]
}

fn area_of(points: &[[f64; 2]], tris: &[[usize; 3]]) -> f64 {
    tris.iter().map(|t| signed_area(&[points[t[0]], points[t[1]], points[t[2]]])).sum()
}

/// Every edge is used once in each direction: a closed, consistently wound
/// surface (no inner walls, no gaps).
fn closed(mesh: &IndexedMesh) -> bool {
    let mut edges = std::collections::HashMap::new();
    for face in &mesh.faces {
        let ids = face.vertices;
        for k in 0..3 {
            *edges.entry((ids[k], ids[(k + 1) % 3])).or_insert(0) += 1;
        }
    }
    edges.iter().all(|(&(a, b), &n)| n == 1 && edges.get(&(b, a)) == Some(&1))
}

fn z_extent_at(mesh: &IndexedMesh, z: f32) -> [f32; 2] {
    let xs: Vec<f32> = mesh.vertices.iter().filter(|v| (v[2] - z).abs() < 1e-5).map(|v| v[0]).collect();
    [xs.iter().copied().fold(f32::MAX, f32::min), xs.iter().copied().fold(f32::MIN, f32::max)]
}

#[test]
fn a_square_with_a_hole_triangulates_to_its_area() {
    let shape = normalized(&Shape { outer: square(0.0, 0.0, 4.0), holes: vec![square(1.0, 1.0, 2.0)] });
    let tris = triangulate(&shape).unwrap();
    let points: Vec<[f64; 2]> = shape.outer.iter().chain(shape.holes.iter().flatten()).copied().collect();
    assert!((area_of(&points, &tris) - 12.0).abs() < 1e-9);
    assert!(tris.iter().all(|t| signed_area(&[points[t[0]], points[t[1]], points[t[2]]]) > 0.0));
}

#[test]
fn a_concave_outline_triangulates_inside_itself() {
    // An L: the ear at the inner corner must not be cut across.
    let l = vec![[0.0, 0.0], [3.0, 0.0], [3.0, 1.0], [1.0, 1.0], [1.0, 3.0], [0.0, 3.0]];
    let tris = triangulate(&normalized(&Shape { outer: l.clone(), holes: vec![] })).unwrap();
    assert!((area_of(&l, &tris) - 5.0).abs() < 1e-9);
}

/// The owner's cliff: an upright 0.2 mm foot moved in, then a 45 degree
/// lean out to the full outline on top, so a scraper's tip goes under it.
#[test]
fn the_slab_leans_out_from_an_upright_lip() {
    let mesh = cliff_slab(&[Shape { outer: square(0.0, 0.0, 10.0), holes: vec![] }], 1.0, 0.8).unwrap();
    assert!(closed(&mesh));
    assert_eq!(z_extent_at(&mesh, 0.0), [0.8, 9.2]);
    assert_eq!(z_extent_at(&mesh, 0.2), [0.8, 9.2]);
    assert_eq!(z_extent_at(&mesh, 1.0), [0.0, 10.0]);
    // Nothing below the plate, nothing wider at the bottom than the top.
    assert!(mesh.vertices.iter().all(|v| v[2] >= 0.0));
}

#[test]
fn the_slope_never_goes_under_30_degrees() {
    let mesh = cliff_slab(&[Shape { outer: square(0.0, 0.0, 10.0), holes: vec![] }], 1.0, 5.0).unwrap();
    // R292: 0.8 mm of height above the lip at 30 degrees from the plate
    // allows 0.8 / tan 30 = 1.386 mm of overhang, no more.
    assert!((z_extent_at(&mesh, 0.0)[0] - 0.8 / 30f32.to_radians().tan()).abs() < 1e-4);
}

/// Overlapping pads become one closed solid: no inner walls left to show
/// through from below (the bottom view's thin lines).
#[test]
fn overlapping_pads_join_into_one_closed_slab() {
    let pads = vec![circle([0.0, 0.0], 2.0, 40), circle([3.0, 0.0], 2.0, 40), circle([1.5, 2.5], 2.0, 40)];
    let shapes = union(&pads);
    assert_eq!(shapes.len(), 1);
    let mesh = cliff_slab(&shapes, 1.0, 0.5).unwrap();
    assert!(closed(&mesh));
    let walls_inside = mesh
        .vertices
        .iter()
        .filter(|v| v[2] == 0.0)
        .filter(|v| (v[0] as f64).hypot(v[1] as f64) < 1.0)
        .count();
    assert_eq!(walls_inside, 0, "a pad's own wall stands inside the joined slab");
}

#[test]
fn a_ring_shaped_raft_keeps_its_hole_and_widens_it_underneath() {
    let shapes = union(&[square(0.0, 0.0, 10.0)]);
    let with_hole = vec![Shape { outer: shapes[0].outer.clone(), holes: vec![square(3.0, 3.0, 4.0)] }];
    let mesh = cliff_slab(&with_hole, 1.0, 0.5).unwrap();
    assert!(closed(&mesh));
    // Under the hole's edge the material is cut back too: the hole is wider
    // at the plate than at the top.
    let hole_bottom = mesh
        .vertices
        .iter()
        .filter(|v| v[2] == 0.0 && v[1] > 2.0 && v[1] < 8.0 && v[0] > 1.0 && v[0] < 9.0)
        .map(|v| v[0])
        .fold(f32::MAX, f32::min);
    assert!((hole_bottom - 2.5).abs() < 1e-4, "{hole_bottom}");
}

/// Two pads that barely touch leave a neck thinner than the undercut; the
/// slab still closes, with a smaller undercut (or none) there.
#[test]
fn a_thin_neck_falls_back_instead_of_folding() {
    let pads = vec![circle([0.0, 0.0], 2.0, 48), circle([3.95, 0.0], 2.0, 48)];
    let shapes = union(&pads);
    assert_eq!(shapes.len(), 1);
    let mesh = cliff_slab(&shapes, 1.0, 0.8).unwrap();
    assert!(closed(&mesh));
}



/// The lattice raft that came out "unrepresentable" (R282, a 24-model
/// benchmark part tilted 30/20): its joined outline has 123 holes, and with
/// some of them several bridges reach the same outline corner. Each new bridge
/// must join the copy of that corner that faces it, or the ears jam. Every
/// prefix of the holes is tried, as each is a valid outline of its own.
#[test]
fn a_lattice_raft_with_many_holes_triangulates() {
    let text = include_str!("test_data/r282_lattice_feet.txt");
    let feet: Vec<[f64; 2]> = text
        .trim()
        .trim_matches(|c| c == '[' || c == ']')
        .split("], [")
        .map(|p| {
            let v: Vec<f64> = p.split(", ").map(|x| x.parse().unwrap()).collect();
            [v[0], v[1]]
        })
        .collect();
    let (pad, half) = (2.5, 0.6);
    let struts = crate::supports::raft_struts(&feet);
    let mut outlines: Vec<Ring> = struts
        .iter()
        .map(|&(a, b)| crate::supports::stadium(feet[a], feet[b], half))
        .collect();
    outlines.extend(feet.iter().map(|&f| circle(f, pad, 40)));
    let shapes = union(&outlines);
    assert_eq!(shapes.len(), 1);
    let shape = normalized(&shapes[0]);
    assert!(shape.holes.len() > 100);
    for count in 0..=shape.holes.len() {
        let part = Shape { outer: shape.outer.clone(), holes: shape.holes[..count].to_vec() };
        assert!(triangulate(&part).is_some(), "{count} holes");
    }
    assert!(cliff_slab(&shapes, 1.0, half / 2.0).is_some());
}

/// The strip caps (the fallback where ear clipping jams) close the slab and
/// cover exactly the outline, holes and cliff included.
#[test]
fn strip_caps_close_the_slab_and_cover_the_outline() {
    let ring_with_holes = Shape {
        outer: vec![[0.0, 0.0], [12.0, 0.0], [14.0, 7.0], [12.0, 12.0], [0.0, 12.0]],
        holes: vec![square(2.0, 2.0, 3.0), square(7.0, 6.0, 3.0), circle([3.5, 9.0], 1.2, 12)],
    };
    for undercut in [0.0, 0.5] {
        let mesh = slab_with(std::slice::from_ref(&ring_with_holes), 0.0, 0.2, 1.0, undercut, false).unwrap();
        assert!(closed(&mesh), "undercut {undercut}");
        let up: f64 = mesh
            .faces
            .iter()
            .filter(|f| f.normal[2] > 0.99)
            .map(|f| f.vertices.map(|i| mesh.vertices[usize::from(i)].coords()))
            .map(|[a, b, c]| f64::from(((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])) / 2.0))
            .sum();
        assert!((up - area(&normalized(&ring_with_holes))).abs() < 1e-3, "{up}");
    }
}

/// R290, from review: an undercut deeper than the pad is thick would pass
/// through the pad's centre and come out turned inside out (a 2 mm radius
/// pad inset 4.8 mm became radius -2.8 mm, folded walls). The foot must stay
/// inside the top and smaller than it.
#[test]
fn an_undercut_deeper_than_the_pad_never_folds() {
    let top = Shape { outer: circle([0.0, 0.0], 2.0, 32), holes: Vec::new() };
    let foot = foot_of(&top, 4.8);
    let reach = foot.outer.iter().map(|p| p[0].hypot(p[1])).fold(0.0f64, f64::max);
    assert!(reach <= 2.0 + 1e-6, "foot reaches {reach} mm");
    assert!(signed_area(&foot.outer) > 0.0);
}

/// `clip_ears` before the ring grid (a stacked plate's tray platform, 45,000
/// points: 3.8 s per cap): every ring point tested against every ear.
fn clip_ears_reference(points: &[[f64; 2]], polygon: Vec<usize>) -> Option<Vec<[usize; 3]>> {
    clip_ears_reference_counted(points, polygon, &mut 0)
}

fn clip_ears_reference_counted(points: &[[f64; 2]], polygon: Vec<usize>, tested: &mut u64) -> Option<Vec<[usize; 3]>> {
    let mut ring = polygon;
    let mut out = Vec::with_capacity(ring.len());
    let mut i = 0;
    let mut stalled = 0;
    while ring.len() > 3 {
        let n = ring.len();
        let (a, b, c) = (ring[(i + n - 1) % n], ring[i % n], ring[(i + 1) % n]);
        let (pa, pb, pc) = (points[a], points[b], points[c]);
        let convex = cross(pa, pb, pc) > 1e-14;
        let ear = convex
            && ring.iter().all(|&k| {
                *tested += 1;
                let q = points[k];
                q == pa || q == pb || q == pc || !in_triangle(pa, pb, pc, q)
            });
        if ear {
            out.push([a, b, c]);
            ring.remove(i % n);
            stalled = 0;
            if i >= ring.len() {
                i = 0;
            }
        } else {
            i = (i + 1) % n;
            stalled += 1;
            if stalled > n {
                let strict = |p: [f64; 2], a: [f64; 2], b: [f64; 2], c: [f64; 2]| {
                    cross(a, b, p) > 1e-12 && cross(b, c, p) > 1e-12 && cross(c, a, p) > 1e-12
                };
                if let Some(k) = (0..n).find(|&k| {
                    let (pa, pb, pc) = (points[ring[(k + n - 1) % n]], points[ring[k]], points[ring[(k + 1) % n]]);
                    cross(pa, pb, pc) > 1e-14 && ring.iter().all(|&q| !strict(points[q], pa, pb, pc))
                }) {
                    out.push([ring[(k + n - 1) % n], ring[k], ring[(k + 1) % n]]);
                    ring.remove(k);
                    stalled = 0;
                    i = 0;
                    continue;
                }
                let k = (0..n).find(|&k| {
                    let (a, b, c) = (ring[(k + n - 1) % n], ring[k], ring[(k + 1) % n]);
                    cross(points[a], points[b], points[c]).abs() <= 1e-14
                })?;
                out.push([ring[(k + n - 1) % n], ring[k], ring[(k + 1) % n]]);
                ring.remove(k);
                stalled = 0;
                i = 0;
            }
        }
    }
    if ring.len() == 3 {
        out.push([ring[0], ring[1], ring[2]]);
    }
    Some(out)
}

/// A tray platform's kind of outline: round pads on a grid joined by struts,
/// `n` by `n`, as one shape with holes between them.
fn lattice_platform(n: usize) -> Vec<Shape> {
    let mut rings: Vec<Ring> = Vec::new();
    for i in 0..n {
        for j in 0..n {
            let c = [i as f64 * 6.0, j as f64 * 6.0];
            rings.push(circle(c, 1.6, 24));
            if i + 1 < n {
                rings.push(crate::supports::stadium(c, [c[0] + 6.0, c[1]], 0.6));
            }
            if j + 1 < n {
                rings.push(crate::supports::stadium(c, [c[0], c[1] + 6.0], 0.6));
            }
        }
    }
    union(&rings)
}

/// The ring grid finds exactly the ears every-point testing found, in the
/// same order, on a platform with hundreds of holes and touching seams.
#[test]
fn ears_from_the_ring_grid_are_the_reference_ears() {
    for n in [3, 8, 14] {
        for shape in lattice_platform(n) {
            let mut points: Vec<[f64; 2]> = shape.outer.clone();
            points.extend(shape.holes.iter().flatten().copied());
            // The same bridged polygon both ways: `triangulate` bridges, then
            // clips; the reference clips that polygon by testing every point.
            let ours = triangulate(&shape).expect("triangulates");
            let polygon = bridged_polygon(&shape).expect("bridges");
            let reference = clip_ears_reference(&polygon.0, polygon.1).expect("triangulates");
            assert_eq!(ours, reference, "{n} x {n} pads");
            assert!(!points.is_empty());
        }
    }
}

/// A slab made from a plan worked out once is bit for bit the slab made in
/// one go, at any height (Stack tiers makes every tray's platform from one).
#[test]
fn a_slab_from_its_plan_is_the_slab() {
    let shapes = lattice_platform(5);
    let plan = slab_plan(&shapes, 0.0);
    for (bottom, top) in [(0.0, 1.0), (37.25, 38.75), (101.3, 102.8)] {
        let once = slab(&shapes, bottom, 0.0, top, 0.0).unwrap();
        let planned = slab_from(&plan, bottom, 0.0, top).unwrap();
        let bits = |m: &IndexedMesh| m.vertices.iter().map(|v| v.coords().map(f32::to_bits)).collect::<Vec<_>>();
        assert_eq!(bits(&once), bits(&planned));
        assert_eq!(once.faces, planned.faces);
    }
}

/// The ring grid looks only near each ear: on a platform of 576 pads (some
/// 11,600 points) it clips several times faster than testing every point
/// (a 306-part stack's tray, 45,000 points, took 3.8 s a cap that way).
#[test]
fn the_ring_grid_clips_a_big_platform_quickly() {
    let shapes = lattice_platform(24);
    let (points, polygon) = bridged_polygon(&shapes[0]).unwrap();
    assert!(points.len() > 10_000, "{}", points.len());
    POINT_TESTS.with(|n| n.set(0));
    let ours = clip_ears(&points, polygon.clone()).unwrap();
    let fast = POINT_TESTS.with(std::cell::Cell::get);
    let mut slow = 0;
    let reference = clip_ears_reference_counted(&points, polygon, &mut slow).unwrap();
    assert_eq!(ours, reference);
    // Counted, not timed: the same on any machine and under any load.
    assert!(fast * 20 < slow, "{fast} points tested with the grid, {slow} without");
}
