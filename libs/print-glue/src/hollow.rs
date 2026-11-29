// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0

//! Hollowing on a sampled distance field. The original exterior is retained.
//! The cavity's wall is a smooth surface where the distance to the exterior
//! equals the wall thickness (surface nets: one vertex per crossing cell, on the
//! interpolated crossings), not a staircase of cubes (R111: the maintainer found
//! hollowed models "pixelated"). Cell pitch starts at 0.125 mm or
//! thickness/16 and may coarsen up to 0.5 mm or thickness/4 to respect the
//! memory bound. Drain holes are cut as exact geometry (`hollow_drill.rs`);
//! a hole that cannot be cut cleanly is left out, never replaced by a voxel
//! rebuild of the model (R282). Open surfaces are refused rather than guessed.
use glam::DVec3;
use sc_mesh_core::{
    indexed_mesh::IndexedMesh,
    primitives::{IndexedTriangle, Normal, Vertex},
};
use std::collections::HashMap;

/// Hollowing failures leave the original mesh untouched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HollowError {
    /// Wall thickness must be finite and positive.
    InvalidThickness,
    /// Input must be finite, closed and consistently wound.
    InvalidMesh,
    /// Grid exceeds the explicit memory or axis limit.
    TooLarge,
    /// No interior cell satisfies the requested wall clearance.
    NoCavity,
    /// Drain channels require finite coordinates, positive dimensions and a direction.
    InvalidDrain,
    /// The hole could not be cut as clean geometry at this spot.
    DrillFailed,
}
/// Plain-English messages: these reach the user verbatim in the hollowing
/// error dialog and the CLI (the bare variant names said nothing useful).
impl std::fmt::Display for HollowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::InvalidThickness => "Enter a wall thickness greater than zero.",
            Self::InvalidMesh => {
                "The model has holes or overlapping surfaces even after repair, so its inside can't be found safely. Fix the mesh in your modelling tool, or print it solid."
            }
            Self::TooLarge => {
                "The model is too large to hollow at this wall thickness. Use a thicker wall, or split the model."
            }
            Self::NoCavity => {
                "The model is too thin to hollow with this wall thickness. Use a thinner wall, or print it solid."
            }
            Self::InvalidDrain => {
                "That drain hole is not valid. Use a positive diameter and click on the model."
            }
            Self::DrillFailed => {
                "The drain hole could not be cut cleanly at this spot. Move it a little and try again."
            }
        })
    }
}
impl std::error::Error for HollowError {}

#[path = "hollow_drill.rs"]
mod drill;

/// A point of the tree stored as f32: every point and bound comes from a
/// mesh's f32 vertices (corners, and minima and maxima of them), so widening
/// it again gives exactly the f64 value it was. Half the memory of f64: each
/// orientation finalist walks a tree of its own pose, and the many at once
/// were waiting on memory (the maintainer: Auto prepare twice as fast, the
/// same result).
#[derive(Clone, Copy, PartialEq)]
struct Point32([f32; 3]);

impl Point32 {
    #[inline]
    fn new(p: DVec3) -> Self {
        let narrow = Self([p.x as f32, p.y as f32, p.z as f32]);
        debug_assert!(narrow.get() == p || p.is_nan(), "a tree point that is not an f32 value");
        narrow
    }
    #[inline]
    fn get(self) -> DVec3 {
        DVec3::new(f64::from(self.0[0]), f64::from(self.0[1]), f64::from(self.0[2]))
    }
}

#[derive(Clone)]
struct Triangle {
    p: [Point32; 3],
    min: Point32,
    max: Point32,
}

impl Triangle {
    fn new(p: [DVec3; 3]) -> Self {
        Self {
            min: Point32::new(p[0].min(p[1]).min(p[2])),
            max: Point32::new(p[0].max(p[1]).max(p[2])),
            p: p.map(Point32::new),
        }
    }
    #[inline]
    fn p(&self) -> [DVec3; 3] {
        self.p.map(Point32::get)
    }
    #[inline]
    fn min(&self) -> DVec3 {
        self.min.get()
    }
    #[inline]
    fn max(&self) -> DVec3 {
        self.max.get()
    }
}
/// A bounding-volume tree over a mesh's triangles, flat (R327): every node
/// lives in one array and every leaf is a range of one triangle array. Each
/// orientation finalist builds one for its pose; built from boxed nodes and a
/// Vec per leaf, the finalists building at once spent most of their time
/// allocating (68 CPU-s for a 370,000-triangle model, 16 s on one thread).
/// Splits and visiting order are those of the boxed tree, so every query
/// answers exactly as before.
pub(crate) struct Tree {
    /// The whole tree's bounds (its root node's).
    min: DVec3,
    max: DVec3,
    nodes: Vec<Node>,
    triangles: Vec<Triangle>,
}

#[derive(Clone, Copy, PartialEq)]
struct Node {
    min: Point32,
    max: Point32,
    /// Children's node indices, or (for a leaf) `first..end` of `triangles`.
    a: u32,
    b: u32,
    leaf: bool,
}

impl Node {
    #[inline]
    fn min(&self) -> DVec3 {
        self.min.get()
    }
    #[inline]
    fn max(&self) -> DVec3 {
        self.max.get()
    }
}

impl Tree {
    /// Build the existing surface-distance accelerator for geometry queries.
    pub(crate) fn from_mesh(mesh: &IndexedMesh) -> Self {
        use rayon::prelude::*;
        let triangle = |face: &IndexedTriangle| {
            Triangle::new(face.vertices.map(|i| DVec3::from_array(mesh.vertices[usize::from(i)].coords().map(f64::from))))
        };
        Self::new(if mesh.faces.len() >= PARALLEL_BUILD_MIN {
            mesh.faces.par_iter().map(triangle).collect()
        } else {
            mesh.faces.iter().map(triangle).collect()
        })
    }

    fn new(mut triangles: Vec<Triangle>) -> Self {
        let empty = Node { min: Point32([0.0; 3]), max: Point32([0.0; 3]), a: 0, b: 0, leaf: true };
        let mut nodes = vec![empty; subtree_nodes(triangles.len())];
        Self::build(&mut triangles, 0, &mut nodes, 0);
        let (min, max) = (nodes[0].min(), nodes[0].max());
        Self { min, max, nodes, triangles }
    }

