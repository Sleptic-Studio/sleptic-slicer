// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0

//! The part as it prints, layer by layer, for planning its supports.
//!
//! One rasterization pass, like the island scan (`islands.rs`), keeps for
//! every layer its connected regions ("components"): their area, outline
//! length, centre and extent, the components of the layer below that hold
//! them up, and how much of each is a hole sealed off from the vat. It finds
//! the same unsupported islands as [`crate::analyze_islands`], with the
//! component each one is, and tells for points on the part's surface which
//! component they belong to. The support planner works from this alone:
//! what holds what, how hard each layer pulls on the part when it peels,
//! and where a contact can help, all on the printer's own pixels and layers,
//! the same ones the final island check looks at.

use sc_sl1cer::contour::ContourStack;
use sc_sl1cer::geom2d::Point2D;
use sc_sl1cer::profile::SliceProfile;
use sc_sl1cer::raster::accuracy::rasterize_accurate;
use sc_sl1cer::raster::pixel_map::PixelMap;

use crate::Island;
use crate::islands::{
    IslandScanner, Prepared, RASTER_BATCH, Spans, cure_bleed_px, find, label_spans, lip_limits,
    regions, self_supporting_reach_px, speck_persistence_layers,
};

/// How far (mm) a query point may sit from the lit pixels it belongs to: a
/// point on a sloped underside is a little beside the first pixels lit
/// above it.
const QUERY_REACH_MM: f64 = 0.15;

/// Layers above its own a query point may find its pixels in.
const QUERY_LAYERS: usize = 3;

/// One connected region of one layer.
#[derive(Clone, Debug, PartialEq)]
pub struct Component {
    /// Lit area, mm2.
    pub area_mm2: f64,
    /// Outline length, mm: pixel edges, times pi / 4 for their staircase.
    pub perimeter_mm: f64,
    /// Centre of its area, world XY mm.
    pub centroid_mm: [f64; 2],
    /// Its extent, world XY mm.
    pub min_mm: [f64; 2],
    /// See `min_mm`.
    pub max_mm: [f64; 2],
    /// The components of the layer below within the self-supporting reach
    /// of it (what holds it up), ascending; empty for an island or the
    /// first layer.
    pub below: Vec<u32>,
    /// Area of holes in it sealed off from the vat, mm2: resin there cannot
    /// flow back in as the layer peels, so it pulls like a suction cup.
    pub sealed_mm2: f64,
    /// For a component with nothing below it (where an island starts): up
    /// to [`ANCHORS`] of its own pixels, world XY mm, spread to its ends and
    /// sides and a little in from them, where a contact could hold it when
    /// the one nearest its middle cannot be built. Empty otherwise.
    pub anchors_mm: Vec<[f64; 2]>,
}

/// Most anchors a component keeps.
pub const ANCHORS: usize = 8;

/// One layer.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelLayer {
    /// Where the layer is cut, mm (the middle of its slab).
    pub z_mm: f64,
    /// Its components, in the order of their first pixel.
    pub components: Vec<Component>,
}

/// The layer model of a part (see the module docs).
#[derive(Clone, Debug, PartialEq)]
pub struct LayerModel {
    /// Every layer of the stack, bottom first.
    pub layers: Vec<ModelLayer>,
    /// The unsupported islands, exactly as [`crate::analyze_islands`] finds
    /// them, in layer order.
    pub islands: Vec<Island>,
    /// For each island, its component in its layer.
    pub island_components: Vec<u32>,
    /// For each query point, the layer and component it belongs to: the
    /// first layer cut at or above it with lit pixels within
    /// [`QUERY_REACH_MM`], or `None` (not on the part).
    pub queries: Vec<Option<(u32, u32)>>,
}

impl LayerModel {
    /// The component `(layer, index)`.
    pub fn component(&self, layer: u32, index: u32) -> &Component {
        &self.layers[layer as usize].components[index as usize]
    }
}

