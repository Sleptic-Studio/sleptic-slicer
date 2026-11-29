// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0

//! Per-vertex shading normals for the viewer.
//!
//! The mesh shader used to light every pixel by a normal taken from
//! screen-space derivatives of its position: flat facets, and on thin round
//! parts (support tips, branches, pillars) a normal that changed from one
//! 2x2 pixel block to the next, which read as pixelated stair steps.
//! Here each corner of a triangle gets the average of the normals of the
//! faces round its vertex that meet this face at under [`CREASE_DEG`], each
//! weighted by its angle at the vertex: round surfaces shade smoothly, real
//! edges (a cube's, a pillar's end caps) stay sharp. A vertex shared by
//! faces on both sides of an edge is split into one vertex per side.

use std::collections::HashMap;

/// Support parts: faces meeting at less than this (degrees) shade as one
/// smooth surface. Above the 45 degrees between an 8-sided support's faces,
/// below a cube's 90.
pub(crate) const CREASE_DEG: f32 = 50.0;

/// Models: a lower crease, so a 45 degree chamfer or bevel stays an edge.
/// At 50 degrees it was blended into the faces either side and shaded as a
/// rounded fillet (Sleptic: embossed letters "roll when they are supposed
/// to be sharp"). Curved surfaces exported for printing are tessellated far
/// finer than 30 degrees between faces, so they still shade smoothly.
pub(crate) const MODEL_CREASE_DEG: f32 = 30.0;

/// Faces within this many degrees of each other are one flat surface: a
/// flat face in an STL is often many triangles a few hundredths of a degree
/// apart from rounding. Shading them one by one shows that noise; together
/// they shade as the one surface they are. Blending proper is between this
/// and the crease.
pub(crate) const FLAT_DEG: f32 = 0.5;

/// Whether each vertex sits on a crease: two of its faces meet at
/// `crease_deg` or more.
fn on_crease(positions: &[[f32; 3]], triangles: &[[u32; 3]], crease_deg: f32) -> Vec<bool> {
    let p = |i: u32| glam::Vec3::from(positions[i as usize]);
    let mut faces: Vec<Vec<glam::Vec3>> = vec![Vec::new(); positions.len()];
    for t in triangles {
        let n = (p(t[1]) - p(t[0])).cross(p(t[2]) - p(t[0])).normalize_or_zero();
        if n == glam::Vec3::ZERO {
            continue;
        }
        for &v in t {
            faces[v as usize].push(n);
        }
    }
    let cos_crease = crease_deg.to_radians().cos();
    faces
        .iter()
        .map(|ns| ns.iter().enumerate().any(|(i, a)| ns[i + 1..].iter().any(|b| a.dot(*b) < cos_crease)))
        .collect()
}