    /// Halve along the longest axis down to leaves of eight. The halves are
    /// partitioned in place around the median (R86): sorting every level and
    /// copying each half made a 225,000-triangle tree cost a quarter second,
    /// and far more with every orientation finalist building one at once.
    /// Writes the subtree into `nodes` (exactly [`subtree_nodes`] long, its
    /// root first, then the lower half's subtree, then the upper's); `base`
    /// is its root's index, `offset` where `triangles` starts. A big mesh's
    /// halves are built at once, each into its own part of `nodes`, so the
    /// tree is node for node the one built a half at a time (the maintainer:
    /// Auto prepare twice as fast, the same result; a huge mesh's finalists
    /// are finalized a few at a time, for memory, and each built its trees
    /// on one thread while the others waited).
    fn build(triangles: &mut [Triangle], offset: usize, nodes: &mut [Node], base: u32) {
        let min = triangles
            .iter()
            .fold(DVec3::splat(f64::INFINITY), |a, t| a.min(t.min()));
        let max = triangles
            .iter()
            .fold(DVec3::splat(f64::NEG_INFINITY), |a, t| a.max(t.max()));
        let count = triangles.len();
        if count <= 8 {
            nodes[0] = Node {
                min: Point32::new(min),
                max: Point32::new(max),
                a: offset as u32,
                b: (offset + count) as u32,
                leaf: true,
            };
            return;
        }
        let size = max - min;
        let axis = if size.x >= size.y && size.x >= size.z {
            0
        } else if size.y >= size.z {
            1
        } else {
            2
        };
        let middle = count / 2;
        triangles.select_nth_unstable_by(middle, |a, b| {
            (a.min()[axis] + a.max()[axis]).total_cmp(&(b.min()[axis] + b.max()[axis]))
        });
        let (low, high) = triangles.split_at_mut(middle);
        let (root, rest) = nodes.split_first_mut().expect("a node per subtree");
        let (lower, upper) = rest.split_at_mut(subtree_nodes(middle));
        let (a, b) = (base + 1, base + 1 + lower.len() as u32);
        *root = Node { min: Point32::new(min), max: Point32::new(max), a, b, leaf: false };
        if count >= PARALLEL_BUILD_MIN {
            rayon::join(|| Self::build(low, offset, lower, a), || Self::build(high, offset + middle, upper, b));
        } else {
            Self::build(low, offset, lower, a);
            Self::build(high, offset + middle, upper, b);
        }
    }

    fn leaf(&self, node: &Node) -> &[Triangle] {
        &self.triangles[node.a as usize..node.b as usize]
    }

    /// Bounded ray query used by orientation contact-access checks. The tree
    /// stays in model coordinates and is shared by all rotated finalists.
    pub(crate) fn ray_any(
        &self,
        origin: DVec3,
        direction: DVec3,
        minimum: f64,
        maximum: f64,
    ) -> bool {
        self.ray_any_at(0, origin, direction, minimum, maximum)
    }

    /// Every distance along `direction` from `origin`, between `minimum` and
    /// `maximum`, where the ray crosses a face whose outward side faces along
    /// `direction` (leaving that face's model): the surfaces a support's tip
    /// may meet, seen from inside the part (R348). Overlapping bodies have
    /// such faces inside the others too.
    pub(crate) fn ray_exits(&self, origin: DVec3, direction: DVec3, minimum: f64, maximum: f64, out: &mut Vec<f64>) {
        self.ray_exits_at(0, origin, direction, minimum, maximum, out);
    }

    /// Whether `p` is inside the models seen along `direction` (a unit
    /// vector): the faces a ray from `p` that way crosses, signed by which
    /// way each faces, do not cancel out. [`Tree::inside`] looks along +X
    /// only; a mesh with holes answers differently along another direction,
    /// and a point both agree on is inside for sure (R348's clipping measure).
    pub(crate) fn inside_along(&self, p: DVec3, direction: DVec3) -> bool {
        let reach = (self.max - self.min).length() + (p - self.min).length() + 1.0;
        let mut exits = Vec::new();
        self.ray_exits(p, direction, 0.0, reach, &mut exits);
        // The faces the ray leaves a model through, less those it enters by.
        let winding = exits.len() as i64 - self.entries_along(p, direction, reach) as i64;
        winding != 0
    }

    /// How many faces a ray from `origin` along `direction` enters the
    /// models through within `maximum` (their outward side faces against it).
    fn entries_along(&self, origin: DVec3, direction: DVec3, maximum: f64) -> usize {
        let mut count = 0;
        self.entries_at(0, origin, direction, maximum, &mut count);
        count
    }

    fn entries_at(&self, at: u32, origin: DVec3, direction: DVec3, maximum: f64, count: &mut usize) {
        let node = &self.nodes[at as usize];
        let padding = 2e-8 * (node.max() - node.min()).max_element() + 1e-7;
        let mut near = 0.0f64;
        let mut far = maximum;
        for axis in 0..3 {
            if direction[axis].abs() < 1e-12 {
                if origin[axis] < node.min()[axis] - padding || origin[axis] > node.max()[axis] + padding {
                    return;
                }
            } else {
                let a = (node.min()[axis] - padding - origin[axis]) / direction[axis];
                let b = (node.max()[axis] + padding - origin[axis]) / direction[axis];
                near = near.max(a.min(b));
                far = far.min(a.max(b));
                if far < near {
                    return;
                }
            }
        }
        if !node.leaf {
            self.entries_at(node.a, origin, direction, maximum, count);
            self.entries_at(node.b, origin, direction, maximum, count);
            return;
        }
        for triangle in self.leaf(node) {
            let [a, b, c] = triangle.p();
            let edge = b - a;
            let other = c - a;
            if edge.cross(other).dot(direction) >= 0.0 {
                continue;
            }
            let cross = direction.cross(other);
            let determinant = edge.dot(cross);
            if determinant.abs() < 1e-12 {
                continue;
            }
            let relative = origin - a;
            let u = relative.dot(cross) / determinant;
            let q = relative.cross(edge);
            let v = direction.dot(q) / determinant;
            let distance = other.dot(q) / determinant;
            if u >= -1e-8 && v >= -1e-8 && u + v <= 1.0 + 1e-8 && distance > 0.0 && distance < maximum {
                *count += 1;
            }
        }
    }

    fn ray_exits_at(&self, at: u32, origin: DVec3, direction: DVec3, minimum: f64, maximum: f64, out: &mut Vec<f64>) {
        let node = &self.nodes[at as usize];
        let padding = 2e-8 * (node.max() - node.min()).max_element() + 1e-7;
        let mut near = minimum;
        let mut far = maximum;
        for axis in 0..3 {
            if direction[axis].abs() < 1e-12 {
                if origin[axis] < node.min()[axis] - padding || origin[axis] > node.max()[axis] + padding {
                    return;
                }
            } else {
                let a = (node.min()[axis] - padding - origin[axis]) / direction[axis];
                let b = (node.max()[axis] + padding - origin[axis]) / direction[axis];
                near = near.max(a.min(b));
                far = far.min(a.max(b));
                if far < near {
                    return;
                }
            }
        }
        if !node.leaf {
            self.ray_exits_at(node.a, origin, direction, minimum, maximum, out);
            self.ray_exits_at(node.b, origin, direction, minimum, maximum, out);
            return;
        }
        for triangle in self.leaf(node) {
            let [a, b, c] = triangle.p();
            let edge = b - a;
            let other = c - a;
            if edge.cross(other).dot(direction) <= 0.0 {
                continue;
            }
            let cross = direction.cross(other);
            let determinant = edge.dot(cross);
            if determinant.abs() < 1e-12 {
                continue;
            }
            let relative = origin - a;
            let u = relative.dot(cross) / determinant;
            let q = relative.cross(edge);
            let v = direction.dot(q) / determinant;
            let distance = other.dot(q) / determinant;
            if u >= -1e-8 && v >= -1e-8 && u + v <= 1.0 + 1e-8 && distance > minimum && distance < maximum {
                out.push(distance);
            }
        }
    }