/// Builds the layer model of `stack` as `profile` prints it, locating each
/// of `queries` (world mm) on it.
pub fn layer_model(stack: &ContourStack, profile: &SliceProfile, queries: &[[f64; 3]]) -> LayerModel {
    let b = profile.build_volume();
    let r = profile.pixel_resolution();
    let map =
        PixelMap::new(b.x(), b.y(), *r, profile.mirror()).with_calibration(profile.calibration());
    let pixel_area_mm2 = b.x_mm() * b.y_mm() / (f64::from(r.x()) * f64::from(r.y()));
    let origin = map.pixel_to_mm((0.0, 0.0));
    let along = |p: Point2D| ((p.x - origin.x).powi(2) + (p.y - origin.y).powi(2)).sqrt();
    // Pixel pitch along raster columns and rows, whatever the screen's turn.
    let pitch = [along(map.pixel_to_mm((1.0, 0.0))), along(map.pixel_to_mm((0.0, 1.0)))];
    let reach = self_supporting_reach_px(profile);
    let bleed = cure_bleed_px(profile);
    let mut scanner = IslandScanner::new(pixel_area_mm2, reach, bleed);
    scanner.persistence = speck_persistence_layers(profile);
    (scanner.lip_gap, scanner.lip_persistence) = lip_limits(profile);
    let geometry = Geometry {
        map,
        pixel_area_mm2,
        pitch,
        reach,
        bleed,
    };
    let layers = stack.layers();
    // The part's pixel extent with a margin: voids reaching it are open to
    // the vat around the part.
    let frame = frame_of(stack, &geometry.map);
    let mut voids = VoidTracker::new(frame);
    // Queries by the first layer they may be found in.
    let query_reach = ((QUERY_REACH_MM / pitch[0].min(pitch[1]).max(1e-6)).ceil() as u32).clamp(1, 8);
    let cuts: Vec<f64> = layers.iter().map(|l| l.z_mm()).collect();
    // Waiting queries by the layer they are looked for on next: (query,
    // pixel x, pixel y, the first layer it may be found in).
    let mut waiting: Vec<Vec<(usize, f64, f64, usize)>> = vec![Vec::new(); layers.len()];
    for (index, q) in queries.iter().enumerate() {
        if !q.iter().all(|c| c.is_finite()) {
            continue;
        }
        let first = cuts.partition_point(|&z| z < q[2] - 1e-6);
        if first < layers.len() {
            let (px, py) = geometry.map.mm_to_pixel(Point2D::new(q[0], q[1]));
            waiting[first].push((index, px, py, first));
        }
    }
    let mut located: Vec<Option<(u32, u32)>> = vec![None; queries.len()];
    let mut model = Vec::with_capacity(layers.len());
    use rayon::prelude::*;
    let mut carried: Option<(std::sync::Arc<Spans>, std::sync::Arc<Vec<u32>>)> = None;
    let mut i = 0;
    while i < layers.len() {
        let end = (i + RASTER_BATCH).min(layers.len());
        let spans: Vec<std::sync::Arc<Spans>> = (i..end)
            .into_par_iter()
            .map(|k| {
                let raster = rasterize_accurate(
                    &layers[k],
                    &geometry.map,
                    profile.aa_level(),
                    0.0,
                    profile.accuracy(),
                    k,
                );
                std::sync::Arc::new(Spans::from_raster(&raster))
            })
            .collect();
        // Each layer's own labelling first (independent of the others), then
        // its links to the layer below, both in parallel.
        let own: Vec<(Vec<u32>, usize)> = spans.par_iter().map(|s| partition(s, bleed)).collect();
        let own: Vec<std::sync::Arc<Vec<u32>>> =
            own.into_iter().map(|(labels, _)| std::sync::Arc::new(labels)).collect();
        let below_of = |k: usize| -> Option<(std::sync::Arc<Spans>, std::sync::Arc<Vec<u32>>)> {
            if k == 0 {
                carried.clone()
            } else {
                Some((spans[k - 1].clone(), own[k - 1].clone()))
            }
        };
        let work: Vec<(Vec<Component>, Prepared)> = (0..spans.len())
            .into_par_iter()
            .map(|k| {
                let below = below_of(k);
                let mut components = geometry.components(
                    &spans[k],
                    &own[k],
                    below.as_ref().map(|(s, l)| (&**s, &***l)),
                );
                geometry.contour_perimeters(&layers[i + k], &spans[k], &own[k], &mut components);
                let infos = below
                    .as_ref()
                    .map(|(below, _)| regions(&spans[k], below, reach, bleed, &[]));
                (
                    components,
                    Prepared {
                        spans: spans[k].clone(),
                        infos,
                    },
                )
            })
            .collect();
        carried = Some((spans[spans.len() - 1].clone(), own[own.len() - 1].clone()));
        for (offset, (mut components, prepared)) in work.into_iter().enumerate() {
            let k = i + offset;
            let layer_spans = prepared.spans.clone();
            let labels = &own[offset];
            scanner.push_prepared(prepared);
            voids.push(&layer_spans, labels, &mut components, pixel_area_mm2);
            // Queries whose layer has come: found here, or looked for again
            // a layer or two up; past that they are not on the part.
            for (index, px, py, first) in std::mem::take(&mut waiting[k]) {
                if let Some(c) = locate(&layer_spans, labels, px, py, query_reach) {
                    located[index] = Some((k as u32, c));
                } else if k + 1 < first + QUERY_LAYERS && k + 1 < waiting.len() {
                    waiting[k + 1].push((index, px, py, first));
                }
            }
            model.push(ModelLayer {
                z_mm: layers[k].z_mm(),
                components,
            });
        }
        i = end;
    }
    let (islands, regions) = scanner.finish_with_regions();
    LayerModel {
        layers: model,
        island_components: regions.into_iter().map(|r| r as u32).collect(),
        islands,
        queries: located,
    }
}