/// How far each vertex lies in a hollow, 0 (flat or bulging) to 1 (deep
/// crease), for shading recesses darker as a real print's are (R316). A
/// vertex whose neighbours rise above its tangent plane is in a hollow;
/// the measure is the mean rise per unit of edge length, smoothed over the
/// neighbourhood a few times so a whole fold darkens, not single triangles.
///
/// Vertices on a crease (`sharp`) get none and pass none on: a recess
/// darkness there was spread across every triangle touching the vertex, so
/// a long flat triangle running from a letter's foot to the hull's edge
/// shaded as a dark curved smear (Sleptic: Benchy's underside lettering).
pub(crate) fn cavities(positions: &[[f32; 3]], triangles: &[[u32; 3]], sharp: &[bool]) -> Vec<f32> {
    const PASSES: usize = 3;
    const STRENGTH: f32 = 2.5;
    let p = |i: u32| glam::Vec3::from(positions[i as usize]);
    // Area-weighted vertex normals, no creases: the tangent plane.
    let mut normal = vec![glam::Vec3::ZERO; positions.len()];
    let mut neighbours: Vec<Vec<u32>> = vec![Vec::new(); positions.len()];
    for t in triangles {
        let n = (p(t[1]) - p(t[0])).cross(p(t[2]) - p(t[0]));
        for k in 0..3 {
            normal[t[k] as usize] += n;
            let (a, b) = (t[k], t[(k + 1) % 3]);
            neighbours[a as usize].push(b);
            neighbours[b as usize].push(a);
        }
    }
    let sharp = |v: usize| sharp.get(v).copied().unwrap_or(false);
    let mut cavity: Vec<f32> = (0..positions.len())
        .map(|v| {
            if sharp(v) {
                return 0.0;
            }
            let n = normal[v].normalize_or_zero();
            let ring = &neighbours[v];
            if ring.is_empty() || n == glam::Vec3::ZERO {
                return 0.0;
            }
            let here = glam::Vec3::from(positions[v]);
            let rise: f32 = ring
                .iter()
                .map(|&u| {
                    let d = p(u) - here;
                    let len = d.length();
                    if len > 1e-12 { n.dot(d) / len } else { 0.0 }
                })
                .sum();
            (rise / ring.len() as f32 * STRENGTH).clamp(0.0, 1.0)
        })
        .collect();
    for _ in 0..PASSES {
        cavity = (0..positions.len())
            .map(|v| {
                let ring: Vec<u32> = neighbours[v].iter().copied().filter(|&u| !sharp(u as usize)).collect();
                if sharp(v) || ring.is_empty() {
                    return cavity[v];
                }
                let around: f32 = ring.iter().map(|&u| cavity[u as usize]).sum::<f32>() / ring.len() as f32;
                0.5 * cavity[v] + 0.5 * around
            })
            .collect();
    }
    cavity
}

