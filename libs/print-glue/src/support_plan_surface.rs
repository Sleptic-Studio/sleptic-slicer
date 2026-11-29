// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0

//! Where on a part a contact may go, and what its mark there costs
//! (docs/SUPPORT_REBUILD_PLAN.md, 5.4).
//!
//! Spots are sampled on every face that faces down enough for a tip to meet
//! it: densely where the face overhangs past the resin's support angle (it
//! must be held), sparsely on steeper downward faces (a contact there can
//! still carry load or steady the part). Each spot knows whether the wall it
//! hangs from already holds it, whether a tool can reach a support there,
//! whether the part is in the way below, and, for the looks modes, how much
//! fine detail is there (normals changing between a fine and a coarse scale,
//! the idea of mesh saliency, Lee et al. 2005) and how much of it shows when
//! the part stands as it was loaded (rays from the spot toward the viewing
//! directions a person looks from, weighted toward eye level).

use glam::{DMat3, DVec3};
use rayon::prelude::*;
use sc_mesh_core::IndexedMesh;
use sc_mesh_core::geometry::compute_normal_from_triangle_vertices;

use super::super::{
    HeightTree, SharpEdges, SupportError, SupportPoint, WallEdges, face_edges, height_at,
    model_grid_origin, narrow_overhang_faces_within, triangles, unreachable,
};

/// Spacing of spots on faces that must be held, mm.
pub(crate) const FINE_MM: f64 = 0.7;
/// Spacing of spots on steeper downward faces, mm.
pub(crate) const COARSE_MM: f64 = 1.4;
/// A face a tip can meet faces down at least this far from the vertical
/// wall (its normal within 70 degrees of straight down).
const STEEPEST_DEG: f64 = 70.0;
/// Most spots on one part.
const SPOT_LIMIT: usize = 600_000;

/// One place on the part a contact may go.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Spot {
    /// World position, mm.
    pub(crate) position: [f64; 3],
    /// Outward unit normal.
    pub(crate) normal: [f64; 3],
    /// The surface's angle from horizontal, degrees: 0 a flat underside.
    pub(crate) slope_deg: f64,
    /// It overhangs past the support angle and must be held.
    pub(crate) overhang: bool,
    /// The wall it hangs from holds it: no contact needed for it.
    pub(crate) by_wall: bool,
    /// A support here can be removed: a tool reaches it.
    pub(crate) reachable: bool,
    /// Part surface below it: its support needs an arm or a branch.
    pub(crate) blocked: bool,
    /// Fine detail or a sharp edge here, 0 to 1 (looks modes).
    pub(crate) detail: f64,
    /// How much of it shows when the part stands as loaded, 0 to 1 (looks
    /// modes; 1 otherwise).
    pub(crate) visible: f64,
}

/// What [`spots`] needs.
pub(crate) struct SurfaceInput<'a> {
    /// The part, placed and lifted, world mm.
    pub(crate) mesh: &'a IndexedMesh,
    /// The resin's support angle from vertical, degrees.
    pub(crate) overhang_deg: f64,
    /// Top of the raft (or the plate), mm.
    pub(crate) plate: f64,
    /// Lowest height a contact can be at, mm (room for a tip and a foot).
    pub(crate) lowest: f64,
    /// How far an overhang reaches out from the wall it hangs from before
    /// it needs a contact of its own, mm.
    pub(crate) wall_reach: f64,
    /// Overhang patches smaller than this (plan area, mm2) print on their
    /// own: they are not overhangs to hold.
    pub(crate) min_patch_mm2: f64,
    /// Overhang strips narrower than this print on their own, mm.
    pub(crate) narrow_mm: f64,
    /// Spots within this of a sharp edge count as detail, mm (0: off).
    pub(crate) edge_offset: f64,
    /// Work out detail and visibility.
    pub(crate) looks: bool,
    /// The part's own frame (as loaded, standing as displayed) to world:
    /// the linear part of its placement.
    pub(crate) display: Option<DMat3>,
}