/// What turns pixels into millimetres, and the scan's reach and bleed.
struct Geometry {
    map: PixelMap,
    pixel_area_mm2: f64,
    /// Pixel pitch along columns and rows, mm.
    pitch: [f64; 2],
    reach: u32,
    bleed: u32,
}

impl Geometry {
    /// The components of a layer from its own labels (see [`partition`]),
    /// linked to the components of the layer below (spans and their labels).
    fn components(
        &self,
        spans: &Spans,
        labels: &[u32],
        below: Option<(&Spans, &[u32])>,
    ) -> Vec<Component> {
        let count = labels.iter().map(|&l| l as usize + 1).max().unwrap_or(0);
        // Per component: pixels, sums of x and y, bounds, pixel edges.
        let mut pixels = vec![0u64; count];
        let mut sum = vec![[0.0f64; 2]; count];
        let mut lo = vec![[u32::MAX; 2]; count];
        let mut hi = vec![[0u32; 2]; count];
        let mut across = vec![0u64; count];
        let mut upright = vec![0u64; count];
        let mut links: Vec<Vec<u32>> = vec![Vec::new(); count];
        // Edges between rows: each span's length not covered by the row
        // beside it, above and below.
        let mut covered = vec![0u64; spans.spans.len()];
        for &(row, first, end) in &spans.rows {
            let (base, next) = spans.row_indexed(row + 1);
            let (mut a, mut b) = (first, 0);
            while a < end && b < next.len() {
                let (_, a0, a1) = spans.spans[a];
                let (_, b0, b1) = next[b];
                let overlap = a1.min(b1).saturating_sub(a0.max(b0));
                if overlap > 0 {
                    covered[a] += u64::from(overlap);
                    covered[base + b] += u64::from(overlap);
                }
                if a1 < b1 { a += 1 } else { b += 1 }
            }
        }
        for (i, &(row, x0, x1)) in spans.spans.iter().enumerate() {
            let c = labels[i] as usize;
            let len = u64::from(x1 - x0);
            pixels[c] += len;
            sum[c][0] += (f64::from(x0) + f64::from(x1)) / 2.0 * len as f64;
            sum[c][1] += (f64::from(row) + 0.5) * len as f64;
            lo[c] = [lo[c][0].min(x0), lo[c][1].min(row)];
            hi[c] = [hi[c][0].max(x1), hi[c][1].max(row + 1)];
            across[c] += 2 * len - covered[i];
            upright[c] += 2;
        }
        if let Some((below, below_labels)) = below {
            let tags: Vec<Option<usize>> = below_labels.iter().map(|&l| Some(l as usize)).collect();
            let (_, _, touched) = label_spans(spans, below, self.reach, self.bleed, &tags);
            for (i, held) in touched.into_iter().enumerate() {
                links[labels[i] as usize].extend(held.into_iter().map(|h| h as u32));
            }
        }
        (0..count)
            .map(|c| {
                let mut below = std::mem::take(&mut links[c]);
                below.sort_unstable();
                below.dedup();
                let n = pixels[c].max(1) as f64;
                let centre = self.map.pixel_to_mm((sum[c][0] / n, sum[c][1] / n));
                let a = self.map.pixel_to_mm((f64::from(lo[c][0]), f64::from(lo[c][1])));
                let z = self.map.pixel_to_mm((f64::from(hi[c][0]), f64::from(hi[c][1])));
                Component {
                    area_mm2: pixels[c] as f64 * self.pixel_area_mm2,
                    perimeter_mm: (across[c] as f64 * self.pitch[0] + upright[c] as f64 * self.pitch[1])
                        * std::f64::consts::FRAC_PI_4,
                    centroid_mm: [centre.x, centre.y],
                    min_mm: [a.x.min(z.x), a.y.min(z.y)],
                    max_mm: [a.x.max(z.x), a.y.max(z.y)],
                    below,
                    sealed_mm2: 0.0,
                    anchors_mm: Vec::new(),
                }
            })
            .collect::<Vec<_>>()
            .into_iter()
            .enumerate()
            .map(|(c, mut component)| {
                if below.is_some() && component.below.is_empty() {
                    let centre = (sum[c][0] / pixels[c].max(1) as f64, sum[c][1] / pixels[c].max(1) as f64);
                    component.anchors_mm = anchors(spans, labels, c as u32, centre)
                        .into_iter()
                        .map(|(x, y)| {
                            let p = self.map.pixel_to_mm((x, y));
                            [p.x, p.y]
                        })
                        .collect();
                }
                component
            })
            .collect()
    }
}