    fn ray_any_at(
        &self,
        at: u32,
        origin: DVec3,
        direction: DVec3,
        minimum: f64,
        maximum: f64,
    ) -> bool {
        if maximum <= minimum {
            return false;
        }
        let node = &self.nodes[at as usize];
        let padding = 2e-8 * (node.max() - node.min()).max_element() + 1e-7;
        let mut near = minimum;
        let mut far = maximum;
        for axis in 0..3 {
            if direction[axis].abs() < 1e-12 {
                if origin[axis] < node.min()[axis] - padding
                    || origin[axis] > node.max()[axis] + padding
                {
                    return false;
                }
            } else {
                let a = (node.min()[axis] - padding - origin[axis]) / direction[axis];
                let b = (node.max()[axis] + padding - origin[axis]) / direction[axis];
                near = near.max(a.min(b));
                far = far.min(a.max(b));
                if far < near {
                    return false;
                }
            }
        }
        if !node.leaf {
            return self.ray_any_at(node.a, origin, direction, minimum, maximum)
                || self.ray_any_at(node.b, origin, direction, minimum, maximum);
        }
        self.leaf(node).iter().any(|triangle| {
            let [a, b, c] = triangle.p();
            let edge = b - a;
            let other = c - a;
            let cross = direction.cross(other);
            let determinant = edge.dot(cross);
            if determinant.abs() < 1e-12 {
                return false;
            }
            let relative = origin - a;
            let u = relative.dot(cross) / determinant;
            let q = relative.cross(edge);
            let v = direction.dot(q) / determinant;
            let distance = other.dot(q) / determinant;
            u >= -1e-8
                && v >= -1e-8
                && u + v <= 1.0 + 1e-8
                && distance > minimum
                && distance < maximum
        })
    }

    /// Lowers `best` to the distance from `p` to the nearest triangle, when
    /// that is nearer than `best` already is.
    pub(crate) fn nearest(&self, p: DVec3, best: &mut f64) {
        self.nearest_at(0, p, best);
    }

    fn nearest_at(&self, at: u32, p: DVec3, best: &mut f64) {
        let node = &self.nodes[at as usize];
        if (p - p.clamp(node.min(), node.max())).length_squared() >= *best * *best {
            return;
        }
        if !node.leaf {
            let reach = |i: u32| {
                let n = &self.nodes[i as usize];
                (p - p.clamp(n.min(), n.max())).length_squared()
            };
            let (first, second) = if reach(node.a) <= reach(node.b) {
                (node.a, node.b)
            } else {
                (node.b, node.a)
            };
            self.nearest_at(first, p, best);
            self.nearest_at(second, p, best);
            return;
        }
        for t in self.leaf(node) {
            *best = best.min(triangle_distance(p, t.p()));
        }
    }

    pub(crate) fn near(&self, p: DVec3, distance: f64) -> bool {
        self.near_at(0, p, distance)
    }

    fn near_at(&self, at: u32, p: DVec3, distance: f64) -> bool {
        let node = &self.nodes[at as usize];
        if (p - p.clamp(node.min(), node.max())).length_squared() >= distance * distance {
            return false;
        }
        if !node.leaf {
            // The nearer child first: a hit there ends the search sooner
            // (the answer is the same either way).
            let reach = |i: u32| {
                let n = &self.nodes[i as usize];
                (p - p.clamp(n.min(), n.max())).length_squared()
            };
            let (first, second) = if reach(node.a) <= reach(node.b) { (node.a, node.b) } else { (node.b, node.a) };
            return self.near_at(first, p, distance) || self.near_at(second, p, distance);
        }
        // A triangle whose box is farther than `distance` (with a margin far
        // above rounding) is never nearer: only the others are measured.
        let boxed = (distance + NEAR_MARGIN_MM) * (distance + NEAR_MARGIN_MM);
        self.leaf(node).iter().any(|t| {
            (p - p.clamp(t.min(), t.max())).length_squared() < boxed && triangle_distance(p, t.p()) < distance
        })
    }
    /// Whether `p` lies inside the models: the faces crossed by a ray from
    /// `p` along +X, signed by which way each faces, do not cancel out.
    /// Overlapping shells count as one body.
    pub(crate) fn inside(&self, p: DVec3) -> bool {
        let mut winding = 0.0;
        self.winding_right(0, p, &mut winding);
        winding.abs() > 0.5
    }

    /// Adds to `winding` the sign of every crossing [`Tree::crossings`]
    /// finds right of `p` (x over `p.x`) on the line through `p` along X, in
    /// the same order: what [`Tree::inside`] sums. A node or triangle wholly
    /// left of `p`, or off the line, holds none of them (its crossings lie on
    /// it, give or take far less than [`INSIDE_MARGIN_MM`]), so it is not
    /// tested (the maintainer: Auto prepare twice as fast, the same result;
    /// collecting every crossing of the whole line was a sixth of auto
    /// orient's time on a detailed figure).
    fn winding_right(&self, at: u32, p: DVec3, winding: &mut f64) {
        let node = &self.nodes[at as usize];
        if p.y < node.min().y || p.y > node.max().y || p.z < node.min().z || p.z > node.max().z {
            return;
        }
        if node.max().x + INSIDE_MARGIN_MM < p.x {
            return;
        }
        if !node.leaf {
            self.winding_right(node.a, p, winding);
            self.winding_right(node.b, p, winding);
            return;
        }
        let (y, z) = (p.y, p.z);
        for t in self.leaf(node) {
            if t.max().x + INSIDE_MARGIN_MM < p.x
                || y < t.min().y - INSIDE_MARGIN_MM
                || y > t.max().y + INSIDE_MARGIN_MM
                || z < t.min().z - INSIDE_MARGIN_MM
                || z > t.max().z + INSIDE_MARGIN_MM
            {
                continue;
            }
            let [a, b, c] = t.p();
            let n = (b - a).cross(c - a);
            if n.x.abs() < 1e-14 {
                continue;
            }
            let at = DVec3::new(a.x - (n.y * (y - a.y) + n.z * (z - a.z)) / n.x, y, z);
            let v = b - a;
            let w = c - a;
            let q = at - a;
            let d = v.dot(v) * w.dot(w) - v.dot(w).powi(2);
            if d <= 1e-20 {
                continue;
            }
            let u = (q.dot(v) * w.dot(w) - q.dot(w) * v.dot(w)) / d;
            let v = (q.dot(w) * v.dot(v) - q.dot(v) * v.dot(w)) / d;
            if u >= -1e-10 && v >= -1e-10 && u + v <= 1.0 + 1e-10 && at.x > p.x {
                *winding += n.x.signum();
            }
        }
    }

    fn crossings(&self, y: f64, z: f64, out: &mut Vec<(f64, f64)>) {
        self.crossings_at(0, y, z, out);
    }

    fn crossings_at(&self, at: u32, y: f64, z: f64, out: &mut Vec<(f64, f64)>) {
        let node = &self.nodes[at as usize];
        if y < node.min().y || y > node.max().y || z < node.min().z || z > node.max().z {
            return;
        }
        if !node.leaf {
            self.crossings_at(node.a, y, z, out);
            self.crossings_at(node.b, y, z, out);
            return;
        }
        for t in self.leaf(node) {
            let [a, b, c] = t.p();
            let n = (b - a).cross(c - a);
            if n.x.abs() < 1e-14 {
                continue;
            }
            let p = DVec3::new(a.x - (n.y * (y - a.y) + n.z * (z - a.z)) / n.x, y, z);
            let v = b - a;
            let w = c - a;
            let q = p - a;
            let d = v.dot(v) * w.dot(w) - v.dot(w).powi(2);
            if d <= 1e-20 {
                continue;
            }
            let u = (q.dot(v) * w.dot(w) - q.dot(w) * v.dot(w)) / d;
            let v = (q.dot(w) * v.dot(v) - q.dot(v) * v.dot(w)) / d;
            if u >= -1e-10 && v >= -1e-10 && u + v <= 1.0 + 1e-10 {
                out.push((p.x, n.x.signum()));
            }
        }
    }
}