/// The spots of a part (see the module docs), in a fixed order.
pub(crate) fn spots(input: &SurfaceInput<'_>) -> Result<Vec<Spot>, SupportError> {
    let mesh = input.mesh;
    let tris = triangles(mesh)?;
    let overhang_threshold = input.overhang_deg.to_radians().cos() + 1e-5;
    let steepest = STEEPEST_DEG.to_radians().cos();
    let narrow = narrow_overhang_faces_within(mesh, overhang_threshold, input.narrow_mm);
    let small = small_patches(mesh, &tris, overhang_threshold, &narrow, input.min_patch_mm2);
    let (grid_x, grid_y) = model_grid_origin(mesh);
    let mut raw: Vec<(usize, [f64; 3], [f64; 3], bool)> = Vec::new();
    let mut seen: std::collections::HashSet<(i64, i64, i64)> = Default::default();
    for (face, t) in tris.iter().enumerate() {
        let Ok(normal) = compute_normal_from_triangle_vertices(t) else {
            continue;
        };
        let normal = normal.coords().map(f64::from);
        let down = -normal[2];
        if down < steepest {
            continue;
        }
        let overhang = down >= overhang_threshold && !narrow[face] && !small[face];
        let spacing = if overhang { FINE_MM } else { COARSE_MM };
        // A hexagonal grid anchored to the part (copies sample alike).
        let point_pitch = spacing;
        let row_pitch = spacing * 3f64.sqrt() / 2.0;
        let (mut x0, mut x1, mut y0, mut y1) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
        for v in t {
            x0 = x0.min(f64::from(v[0]));
            x1 = x1.max(f64::from(v[0]));
            y0 = y0.min(f64::from(v[1]));
            y1 = y1.max(f64::from(v[1]));
        }
        let r0 = ((y0 - grid_y) / row_pitch).ceil() as i64;
        let r1 = ((y1 - grid_y) / row_pitch).floor() as i64;
        for row in r0..=r1 {
            let y = grid_y + row as f64 * row_pitch;
            let offset = if row.rem_euclid(2) == 1 { 0.5 } else { 0.0 };
            let c0 = ((x0 - grid_x) / point_pitch - offset).ceil() as i64;
            let c1 = ((x1 - grid_x) / point_pitch - offset).floor() as i64;
            for col in c0..=c1 {
                let x = grid_x + (col as f64 + offset) * point_pitch;
                let Some(z) = height_at(t, x, y) else {
                    continue;
                };
                if z <= input.lowest {
                    continue;
                }
                // A point on an edge shared by two faces is sampled once.
                if !seen.insert(((x * 1e4).round() as i64, (y * 1e4).round() as i64, (z * 1e3).round() as i64)) {
                    continue;
                }
                raw.push((face, [x, y, z], normal, overhang));
                if raw.len() > SPOT_LIMIT {
                    return Err(SupportError::SamplingLimit);
                }
            }
        }
    }
    // The search structures are independent of each other: built at once
    // (the maintainer: Auto prepare as fast as PreForm; one after another
    // they were most of a large part's study).
    let ((walls, heights), (solid, (edges, detail))) = rayon::join(
        || {
            rayon::join(
                || WallEdges::new(mesh, overhang_threshold, input.wall_reach, None),
                || HeightTree::new(&tris),
            )
        },
        || {
            rayon::join(
                || crate::hollow::Tree::from_mesh(mesh),
                || {
                    rayon::join(
                        || {
                            (input.looks && input.edge_offset > 0.0)
                                .then(|| SharpEdges::new(mesh, &tris, overhang_threshold, input.edge_offset, None))
                        },
                        || input.looks.then(|| Detail::new(&tris)),
                    )
                },
            )
        },
    );
    // A face with the part just under it is inside the part, where two
    // shells overlap (a leg's bottom face inside the table top it stands
    // on): it never prints as an underside. Each spot is tested on its own,
    // on all cores.
    let outside: Vec<bool> =
        raw.par_iter().map(|&(_, p, _, _)| !solid.inside(DVec3::new(p[0], p[1], p[2] - 0.02))).collect();
    let mut next = outside.iter();
    raw.retain(|_| *next.next().expect("a flag per spot"));
    let views = input.looks.then(|| views(input.display.unwrap_or(DMat3::IDENTITY)));
    let spots = raw
        .par_iter()
        .map(|&(_, p, n, overhang)| {
            let point = SupportPoint {
                position: p.map(|c| c as f32),
                normal: n.map(|c| c as f32),
            };
            let reachable = !unreachable(&solid, &point, glam::DQuat::IDENTITY, DVec3::ZERO);
            let blocked = heights.any_between(&tris, p[0], p[1], input.plate + 1e-5, p[2] - 1e-3);
            let mut detail_here = detail.as_ref().map_or(0.0, |d| d.at(DVec3::from_array(p), DVec3::from_array(n)));
            if edges.as_ref().is_some_and(|e| e.nearest(DVec3::from_array(p)).is_some()) {
                detail_here = 1.0;
            }
            let visible = views
                .as_ref()
                .map_or(1.0, |v| visibility(&solid, DVec3::from_array(p), DVec3::from_array(n), v));
            Spot {
                position: p,
                normal: n,
                slope_deg: (-n[2]).clamp(-1.0, 1.0).acos().to_degrees(),
                overhang,
                by_wall: overhang && walls.near(p),
                reachable,
                blocked,
                detail: detail_here,
                visible,
            }
        })
        .collect();
    Ok(spots)
}