/// Up to [`ANCHORS`] pixel centres of component `c`: its extremes along x, y
/// and both diagonals, each moved a quarter of the way toward `centre` (so a
/// tip there sits on the part, not on its outline) and then onto the
/// nearest of its own pixels; duplicates are dropped.
fn anchors(spans: &Spans, labels: &[u32], c: u32, centre: (f64, f64)) -> Vec<(f64, f64)> {
    let own: Vec<(u32, u32, u32)> = spans
        .spans
        .iter()
        .zip(labels)
        .filter(|(_, l)| **l == c)
        .map(|(s, _)| *s)
        .collect();
    if own.is_empty() {
        return Vec::new();
    }
    // Extremes of x, y, x + y and x - y over the pixel centres.
    let measures: [fn(f64, f64) -> f64; 4] = [|x, _| x, |_, y| y, |x, y| x + y, |x, y| x - y];
    let mut extremes = Vec::with_capacity(ANCHORS);
    for measure in measures {
        let (mut lo, mut hi) = ((f64::INFINITY, (0.0, 0.0)), (f64::NEG_INFINITY, (0.0, 0.0)));
        for &(row, x0, x1) in &own {
            let y = f64::from(row) + 0.5;
            for x in [f64::from(x0) + 0.5, f64::from(x1) - 0.5] {
                let m = measure(x, y);
                if m < lo.0 {
                    lo = (m, (x, y));
                }
                if m > hi.0 {
                    hi = (m, (x, y));
                }
            }
        }
        extremes.push(lo.1);
        extremes.push(hi.1);
    }
    let mut out: Vec<(f64, f64)> = Vec::with_capacity(ANCHORS);
    for (x, y) in extremes {
        let q = (x + 0.25 * (centre.0 - x), y + 0.25 * (centre.1 - y));
        // The nearest of its pixels to q.
        let mut best = (f64::INFINITY, (x, y));
        for &(row, x0, x1) in &own {
            let py = f64::from(row) + 0.5;
            let px = q.0.clamp(f64::from(x0) + 0.5, f64::from(x1) - 0.5);
            let d = (px - q.0).powi(2) + (py - q.1).powi(2);
            if d < best.0 {
                best = (d, (px, py));
            }
        }
        if !out.iter().any(|o| (o.0 - best.1.0).abs() < 0.5 && (o.1 - best.1.1).abs() < 0.5) {
            out.push(best.1);
        }
    }
    out
}

