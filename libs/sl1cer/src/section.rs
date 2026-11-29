// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! Plane sections use topological endpoint keys, never positional welding.
use crate::{contour::*, error::SliceError, geom2d::Point2D};
use i_overlay::{
    core::{fill_rule::FillRule, overlay::Overlay, overlay_rule::OverlayRule},
    i_float::int::point::IntPoint,
};
use sc_mesh_core::{IndexedMesh, indexed_mesh::MeshTopology};
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Key(usize, usize, usize);
#[derive(Clone, Copy)]
struct End {
    point: Point2D,
    key: Key,
    order: usize,
}
#[derive(Clone, Copy)]
struct Passage {
    ends: [End; 2],
}
fn square(a: Point2D, b: Point2D) -> f64 {
    (a.x - b.x).powi(2) + (a.y - b.y).powi(2)
}
fn fixed(p: Point2D) -> Result<(i64, i64), SliceError> {
    let x = p.x * 100000.;
    let y = p.y * 100000.;
    if !x.is_finite()
        || !y.is_finite()
        || x.abs() >= (1u64 << 61) as f64
        || y.abs() >= (1u64 << 61) as f64
    {
        return Err(SliceError::TolerantCoordinateOutOfRange);
    }
    Ok((x.round() as i64, y.round() as i64))
}
thread_local! {
    /// Each thread's overlay, kept from one union to the next: building its
    /// working storage afresh for every layer of every part was a large
    /// share of slicing (a 306-part plate unions 245,000 layers).
    /// `reinit_with_subj` replaces the geometry and keeps only storage.
    static OVERLAY: std::cell::RefCell<Option<Overlay<i64>>> = const { std::cell::RefCell::new(None) };
}
#[cfg(test)]
thread_local! {
    /// Overlays made on this thread.
    pub(crate) static OVERLAYS_MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
#[cfg(test)]
thread_local! {
    /// Groups unioned apart on this thread.
    pub(crate) static GROUPED_UNIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
pub(crate) fn union(rings: Vec<ClosedRing>) -> Result<Vec<Polygon>, SliceError> {
    let mut paths = Vec::new();
    union_with(rings, &mut paths)
}
/// [`union`] building its integer paths in `paths`' storage.
fn union_with(rings: Vec<ClosedRing>, paths: &mut Vec<Vec<IntPoint<i64>>>) -> Result<Vec<Polygon>, SliceError> {
    if rings.is_empty() {
        return Ok(vec![]);
    }
    paths.truncate(rings.len());
    while paths.len() < rings.len() {
        paths.push(Vec::new());
    }
    for (r, path) in rings.iter().zip(paths.iter_mut()) {
        path.clear();
        path.reserve(r.len());
        for &p in r.vertices() {
            let (x, y) = fixed(p)?;
            path.push(IntPoint::new(x, y))
        }
    }
    let count = rings.len();
    let groups = touching_groups(&paths[..count]);
    let overlay_of = |paths: &[Vec<IntPoint<i64>>]| {
        OVERLAY.with(|kept| {
            let mut kept = kept.borrow_mut();
            let overlay = match kept.as_mut() {
                Some(overlay) => {
                    overlay.reinit_with_subj(paths);
                    overlay
                }
                None => {
                    #[cfg(test)]
                    OVERLAYS_MADE.with(|n| n.set(n.get() + 1));
                    kept.insert(Overlay::<i64>::from_subj(paths))
                }
            };
            overlay.overlay(OverlayRule::Subject, FillRule::NonZero)
        })
    };
    let shapes = if groups.len() <= 1 {
        overlay_of(&paths[..count])
    } else {
        // Rings whose boxes do not touch share no point, so each group's
        // union is its own: unioned apart, the sweep never weighs a ring
        // against the far side of the plate. A stacked plate's scaffold
        // layers were ~1,400 rings (legs and their spokes) in one union.
        #[cfg(test)]
        GROUPED_UNIONS.with(|n| n.set(n.get() + groups.len()));
        let mut shapes = Vec::new();
        let mut group = Vec::new();
        for members in &groups {
            group.clear();
            group.extend(members.iter().map(|&i| std::mem::take(&mut paths[i])));
            shapes.extend(overlay_of(&group));
            for (&i, path) in members.iter().zip(group.drain(..)) {
                paths[i] = path;
            }
        }
        shapes
    };
    Ok(shapes
        .into_iter()
        .filter_map(|s| {
            let mut it = s.into_iter().map(|r| {
                ClosedRing::new(
                    r.into_iter()
                        .map(|p| Point2D::new(p.x as f64 / 100000., p.y as f64 / 100000.))
                        .collect(),
                )
            });
            let outer = it.next()?;
            Some(Polygon::new_unchecked(outer, it.collect()))
        })
        .collect())
}
/// The rings of `paths` in groups whose bounding boxes touch, directly or
/// through others (each group in ring order, groups in the order of their
/// first ring).
fn touching_groups(paths: &[Vec<IntPoint<i64>>]) -> Vec<Vec<usize>> {
    let boxes: Vec<[i64; 4]> = paths
        .iter()
        .map(|p| {
            p.iter().fold([i64::MAX, i64::MAX, i64::MIN, i64::MIN], |b, q| [b[0].min(q.x), b[1].min(q.y), b[2].max(q.x), b[3].max(q.y)])
        })
        .collect();
    let mut parent: Vec<usize> = (0..paths.len()).collect();
    fn find(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let mut order: Vec<usize> = (0..paths.len()).collect();
    order.sort_unstable_by_key(|&i| (boxes[i][0], i));
    let mut active: Vec<usize> = Vec::new();
    for &i in &order {
        let b = boxes[i];
        active.retain(|&j| boxes[j][2] >= b[0]);
        for &j in &active {
            let c = boxes[j];
            if c[1] <= b[3] && b[1] <= c[3] {
                let (ri, rj) = (find(&mut parent, i), find(&mut parent, j));
                if ri != rj {
                    parent[ri.max(rj)] = ri.min(rj);
                }
            }
        }
        active.push(i);
    }
    let mut slot = vec![usize::MAX; paths.len()];
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for i in 0..paths.len() {
        let root = find(&mut parent, i);
        if slot[root] == usize::MAX {
            slot[root] = groups.len();
            groups.push(Vec::new());
        }
        groups[slot[root]].push(i);
    }
    groups
}
fn passages(
    mesh: &IndexedMesh,
    faces: &[usize],
    z: f64,
    topology: Option<&MeshTopology>,
    limit: bool,
    tolerant: bool,
) -> Vec<Passage> {
    let mut out = Vec::new();
    passages_into(&mut out, mesh, faces, z, topology, limit, tolerant);
    out
}
/// [`passages`] into `out` (cleared first), its storage reused.
fn passages_into(
    out: &mut Vec<Passage>,
    mesh: &IndexedMesh,
    faces: &[usize],
    z: f64,
    topology: Option<&MeshTopology>,
    limit: bool,
    tolerant: bool,
) {
    out.clear();
    out.reserve(faces.len());
    for &fi in faces {
        let face = &mesh.faces[fi];
        let ids = face.vertices.map(usize::from);
        let v = ids.map(|i| mesh.vertices[i].coords().map(|x| x as f64));
        let side = v.map(|p| {
            if tolerant {
                if p[2] > z { 1 } else { -1 }
            } else if p[2] - z > 1e-6 {
                1
            } else if p[2] - z < -1e-6 {
                -1
            } else {
                0
            }
        });
        let above = side.iter().filter(|&&s| s > 0).count();
        let below = side.iter().filter(|&&s| s < 0).count();
        let on = 3 - above - below;
        if !limit
            && !tolerant
            && (above == 3 || below == 3 || on == 3 || on == 1 && (above == 2 || below == 2))
        {
            continue;
        }
        let vertex_end = |i: usize| {
            let mut fan = 0;
            let mut order = fi;
            if let Some(t) = topology
                && let Some(fans) = t.vertex_fans(face.vertices[i])
            {
                for (j, fs) in fans.enumerate() {
                    if let Some(k) = fs.iter().position(|&f| usize::from(f) == fi) {
                        fan = j;
                        order = k;
                        break;
                    }
                }
            }
            End {
                point: Point2D::new(v[i][0], v[i][1]),
                key: Key(usize::MAX, ids[i], fan),
                order,
            }
        };
        let mut ends = [End {
            point: Point2D::new(0., 0.),
            key: Key(0, 0, 0),
            order: 0,
        }; 2];
        let mut count = 0;
        if on == 2 && !limit && !tolerant {
            let a = side.iter().position(|&s| s == 0).unwrap();
            let b = (a + 1..3)
                .find(|&i| side[i] == 0)
                .unwrap_or_else(|| (0..a).find(|&i| side[i] == 0).unwrap());
            let c = 3 - a - b;
            let Some(t) = topology else { continue };
            let Some(neighbors) = t.edge_faces(face.vertices[a], face.vertices[b]) else {
                continue;
            };
            let other = neighbors
                .iter()
                .copied()
                .find(|&f| usize::from(f) != fi)
                .map(usize::from)
                .unwrap();
            if fi < other {
                continue;
            }
            let third = mesh.faces[other]
                .vertices
                .iter()
                .copied()
                .find(|i| *i != face.vertices[a] && *i != face.vertices[b])
                .unwrap();
            let dz = mesh.vertices[usize::from(third)][2] as f64 - z;
            let os = if dz > 1e-6 {
                1
            } else if dz < -1e-6 {
                -1
            } else {
                0
            };
            if os * side[c] >= 0 {
                continue;
            }
            ends = [vertex_end(a), vertex_end(b)];
            count = 2;
        } else {
            let s = side.map(|s| if s == 0 && limit { -1 } else { s });
            if !tolerant && !limit {
                for (i, &si) in s.iter().enumerate() {
                    if si == 0 && count < 2 {
                        ends[count] = vertex_end(i);
                        count += 1
                    }
                }
            }
            for i in 0..3 {
                let j = (i + 1) % 3;
                if s[i] * s[j] >= 0 {
                    continue;
                }
                if count == 2 {
                    break;
                }
                let (a, b) = if ids[i] < ids[j] { (i, j) } else { (j, i) };
                let t = (z - v[a][2]) / (v[b][2] - v[a][2]);
                let p = Point2D::new(
                    (v[b][0] - v[a][0]).mul_add(t, v[a][0]),
                    (v[b][1] - v[a][1]).mul_add(t, v[a][1]),
                );
                ends[count] = if side[a] == 0 {
                    vertex_end(a)
                } else if side[b] == 0 {
                    vertex_end(b)
                } else {
                    End {
                        point: p,
                        key: Key(ids[a], ids[b], 0),
                        order: fi,
                    }
                };
                count += 1
            }
        }
        if count != 2 {
            continue;
        }
        let a = v[0];
        let b = v[1];
        let c = v[2];
        let nx = (b[1] - a[1]) * (c[2] - a[2]) - (b[2] - a[2]) * (c[1] - a[1]);
        let ny = (b[2] - a[2]) * (c[0] - a[0]) - (b[0] - a[0]) * (c[2] - a[2]);
        let d = Point2D::new(
            ends[1].point.x - ends[0].point.x,
            ends[1].point.y - ends[0].point.y,
        );
        if d.x * (-ny) + d.y * nx < 0. {
            ends.swap(0, 1)
        }
        out.push(Passage { ends });
    }
}
/// The ends that meet, end index by end index (`usize::MAX` for none), and
/// how many ends were left without a partner. Ends meet in key order, by
/// their order then end index within a key, paired two by two.
#[cfg(test)]
fn links(segments: &[Passage]) -> (Vec<usize>, usize) {
    let mut scratch = SectionScratch::default();
    let bad = links_into(segments, &mut scratch);
    (scratch.links, bad)
}
/// One thread's section storage, kept from one layer to the next: every
/// layer of every part took its lists fresh from the heap and gave them
/// back, and with every core slicing the threads queued on the heap.
#[derive(Default)]
struct SectionScratch {
    segments: Vec<Passage>,
    links: Vec<usize>,
    slots: Vec<u32>,
    buckets: Vec<StitchBucket>,
    extra: Vec<(u64, usize)>,
    group: Vec<u64>,
    seen: Vec<bool>,
    paths: Vec<Vec<IntPoint<i64>>>,
}
struct StitchBucket {
    key: u128,
    first: u64,
    second: u64,
    count: usize,
    extra: usize,
}

fn stitch_hash(key: u128) -> usize {
    let mut x = key as u64 ^ (key >> 64) as u64;
    x ^= x >> 30;
    x = x.wrapping_mul(0xbf58476d1ce4e5b9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94d049bb133111eb);
    (x ^ (x >> 31)) as usize
}

thread_local! {
    static SECTION: std::cell::Cell<Option<Box<SectionScratch>>> = const { std::cell::Cell::new(None) };
}
/// [`links`] into `scratch.links`; the ends left without a partner.
fn links_into(segments: &[Passage], scratch: &mut SectionScratch) -> usize {
    let ends = 2 * segments.len();
    let links = &mut scratch.links;
    links.clear();
    links.resize(ends, usize::MAX);
    let mut bad = 0;
    // A key, order and end index packed into two integers sort in the order
    // the tuples do (the index is unique, so the order is total either way)
    // with far cheaper comparisons: stitching was a fifth of slicing.
    let narrow = |v: usize| v <= u32::MAX as usize;
    let packable = ends <= u32::MAX as usize
        && segments.iter().all(|s| {
            s.ends.iter().all(|e| {
                (e.key.0 == usize::MAX || e.key.0 < u32::MAX as usize) && narrow(e.key.1) && narrow(e.key.2) && narrow(e.order)
            })
        });
    if packable {
        #[cfg(test)]
        PACKED_STITCHES.with(|n| n.set(n.get() + 1));
        let capacity = (ends.saturating_mul(2)).max(2).next_power_of_two();
        scratch.slots.clear();
        scratch.slots.resize(capacity, u32::MAX);
        scratch.buckets.clear();
        scratch.extra.clear();
        for (i, s) in segments.iter().enumerate() {
            for k in 0..2 {
                let e = &s.ends[k];
                let first = if e.key.0 == usize::MAX { 1u128 << 32 } else { e.key.0 as u128 };
                let key = (first << 64) | ((e.key.1 as u128) << 32) | e.key.2 as u128;
                let value = ((e.order as u64) << 32) | (i * 2 + k) as u64;
                let mut slot = stitch_hash(key) & (capacity - 1);
                loop {
                    let index = scratch.slots[slot];
                    if index == u32::MAX {
                        scratch.slots[slot] = scratch.buckets.len() as u32;
                        scratch.buckets.push(StitchBucket { key, first: value, second: 0, count: 1, extra: usize::MAX });
                        break;
                    }
                    let bucket = &mut scratch.buckets[index as usize];
                    if bucket.key == key {
                        if bucket.count == 1 {
                            bucket.second = value;
                        } else {
                            scratch.extra.push((value, bucket.extra));
                            bucket.extra = scratch.extra.len() - 1;
                        }
                        bucket.count += 1;
                        break;
                    }
                    slot = (slot + 1) & (capacity - 1);
                }
            }
        }
        for bucket in &scratch.buckets {
            if bucket.count % 2 != 0 {
                bad += bucket.count;
            } else if bucket.count == 2 {
                let a = bucket.first as u32 as usize;
                let b = bucket.second as u32 as usize;
                links[a] = b;
                links[b] = a;
            } else {
                scratch.group.clear();
                scratch.group.push(bucket.first);
                scratch.group.push(bucket.second);
                let mut next = bucket.extra;
                while next != usize::MAX {
                    let (value, following) = scratch.extra[next];
                    scratch.group.push(value);
                    next = following;
                }
                #[cfg(test)]
                SORTED_STITCH_RECORDS.with(|n| n.set(n.get() + scratch.group.len()));
                scratch.group.sort_unstable();
                for pair in scratch.group.as_chunks::<2>().0 {
                    let a = pair[0] as u32 as usize;
                    let b = pair[1] as u32 as usize;
                    links[a] = b;
                    links[b] = a;
                }
            }
        }
        return bad;
    }
    let mut records = Vec::with_capacity(ends);
    for (i, s) in segments.iter().enumerate() {
        for k in 0..2 {
            records.push((s.ends[k].key, s.ends[k].order, i * 2 + k))
        }
    }
    records.sort_unstable();
    let mut i = 0;
    while i < records.len() {
        let mut j = i + 1;
        while j < records.len() && records[j].0 == records[i].0 {
            j += 1
        }
        if (j - i) % 2 != 0 {
            bad += j - i
        } else {
            for pair in records[i..j].as_chunks::<2>().0 {
                links[pair[0].2] = pair[1].2;
                links[pair[1].2] = pair[0].2
            }
        }
        i = j
    }
    bad
}
#[cfg(test)]
fn packed_sort_reference(segments: &[Passage]) -> (Vec<usize>, usize) {
    let mut records = Vec::new();
    for (i, segment) in segments.iter().enumerate() {
        for (k, e) in segment.ends.iter().enumerate() {
            let first = if e.key.0 == usize::MAX { 1u128 << 32 } else { e.key.0 as u128 };
            let key = (first << 64) | ((e.key.1 as u128) << 32) | e.key.2 as u128;
            records.push((key, ((e.order as u64) << 32) | (i * 2 + k) as u64));
        }
    }
    records.sort_unstable();
    let mut links = vec![usize::MAX; records.len()];
    let mut bad = 0;
    for group in records.chunk_by(|a, b| a.0 == b.0) {
        if group.len() % 2 != 0 {
            bad += group.len();
        } else {
            for pair in group.as_chunks::<2>().0 {
                let a = pair[0].1 as u32 as usize;
                let b = pair[1].1 as u32 as usize;
                links[a] = b;
                links[b] = a;
            }
        }
    }
    (links, bad)
}
#[cfg(test)]
thread_local! {
    pub(crate) static SORTED_STITCH_RECORDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Stitches using packed ends.
    pub(crate) static PACKED_STITCHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
fn strict_rings(segments: &[Passage], z: f64, scratch: &mut SectionScratch) -> Result<Vec<ClosedRing>, SliceError> {
    let bad = links_into(segments, scratch);
    if bad > 0 {
        return Err(SliceError::NonManifoldDuringStitching {
            z_mm: z,
            dangling_endpoints: bad,
        });
    }
    let SectionScratch { links, seen, .. } = scratch;
    let links = &*links;
    seen.clear();
    seen.resize(segments.len(), false);
    let mut rings = Vec::new();
    for start in 0..segments.len() {
        if seen[start] {
            continue;
        }
        let mut vertices = Vec::new();
        let mut current = start * 2;
        let mut vote = 0.;
        loop {
            let segment = current / 2;
            if seen[segment] {
                break;
            }
            seen[segment] = true;
            let k = current % 2;
            let a = segments[segment].ends[k].point;
            let b = segments[segment].ends[1 - k].point;
            vote += if k == 0 { square(a, b) } else { -square(a, b) };
            vertices.push(a);
            current = links[current ^ 1];
        }
        if vertices.len() >= 3 {
            let mut r = ClosedRing::new(vertices);
            if vote < -1e-12 {
                r.reverse()
            }
            if r.signed_area() != 0. {
                rings.push(r)
            }
        }
    }
    Ok(rings)
}
fn tolerant_rings(segments: Vec<Passage>) -> Result<(Vec<ClosedRing>, usize), SliceError> {
    // Sort directed grid keys once, retaining the earliest original segment.
    let mut keys = Vec::with_capacity(segments.len());
    for (index, s) in segments.iter().enumerate() {
        let a = fixed(s.ends[0].point)?;
        let b = fixed(s.ends[1].point)?;
        if a != b {
            keys.push((a, b, index));
        }
    }
    keys.sort_unstable();
    keys.dedup_by(|b, a| a.0 == b.0 && a.1 == b.1);
    keys.sort_unstable_by_key(|k| k.2);
    let segs: Vec<_> = keys.into_iter().map(|k| segments[k.2]).collect();
    let mut starts: Vec<_> = segs
        .iter()
        .enumerate()
        .map(|(i, s)| (s.ends[0].point.x, i))
        .collect();
    starts.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut seen = vec![false; segs.len()];
    let mut rings = vec![];
    let mut discarded = 0;
    for i in 0..segs.len() {
        if seen[i] {
            continue;
        }
        seen[i] = true;
        let mut points = vec![segs[i].ends[0].point, segs[i].ends[1].point];
        loop {
            let first = points[0];
            let last = *points.last().unwrap();
            if points.len() >= 4 && square(first, last) <= 1e-10 {
                points.pop();
                rings.push(ClosedRing::new(points));
                break;
            }
            let lo = starts.partition_point(|&(x, _)| x < last.x - 0.01);
            let hi = starts.partition_point(|&(x, _)| x <= last.x + 0.01);
            let mut best = None;
            for &(_, j) in &starts[lo..hi] {
                if seen[j] {
                    continue;
                }
                let d = square(last, segs[j].ends[0].point);
                if d <= 0.0001 && best.is_none_or(|(bd, bi)| d < bd || d == bd && j < bi) {
                    best = Some((d, j))
                }
            }
            if let Some((_, j)) = best {
                seen[j] = true;
                points.push(segs[j].ends[1].point)
            } else {
                if points.len() >= 4 && square(first, last) <= 0.0001 {
                    rings.push(ClosedRing::new(points))
                } else {
                    discarded += 1
                }
                break;
            }
        }
    }
    Ok((rings, discarded))
}
pub(crate) fn section(
    mesh: &IndexedMesh,
    faces: &[usize],
    z: f64,
    topology: Option<&MeshTopology>,
    tolerant: bool,
) -> Result<(ContourLayer, usize), SliceError> {
    if tolerant {
        let (rings, d) = tolerant_rings(passages(mesh, faces, z, None, true, true))?;
        return Ok((ContourLayer::new(z, union(rings)?), d));
    }
    let mut scratch = SECTION.with(|s| s.take()).unwrap_or_default();
    let polygons = strict_section(mesh, faces, z, topology, &mut scratch);
    SECTION.with(|s| s.set(Some(scratch)));
    Ok((ContourLayer::new(z, polygons?), 0))
}
fn strict_section(
    mesh: &IndexedMesh,
    faces: &[usize],
    z: f64,
    topology: Option<&MeshTopology>,
    scratch: &mut SectionScratch,
) -> Result<Vec<Polygon>, SliceError> {
    let mut segments = std::mem::take(&mut scratch.segments);
    passages_into(&mut segments, mesh, faces, z, topology, false, false);
    let rings = match strict_rings(&segments, z, scratch) {
        Ok(r) => r,
        Err(_) => {
            passages_into(&mut segments, mesh, faces, z, topology, true, false);
            match strict_rings(&segments, z, scratch) {
                Ok(r) => r,
                Err(e) => {
                    scratch.segments = segments;
                    return Err(e);
                }
            }
        }
    };
    scratch.segments = segments;
    if rings.len() == 1 {
        let mut r = rings.into_iter().next().unwrap();
        if r.signed_area() < 0. {
            r.reverse()
        }
        Ok(vec![Polygon::new_unchecked(r, vec![])])
    } else {
        union_with(rings, &mut scratch.paths)
    }
}

#[cfg(test)]
#[path = "tests_section.rs"]
mod tests_section;