/// Faces in overhang patches (overhang faces joined by shared edges) whose
/// plan area is under `min_mm2`: a small chamfer or bump prints on its own.
fn small_patches(
    mesh: &IndexedMesh,
    tris: &[[sc_mesh_core::Vertex; 3]],
    threshold: f64,
    narrow: &[bool],
    min_mm2: f64,
) -> Vec<bool> {
    let n = tris.len();
    if min_mm2 <= 0.0 {
        return vec![false; n];
    }
    let plan: Vec<Option<f64>> = tris
        .iter()
        .enumerate()
        .map(|(f, t)| {
            let [a, b, c] = t.map(|v| DVec3::from_array(v.coords().map(f64::from)));
            let cross = (b - a).cross(c - a);
            let length = cross.length();
            (length > 1e-12 && -cross.z / length >= threshold && !narrow[f]).then_some(-cross.z / 2.0)
        })
        .collect();
    let mut parent: Vec<usize> = (0..n).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for (_, _, f, g) in face_edges(mesh) {
        if plan[f].is_some() && plan[g].is_some() {
            let (a, b) = (root(&mut parent, f), root(&mut parent, g));
            if a != b {
                parent[a.max(b)] = a.min(b);
            }
        }
    }
    let mut area = vec![0.0f64; n];
    for f in 0..n {
        if let Some(a) = plan[f] {
            let r = root(&mut parent, f);
            area[r] += a;
        }
    }
    (0..n)
        .map(|f| plan[f].is_some() && area[root(&mut parent, f)] < min_mm2)
        .collect()
}

/// Fine detail: how far the surface's mean normal near a point (within
/// `SMALL_MM`) turns from its mean normal over a wider patch (`LARGE_MM`). A
/// flat or gently curved patch scores 0; a face, a crease, texture score up
/// to 1 (a quarter turn of the mean over the patch is full detail).
struct Detail {
    cells: std::collections::HashMap<(i64, i64, i64), Vec<(DVec3, DVec3)>>,
}

const SMALL_MM: f64 = 0.6;
const LARGE_MM: f64 = 2.0;
/// One minus the cosine between the two means that counts as full detail.
const FULL_DETAIL: f64 = 0.05;

impl Detail {
    fn new(tris: &[[sc_mesh_core::Vertex; 3]]) -> Self {
        let mut cells: std::collections::HashMap<(i64, i64, i64), Vec<(DVec3, DVec3)>> = Default::default();
        for t in tris {
            let [a, b, c] = t.map(|v| DVec3::from_array(v.coords().map(f64::from)));
            let area_normal = (b - a).cross(c - a) * 0.5;
            if !area_normal.is_finite() || area_normal.length_squared() < 1e-18 {
                continue;
            }
            let centre = (a + b + c) / 3.0;
            cells.entry(Self::key(centre)).or_default().push((centre, area_normal));
        }
        Self { cells }
    }