impl Geometry {
    /// Replaces each component's pixel-edge outline with the exact length of
    /// the slice contours it holds: pixel edges are right for outlines along
    /// the screen's axes and up to 41% long on diagonals. A contour belongs to
    /// the component lit nearest its first point; a component no contour
    /// reaches (lit by anti-aliasing alone) keeps its pixel estimate.
    fn contour_perimeters(
        &self,
        layer: &sc_sl1cer::contour::ContourLayer,
        spans: &Spans,
        labels: &[u32],
        components: &mut [Component],
    ) {
        let ring_length = |ring: &sc_sl1cer::contour::ClosedRing| {
            let v = ring.vertices();
            (0..v.len())
                .map(|i| {
                    let (a, b) = (v[i], v[(i + 1) % v.len()]);
                    ((b.x - a.x).powi(2) + (b.y - a.y).powi(2)).sqrt()
                })
                .sum::<f64>()
        };
        let mut exact = vec![0.0f64; components.len()];
        let mut found = vec![false; components.len()];
        for polygon in layer.polygons() {
            let Some(&first) = polygon.outer().vertices().first() else {
                continue;
            };
            let (px, py) = self.map.mm_to_pixel(first);
            let Some(c) = locate(spans, labels, px, py, 3) else {
                continue;
            };
            let length = ring_length(polygon.outer())
                + polygon.holes().iter().map(ring_length).sum::<f64>();
            exact[c as usize] += length;
            found[c as usize] = true;
        }
        for (c, component) in components.iter_mut().enumerate() {
            if found[c] {
                component.perimeter_mm = exact[c];
            }
        }
    }
}

/// Each span's component: spans joined as the island scan joins them
/// (8-connected, across the cure bleed), numbered in the order of their
/// first span, the same order as [`regions`]. Also the count.
fn partition(spans: &Spans, bleed: u32) -> (Vec<u32>, usize) {
    let empty = Spans {
        spans: Vec::new(),
        rows: Vec::new(),
    };
    let (mut parent, _, _) = label_spans(spans, &empty, 0, bleed, &[]);
    let mut ids = vec![u32::MAX; spans.spans.len()];
    let mut labels = vec![0u32; spans.spans.len()];
    let mut count = 0u32;
    for i in 0..spans.spans.len() {
        let root = find(&mut parent, i);
        if ids[root] == u32::MAX {
            ids[root] = count;
            count += 1;
        }
        labels[i] = ids[root];
    }
    (labels, count as usize)
}

/// The component whose pixel is nearest (`px`, `py`), within `reach` pixels.
fn locate(spans: &Spans, labels: &[u32], px: f64, py: f64, reach: u32) -> Option<u32> {
    let row0 = py.floor() as i64;
    let limit = (f64::from(reach) + 0.5).powi(2);
    let mut best: Option<(f64, u32)> = None;
    for row in row0 - i64::from(reach)..=row0 + i64::from(reach) {
        if row < 0 || row > i64::from(u32::MAX) {
            continue;
        }
        let (base, here) = spans.row_indexed(row as u32);
        let dy = row as f64 + 0.5 - py;
        // Spans are sorted along the row: only those near `px` matter.
        let start = here.partition_point(|&(_, _, x1)| f64::from(x1) < px - f64::from(reach) - 1.0);
        for (j, &(_, x0, x1)) in here.iter().enumerate().skip(start) {
            if f64::from(x0) > px + f64::from(reach) + 1.0 {
                break;
            }
            let x = px.clamp(f64::from(x0) + 0.5, f64::from(x1) - 0.5);
            let d = (x - px).powi(2) + dy * dy;
            if d <= limit && best.is_none_or(|(b, _)| d < b) {
                best = Some((d, labels[base + j]));
            }
        }
    }
    best.map(|(_, c)| c)
}

/// The pixel rectangle `[x0, y0, x1, y1)` around everything in `stack`, two
/// pixels wider each side, inside the screen.
fn frame_of(stack: &ContourStack, map: &PixelMap) -> [u32; 4] {
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    for layer in stack.layers() {
        for polygon in layer.polygons() {
            for p in polygon.outer().vertices() {
                let (x, y) = map.mm_to_pixel(*p);
                lo = [lo[0].min(x), lo[1].min(y)];
                hi = [hi[0].max(x), hi[1].max(y)];
            }
        }
    }
    let (w, h) = (map.width(), map.height());
    if !lo[0].is_finite() {
        return [0, 0, w, h];
    }
    let clamp = |v: f64, max: u32| v.clamp(0.0, f64::from(max)) as u32;
    [
        clamp(lo[0].floor() - 2.0, w),
        clamp(lo[1].floor() - 2.0, h),
        clamp(hi[0].ceil() + 2.0, w),
        clamp(hi[1].ceil() + 2.0, h),
    ]
}

