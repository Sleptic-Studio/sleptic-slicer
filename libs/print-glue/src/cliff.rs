// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! Cliff edges for what the supports stand on: rafts and support feet.
//!
//! The owner's rule (R282): every generated base ends in a cliff a scraper can
//! pry under. The bottom [`LIP_MM`] stays upright, so the first layers cure
//! with a crisp edge, then the edge leans outward to the full outline at the
//! top: the top overhangs the plate and a scraper's tip slides in under it.
//! The edge rises at [`EDGE_SLOPE_DEG`] from the plate (R292): Chitubox's
//! skate raft defaults to 30 degrees and the shallower the slope the more a
//! scraper's push lifts (about 1.7 times 45 degrees' lift at 30). A raft's
//! edge is part of its layer, which the rest of the raft holds, so the
//! steeper overhang still prints.
//!
//! Overlapping pieces (a lattice raft's pads and struts) are first joined into
//! one outline. Left as separate overlapping solids, their inner walls met the
//! plate at the same height as the bottom faces and showed through as thin
//! lines from below.
use i_overlay::core::{fill_rule::FillRule, overlay::Overlay, overlay_rule::OverlayRule};
use i_overlay::i_float::int::point::IntPoint;
use sc_mesh_core::geometry::compute_normal_from_triangle_vertices;
use sc_mesh_core::{IndexedMesh, IndexedTriangle, Vertex};

/// Height of the upright foot under the overhang, mm.
pub(crate) const LIP_MM: f64 = 0.2;

/// The raft edge's slope from the plate, degrees (R292, was 45).
pub(crate) const EDGE_SLOPE_DEG: f64 = 30.0;

/// How far the full slope cuts a `thickness` mm raft's foot in from its top
/// outline, mm: the rise above the upright lip over the slope.
pub(crate) fn full_undercut(thickness: f64) -> f64 {
    let lip = LIP_MM.min(thickness / 2.0);
    (thickness - lip).max(0.0) / EDGE_SLOPE_DEG.to_radians().tan()
}

/// A closed outline, mm.
pub(crate) type Ring = Vec<[f64; 2]>;

/// One connected outline with its holes.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Shape {
    pub outer: Ring,
    pub holes: Vec<Ring>,
}

/// Points and heights closer than this (0.1 micron) are one, mm.
const SNAP_MM: f64 = 1e-4;

/// Fixed-point scale for the union (0.01 micron), as the slicer's own union.
const SCALE: f64 = 100_000.0;

/// Join overlapping outlines (any winding) into separate shapes.
pub(crate) fn union(rings: &[Ring]) -> Vec<Shape> {
    overlay(rings, &[], false)
}

/// The parts of `shapes` inside the `clip` outlines (any winding).
pub(crate) fn intersect(shapes: &[Shape], clip: &[Ring]) -> Vec<Shape> {
    let rings: Vec<Ring> = shapes
        .iter()
        .flat_map(|s| std::iter::once(s.outer.clone()).chain(s.holes.iter().cloned()))
        .collect();
    overlay(&rings, clip, true)
}

/// Rings to fixed point. In an intersection the subject keeps its winding, so
/// its holes stay holes under the non-zero rule; otherwise every ring is
/// turned counter-clockwise. The fixed-point overlay takes coordinates up to
/// 2^50: anything past that (or not finite) is not a real raft and is
/// refused, not a panic.
fn fixed(rings: &[Ring], keep_winding: bool) -> Option<Vec<Vec<IntPoint<i64>>>> {
    let in_range = |r: &Ring| r.iter().flatten().all(|v| v.is_finite() && (v * SCALE).abs() < (1u64 << 50) as f64);
    let rings: Vec<&Ring> = rings.iter().filter(|r| r.len() >= 3).collect();
    if !rings.iter().all(|r| in_range(r)) {
        return None;
    }
    Some(
        rings
            .into_iter()
            .map(|r| {
                let mut ring = r.clone();
                if !keep_winding && signed_area(&ring) < 0.0 {
                    ring.reverse();
                }
                ring.iter()
                    .map(|p| IntPoint::new((p[0] * SCALE).round() as i64, (p[1] * SCALE).round() as i64))
                    .collect()
            })
            .collect(),
    )
}

fn overlay(subject: &[Ring], clip: &[Ring], intersect: bool) -> Vec<Shape> {
    let (Some(subj), Some(clip)) = (fixed(subject, intersect), fixed(clip, false)) else {
        return Vec::new();
    };
    if subj.is_empty() || (intersect && clip.is_empty()) {
        return Vec::new();
    }
    let shapes = if intersect {
        Overlay::<i64>::from_subj_and_clip(&subj, &clip).overlay(OverlayRule::Intersect, FillRule::NonZero)
    } else {
        Overlay::<i64>::from_subj(&subj).overlay(OverlayRule::Subject, FillRule::NonZero)
    };
    shapes
        .into_iter()
        .filter_map(|shape| {
            let mut rings = shape.into_iter().map(|r| {
                r.into_iter()
                    .map(|p| [p.x as f64 / SCALE, p.y as f64 / SCALE])
                    .collect::<Ring>()
            });
            let outer = rings.next()?;
            Some(Shape { outer, holes: rings.collect() })
        })
        .collect()
}