    fn key(p: DVec3) -> (i64, i64, i64) {
        (
            (p.x / LARGE_MM).floor() as i64,
            (p.y / LARGE_MM).floor() as i64,
            (p.z / LARGE_MM).floor() as i64,
        )
    }

    fn at(&self, p: DVec3, normal: DVec3) -> f64 {
        let (cx, cy, cz) = Self::key(p);
        let (mut small, mut large) = (DVec3::ZERO, DVec3::ZERO);
        for i in cx - 1..=cx + 1 {
            for j in cy - 1..=cy + 1 {
                for k in cz - 1..=cz + 1 {
                    for &(centre, n) in self.cells.get(&(i, j, k)).map(Vec::as_slice).unwrap_or(&[]) {
                        let d = centre.distance(p);
                        // Only the same side of the surface (a thin wall's
                        // far face is not this surface's detail).
                        if n.dot(normal) <= 0.0 {
                            continue;
                        }
                        if d <= LARGE_MM {
                            large += n;
                            if d <= SMALL_MM {
                                small += n;
                            }
                        }
                    }
                }
            }
        }
        let small = if small.length_squared() > 0.0 { small.normalize() } else { normal };
        let large = if large.length_squared() > 0.0 { large.normalize() } else { normal };
        ((1.0 - small.dot(large)) / FULL_DETAIL).clamp(0.0, 1.0)
    }
}

/// Viewing directions (world, unit) with their weights: how people look at
/// a part standing as loaded (`display`: its own frame to world). Eye level
/// and a little above count most, straight down less, from below hardly at
/// all. Every other ring is turned half a step, so the rings look from
/// different sides. Only the turn of `display` counts: a part scaled more
/// one way than another is still looked at level.
pub(crate) fn views(display: DMat3) -> Vec<(DVec3, f64)> {
    let display = turn_of(display);
    let mut out = Vec::new();
    for (ring, (elevation, count, weight)) in
        [(-30.0, 6, 0.2), (0.0, 8, 1.0), (30.0, 8, 1.0), (60.0, 6, 0.6), (90.0, 1, 0.4)].into_iter().enumerate()
    {
        let e = f64::to_radians(elevation);
        let stagger = if ring % 2 == 0 { 0.5 } else { 0.0 };
        for k in 0..count {
            let a = std::f64::consts::TAU * (k as f64 + stagger) / count as f64;
            let local = DVec3::new(e.cos() * a.cos(), e.cos() * a.sin(), e.sin());
            let world = (display * local).normalize_or_zero();
            if world.length_squared() > 0.5 {
                out.push((world, weight));
            }
        }
    }
    out
}

/// The turn (a rotation, or a mirror) in `m`, its scale and shear left out:
/// its up axis kept, the others squared to it. Identity if `m` is flat.
fn turn_of(m: DMat3) -> DMat3 {
    let up = m.z_axis.normalize_or_zero();
    let x = m.x_axis.reject_from_normalized(up).normalize_or_zero();
    if up == DVec3::ZERO || x == DVec3::ZERO {
        return DMat3::IDENTITY;
    }
    let y = up.cross(x) * if m.determinant() < 0.0 { -1.0 } else { 1.0 };
    DMat3::from_cols(x, y, up)
}

/// Weighted share of `views` from which the surface at `p` (normal `n`) is
/// seen: it faces the viewer and nothing of the part is in between.
pub(crate) fn visibility(solid: &crate::hollow::Tree, p: DVec3, n: DVec3, views: &[(DVec3, f64)]) -> f64 {
    let total: f64 = views.iter().map(|(_, w)| w).sum();
    if total <= 0.0 {
        return 1.0;
    }
    let origin = p + n * 0.05;
    let seen: f64 = views
        .iter()
        .filter(|(u, _)| n.dot(*u) > 0.05 && !solid.ray_any(origin, *u, 1e-4, 1e4))
        .map(|(_, w)| w)
        .sum();
    seen / total
}