/// Holes sealed off from the vat, layer by layer. The unlit pixels inside
/// the frame are joined into voids (4-connected, as the risk scan's cups);
/// a void is open where it reaches the frame's edge or, through the layer
/// below, an open void, and on the first layer (all of it lies on the
/// plate side). Whatever is still closed is sealed: as the layer peels,
/// the resin in it cannot flow back in. Only the layer below is kept.
struct VoidTracker {
    frame: [u32; 4],
    layer: usize,
    /// The layer below's unlit spans, with whether each is open.
    below: Vec<((u32, u32, u32), bool)>,
}

impl VoidTracker {
    fn new(frame: [u32; 4]) -> Self {
        Self {
            frame,
            layer: 0,
            below: Vec::new(),
        }
    }

    /// Adds the sealed area of `spans`' layer to the component beside each
    /// sealed hole (the one lit just left of it in its row).
    fn push(&mut self, spans: &Spans, labels: &[u32], components: &mut [Component], pixel_area: f64) {
        let [x0, y0, x1, y1] = self.frame;
        let mut empty: Vec<(u32, u32, u32)> = Vec::new();
        let mut left: Vec<Option<u32>> = Vec::new();
        for row in y0..y1 {
            let (base, here) = spans.row_indexed(row);
            let mut x = x0;
            let mut beside = None;
            for (j, &(_, a, b)) in here.iter().enumerate() {
                let (a, b) = (a.max(x0), b.min(x1));
                if a >= b {
                    continue;
                }
                if a > x {
                    empty.push((row, x, a));
                    left.push(beside);
                }
                x = x.max(b);
                beside = Some(labels[base + j]);
            }
            if x < x1 {
                empty.push((row, x, x1));
                left.push(beside);
            }
        }
        let mut parent: Vec<usize> = (0..empty.len()).collect();
        let mut open = vec![false; empty.len()];
        // Unlit spans in consecutive rows that overlap are one void.
        let mut row_start = 0;
        let mut previous: Option<(usize, usize)> = None;
        while row_start < empty.len() {
            let row = empty[row_start].0;
            let mut row_end = row_start + 1;
            while row_end < empty.len() && empty[row_end].0 == row {
                row_end += 1;
            }
            if let Some((p0, p1)) = previous.filter(|&(p0, _)| empty[p0].0 + 1 == row) {
                let (mut a, mut b) = (p0, row_start);
                while a < p1 && b < row_end {
                    let (s, t) = (empty[a], empty[b]);
                    if s.1 < t.2 && t.1 < s.2 {
                        let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
                        if ra != rb {
                            parent[ra.max(rb)] = ra.min(rb);
                        }
                    }
                    if s.2 < t.2 { a += 1 } else { b += 1 }
                }
            }
            previous = Some((row_start, row_end));
            row_start = row_end;
        }
        for (i, &(row, a, b)) in empty.iter().enumerate() {
            open[i] = self.layer == 0 || row == y0 || row + 1 == y1 || a == x0 || b == x1;
        }
        // Through the layer below: overlapping an open void opens this one.
        let (mut a, mut b) = (0, 0);
        while a < empty.len() && b < self.below.len() {
            let (s, (t, below_open)) = (empty[a], self.below[b]);
            if s.0 == t.0 && s.1 < t.2 && t.1 < s.2 && below_open {
                open[a] = true;
            }
            if (s.0, s.2) < (t.0, t.2) { a += 1 } else { b += 1 }
        }
        let mut root_open = vec![false; empty.len()];
        for i in 0..empty.len() {
            let root = find(&mut parent, i);
            root_open[root] |= open[i];
        }
        let mut next = Vec::with_capacity(empty.len());
        for (i, &span) in empty.iter().enumerate() {
            let is_open = root_open[find(&mut parent, i)];
            if !is_open && let Some(c) = left[i] {
                components[c as usize].sealed_mm2 += f64::from(span.2 - span.1) * pixel_area;
            }
            next.push((span, is_open));
        }
        self.below = next;
        self.layer += 1;
    }
}

#[cfg(test)]
#[path = "tests_layer_model.rs"]
mod tests;