/// How much farther than asked a bounding test reaches before it rules
/// anything out, mm: far above the rounding of distances in mm, so a bound
/// never rules out what the exact test would find.
pub(crate) const NEAR_MARGIN_MM: f64 = 1e-9;

/// Meshes (and subtrees) of at least this many triangles build their search
/// trees' halves at once: smaller ones gain nothing from more threads.
pub(crate) const PARALLEL_BUILD_MIN: usize = 32_768;

/// How many nodes a search tree halved down to leaves of at most eight has
/// over `count` triangles ([`Tree::build`], and the supports' height tree):
/// one, or one and its halves', `count / 2` and the rest. Worked out from the
/// two sizes each level has (`m` and `m + 1`), not node by node.
pub(crate) fn subtree_nodes(count: usize) -> usize {
    /// (nodes over `n`, over `n + 1`).
    fn pair(n: usize) -> (usize, usize) {
        if n < 8 {
            return (1, 1);
        }
        if n == 8 {
            return (1, 3);
        }
        let (c, d) = pair(n / 2);
        if n % 2 == 0 { (1 + 2 * c, 1 + c + d) } else { (1 + c + d, 1 + 2 * d) }
    }
    pair(count).0
}

/// How far (mm) past a triangle's bounds a crossing [`Tree::crossings`]
/// accepts for it can lie: its barycentric slack (1e-10 of an edge) and
/// rounding are far below this, so a bound this much wider never rules out
/// a crossing.
const INSIDE_MARGIN_MM: f64 = 1e-4;

fn triangle_distance(p: DVec3, [a, b, c]: [DVec3; 3]) -> f64 {
    let n = (b - a).cross(c - a);
    let norm = n.length_squared();
    if norm > 1e-24 {
        let projection = p - n * ((p - a).dot(n) / norm);
        if [(a, b), (b, c), (c, a)]
            .iter()
            .all(|&(s, e)| (e - s).cross(projection - s).dot(n) >= -1e-12)
        {
            return (p - a).dot(n).abs() / norm.sqrt();
        }
    }
    [(a, b), (b, c), (c, a)]
        .iter()
        .map(|&(s, e)| {
            let d = e - s;
            (p - (s + d * ((p - s).dot(d) / d.length_squared().max(1e-30)).clamp(0.0, 1.0)))
                .length()
        })
        .fold(f64::INFINITY, f64::min)
}

/// Hollowed mesh and conservatively removed cavity volume in cubic millimetres.
#[derive(Clone, Debug)]
pub struct HollowedMesh {
    /// Original exterior plus an inward-facing staircase cavity surface.
    pub mesh: IndexedMesh,
    /// Removed cavity and drain volume (relative to the sampled solid for drains).
    pub saved_mm3: f64,
    /// Actual interior grid pitch in millimetres.
    pub pitch_mm: f64,
    /// Two bottom-facing suggested channel starts per connected cavity.
    pub suggested_holes: Vec<[f64; 3]>,
    /// Indices of the drain holes that could not be cut and were left out
    /// (R282: the model is never rebuilt from voxel cubes instead).
    pub skipped_holes: Vec<usize>,
}

/// Finite cylindrical drain channel in the same coordinates as the input mesh.
#[derive(Clone, Debug, PartialEq)]
pub struct DrainHole {
    /// Surface entry point.
    pub position: [f64; 3],
    /// Inward direction (normalized internally).
    pub direction: [f64; 3],
    /// Diameter in millimetres.
    pub diameter_mm: f64,
    /// Channel length in millimetres.
    pub depth_mm: f64,
}

/// The mesh hollowing should work on: the input itself when it already passes
/// validation, otherwise a repaired copy. Real STL files routinely carry
/// zero-length edges or duplicate faces that slicing repairs silently; without
/// this, every such model was refused as `InvalidMesh`. Callers that later
/// relate the hollowed result to the source (outer face count, drain depth)
/// must use the returned mesh, not the original.
pub fn hollow_source(mesh: &IndexedMesh) -> std::borrow::Cow<'_, IndexedMesh> {
    let valid = mesh.validate_vertices().is_ok()
        && mesh
            .validated_faces()
            .is_ok_and(|v| v.validate_edge_manifold().is_ok());
    if valid {
        std::borrow::Cow::Borrowed(mesh)
    } else {
        let mut repaired = mesh.clone();
        repaired.repair(sc_mesh_core::indexed_mesh::RepairPasses::default_repair());
        std::borrow::Cow::Owned(repaired)
    }
}

/// Erode the interior using exact triangle-distance queries accelerated by a BVH.
pub fn hollow(mesh: &IndexedMesh, thickness: f64) -> Result<HollowedMesh, HollowError> {
    hollow_with_holes(mesh, thickness, &[])
}

/// Hollow and cut drain holes into the hollowed model as exact geometry.
/// A hole that cannot be cut cleanly is left out and listed in
/// `skipped_holes`; the model is never rebuilt from voxels (R282: the old
/// fallback turned whole models into cubes).
pub fn hollow_with_holes(
    mesh: &IndexedMesh,
    thickness: f64,
    holes: &[DrainHole],
) -> Result<HollowedMesh, HollowError> {
    check_holes(holes)?;
    let hollowed = process_mesh(mesh, thickness)?;
    Ok(drill_hollowed(hollowed, holes))
}

/// Cut `holes` into an already hollowed model (so the hollow itself can be
/// computed once and reused while holes are added and removed).
pub fn drill_hollowed(hollowed: HollowedMesh, holes: &[DrainHole]) -> HollowedMesh {
    let before = volume(&hollowed.mesh);
    let (mesh, skipped_holes) = drill_each(hollowed.mesh, holes);
    HollowedMesh {
        saved_mm3: hollowed.saved_mm3 + before - volume(&mesh),
        mesh,
        skipped_holes,
        ..hollowed
    }
}

/// Cuts each hole in turn; one that does not leave a closed surface is
/// retried moved a few hundredths of a mm and tilted half a degree (dodging
/// an edge the cut grazed), then left out.
fn drill_each(mut mesh: IndexedMesh, holes: &[DrainHole]) -> (IndexedMesh, Vec<usize>) {
    let mut skipped = Vec::new();
    for (index, hole) in holes.iter().enumerate() {
        // An invalid hole (no diameter, no direction) is left out, never cut
        // (R289 review: Auto passed an unchecked diameter straight through).
        if check_holes(std::slice::from_ref(hole)).is_err() {
            skipped.push(index);
            continue;
        }
        let tries = [hole.clone(), nudged(hole, 0.02, 0.009), nudged(hole, -0.03, -0.006)];
        let defects_before = defects(&mesh);
        let clean = |m: &IndexedMesh| defects(m) <= defects_before;
        match tries.iter().find_map(|h| drill::drill(&mesh, std::slice::from_ref(h)).filter(clean)) {
            Some(drilled) => mesh = drilled,
            None => skipped.push(index),
        }
    }
    (mesh, skipped)
}