/// The signed area (counter-clockwise positive), mm2.
pub(crate) fn signed_area(ring: &[[f64; 2]]) -> f64 {
    let n = ring.len();
    (0..n)
        .map(|i| {
            let (a, b) = (ring[i], ring[(i + 1) % n]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f64>()
        / 2.0
}

/// The shape with its outer outline counter-clockwise and holes clockwise, so
/// material is on the left of every ring. Points closer than 0.1 micron and
/// points on a straight line are dropped: once stored as 32-bit floats they
/// would make zero-area triangles.
fn normalized(shape: &Shape) -> Shape {
    let clean = |ring: &Ring, ccw: bool| {
        let mut r: Ring = Vec::with_capacity(ring.len());
        for &p in ring {
            if r.last().is_none_or(|q: &[f64; 2]| (q[0] - p[0]).hypot(q[1] - p[1]) > 1e-4) {
                r.push(p);
            }
        }
        while r.len() > 1 && (r[0][0] - r[r.len() - 1][0]).hypot(r[0][1] - r[r.len() - 1][1]) <= 1e-4 {
            r.pop();
        }
        let mut changed = true;
        while changed && r.len() > 3 {
            changed = false;
            let n = r.len();
            for i in 0..n {
                let (a, b, c) = (r[(i + n - 1) % n], r[i], r[(i + 1) % n]);
                if cross(a, b, c).abs() <= 1e-9 {
                    r.remove(i);
                    changed = true;
                    break;
                }
            }
        }
        if (signed_area(&r) > 0.0) != ccw {
            r.reverse();
        }
        r
    };
    Shape {
        outer: clean(&shape.outer, true),
        holes: shape.holes.iter().map(|h| clean(h, false)).filter(|h| h.len() >= 3).collect(),
    }
}

/// Move every point `by` mm into the material (to the left of the ring's
/// direction). Sharp inner corners are capped at three times `by`.
fn inset_ring(ring: &[[f64; 2]], by: f64) -> Ring {
    let n = ring.len();
    let left = |a: [f64; 2], b: [f64; 2]| {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len = dx.hypot(dy).max(1e-12);
        [-dy / len, dx / len]
    };
    (0..n)
        .map(|i| {
            let (prev, here, next) = (ring[(i + n - 1) % n], ring[i], ring[(i + 1) % n]);
            let (n1, n2) = (left(prev, here), left(here, next));
            let sum = [n1[0] + n2[0], n1[1] + n2[1]];
            let len = sum[0].hypot(sum[1]);
            if len < 1e-9 {
                return [here[0] + n1[0] * by, here[1] + n1[1] * by];
            }
            let dir = [sum[0] / len, sum[1] / len];
            let cos = (dir[0] * n1[0] + dir[1] * n1[1]).max(1.0 / 3.0);
            let reach = by / cos;
            [here[0] + dir[0] * reach, here[1] + dir[1] * reach]
        })
        .collect()
}

/// Whether segments a-b and c-d cross (touching at a shared end does not count).
fn segments_cross(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let orient = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
    let (o1, o2) = (orient(a, b, c), orient(a, b, d));
    let (o3, o4) = (orient(c, d, a), orient(c, d, b));
    o1 * o2 < 0.0 && o3 * o4 < 0.0
}

/// Whether no two edges of the rings cross: an inset that folded over itself
/// (a neck thinner than twice the inset) is refused.
fn rings_simple(rings: &[&Ring]) -> bool {
    let mut edges = Vec::new();
    for ring in rings {
        let n = ring.len();
        for i in 0..n {
            edges.push((ring[i], ring[(i + 1) % n]));
        }
    }
    if edges.is_empty() {
        return true;
    }
    let mean = edges.iter().map(|(a, b)| (b[0] - a[0]).hypot(b[1] - a[1])).sum::<f64>() / edges.len() as f64;
    let cell = (mean * 2.0).max(1e-6);
    let key = |v: f64| (v / cell).floor() as i64;
    let mut grid: std::collections::HashMap<(i64, i64), Vec<usize>> = std::collections::HashMap::new();
    for (k, (a, b)) in edges.iter().enumerate() {
        for x in key(a[0].min(b[0]))..=key(a[0].max(b[0])) {
            for y in key(a[1].min(b[1]))..=key(a[1].max(b[1])) {
                grid.entry((x, y)).or_default().push(k);
            }
        }
    }
    grid.values().all(|list| {
        list.iter().enumerate().all(|(i, &p)| {
            list[i + 1..].iter().all(|&q| {
                let ((a, b), (c, d)) = (edges[p], edges[q]);
                !segments_cross(a, b, c, d)
            })
        })
    })
}

/// Triangles (counter-clockwise, indices into the outer ring followed by each
/// hole in order) covering a normalized shape. Holes are bridged to the
/// outline, then ears are clipped. `None` if the outline is not simple.
pub(crate) fn triangulate(shape: &Shape) -> Option<Vec<[usize; 3]>> {
    let (points, polygon) = bridged_polygon(shape)?;
    clip_ears(&points, polygon)
}

/// `shape` as one polygon: its points (the outline's, then each hole's) and
/// the order round them, every hole bridged in.
fn bridged_polygon(shape: &Shape) -> Option<(Vec<[f64; 2]>, Vec<usize>)> {
    let mut points: Vec<[f64; 2]> = shape.outer.clone();
    let mut polygon: Vec<usize> = (0..shape.outer.len()).collect();
    let mut holes: Vec<(usize, usize)> = Vec::new();
    for hole in &shape.holes {
        holes.push((points.len(), hole.len()));
        points.extend_from_slice(hole);
    }
    // Bridge the holes with the right-most point first.
    holes.sort_by(|a, b| {
        let max_x = |&(start, len): &(usize, usize)| points[start..start + len].iter().map(|p| p[0]).fold(f64::MIN, f64::max);
        max_x(b).total_cmp(&max_x(a))
    });
    for &(start, len) in &holes {
        let m = (start..start + len).max_by(|&a, &b| points[a][0].total_cmp(&points[b][0]))?;
        let hole: Vec<usize> = (start..start + len).collect();
        let at = bridge_target(&points, &polygon, points[m])
            .filter(|&at| bridge_clear(&points, &polygon, &hole, points[m], points[polygon[at]]))
            .or_else(|| {
                // Ties and touching rings can fool the ray rule (R282: a
                // lattice raft with 123 holes): take the nearest point the
                // hole can reach through material without crossing an edge.
                let mut order: Vec<usize> = (0..polygon.len()).collect();
                let d = |k: &usize| {
                    let q = points[polygon[*k]];
                    (q[0] - points[m][0]).hypot(q[1] - points[m][1])
                };
                order.sort_by(|a, b| d(a).total_cmp(&d(b)));
                order.into_iter().find(|&k| {
                    let q = points[polygon[k]];
                    q != points[m]
                        && heads_into_material(&points, &hole, m, q)
                        && bridge_clear(&points, &polygon, &hole, points[m], q)
                })
            });
        let at = facing_copy(&points, &polygon, at?, points[m]);
        let mut merged = Vec::with_capacity(polygon.len() + len + 2);
        merged.extend_from_slice(&polygon[..=at]);
        for k in 0..=len {
            merged.push(start + (m - start + k) % len);
        }
        merged.extend_from_slice(&polygon[at..]);
        polygon = merged;
    }
    Some((points, polygon))
}

/// Whether a bridge from `m` to `q` crosses no edge of the polygon so far or
/// of the hole being bridged.
fn bridge_clear(points: &[[f64; 2]], polygon: &[usize], hole: &[usize], m: [f64; 2], q: [f64; 2]) -> bool {
    let ring_clear = |ring: &[usize]| {
        let n = ring.len();
        (0..n).all(|i| {
            let (a, b) = (points[ring[i]], points[ring[(i + 1) % n]]);
            a == m || b == m || a == q || b == q || !segments_cross(m, q, a, b)
        })
    };
    ring_clear(polygon) && ring_clear(hole)
}

/// Whether a bridge leaving the hole's point `m` towards `q` starts into the
/// material and not across the hole. The hole runs clockwise, so the
/// material is on the left of its edges.
fn heads_into_material(points: &[[f64; 2]], hole: &[usize], m: usize, q: [f64; 2]) -> bool {
    let n = hole.len();
    let at = hole.iter().position(|&i| i == m).unwrap_or(0);
    in_wedge(points[hole[(at + n - 1) % n]], points[m], points[hole[(at + 1) % n]], q)
}

/// Whether the direction from `here` to `q` lies in the corner a ring makes
/// at `here` (from `prev` to `next`) on its left, the material side.
fn in_wedge(prev: [f64; 2], here: [f64; 2], next: [f64; 2], q: [f64; 2]) -> bool {
    let dir = [q[0] - here[0], q[1] - here[1]];
    let (e1, e2) = ([here[0] - prev[0], here[1] - prev[1]], [next[0] - here[0], next[1] - here[1]]);
    // Left of an edge: its cross product with the direction is positive.
    let (left1, left2) = (e1[0] * dir[1] - e1[1] * dir[0] > 0.0, e2[0] * dir[1] - e2[1] * dir[0] > 0.0);
    if e1[0] * e2[1] - e1[1] * e2[0] > 0.0 {
        left1 && left2
    } else {
        left1 || left2
    }
}

/// A point bridged to before appears in the polygon more than once; a new
/// bridge must join the copy whose corner opens towards it, or it cuts
/// across an earlier bridge.
fn facing_copy(points: &[[f64; 2]], polygon: &[usize], at: usize, from: [f64; 2]) -> usize {
    let n = polygon.len();
    let p = points[polygon[at]];
    (0..n)
        .filter(|&k| points[polygon[k]] == p)
        .find(|&k| in_wedge(points[polygon[(k + n - 1) % n]], p, points[polygon[(k + 1) % n]], from))
        .unwrap_or(at)
}

/// The position in `polygon` of a point `m` can see along a ray to +x: the
/// nearer end of the first edge crossed, or a reflex point inside the
/// triangle the ray, the edge and `m` make, if one is closer in angle.
fn bridge_target(points: &[[f64; 2]], polygon: &[usize], m: [f64; 2]) -> Option<usize> {
    let n = polygon.len();
    let mut best: Option<(f64, usize)> = None;
    for i in 0..n {
        let (a, b) = (points[polygon[i]], points[polygon[(i + 1) % n]]);
        if (a[1] > m[1]) == (b[1] > m[1]) {
            continue;
        }
        let x = a[0] + (m[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
        if x < m[0] || best.is_some_and(|(bx, _)| x >= bx) {
            continue;
        }
        let pick = if a[0] > b[0] { i } else { (i + 1) % n };
        best = Some((x, pick));
    }
    let (x, mut pick) = best?;
    let p = points[polygon[pick]];
    let hit = [x, m[1]];
    let mut best_angle = f64::INFINITY;
    for (k, &id) in polygon.iter().enumerate() {
        let q = points[id];
        if q == p || !in_triangle(m, hit, p, q) {
            continue;
        }
        let angle = (q[1] - m[1]).abs().atan2(q[0] - m[0]);
        if angle < best_angle {
            best_angle = angle;
            pick = k;
        }
    }
    Some(pick)
}

fn cross(o: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
}

fn in_triangle(a: [f64; 2], b: [f64; 2], c: [f64; 2], p: [f64; 2]) -> bool {
    let (d1, d2, d3) = (cross(a, b, p), cross(b, c, p), cross(c, a, p));
    let neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(neg && pos)
}

/// The points still on the ring, filed in a grid, to find those that could
/// lie in a candidate ear without going round the whole ring (a stacked
/// plate's tray platform: 45,000 points, 3.8 s per cap). A point is on the
/// ring as many times as it is listed (a bridge seam lists one twice).
struct RingGrid {
    lo: [f64; 2],
    cell: f64,
    columns: usize,
    rows: usize,
    cells: Vec<Vec<u32>>,
    on_ring: Vec<u32>,
}

#[cfg(test)]
thread_local! {
    /// Points the ring grid has tested against an ear (tests).
    static POINT_TESTS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How far past an ear's bounds a point is still looked at, mm: a point
/// further out cannot test as inside it, whatever the rounding.
const RING_GRID_MARGIN_MM: f64 = 1e-3;

impl RingGrid {
    fn new(points: &[[f64; 2]], ring: &[usize]) -> RingGrid {
        let mut on_ring = vec![0u32; points.len()];
        for &k in ring {
            on_ring[k] += 1;
        }
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for &k in ring {
            for axis in 0..2 {
                lo[axis] = lo[axis].min(points[k][axis]);
                hi[axis] = hi[axis].max(points[k][axis]);
            }
        }
        let (w, h) = ((hi[0] - lo[0]).max(1e-9), (hi[1] - lo[1]).max(1e-9));
        // About four points to a cell.
        let cell = (w * h * 4.0 / ring.len().max(1) as f64).sqrt().max(1e-6);
        let columns = ((w / cell) as usize + 1).min(4096);
        let rows = ((h / cell) as usize + 1).min(4096);
        let cell = (w / columns as f64).max(h / rows as f64).max(1e-9);
        let mut cells = vec![Vec::new(); columns * rows];
        for (k, &count) in on_ring.iter().enumerate() {
            if count > 0 {
                let (c, r) = (Self::at(lo[0], cell, columns, points[k][0]), Self::at(lo[1], cell, rows, points[k][1]));
                cells[r * columns + c].push(k as u32);
            }
        }
        RingGrid { lo, cell, columns, rows, cells, on_ring }
    }

    fn at(lo: f64, cell: f64, count: usize, v: f64) -> usize {
        (((v - lo) / cell).floor().max(0.0) as usize).min(count - 1)
    }

    /// Whether no point on the ring, but the corners' own, lies in the
    /// triangle: as testing every point on the ring.
    fn none_inside(&self, points: &[[f64; 2]], pa: [f64; 2], pb: [f64; 2], pc: [f64; 2]) -> bool {
        let m = RING_GRID_MARGIN_MM;
        let (x0, x1) = (pa[0].min(pb[0]).min(pc[0]) - m, pa[0].max(pb[0]).max(pc[0]) + m);
        let (y0, y1) = (pa[1].min(pb[1]).min(pc[1]) - m, pa[1].max(pb[1]).max(pc[1]) + m);
        let (c0, c1) = (Self::at(self.lo[0], self.cell, self.columns, x0), Self::at(self.lo[0], self.cell, self.columns, x1));
        let (r0, r1) = (Self::at(self.lo[1], self.cell, self.rows, y0), Self::at(self.lo[1], self.cell, self.rows, y1));
        for r in r0..=r1 {
            for c in c0..=c1 {
                for &k in &self.cells[r * self.columns + c] {
                    if self.on_ring[k as usize] == 0 {
                        continue;
                    }
                    let q = points[k as usize];
                    #[cfg(test)]
                    POINT_TESTS.with(|n| n.set(n.get() + 1));
                    if !(q == pa || q == pb || q == pc) && in_triangle(pa, pb, pc, q) {
                        return false;
                    }
                }
            }
        }
        true
    }
}

fn clip_ears(points: &[[f64; 2]], polygon: Vec<usize>) -> Option<Vec<[usize; 3]>> {
    // The ring is linked both ways round (an ear cut takes its point out in
    // one step): taking it out of the middle of a list moved every point
    // after it, and a tray platform with 1,300 holes has some 40,000. The
    // walk is the list's: an ear's next point is the one that moved into its
    // place, the last one's the first.
    let m = polygon.len();
    let mut grid = RingGrid::new(points, &polygon);
    let mut out = Vec::with_capacity(m);
    if m < 3 {
        return Some(out);
    }
    let mut next: Vec<usize> = (0..m).map(|k| (k + 1) % m).collect();
    let mut prev: Vec<usize> = (0..m).map(|k| (k + m - 1) % m).collect();
    let mut head = 0;
    let mut len = m;
    // Takes `node` out; the point after it.
    fn remove(prev: &mut [usize], next: &mut [usize], node: usize, head: &mut usize, len: &mut usize) -> usize {
        let (p, q) = (prev[node], next[node]);
        next[p] = q;
        prev[q] = p;
        if node == *head {
            *head = q;
        }
        *len -= 1;
        q
    }
    let mut cur = 0;
    let mut stalled = 0;
    while len > 3 {
        let n = len;
        let (a, b, c) = (polygon[prev[cur]], polygon[cur], polygon[next[cur]]);
        let (pa, pb, pc) = (points[a], points[b], points[c]);
        let convex = cross(pa, pb, pc) > 1e-14;
        let ear = convex && grid.none_inside(points, pa, pb, pc);
        if ear {
            out.push([a, b, c]);
            grid.on_ring[b] -= 1;
            cur = remove(&mut prev, &mut next, cur, &mut head, &mut len);
            stalled = 0;
        } else {
            cur = next[cur];
            stalled += 1;
            if stalled > n {
                // Points on a bridge seam lie on candidate ears' edges and
                // block every one: accept a convex ear that only such points
                // touch, none strictly inside it.
                let strict = |p: [f64; 2], a: [f64; 2], b: [f64; 2], c: [f64; 2]| {
                    cross(a, b, p) > 1e-12 && cross(b, c, p) > 1e-12 && cross(c, a, p) > 1e-12
                };
                let order: Vec<usize> = std::iter::successors(Some(head), |&k| Some(next[k])).take(n).collect();
                if let Some(&k) = order.iter().find(|&&k| {
                    let (pa, pb, pc) = (points[polygon[prev[k]]], points[polygon[k]], points[polygon[next[k]]]);
                    cross(pa, pb, pc) > 1e-14 && order.iter().all(|&q| !strict(points[polygon[q]], pa, pb, pc))
                }) {
                    out.push([polygon[prev[k]], polygon[k], polygon[next[k]]]);
                    grid.on_ring[polygon[k]] -= 1;
                    remove(&mut prev, &mut next, k, &mut head, &mut len);
                    stalled = 0;
                    cur = head;
                    continue;
                }
                // Only flat points are left to cut (a bridge seam lined up
                // with its neighbours): cut one off with a zero-area triangle,
                // which keeps its two edges covered and the surface closed.
                let &k = order.iter().find(|&&k| {
                    let (a, b, c) = (polygon[prev[k]], polygon[k], polygon[next[k]]);
                    cross(points[a], points[b], points[c]).abs() <= 1e-14
                })?;
                out.push([polygon[prev[k]], polygon[k], polygon[next[k]]]);
                grid.on_ring[polygon[k]] -= 1;
                remove(&mut prev, &mut next, k, &mut head, &mut len);
                stalled = 0;
                cur = head;
            }
        }
    }
    if len == 3 {
        out.push([polygon[head], polygon[next[head]], polygon[next[next[head]]]]);
    }
    Some(out)
}

/// A slab over `shapes` with cliff edges: `thickness` tall, full outline on
/// top, the bottom [`LIP_MM`] upright at the outline moved `undercut` mm in.
/// Where an inset would fold (a neck thinner than twice it) a smaller one is
/// tried, down to a straight wall. `None` if a shape cannot be capped.
pub(crate) fn cliff_slab(shapes: &[Shape], thickness: f64, undercut: f64) -> Option<IndexedMesh> {
    let lip = LIP_MM.min(thickness / 2.0);
    slab(shapes, 0.0, lip, thickness, undercut.clamp(0.0, full_undercut(thickness)))
}

/// The outline a cliff stands on: `top` (normalized) moved `undercut` mm in,
/// or less where that would fold (a neck thinner than twice it), down to
/// `top` itself.
/// Whether `p` is inside (or on) the closed ring, by crossings.
fn contains(ring: &[[f64; 2]], p: [f64; 2]) -> bool {
    let mut inside = false;
    for i in 0..ring.len() {
        let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
        if (a[1] > p[1]) != (b[1] > p[1]) {
            let x = a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
            if p[0] < x + 1e-9 {
                inside = !inside;
            }
        }
    }
    inside
}

pub(crate) fn foot_of(top: &Shape, undercut: f64) -> Shape {
    let top = normalized(top);
    [undercut, undercut / 2.0, undercut / 4.0]
        .into_iter()
        .filter(|&by| by > 1e-4)
        .find_map(|by| {
            let inset = Shape {
                outer: inset_ring(&top.outer, by),
                holes: top.holes.iter().map(|h| inset_ring(h, by)).collect(),
            };
            let rings: Vec<&Ring> = std::iter::once(&inset.outer).chain(&inset.holes).collect();
            // An inset deeper than the shape is thick passes through itself
            // and comes out turned inside out, still simple and positive:
            // every point must stay inside the original and the area shrink
            // (R290, from review: a 2 mm pad inset 4.8 mm became radius -2.8).
            let inside = rings.iter().flat_map(|r| r.iter()).all(|&p| contains(&top.outer, p));
            (signed_area(&inset.outer) > 0.0
                && signed_area(&inset.outer) < signed_area(&top.outer)
                && inside
                && rings_simple(&rings))
            .then_some(inset)
        })
        .unwrap_or(top)
}

/// Caps for a top and foot outline that match point for point: their rings
/// and triangles. Indices at or past the ring point count are the caps' own
/// extra points (`top_extra`, `foot_extra`).
struct Caps {
    top: Vec<Ring>,
    foot: Vec<Ring>,
    top_tris: Vec<[usize; 3]>,
    foot_tris: Vec<[usize; 3]>,
    top_extra: Vec<[f64; 2]>,
    foot_extra: Vec<[f64; 2]>,
}

fn rings_of(s: &Shape) -> Vec<Ring> {
    std::iter::once(s.outer.clone()).chain(s.holes.iter().cloned()).collect()
}

/// Ear clipping first; where it jams (R282: rows of holes whose bridges line
/// up, in big lattice rafts), both caps are cut into horizontal strips
/// instead, which cannot fail (see [`strip_cap`]). Their edges are split at
/// the same places on top and foot, so the walls still pair them up.
fn caps(top: &Shape, foot: &Shape, ears: bool) -> Caps {
    // A foot no smaller than the top (no undercut) is the top: triangulated
    // once (the same points give the same triangles).
    let (top_ears, foot_ears) = if ears {
        let top_ears = triangulate(top);
        let foot_ears = if foot == top { top_ears.clone() } else { triangulate(foot) };
        (top_ears, foot_ears)
    } else {
        (None, None)
    };
    if let (true, Some(top_tris), Some(foot_tris)) = (ears, top_ears, foot_ears) {
        return Caps {
            top: rings_of(top),
            foot: rings_of(foot),
            top_tris,
            foot_tris,
            top_extra: vec![],
            foot_extra: vec![],
        };
    }
    // Heights a hair apart (a circle's mirror points, 8.4 against
    // 8.399999...; thousands of heights in a big lattice) would make
    // hair-thin strips and points that fall on top of each other in 32-bit
    // floats: heights within 0.1 micron are snapped to one first.
    let snap = |rings: Vec<Ring>| -> Vec<Ring> {
        let mut ys: Vec<f64> = rings.iter().flatten().map(|p| p[1]).collect();
        ys.sort_by(f64::total_cmp);
        let mut reps: Vec<f64> = Vec::new();
        for y in ys {
            if reps.last().is_none_or(|&r| y - r > SNAP_MM) {
                reps.push(y);
            }
        }
        rings
            .into_iter()
            .map(|ring| {
                ring.into_iter()
                    .map(|[x, y]| {
                        let k = reps.partition_point(|&r| r <= y + SNAP_MM).saturating_sub(1);
                        [x, if (y - reps[k]).abs() <= SNAP_MM { reps[k] } else { y }]
                    })
                    .collect()
            })
            .collect()
    };
    let (upper, lower) = (snap(rings_of(top)), snap(rings_of(foot)));
    let heights = |rings: &[Ring]| {
        let mut ys: Vec<f64> = rings.iter().flatten().map(|p| p[1]).collect();
        ys.sort_by(f64::total_cmp);
        ys.dedup();
        ys
    };
    let (top_ys, foot_ys) = (heights(&upper), heights(&lower));
    let mut dense_top = Vec::with_capacity(upper.len());
    let mut dense_foot = Vec::with_capacity(lower.len());
    for (t, f) in upper.iter().zip(&lower) {
        let n = t.len();
        let (mut out_t, mut out_f) = (Vec::new(), Vec::new());
        for i in 0..n {
            let (a, b, c, d) = (t[i], t[(i + 1) % n], f[i], f[(i + 1) % n]);
            out_t.push(a);
            out_f.push(c);
            // (fraction along the edge, exact top height, exact foot height)
            let mut cuts: Vec<(f64, Option<f64>, Option<f64>)> = Vec::new();
            let mut add = |from: [f64; 2], to: [f64; 2], ys: &[f64], on_top: bool| {
                let (lo, hi) = (from[1].min(to[1]), from[1].max(to[1]));
                if hi <= lo {
                    return;
                }
                let first = ys.partition_point(|&y| y <= lo);
                for &y in ys[first..].iter().take_while(|&&y| y < hi) {
                    let u = (y - from[1]) / (to[1] - from[1]);
                    cuts.push(if on_top { (u, Some(y), None) } else { (u, None, Some(y)) });
                }
            };
            add(a, b, &top_ys, true);
            add(c, d, &foot_ys, false);
            cuts.sort_by(|p, q| p.0.total_cmp(&q.0));
            // Cuts closer than 0.1 micron along the edge (one both caps need,
            // or two a hair apart) are one point; none sits on an end.
            let length = (b[0] - a[0]).hypot(b[1] - a[1]).max((d[0] - c[0]).hypot(d[1] - c[1])).max(1e-12);
            cuts.retain(|cut| cut.0 * length > SNAP_MM && (1.0 - cut.0) * length > SNAP_MM);
            let mut merged: Vec<(f64, Option<f64>, Option<f64>)> = Vec::with_capacity(cuts.len());
            for cut in cuts {
                match merged.last_mut() {
                    Some(last) if (cut.0 - last.0) * length < SNAP_MM => {
                        last.1 = last.1.or(cut.1);
                        last.2 = last.2.or(cut.2);
                    }
                    _ => merged.push(cut),
                }
            }
            for (u, ty, fy) in merged {
                out_t.push([a[0] + u * (b[0] - a[0]), ty.unwrap_or(a[1] + u * (b[1] - a[1]))]);
                out_f.push([c[0] + u * (d[0] - c[0]), fy.unwrap_or(c[1] + u * (d[1] - c[1]))]);
            }
        }
        dense_top.push(out_t);
        dense_foot.push(out_f);
    }
    let (top_tris, top_extra) = strip_cap(&dense_top, &top_ys);
    let (foot_tris, foot_extra) = strip_cap(&dense_foot, &foot_ys);
    Caps { top: dense_top, foot: dense_foot, top_tris, foot_tris, top_extra, foot_extra }
}

/// Triangles covering `rings` (material on the left of each), cut into
/// strips between the heights `ys` (every corner's height; every ring point
/// at a strip boundary must sit exactly at it). In each strip the ring's
/// runs from one boundary to the other pair up left to right; each pair
/// bounds a trapezoid, fanned from its own centre (an extra point, indexed
/// after the ring points) and taking in every ring point on its sides, so
/// neighbouring strips and the walls meet exactly.
fn strip_cap(rings: &[Ring], ys: &[f64]) -> (Vec<[usize; 3]>, Vec<[f64; 2]>) {
    let points: Vec<[f64; 2]> = rings.iter().flatten().copied().collect();
    let band_of = |y: f64| ys.binary_search_by(|v| v.total_cmp(&y)).ok();
    let mut at_height: std::collections::HashMap<usize, Vec<usize>> = std::collections::HashMap::new();
    for (i, p) in points.iter().enumerate() {
        if let Some(k) = band_of(p[1]) {
            at_height.entry(k).or_default().push(i);
        }
    }
    // Runs of ring points from one strip boundary to the next, low end first.
    let mut runs: Vec<Vec<Vec<usize>>> = vec![Vec::new(); ys.len().saturating_sub(1)];
    let mut start = 0;
    for ring in rings {
        let n = ring.len();
        for i in 0..n {
            let Some(k) = band_of(ring[i][1]) else { continue };
            let mut run = vec![start + i];
            let mut j = (i + 1) % n;
            while band_of(ring[j][1]).is_none() && j != i {
                run.push(start + j);
                j = (j + 1) % n;
            }
            let Some(k2) = band_of(ring[j][1]) else { continue };
            run.push(start + j);
            if k2 == k + 1 {
                runs[k].push(run);
            } else if k == k2 + 1 {
                run.reverse();
                runs[k2].push(run);
            }
        }
        start += n;
    }
    let mut tris = Vec::new();
    let mut extra = Vec::new();
    let base = points.len();
    for (k, mut band) in runs.into_iter().enumerate() {
        let mid = (ys[k] + ys[k + 1]) / 2.0;
        let x_at = |run: &Vec<usize>| {
            let (a, b) = (points[run[0]], points[run[run.len() - 1]]);
            a[0] + (mid - a[1]) * (b[0] - a[0]) / (b[1] - a[1])
        };
        band.sort_by(|p, q| x_at(p).total_cmp(&x_at(q)));
        for pair in band.chunks_exact(2) {
            let (left, right) = (&pair[0], &pair[1]);
            let between = |k: usize, from: usize, to: usize| {
                let (x0, x1) = (points[from][0].min(points[to][0]), points[from][0].max(points[to][0]));
                let mut on: Vec<usize> = at_height
                    .get(&k)
                    .into_iter()
                    .flatten()
                    .copied()
                    .filter(|&i| i != from && i != to && points[i][0] > x0 && points[i][0] < x1)
                    .collect();
                on.sort_by(|a, b| points[*a][0].total_cmp(&points[*b][0]));
                on
            };
            let mut polygon = vec![left[0]];
            polygon.extend(between(k, left[0], right[0]));
            polygon.extend(right.iter().copied());
            let mut top = between(k + 1, left[left.len() - 1], right[right.len() - 1]);
            top.reverse();
            polygon.extend(top);
            polygon.extend(left[1..].iter().rev().copied());
            polygon.dedup();
            if polygon.len() > 1 && polygon[0] == polygon[polygon.len() - 1] {
                polygon.pop();
            }
            if polygon.len() < 3 {
                continue;
            }
            let n = polygon.len() as f64;
            let centre = polygon
                .iter()
                .fold([0.0, 0.0], |c, &i| [c[0] + points[i][0] / n, c[1] + points[i][1] / n]);
            let c = base + extra.len();
            extra.push(centre);
            for i in 0..polygon.len() {
                tris.push([c, polygon[i], polygon[(i + 1) % polygon.len()]]);
            }
        }
    }
    (tris, extra)
}

/// A slab from height `z0`: upright for `lip` mm at the foot outline (see
/// [`foot_of`]), then leaning out to the full outline at `top_z`.
pub(crate) fn slab(shapes: &[Shape], z0: f64, lip: f64, top_z: f64, undercut: f64) -> Option<IndexedMesh> {
    slab_with(shapes, z0, lip, top_z, undercut, true)
}

/// [`slab`], with `ears` false forcing the strip caps (for their tests).
fn slab_with(shapes: &[Shape], z0: f64, lip: f64, top_z: f64, undercut: f64, ears: bool) -> Option<IndexedMesh> {
    slab_from(&slab_plan_with(shapes, undercut, ears), z0, lip, top_z)
}

/// What [`slab`] makes of `shapes` whatever its heights: each shape's rings
/// and caps (the caps' triangulation is most of a slab's work: Stack tiers
/// made the same tray platform five times over, 7.8 s each, for 306 parts).
pub(crate) struct SlabPlan(Vec<Caps>);

/// [`SlabPlan`] for `shapes` and `undercut`, for [`slab_from`].
pub(crate) fn slab_plan(shapes: &[Shape], undercut: f64) -> SlabPlan {
    slab_plan_with(shapes, undercut, true)
}

fn slab_plan_with(shapes: &[Shape], undercut: f64, ears: bool) -> SlabPlan {
    SlabPlan(
        shapes
            .iter()
            .filter_map(|shape| {
                let top = normalized(shape);
                if top.outer.len() < 3 {
                    return None;
                }
                let foot = foot_of(&top, undercut);
                Some(caps(&top, &foot, ears))
            })
            .collect(),
    )
}

/// The slab of `plan` from `z0` (a lip `lip` high) to `top_z`: exactly what
/// [`slab`] makes of the shapes `plan` was made from.
pub(crate) fn slab_from(plan: &SlabPlan, z0: f64, lip: f64, top_z: f64) -> Option<IndexedMesh> {
    let mut vertices: Vec<Vertex> = Vec::new();
    let mut faces: Vec<([u32; 3], [f32; 3])> = Vec::new();
    let mut caps_out: Vec<([u32; 3], f32)> = Vec::new();
    for shape_caps in &plan.0 {
        let Caps { top: upper, foot: lower, top_tris, foot_tris, top_extra, foot_extra } = shape_caps;
        let count: usize = upper.iter().map(Vec::len).sum();
        let base = vertices.len() as u32;
        // The foot, the top of the upright lip (when there is one), the top.
        let mut levels = vec![(z0, lower)];
        if lip > 1e-6 {
            levels.push((z0 + lip, lower));
        }
        levels.push((top_z, upper));
        for (z, rings) in &levels {
            for p in rings.iter().flatten() {
                vertices.push(Vertex::new([p[0] as f32, p[1] as f32, *z as f32]));
            }
        }
        let top_extra_at = vertices.len() as u32;
        for p in top_extra {
            vertices.push(Vertex::new([p[0] as f32, p[1] as f32, top_z as f32]));
        }
        let foot_extra_at = vertices.len() as u32;
        for p in foot_extra {
            vertices.push(Vertex::new([p[0] as f32, p[1] as f32, z0 as f32]));
        }
        let last = levels.len() as u32 - 1;
        let level = |l: u32, i: usize| base + l * count as u32 + i as u32;
        let upper_flat: Vec<[f64; 2]> = upper.iter().flatten().copied().collect();
        let lower_flat: Vec<[f64; 2]> = lower.iter().flatten().copied().collect();
        let mut start = 0usize;
        for ring in upper {
            let n = ring.len();
            for i in 0..n {
                let (a, b) = (start + i, start + (i + 1) % n);
                for l in 0..last {
                    // Outward, from whichever of the ring's two edges here
                    // is longer, for a sliver that rounds to nothing.
                    let (p, q) = if (upper_flat[b][0] - upper_flat[a][0]).hypot(upper_flat[b][1] - upper_flat[a][1])
                        >= (lower_flat[b][0] - lower_flat[a][0]).hypot(lower_flat[b][1] - lower_flat[a][1])
                    {
                        (upper_flat[a], upper_flat[b])
                    } else {
                        (lower_flat[a], lower_flat[b])
                    };
                    let len = (q[0] - p[0]).hypot(q[1] - p[1]).max(1e-12);
                    let side = [((q[1] - p[1]) / len) as f32, ((p[0] - q[0]) / len) as f32, 0.0];
                    faces.push(([level(l, a), level(l, b), level(l + 1, b)], side));
                    faces.push(([level(l, a), level(l + 1, b), level(l + 1, a)], side));
                }
            }
            start += n;
        }
        // Cap indices past the ring points are the cap's own extra points.
        let at = |l: u32, extra: u32, i: usize| if i < count { level(l, i) } else { extra + (i - count) as u32 };
        for t in foot_tris {
            let ids = [at(0, foot_extra_at, t[0]), at(0, foot_extra_at, t[2]), at(0, foot_extra_at, t[1])];
            caps_out.push((ids, -1.0));
        }
        for t in top_tris {
            let ids = [at(last, top_extra_at, t[0]), at(last, top_extra_at, t[1]), at(last, top_extra_at, t[2])];
            caps_out.push((ids, 1.0));
        }
    }
    if caps_out.is_empty() {
        return None;
    }
    // A wall triangle that rounds to zero area in 32-bit floats keeps the
    // wall's own outward normal, so the surface stays closed.
    let mut out: Vec<IndexedTriangle> = faces
        .into_iter()
        .map(|(ids, side)| {
            let normal = compute_normal_from_triangle_vertices(&ids.map(|i| vertices[i as usize]))
                .unwrap_or_else(|_| sc_mesh_core::Normal::new(side));
            IndexedTriangle::from_raw_indices(normal, ids)
        })
        .collect();
    // The caps are flat and face straight down or up; their normal is set,
    // not computed, so a sliver that rounds to zero area in 32-bit floats
    // still closes the surface.
    out.extend(caps_out.into_iter().map(|(ids, z)| {
        IndexedTriangle::from_raw_indices(sc_mesh_core::Normal::new([0.0, 0.0, z]), ids)
    }));
    Some(IndexedMesh::new(None, vertices, out))
}

/// A shape's area, mm2.
pub(crate) fn area(shape: &Shape) -> f64 {
    signed_area(&shape.outer).abs() - shape.holes.iter().map(|h| signed_area(h).abs()).sum::<f64>()
}

/// A circle as a ring of `sides` points.
pub(crate) fn circle(centre: [f64; 2], radius: f64, sides: usize) -> Ring {
    (0..sides)
        .map(|k| {
            let t = k as f64 / sides as f64 * std::f64::consts::TAU;
            [centre[0] + radius * t.cos(), centre[1] + radius * t.sin()]
        })
        .collect()
}

#[cfg(test)]
#[path = "tests_cliff.rs"]
mod tests;