/// Vertices (position, normal, cavity) and triangle indices for
/// `positions` and `triangles`, split where faces meet at a crease.
///
/// Each face counts towards a corner's normal by its area times its angle
/// at the corner (face area weighting, as CAD-style viewers do). By angle
/// alone a bevel's thin strips pulled as hard as a big flat face, so the
/// face's corners tilted and its large triangles shaded in visible
/// diagonals (the maintainer, Benchy's cabin roof); now the flat face holds
/// its corners and the strips bend to meet it, as a fillet meets its face.
pub(crate) fn smooth_vertices(
    positions: &[[f32; 3]],
    triangles: &[[u32; 3]],
    crease_deg: f32,
) -> (Vec<([f32; 3], [f32; 3], f32)>, Vec<u32>) {
    let hollow = cavities(positions, triangles, &on_crease(positions, triangles, crease_deg));
    let p = |i: u32| glam::Vec3::from(positions[i as usize]);
    let face_normal: Vec<glam::Vec3> = triangles
        .iter()
        .map(|t| {
            (p(t[1]) - p(t[0]))
                .cross(p(t[2]) - p(t[0]))
                .normalize_or_zero()
        })
        .collect();
    let face_area: Vec<f32> = triangles
        .iter()
        .map(|t| 0.5 * (p(t[1]) - p(t[0])).cross(p(t[2]) - p(t[0])).length())
        .map(|a| if a.is_finite() { a } else { 0.0 })
        .collect();
    // The angle of each triangle at each of its corners.
    let corner_angle: Vec<[f32; 3]> = triangles
        .iter()
        .map(|t| {
            std::array::from_fn(|k| {
                let a = p(t[k]);
                let (b, c) = (p(t[(k + 1) % 3]), p(t[(k + 2) % 3]));
                (b - a).angle_between(c - a)
            })
        })
        .map(|a: [f32; 3]| a.map(|x| if x.is_finite() { x } else { 0.0 }))
        .collect();
    // The faces round each vertex, as (face, corner).
    let mut start = vec![0u32; positions.len() + 1];
    for t in triangles {
        for &v in t {
            start[v as usize + 1] += 1;
        }
    }
    for i in 0..positions.len() {
        start[i + 1] += start[i];
    }
    let mut fill = start.clone();
    let mut around = vec![(0u32, 0u8); triangles.len() * 3];
    for (f, t) in triangles.iter().enumerate() {
        for (k, &v) in t.iter().enumerate() {
            around[fill[v as usize] as usize] = (f as u32, k as u8);
            fill[v as usize] += 1;
        }
    }
    let cos_crease = crease_deg.to_radians().cos();
    let cos_flat = FLAT_DEG.to_radians().cos();
    let mut out: Vec<([f32; 3], [f32; 3], f32)> = Vec::with_capacity(positions.len());
    let mut index = Vec::with_capacity(triangles.len() * 3);
    let mut seen: HashMap<(u32, [i16; 3]), u32> = HashMap::with_capacity(positions.len());
    for (f, t) in triangles.iter().enumerate() {
        let own = face_normal[f];
        for &v in t {
            // The corner's own flat surface (faces within FLAT_DEG), then
            // the faces blended with it (within the crease), each by area
            // times corner angle.
            let (mut surface, mut sum) = (glam::Vec3::ZERO, glam::Vec3::ZERO);
            for &(g, k) in &around[start[v as usize] as usize..start[v as usize + 1] as usize] {
                let n = face_normal[g as usize];
                let weight = face_area[g as usize] * corner_angle[g as usize][k as usize];
                let cos = n.dot(own);
                if cos >= cos_flat {
                    surface += n * weight;
                }
                if cos >= cos_crease {
                    sum += n * weight;
                }
            }
            let normal = if sum.length_squared() > 1e-30 {
                sum.normalize()
            } else if surface.length_squared() > 1e-30 {
                surface.normalize()
            } else {
                own
            };
            let key = (v, normal.to_array().map(|c| (c * 4096.0).round() as i16));
            let id = *seen.entry(key).or_insert_with(|| {
                out.push((positions[v as usize], normal.to_array(), hollow[v as usize]));
                (out.len() - 1) as u32
            });
            index.push(id);
        }
    }
    (out, index)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ring of `sides` quads round the Z axis, radius 1, height 1.
    fn tube(sides: u32) -> (Vec<[f32; 3]>, Vec<[u32; 3]>) {
        let mut positions = Vec::new();
        for z in [0.0, 1.0] {
            for i in 0..sides {
                let a = i as f32 * std::f32::consts::TAU / sides as f32;
                positions.push([a.cos(), a.sin(), z]);
            }
        }
        let mut triangles = Vec::new();
        for i in 0..sides {
            let j = (i + 1) % sides;
            triangles.push([i, j, sides + j]);
            triangles.push([i, sides + j, sides + i]);
        }
        (positions, triangles)
    }

    /// A round surface shades smoothly: each vertex of a 24-sided tube gets
    /// a normal pointing straight out from the axis, not a facet's.
    #[test]
    fn a_round_tube_gets_radial_normals() {
        let (positions, triangles) = tube(24);
        let (vertices, index) = smooth_vertices(&positions, &triangles, CREASE_DEG);
        assert_eq!(vertices.len(), positions.len(), "no seam on a smooth tube");
        assert_eq!(index.len(), triangles.len() * 3);
        for (p, n, _) in &vertices {
            let radial = glam::Vec3::new(p[0], p[1], 0.0).normalize();
            assert!(glam::Vec3::from(*n).dot(radial) > 0.999, "{n:?} at {p:?}");
        }
    }

    /// An 8-sided support part (45 degrees between faces) is still smooth.
    #[test]
    fn an_eight_sided_part_is_still_smooth() {
        let (positions, triangles) = tube(8);
        let (vertices, _) = smooth_vertices(&positions, &triangles, CREASE_DEG);
        assert_eq!(vertices.len(), positions.len());
    }

    /// A cube's edges stay sharp: each corner splits into three vertices,
    /// one per face, each with that face's normal.
    #[test]
    fn a_cube_keeps_its_edges() {
        let positions: Vec<[f32; 3]> = (0..8)
            .map(|i| [(i & 1) as f32, ((i >> 1) & 1) as f32, ((i >> 2) & 1) as f32])
            .collect();
        let triangles = vec![
            [0, 2, 1],
            [1, 2, 3],
            [4, 5, 6],
            [5, 7, 6],
            [0, 1, 4],
            [1, 5, 4],
            [2, 6, 3],
            [3, 6, 7],
            [0, 4, 2],
            [2, 4, 6],
            [1, 3, 5],
            [3, 7, 5],
        ];
        let (vertices, _) = smooth_vertices(&positions, &triangles, CREASE_DEG);
        assert_eq!(vertices.len(), 24);
        for (_, n, _) in &vertices {
            let biggest = n.iter().map(|c| c.abs()).fold(0.0, f32::max);
            assert!((biggest - 1.0).abs() < 1e-5, "{n:?} is not a face normal");
        }
    }

    /// R316: a box seen from outside has no hollows; the same box seen
    /// from inside (faces turned in) is all hollow, so its corners shade
    /// darker, as a print's recesses do.
    #[test]
    fn hollows_are_found_and_bulges_are_not() {
        let positions: Vec<[f32; 3]> = (0..8)
            .map(|i| [(i & 1) as f32, ((i >> 1) & 1) as f32, ((i >> 2) & 1) as f32])
            .collect();
        let outward = vec![
            [0, 2, 1], [1, 2, 3], [4, 5, 6], [5, 7, 6], [0, 1, 4], [1, 5, 4],
            [2, 6, 3], [3, 6, 7], [0, 4, 2], [2, 4, 6], [1, 3, 5], [3, 7, 5],
        ];
        assert!(cavities(&positions, &outward, &[]).iter().all(|&c| c == 0.0));
        let inward: Vec<[u32; 3]> = outward.iter().map(|t| [t[0], t[2], t[1]]).collect();
        assert!(cavities(&positions, &inward, &[]).iter().all(|&c| c > 0.5), "{:?}", cavities(&positions, &inward, &[]));
    }

    /// A bar with one edge cut by a 45 degree chamfer, as an extruded
    /// profile.
    fn chamfered_bar() -> (Vec<[f32; 3]>, Vec<[u32; 3]>) {
        // Profile in x-z: (0,0) (2,0) (2,1) (1,2) (0,2), extruded along y.
        let profile = [[0.0, 0.0], [2.0, 0.0], [2.0, 1.0], [1.0, 2.0], [0.0, 2.0]];
        let mut positions = Vec::new();
        for y in [0.0, 4.0] {
            for [x, z] in profile {
                positions.push([x, y, z]);
            }
        }
        let n = profile.len() as u32;
        let mut triangles = Vec::new();
        for i in 0..n {
            let j = (i + 1) % n;
            triangles.push([i, j, n + j]);
            triangles.push([i, n + j, n + i]);
        }
        for i in 1..n - 1 {
            triangles.push([0, i + 1, i]);
            triangles.push([n, n + i, n + i + 1]);
        }
        (positions, triangles)
    }

    /// Sleptic: a 45 degree chamfer on a model shaded as a rounded edge.
    /// With the model crease every corner keeps its own face's normal.
    #[test]
    fn a_models_chamfer_stays_sharp() {
        let (positions, triangles) = chamfered_bar();
        let (vertices, index) = smooth_vertices(&positions, &triangles, MODEL_CREASE_DEG);
        let p = |i: u32| glam::Vec3::from(positions[i as usize]);
        for (f, t) in triangles.iter().enumerate() {
            let own = (p(t[1]) - p(t[0])).cross(p(t[2]) - p(t[0])).normalize();
            for k in 0..3 {
                let n = glam::Vec3::from(vertices[index[3 * f + k] as usize].1);
                assert!(n.dot(own) > 0.9999, "face {f} corner {k}: {n:?} vs {own:?}");
            }
        }
        // The support crease still rounds it, as before.
        let (vertices, index) = smooth_vertices(&positions, &triangles, CREASE_DEG);
        assert!(index.iter().any(|&i| {
            let n = vertices[i as usize].1;
            n[0].abs() > 0.01 && n[0].abs() < 0.99 && n[2].abs() > 0.01
        }));
    }

    /// Sleptic: Benchy's underside lettering smeared dark across the flat
    /// bottom. A raised block's foot is a sharp inner corner; its darkness
    /// must not reach the long flat triangles that touch it.
    #[test]
    fn sharp_inner_corners_do_not_smear_darkness() {
        // A 10 x 10 plate (top at z 0) with a 2 x 2 x 1 block on it.
        let mut positions: Vec<[f32; 3]> = vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [10.0, 10.0, 0.0], [0.0, 10.0, 0.0]];
        for z in [0.0, 1.0] {
            for [x, y] in [[4.0, 4.0], [6.0, 4.0], [6.0, 6.0], [4.0, 6.0]] {
                positions.push([x, y, z]);
            }
        }
        // The plate's top round the block's foot (long thin triangles), the
        // block's walls and its top.
        let mut triangles = vec![
            [0, 1, 5], [0, 5, 4], [1, 2, 6], [1, 6, 5], [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7],
            [8, 9, 10], [8, 10, 11],
        ];
        for i in 0..4u32 {
            let j = (i + 1) % 4;
            triangles.push([4 + i, 4 + j, 8 + j]);
            triangles.push([4 + i, 8 + j, 8 + i]);
        }
        let (vertices, _) = smooth_vertices(&positions, &triangles, MODEL_CREASE_DEG);
        for (p, _, cavity) in &vertices {
            assert_eq!(*cavity, 0.0, "darkness at {p:?}");
        }
        // Without the crease rule the block's foot is a deep hollow.
        assert!(cavities(&positions, &triangles, &[]).iter().any(|&c| c > 0.05));
    }

    /// The maintainer: the flat top of Benchy's cabin roof shaded in
    /// diagonals. A flat 10 x 10 face (two big triangles) with a 0.2 mm
    /// bevel strip at 20 degrees along one edge: the face's corners keep its
    /// normal (within half a degree), so the face shades flat.
    #[test]
    fn a_big_flat_face_is_not_tilted_by_a_thin_bevel() {
        let drop = -0.2 * 20f32.to_radians().tan();
        let positions = vec![
            [0.0, 0.0, 0.0],
            [10.0, 0.0, 0.0],
            [10.0, 10.0, 0.0],
            [0.0, 10.0, 0.0],
            [10.2, 0.0, drop],
            [10.2, 10.0, drop],
        ];
        let triangles = vec![[0, 1, 2], [0, 2, 3], [1, 4, 5], [1, 5, 2]];
        let (vertices, index) = smooth_vertices(&positions, &triangles, MODEL_CREASE_DEG);
        for f in 0..2 {
            for k in 0..3 {
                let n = glam::Vec3::from(vertices[index[3 * f + k] as usize].1);
                let tilt = n.angle_between(glam::Vec3::Z).to_degrees();
                assert!(tilt < FLAT_DEG, "flat face corner tilted {tilt} degrees");
            }
        }
        // The bevel still blends into the face (it is under the crease):
        // its corner on the face's edge leans toward the face's normal.
        let strip = glam::Vec3::from(vertices[index[6] as usize].1);
        assert!(strip.angle_between(glam::Vec3::Z).to_degrees() < 10.0);
    }

    /// Faces a few hundredths of a degree apart (an STL's rounding on a flat
    /// face) shade as one surface: every corner gets the same normal.
    #[test]
    fn near_coplanar_triangles_shade_as_one_surface() {
        let positions = vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [10.0, 10.0, 0.002], [0.0, 10.0, 0.0], [5.0, 5.0, -0.001]];
        let triangles = vec![[0, 1, 4], [1, 2, 4], [2, 3, 4], [3, 0, 4]];
        let (vertices, _) = smooth_vertices(&positions, &triangles, MODEL_CREASE_DEG);
        let centre: Vec<_> = vertices.iter().filter(|v| v.0 == [5.0, 5.0, -0.001]).collect();
        assert_eq!(centre.len(), 1, "one normal at the shared corner");
    }
}