/// `hole` moved `shift` mm sideways and tilted `tilt` radians that way.
fn nudged(hole: &DrainHole, shift: f64, tilt: f64) -> DrainHole {
    let axis = DVec3::from_array(hole.direction).normalize_or_zero();
    let side = axis.any_orthonormal_vector();
    let mut out = hole.clone();
    out.position = (DVec3::from_array(hole.position) + side * shift).to_array();
    out.direction = (axis + side * tilt).normalize_or_zero().to_array();
    out
}

/// Drain holes for a hollowed model (R282), from its cavities' suggested
/// floor points: straight down through the floor's wall, ending 1 mm past
/// the outside. The old holes ran down to the model's lowest point and cut
/// through whatever else of the model lay below. A floor point whose way
/// down never leaves the model gets no hole.
pub fn drain_holes(source: &IndexedMesh, hollowed: &HollowedMesh, diameter_mm: f64) -> Vec<DrainHole> {
    // Each placed channel: its point and the height it runs down to.
    let mut placed: Vec<([f64; 3], f64)> = Vec::new();
    hollowed
        .suggested_holes
        .iter()
        .filter_map(|&p| {
            let exit = exit_below(source, p)?;
            // A hole overlapping one already placed would cut into its wall;
            // overlapping means close side to side AND sharing heights
            // (R289 review: two stacked cavities' holes blocked each other).
            let clear = diameter_mm * 1.5;
            let (top, bottom) = (p[2] + diameter_mm, p[2] - exit - 1.0);
            if placed.iter().any(|&(q, q_bottom)| {
                (q[0] - p[0]).hypot(q[1] - p[1]) < clear && bottom < q[2] + diameter_mm && q_bottom < top
            }) {
                return None;
            }
            placed.push((p, bottom));
            Some(DrainHole {
                position: p,
                direction: [0.0, 0.0, -1.0],
                diameter_mm,
                depth_mm: exit + 1.0,
            })
        })
        .collect()
}

/// How far straight down from `p` (inside the closed `mesh`) the ray
/// first leaves it: the first crossing of a face that looks down.
pub fn exit_below(mesh: &IndexedMesh, p: [f64; 3]) -> Option<f64> {
    let p = DVec3::from_array(p);
    mesh.faces
        .iter()
        .filter_map(|f| {
            let [a, b, c] = f
                .vertices
                .map(|i| DVec3::from_array(mesh.vertices[usize::from(i)].coords().map(f64::from)));
            let n = (b - a).cross(c - a);
            if n.z >= 0.0 {
                return None;
            }
            // Inside the triangle seen from above.
            let side = |u: DVec3, v: DVec3| (v.x - u.x) * (p.y - u.y) - (v.y - u.y) * (p.x - u.x);
            let (s1, s2, s3) = (side(a, b), side(b, c), side(c, a));
            let inside = (s1 >= 0.0 && s2 >= 0.0 && s3 >= 0.0) || (s1 <= 0.0 && s2 <= 0.0 && s3 <= 0.0);
            if !inside {
                return None;
            }
            // The plane's height under p.
            let z = a.z - (n.x * (p.x - a.x) + n.y * (p.y - a.y)) / n.z;
            (z < p.z).then_some(p.z - z)
        })
        .min_by(f64::total_cmp)
}

fn check_holes(holes: &[DrainHole]) -> Result<(), HollowError> {
    if holes.iter().any(|h| {
        !h.position.iter().chain(&h.direction).all(|v| v.is_finite())
            || DVec3::from_array(h.direction).length_squared() < 1e-20
            || !h.diameter_mm.is_finite()
            || h.diameter_mm <= 0.0
            || !h.depth_mm.is_finite()
            || h.depth_mm <= 0.0
    }) {
        return Err(HollowError::InvalidDrain);
    }
    Ok(())
}

/// How many edge defects (open or shared by more than two faces) a mesh
/// has; `usize::MAX` when its faces do not even validate. A hole cut may
/// not add any (R282: it had to leave a perfectly closed mesh, so one
/// pre-existing defect anywhere refused every hole).
fn defects(mesh: &IndexedMesh) -> usize {
    match mesh.validated_faces() {
        Ok(v) => v.validate_edge_manifold().err().map_or(0, |e| e.len()),
        Err(_) => usize::MAX,
    }
}

/// Whether a mesh is closed and edge-manifold.
fn closed(mesh: &IndexedMesh) -> bool {
    mesh.validated_faces()
        .is_ok_and(|v| v.validate_edge_manifold().is_ok())
}

/// Enclosed volume, mm3.
pub(crate) fn volume(mesh: &IndexedMesh) -> f64 {
    mesh.faces
        .iter()
        .map(|f| {
            let [a, b, c] = f
                .vertices
                .map(|i| DVec3::from_array(mesh.vertices[usize::from(i)].coords().map(f64::from)));
            a.dot(b.cross(c)) / 6.0
        })
        .sum()
}

/// Subtract finite drain cylinders from existing geometry without hollowing it.
/// The same bounded voxel grid and surface accuracy as hollowing apply.
pub fn drill_holes(mesh: &IndexedMesh, holes: &[DrainHole]) -> Result<HollowedMesh, HollowError> {
    if holes.is_empty() {
        return Err(HollowError::InvalidDrain);
    }
    check_holes(holes)?;
    if !(closed(mesh) && mesh.validate_vertices().is_ok()) {
        return Err(HollowError::InvalidMesh);
    }
    let (drilled, skipped_holes) = drill_each(mesh.clone(), holes);
    if skipped_holes.len() == holes.len() {
        return Err(HollowError::DrillFailed);
    }
    Ok(HollowedMesh {
        saved_mm3: volume(mesh) - volume(&drilled),
        mesh: drilled,
        pitch_mm: 0.0,
        suggested_holes: Vec::new(),
        skipped_holes,
    })
}

/// How high above a cavity's lowest point its second drain hole may sit, mm.
const FLOOR_BAND_MM: f64 = 2.0;
/// The smallest cavity kept hollow, mm3 (R282); smaller pockets stay solid.
const MIN_CAVITY_MM3: f64 = 100.0;
/// ...and a cavity under this share of the largest one stays solid too.
const MIN_CAVITY_SHARE: f64 = 0.05;

fn process_mesh(mesh: &IndexedMesh, thickness: f64) -> Result<HollowedMesh, HollowError> {
    if !thickness.is_finite() || thickness <= 0.0 {
        return Err(HollowError::InvalidThickness);
    }
    mesh.validate_vertices()
        .map_err(|_| HollowError::InvalidMesh)?;
    let valid = mesh
        .validated_faces()
        .map_err(|_| HollowError::InvalidMesh)?;
    // Closed is enough (R282): an edge shared by four faces, where two
    // parts of a model touch, still has a well-defined inside, and the
    // inside test counts crossings with their winding. Open edges or flipped
    // faces are refused (the inside would leak).
    if let Err(errors) = valid.validate_edge_manifold()
        && !errors.iter().all(|e| {
            matches!(e, sc_mesh_core::indexed_mesh::MeshEdgeManifoldError::NonManifoldEdge { face_indices, .. }
                if face_indices.len() % 2 == 0)
        })
    {
        return Err(HollowError::InvalidMesh);
    }
    let triangles: Vec<_> = mesh
        .faces
        .iter()
        .map(|f| {
            let p = f
                .vertices
                .map(|i| DVec3::from_array(mesh.vertices[usize::from(i)].coords().map(f64::from)));
            Triangle::new(p)
        })
        .collect();
    if triangles.is_empty() {
        return Err(HollowError::InvalidMesh);
    }
    let tree = Tree::new(triangles);
    let mut pitch = 0.125_f64.min(thickness / 16.0);
    // Large models coarsen further (up to a quarter of the wall) instead of
    // being refused: a 0.25 mm floor capped hollowing at about an 80 mm cube,
    // below a typical figurine on a 192 x 120 mm plate. Walls stay at least
    // the requested thickness; only the conservative overestimate grows.
    let limit = 0.5_f64.min(thickness / 4.0);
    let (dims, count) = loop {
        let size = (tree.max - tree.min) / pitch;
        if size.max_element() <= 2048.0 {
            let dims = size.ceil().as_uvec3().to_array().map(|v| v as usize);
            let count = dims
                .iter()
                .try_fold(1usize, |a, b| a.checked_mul(*b))
                .ok_or(HollowError::TooLarge)?;
            if count <= 32_000_000 {
                break (dims, count);
            }
        }
        if pitch >= limit {
            return Err(HollowError::TooLarge);
        }
        pitch = (pitch * 1.1).min(limit);
    };
    let index = |x, y, z| (z * dims[1] + y) * dims[0] + x;
    // One Z slice per task (R282: the single-threaded pass took most of a
    // hollow's time on figurines). Slices are independent: each casts its
    // own rows and queries the shared, read-only tree.
    let slab = dims[0] * dims[1];
    let slices: Vec<(Vec<bool>, usize)> = {
        use rayon::prelude::*;
        (0..dims[2])
            .into_par_iter()
            .map(|z| {
                let mut cells = vec![false; slab];
                let mut saved = 0usize;
                let mut hits = Vec::new();
                for y in 0..dims[1] {
                    hits.clear();
                    // Irrational sub-nanometre perturbation avoids grid/triangle edge coincidences.
                    let yy = tree.min.y + (y as f64 + 0.5) * pitch + 1.314e-9;
                    let zz = tree.min.z + (z as f64 + 0.5) * pitch + 2.718e-9;
                    tree.crossings(yy, zz, &mut hits);
                    hits.sort_by(|a, b| a.0.total_cmp(&b.0));
                    hits.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-8 && a.1 == b.1);
                    let mut at = 0;
                    let mut winding = 0.0_f64;
                    for x in 0..dims[0] {
                        let p = tree.min
                            + (DVec3::new(x as f64, y as f64, z as f64) + DVec3::splat(0.5)) * pitch;
                        while at < hits.len() && hits[at].0 < p.x {
                            winding += hits[at].1;
                            at += 1;
                        }
                        // The smooth wall interpolates the real distance.
                        if winding.abs() > 0.5 && !tree.near(p, thickness) {
                            cells[y * dims[0] + x] = true;
                            saved += 1;
                        }
                    }
                }
                (cells, saved)
            })
            .collect()
    };
    let mut cells = Vec::with_capacity(count);
    for (c, _) in slices {
        cells.extend(c);
    }
    well_composed(&mut cells, dims);
    let mut saved = cells.iter().filter(|&&c| c).count();
    if saved == 0 {
        return Err(HollowError::NoCavity);
    }
    // Small pockets stay solid (R282): thin limbs and folds leave many tiny
    // separate cavities (a pumpkin had 304), each needing its own two drain
    // holes for almost no resin saved. Cavities below MIN_CAVITY_MM3 or
    // MIN_CAVITY_SHARE of the largest are filled back in.
    let cell_mm3 = pitch.powi(3);
    let mut pockets: Vec<Vec<usize>> = Vec::new();
    {
        let mut seen = vec![false; count];
        for start in 0..count {
            if !cells[start] || seen[start] {
                continue;
            }
            seen[start] = true;
            let (mut queue, mut members) = (vec![start], Vec::new());
            while let Some(i) = queue.pop() {
                members.push(i);
                let xyz = [i % dims[0], (i / dims[0]) % dims[1], i / (dims[0] * dims[1])];
                for axis in 0..3 {
                    for delta in [-1isize, 1] {
                        let n = xyz[axis] as isize + delta;
                        if n < 0 || n >= dims[axis] as isize {
                            continue;
                        }
                        let mut next = xyz;
                        next[axis] = n as usize;
                        let j = index(next[0], next[1], next[2]);
                        if cells[j] && !seen[j] {
                            seen[j] = true;
                            queue.push(j);
                        }
                    }
                }
            }
            pockets.push(members);
        }
    }
    let largest = pockets.iter().map(Vec::len).max().unwrap_or(0) as f64 * cell_mm3;
    let keep = MIN_CAVITY_MM3.max(largest * MIN_CAVITY_SHARE).min(largest);
    for pocket in &pockets {
        if (pocket.len() as f64) * cell_mm3 < keep {
            for &i in pocket {
                cells[i] = false;
            }
            saved -= pocket.len();
        }
    }
    if saved == 0 {
        return Err(HollowError::NoCavity);
    }
    // Two drain points per cavity (R282): one at the middle of its floor,
    // the other in the bottom FLOOR_BAND_MM of the cavity three quarters of
    // the way to its far end, so the two holes never overlap (Goblin's
    // lowest layer was a tiny patch and both points landed 0.15 mm apart).
    let mut suggested_holes = Vec::new();
    let band = (FLOOR_BAND_MM / pitch).ceil() as usize;
    let at = |i: usize| [i % dims[0], (i / dims[0]) % dims[1], i / (dims[0] * dims[1])];
    let point = |c: [usize; 3]| {
        [
            tree.min.x + (c[0] as f64 + 0.5) * pitch,
            tree.min.y + (c[1] as f64 + 0.5) * pitch,
            tree.min.z + (c[2] as f64 + 0.5) * pitch,
        ]
    };
    let flat = |a: [usize; 3], b: [f64; 2]| (a[0] as f64 - b[0]).powi(2) + (a[1] as f64 - b[1]).powi(2);
    for pocket in pockets.iter().filter(|p| cells[p[0]]) {
        let cells_at: Vec<[usize; 3]> = pocket.iter().map(|&i| at(i)).collect();
        let low_z = cells_at.iter().map(|c| c[2]).min().expect("nonempty cavity");
        let floor: Vec<[usize; 3]> = cells_at.iter().copied().filter(|c| c[2] == low_z).collect();
        let centre = floor.iter().fold([0.0, 0.0], |a, c| [a[0] + c[0] as f64, a[1] + c[1] as f64]);
        let centre = [centre[0] / floor.len() as f64, centre[1] / floor.len() as f64];
        let first = *floor.iter().min_by(|a, b| flat(**a, centre).total_cmp(&flat(**b, centre))).expect("floor");
        let low: Vec<[usize; 3]> = cells_at.iter().copied().filter(|c| c[2] <= low_z + band).collect();
        let anchor = [first[0] as f64, first[1] as f64];
        let far = *low.iter().max_by(|a, b| flat(**a, anchor).total_cmp(&flat(**b, anchor))).expect("floor");
        let target = [anchor[0] + 0.75 * (far[0] as f64 - anchor[0]), anchor[1] + 0.75 * (far[1] as f64 - anchor[1])];
        // The lowest cell under the target spot.
        let second = *low
            .iter()
            .min_by(|a, b| (flat(**a, target), a[2]).partial_cmp(&(flat(**b, target), b[2])).expect("finite"))
            .expect("floor");
        suggested_holes.push(point(first));
        suggested_holes.push(point(second));
    }
    let mut result = mesh.clone();
    let cavity = surface_net(&tree, &cells, dims, pitch, thickness, &mut result);
    Ok(HollowedMesh {
        mesh: result,
        saved_mm3: cavity,
        pitch_mm: pitch,
        suggested_holes,
        skipped_holes: Vec::new(),
    })
}

/// Fills cavity samples (only ever adds material) until, in every 2x2x2
/// block of samples, the cavity corners are one face-connected group and
/// so are the solid ones (R282). Where two groups touch only along an edge
/// or at a corner, the cavity wall pinched into an edge of four faces; the
/// hollowed Goblin had one, and no drain hole could then be cut into it.
fn well_composed(cells: &mut [bool], dims: [usize; 3]) {
    if dims.iter().any(|&d| d < 2) {
        return;
    }
    // For each block pattern (bit k: corner x = k & 1, y = k >> 1 & 1,
    // z = k >> 2 in the cavity), the corners to fill.
    let groups = |mask: u8| -> Vec<u8> {
        let mut left = mask;
        let mut out = Vec::new();
        while left != 0 {
            let mut group = left & left.wrapping_neg();
            loop {
                let mut grown = group;
                for k in 0..8 {
                    if group & (1 << k) != 0 {
                        for b in [1, 2, 4] {
                            grown |= (1 << (k ^ b)) & mask;
                        }
                    }
                }
                if grown == group {
                    break;
                }
                group = grown;
            }
            out.push(group);
            left &= !group;
        }
        out
    };
    let table: Vec<u8> = (0..=255u8)
        .map(|mask| {
            let cavity = groups(mask);
            if cavity.len() > 1 {
                // Keep the largest cavity group, fill the rest.
                let keep = *cavity.iter().max_by_key(|g| g.count_ones()).unwrap();
                return mask & !keep;
            }
            let solid = groups(!mask);
            if solid.len() > 1 {
                // Fill the cavity corner touching the most solid groups.
                let best = (0..8)
                    .filter(|k| mask & (1 << k) != 0)
                    .max_by_key(|&k| {
                        solid.iter().filter(|&&g| [1, 2, 4].iter().any(|b| g & (1 << (k ^ b)) != 0)).count()
                    })
                    .unwrap_or(0);
                return 1 << best;
            }
            0
        })
        .collect();
    let index = |x: usize, y: usize, z: usize| (z * dims[1] + y) * dims[0] + x;
    loop {
        let mut changed = false;
        for z in 0..dims[2] - 1 {
            for y in 0..dims[1] - 1 {
                for x in 0..dims[0] - 1 {
                    let corner = |k: usize| index(x + (k & 1), y + ((k >> 1) & 1), z + (k >> 2));
                    let mask = (0..8).fold(0u8, |m, k| m | (u8::from(cells[corner(k)]) << k));
                    if mask == 0 || mask == 255 {
                        continue;
                    }
                    let fill = table[mask as usize];
                    if fill != 0 {
                        for k in 0..8 {
                            if fill & (1 << k) != 0 {
                                cells[corner(k)] = false;
                            }
                        }
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
}

/// Appends the cavity wall to `out`: the surface where the distance to the
/// exterior equals `thickness`, by surface nets over the sample lattice
/// (`cavity` marks samples farther than that). Each separate piece of wall
/// in a lattice cube gets one vertex, at the mean of its edges' interpolated
/// crossings;
/// each crossed lattice edge gets a quad of the four cubes around it, facing
/// into the cavity (outward from the material). Returns the cavity volume
/// the new faces enclose, mm3.
fn surface_net(
    tree: &Tree,
    cavity: &[bool],
    dims: [usize; 3],
    pitch: f64,
    thickness: f64,
    out: &mut IndexedMesh,
) -> f64 {
    let index = |x: usize, y: usize, z: usize| (z * dims[1] + y) * dims[0] + x;
    let centre = |x: usize, y: usize, z: usize| {
        tree.min + (DVec3::new(x as f64, y as f64, z as f64) + DVec3::splat(0.5)) * pitch
    };
    // Field at a sample beside the wall: distance minus the wall (> 0 in
    // the cavity). Only samples with a neighbour across the wall need it.
    let mut field: HashMap<usize, f64> = HashMap::new();
    let mut value = |x: usize, y: usize, z: usize| -> f64 {
        let i = index(x, y, z);
        *field.entry(i).or_insert_with(|| {
            let mut best = thickness + 4.0 * pitch;
            tree.nearest(centre(x, y, z), &mut best);
            let f = best - thickness;
            // Keep the sample's side: interpolation must cross between them.
            if cavity[i] { f.max(1e-9) } else { f.min(-1e-9) }
        })
    };
    let solid = |x: isize, y: isize, z: isize| {
        x < 0
            || y < 0
            || z < 0
            || x as usize >= dims[0]
            || y as usize >= dims[1]
            || z as usize >= dims[2]
            || !cavity[index(x as usize, y as usize, z as usize)]
    };
    // A cube's corner (bits x, y, z) is in the cavity.
    let corner_in = |c: [usize; 3], k: usize| {
        cavity[index(c[0] + (k & 1), c[1] + ((k >> 1) & 1), c[2] + (k >> 2))]
    };
    // A cube's 12 edges as corner pairs, and each face's 4 edges in order
    // round it with the corner each pair of consecutive edges meets at.
    const EDGES: [(usize, usize); 12] = [
        (0, 1),
        (2, 3),
        (4, 5),
        (6, 7), // along x
        (0, 2),
        (1, 3),
        (4, 6),
        (5, 7), // along y
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7), // along z
    ];
    let edge_of = |a: usize, b: usize| {
        EDGES
            .iter()
            .position(|&(p, q)| (p, q) == (a.min(b), a.max(b)))
            .expect("cube edge")
    };
    let faces: Vec<[usize; 4]> = (0..3)
        .flat_map(|axis| {
            let (u, v) = (1 << ((axis + 1) % 3), 1 << ((axis + 2) % 3));
            [0, 1 << axis].map(|side| [side, side + u, side + u + v, side + v])
        })
        .collect();
    // Vertices per cube edge: one per separate piece of wall in the cube
    // (R111). A single vertex per cube, as plain surface nets has, pinches
    // two sheets of wall together where cavity samples touch diagonally,
    // and the shared edges then belong to four faces: a hollowed figurine
    // came out with 224 such edges, and no drain hole could be cut into it.
    let mut cube_vertices: HashMap<[usize; 3], [u32; 12]> = HashMap::new();
    let mut vertex_of = |c: [usize; 3],
                         edge: usize,
                         out: &mut IndexedMesh,
                         value: &mut dyn FnMut(usize, usize, usize) -> f64|
     -> Option<u32> {
        if c.iter().zip(dims).any(|(&a, d)| a + 1 >= d) {
            return None;
        }
        if let Some(ids) = cube_vertices.get(&c) {
            return (ids[edge] != u32::MAX).then_some(ids[edge]);
        }
        let crossed: [bool; 12] =
            std::array::from_fn(|e| corner_in(c, EDGES[e].0) != corner_in(c, EDGES[e].1));
        // Group the crossed edges into pieces through the cube's faces. A
        // face with two crossed edges joins them; a face with four (cavity
        // on one diagonal) pairs the edges around each cavity corner, so the
        // cavity corners stay apart. The choice depends only on the face's
        // corners, so the two cubes sharing a face always agree.
        let mut parent: [usize; 12] = std::array::from_fn(|e| e);
        fn root(p: &mut [usize; 12], mut e: usize) -> usize {
            while p[e] != e {
                p[e] = p[p[e]];
                e = p[e];
            }
            e
        }
        for face in &faces {
            let ring: [usize; 4] = std::array::from_fn(|k| edge_of(face[k], face[(k + 1) % 4]));
            let hit: Vec<usize> = (0..4).filter(|&k| crossed[ring[k]]).collect();
            let mut join = |a: usize, b: usize| {
                let (ra, rb) = (root(&mut parent, a), root(&mut parent, b));
                parent[ra] = rb;
            };
            if hit.len() == 2 {
                join(ring[hit[0]], ring[hit[1]]);
            } else if hit.len() == 4 {
                // Corner k sits between ring edges k-1 and k.
                for k in 0..4 {
                    if corner_in(c, face[k]) {
                        join(ring[(k + 3) % 4], ring[k]);
                    }
                }
            }
        }
        let mut ids = [u32::MAX; 12];
        for e in 0..12 {
            if !crossed[e] || ids[e] != u32::MAX {
                continue;
            }
            let r = root(&mut parent, e);
            let members: Vec<usize> = (0..12)
                .filter(|&f| crossed[f] && root(&mut parent, f) == r)
                .collect();
            let mut sum = DVec3::ZERO;
            for &f in &members {
                let (a, b) = EDGES[f];
                let pa = [c[0] + (a & 1), c[1] + ((a >> 1) & 1), c[2] + (a >> 2)];
                let pb = [c[0] + (b & 1), c[1] + ((b >> 1) & 1), c[2] + (b >> 2)];
                let (fa, fb) = (value(pa[0], pa[1], pa[2]), value(pb[0], pb[1], pb[2]));
                let t = (fa / (fa - fb)).clamp(0.0, 1.0);
                sum += centre(pa[0], pa[1], pa[2]).lerp(centre(pb[0], pb[1], pb[2]), t);
            }
            let id = out.vertices.len() as u32;
            out.vertices.push(Vertex::new(
                (sum / members.len() as f64).to_array().map(|v| v as f32),
            ));
            for f in members {
                ids[f] = id;
            }
        }
        cube_vertices.insert(c, ids);
        (ids[edge] != u32::MAX).then_some(ids[edge])
    };
    let mut volume = 0.0;
    for z in 0..dims[2] {
        for y in 0..dims[1] {
            for x in 0..dims[0] {
                if !cavity[index(x, y, z)] {
                    continue;
                }
                for axis in 0..3 {
                    for step in [-1isize, 1] {
                        let mut n = [x as isize, y as isize, z as isize];
                        n[axis] += step;
                        if !solid(n[0], n[1], n[2]) {
                            continue;
                        }
                        // The crossed lattice edge runs from its lower sample.
                        let mut lower = [x as isize, y as isize, z as isize];
                        if step < 0 {
                            lower[axis] -= 1;
                        }
                        if lower.iter().any(|&a| a < 0) {
                            continue;
                        }
                        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                        // The four cubes around the edge, counter-clockwise
                        // about +axis; in each, the edge runs from the
                        // corner offset (du, dv) along the axis.
                        let mut quad = Vec::with_capacity(4);
                        for (du, dv) in [(1, 1), (0, 1), (0, 0), (1, 0)] {
                            let mut c = lower;
                            c[u] -= du;
                            c[v] -= dv;
                            if c.iter().any(|&a| a < 0) {
                                break;
                            }
                            let c = c.map(|a| a as usize);
                            let start = ((du as usize) << u) | ((dv as usize) << v);
                            match vertex_of(c, edge_of(start, start | (1 << axis)), out, &mut value)
                            {
                                Some(id) => quad.push(id),
                                None => break,
                            }
                        }
                        if quad.len() < 4 {
                            continue;
                        }
                        // Facing into the cavity: the cycle above runs
                        // counter-clockwise about +axis, which faces the
                        // upper end, so reverse it when the cavity is below.
                        if step > 0 {
                            quad.reverse();
                        }
                        for ids in [[quad[0], quad[1], quad[2]], [quad[0], quad[2], quad[3]]] {
                            let [a, b, c] = ids.map(|i| {
                                DVec3::from_array(out.vertices[i as usize].coords().map(f64::from))
                            });
                            // A sliver stays: dropping it would open the wall.
                            let normal = (b - a).cross(c - a).try_normalize().unwrap_or(DVec3::Z);
                            volume += a.dot(b.cross(c)) / 6.0;
                            out.faces.push(IndexedTriangle::from_raw_indices(
                                Normal::new(normal.to_array().map(|v| v as f32)),
                                ids,
                            ));
                        }
                    }
                }
            }
        }
    }
    // The wall faces into the cavity, so it encloses negative volume.
    -volume
}

#[cfg(test)]
#[path = "tests_hollow_speed.rs"]
pub(crate) mod speed_tests;

#[cfg(test)]
mod net_tests {
    use super::*;

    /// R111: two cavity samples touching across a lattice face's diagonal
    /// make two separate walls. With one vertex per cube they shared the
    /// cubes between them, and two edges belonged to four faces each (a
    /// hollowed figurine had 224 such edges, so no drain hole could be cut).
    #[test]
    fn diagonal_cavity_samples_give_two_separate_closed_walls() {
        let cube = sc_scene::bake_mesh_to_world(
            &sc_mesh_fixtures::unit_cube_mesh(),
            &sc_mesh_core::transform::Transform3D::Affine(
                sc_mesh_core::transform::AffineTransform3D::from_uniform_scale(16.0),
            ),
        )
        .unwrap();
        let tree = Tree::from_mesh(&cube);
        let dims = [8, 8, 8];
        let mut cavity = vec![false; 512];
        for [x, y, z] in [[2, 2, 2], [3, 3, 2]] {
            cavity[(z * 8 + y) * 8 + x] = true;
        }
        let mut out = IndexedMesh::new(None, Vec::new(), Vec::new());
        surface_net(&tree, &cavity, dims, 1.0, 2.0, &mut out);
        let mut uses: HashMap<(u32, u32), usize> = HashMap::new();
        for f in &out.faces {
            let v = f.vertices.map(u32::from);
            for k in 0..3 {
                let (a, b) = (v[k], v[(k + 1) % 3]);
                *uses.entry((a.min(b), a.max(b))).or_default() += 1;
            }
        }
        // Two closed walls of six quads each.
        assert_eq!(out.faces.len(), 24);
        assert!(uses.values().all(|&n| n == 2), "{uses:?}");
        assert_eq!(out.vertices.len(), 16);
    }
}

#[cfg(test)]
mod message_tests {
    use super::HollowError;

    // Workflow sweep: the dialog text had runs of spaces mid-sentence
    // ("so its                  inside") from a broken line continuation.
    #[test]
    fn hollow_messages_have_no_runs_of_spaces() {
        for e in [
            HollowError::InvalidThickness,
            HollowError::InvalidMesh,
            HollowError::TooLarge,
            HollowError::NoCavity,
            HollowError::InvalidDrain,
        ] {
            let text = e.to_string();
            assert!(!text.contains("  "), "{text}");
        }
    }
}
