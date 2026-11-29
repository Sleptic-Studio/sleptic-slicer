// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! Row buckets and constant-coverage intervals avoid full-frame pixel storage.
use super::{
    pixel_map::PixelMap,
    rle::{LayerRaster, RleRunAccumulator},
};
use crate::{contour::ContourLayer, geom2d::Point2D, profile::AaLevel};
#[cfg(test)]
thread_local! {
    /// Rasterizing storage made on this thread.
    pub(crate) static SCRATCH_MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static EDGE_ROW_SAMPLES:std::cell::Cell<usize>=const{std::cell::Cell::new(0)};
    pub(crate) static COVERAGE_SPAN_SAMPLES:std::cell::Cell<usize>=const{std::cell::Cell::new(0)};
}
#[derive(Clone)]
struct Edge {
    a: Point2D,
    b: Point2D,
    rows: std::ops::Range<usize>,
}
#[derive(Clone, Copy)]
struct Span {
    a: f64,
    b: f64,
}
/// A thread's rasterizing storage, kept from one layer to the next: each
/// layer took several fresh megabytes (edges, row index) from the heap and
/// gave them back, and threads queued on the heap for them (a 306-part
/// stack's analysis left most cores idle).
#[derive(Default)]
struct Scratch {
    edges: Vec<Edge>,
    offsets: Vec<usize>,
    starts: Vec<isize>,
    cursors: Vec<usize>,
    indices: Vec<u32>,
    pixels: Vec<Point2D>,
    crossings: Vec<(f64, i32, u32)>,
    spans: Vec<Span>,
    boundaries: Vec<usize>,
    marks: Vec<u64>,
}
thread_local! {
    static SCRATCH: std::cell::Cell<Option<Box<Scratch>>> = const { std::cell::Cell::new(None) };
    /// A finished raster's runs handed back ([`recycle`]), for this thread's
    /// next raster to write into.
    static SPARE_RUNS: std::cell::Cell<Vec<super::rle::RleRun>> = const { std::cell::Cell::new(Vec::new()) };
}
/// Hands a raster the caller is done with back to this thread's
/// rasterizing, its runs' storage reused by the next layer (a 306-part
/// stack's analysis grew every layer's runs afresh, threads queueing on the
/// heap for them).
pub fn recycle(raster: LayerRaster) {
    let runs = raster.into_runs();
    SPARE_RUNS.with(|s| s.set(runs));
}
pub fn rasterize_layer(
    layer: &ContourLayer,
    map: &PixelMap,
    aa: AaLevel,
    min_alpha: f32,
) -> LayerRaster {
    let mut scratch = SCRATCH.with(|s| s.take()).unwrap_or_else(|| {
        #[cfg(test)]
        SCRATCH_MADE.with(|n| n.set(n.get() + 1));
        Box::default()
    });
    let raster = rasterize_with(layer, map, aa, min_alpha, &mut scratch);
    SCRATCH.with(|s| s.set(Some(scratch)));
    raster
}
fn rasterize_with(
    layer: &ContourLayer,
    map: &PixelMap,
    aa: AaLevel,
    min_alpha: f32,
    scratch: &mut Scratch,
) -> LayerRaster {
    let Scratch { edges, offsets, starts, cursors: row_cursors, indices, pixels, crossings, spans, boundaries, marks } = scratch;
    let w = map.width() as usize;
    let h = map.height() as usize;
    let n = match aa {
        AaLevel::Off => 1,
        AaLevel::X2 => 2,
        AaLevel::X4 => 4,
        AaLevel::X8 => 8,
    };
    edges.clear();
    offsets.clear();
    offsets.resize(h + 1, 0);
    starts.clear();
    starts.resize(h + 2, 0);
    // Each ring's points in pixels, each converted once (an edge's end is
    // the next one's start: each was converted twice).
    for p in layer.polygons() {
        for r in std::iter::once(p.outer()).chain(p.holes()) {
            pixels.clear();
            pixels.extend(r.vertices().iter().map(|&v| {
                let (x, y) = map.mm_to_pixel(v);
                Point2D::new(x, y)
            }));
            for (&a, &b) in pixels.iter().zip(pixels.iter().cycle().skip(1)) {
                if a.y == b.y {
                    continue;
                }
                let lo = a.y.min(b.y).floor().max(0.).min(h as f64) as usize;
                let hi = a.y.max(b.y).ceil().max(0.).min(h as f64) as usize;
                edges.push(Edge { a, b, rows: lo..hi });
                // Counted as a difference (+1 where its rows begin, -1 past
                // their end), summed below into each row's count.
                if lo < hi {
                    starts[lo + 1] += 1;
                    starts[hi + 1] -= 1;
                }
            }
        }
    }
    let mut running = 0isize;
    for row in 1..offsets.len() {
        running += starts[row];
        offsets[row] = running as usize;
    }
    // A contiguous row index avoids thousands of tiny allocations per layer.
    // Filling in edge order also preserves the stable crossing order at ties.
    for row in 1..offsets.len() {
        offsets[row] += offsets[row - 1];
    }
    row_cursors.clear();
    row_cursors.extend_from_slice(&offsets[..h]);
    indices.clear();
    indices.resize(offsets[h], 0);
    for (index, edge) in edges.iter().enumerate() {
        for cursor in &mut row_cursors[edge.rows.clone()] {
            indices[*cursor] = index as u32;
            *cursor += 1;
        }
    }
    let mut out = RleRunAccumulator::reusing(SPARE_RUNS.with(|s| s.take()));
    let threshold = (min_alpha as f64 * 255. / 100.).round().clamp(0., 256.) as u16;
    let mut empty = 0u64;
    for row in 0..h {
        let ids = &indices[offsets[row]..offsets[row + 1]];
        if ids.is_empty() {
            empty += w as u64;
            continue;
        }
        black(&mut out, &mut empty);
        spans.clear();
        boundaries.clear();
        boundaries.extend([0, w]);
        let mut cursors = [0usize; 8];
        let mut ends = [0usize; 8];
        for k in 0..n {
            cursors[k] = spans.len();
            let y = row as f64 + (k as f64 + 0.5) / n as f64;
            crossings.clear();
            let mut unordered = false;
            for &i in ids {
                #[cfg(test)]
                EDGE_ROW_SAMPLES.with(|c| c.set(c.get() + 1));
                let e = &edges[i as usize];
                if (e.a.y > y) != (e.b.y > y) {
                    let x = (e.b.x - e.a.x) * (y - e.a.y) / (e.b.y - e.a.y) + e.a.x;
                    unordered |= x.is_nan();
                    crossings.push((x, if e.b.y > e.a.y { 1 } else { -1 }, crossings.len() as u32))
                }
            }
            sort_crossings(crossings, unordered);
            let mut winding = 0;
            let mut start = 0.;
            for &(x, d, _) in crossings.iter() {
                let before = winding;
                winding += d;
                if before == 0 && winding != 0 {
                    start = x
                } else if before != 0 && winding == 0 {
                    let a = start.max(0.).min(w as f64);
                    let b = x.max(0.).min(w as f64);
                    if !a.is_finite() || !b.is_finite() || b <= a {
                        continue;
                    }
                    if aa == AaLevel::Off {
                        let l = (a - 0.5).ceil().max(0.) as usize;
                        let r = (b - 0.5).ceil().max(0.).min(w as f64) as usize;
                        if l < r {
                            spans.push(Span {
                                a: l as f64,
                                b: r as f64,
                            });
                            boundaries.extend([l, r]);
                        }
                    } else {
                        spans.push(Span { a, b });
                        let l = a.floor() as usize;
                        let r = b.floor() as usize;
                        boundaries.extend([l, (l + 1).min(w), r, (r + 1).min(w)]);
                    }
                }
            }
            ends[k] = spans.len();
        }
        order_columns(boundaries, marks, w);
        // Without AA a row's spans are whole pixels, in order and apart: one
        // pointer walks them along the boundaries (each boundary looked
        // through every span of the row).
        let sorted = aa == AaLevel::Off && spans.windows(2).all(|p| p[0].b <= p[1].a);
        let mut next_span = 0;
        for pair in boundaries.windows(2) {
            let x = pair[0];
            let coverage = if aa == AaLevel::Off {
                let inside = if sorted {
                    while next_span < spans.len() && spans[next_span].b <= x as f64 {
                        next_span += 1;
                    }
                    next_span < spans.len() && spans[next_span].a <= x as f64
                } else {
                    spans.iter().any(|s| s.a <= x as f64 && (x as f64) < s.b)
                };
                if inside {
                    1.
                } else {
                    0.
                }
            } else {
                let mut sum = 0.;
                if spans.len() <= 16 {
                    // A short flat sum costs less than setting up a sweep for
                    // ordinary single-shell contours.
                    for s in spans.iter() {
                        #[cfg(test)]
                        COVERAGE_SPAN_SAMPLES.with(|c| c.set(c.get() + 1));
                        sum += (s.b.min(x as f64 + 1.) - s.a.max(x as f64)).max(0.);
                    }
                } else {
                    // Spans are ordered and disjoint within each supersample.
                    // Advance only past zero contributions, keeping the original
                    // summation order (and therefore exact grayscale rounding).
                    for k in 0..n {
                        while cursors[k] < ends[k] && spans[cursors[k]].b <= x as f64 {
                            cursors[k] += 1;
                        }
                        for s in &spans[cursors[k]..ends[k]] {
                            if s.a >= x as f64 + 1. {
                                break;
                            }
                            #[cfg(test)]
                            COVERAGE_SPAN_SAMPLES.with(|c| c.set(c.get() + 1));
                            sum += (s.b.min(x as f64 + 1.) - s.a.max(x as f64)).max(0.);
                        }
                    }
                }
                sum / n as f64
            };
            let mut v = (coverage * 255.).round().clamp(0., 255.) as u8;
            if aa != AaLevel::Off && v > 0 && (v as u16) < threshold {
                v = 0
            }
            out.push(v, (pair[1] - x) as u32);
        }
    }
    black(&mut out, &mut empty);
    LayerRaster::new(layer.z_mm(), w as u32, h as u32, out.into_runs())
}
/// `boundaries` (columns, each 0 to `w`) put in order without repeats, as
/// sorting and deduplicating them would: each set as a bit, then read back.
/// A row at 8x anti-aliasing has four per span per supersample (~500 on a
/// stacked plate, ~100 different), and sorting them was the largest part of
/// rasterizing. `marks` is left all clear for the next row.
fn order_columns(boundaries: &mut Vec<usize>, marks: &mut Vec<u64>, w: usize) {
    let words = w / 64 + 1;
    if marks.len() < words {
        marks.resize(words, 0);
    }
    let (mut lo, mut hi) = (usize::MAX, 0);
    for &column in boundaries.iter() {
        let k = column >> 6;
        marks[k] |= 1 << (column & 63);
        lo = lo.min(k);
        hi = hi.max(k);
    }
    boundaries.clear();
    if lo > hi {
        return;
    }
    for (k, mark) in marks.iter_mut().enumerate().take(hi + 1).skip(lo) {
        let mut word = std::mem::take(mark);
        while word != 0 {
            boundaries.push(k * 64 + word.trailing_zeros() as usize);
            word &= word - 1;
        }
    }
}
/// Crossings in x order, ties in the order they were found: what a stable
/// sort gives, without one. The stable sort took scratch storage from the
/// heap for every row and supersample with more than a handful of
/// crossings (127 million sorts for a 306-part stack at 8x anti-aliasing,
/// the threads queueing on the heap). The finding order breaks ties, so the
/// order is total and an unstable sort gives exactly the stable one. A NaN
/// (never seen: edges are skipped when flat) keeps the stable sort, whose
/// treatment of it is what the rasters were made with.
fn sort_crossings(crossings: &mut [(f64, i32, u32)], unordered: bool) {
    if unordered {
        crossings.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    } else {
        // `<` and `>`, not `total_cmp`: -0 and 0 tie, as they did.
        crossings.sort_unstable_by(|a, b| {
            if a.0 < b.0 {
                std::cmp::Ordering::Less
            } else if a.0 > b.0 {
                std::cmp::Ordering::Greater
            } else {
                a.2.cmp(&b.2)
            }
        });
    }
}
fn black(out: &mut RleRunAccumulator, count: &mut u64) {
    while *count > 0 {
        let n = (*count).min(u32::MAX as u64) as u32;
        out.push(0, n);
        *count -= n as u64
    }
}

#[cfg(test)]
mod ordering_tests {
    use super::{order_columns, sort_crossings};

    /// A small deterministic generator (xorshift).
    fn numbers(mut seed: u64) -> impl FnMut() -> u64 {
        move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        }
    }

    #[test]
    fn columns_set_as_bits_come_back_sorted_without_repeats() {
        let mut next = numbers(7);
        let mut marks = Vec::new();
        for case in 0..400 {
            let w = 1 + (next() % 6000) as usize;
            let count = (next() % 700) as usize;
            // Clustered values, like the boundaries of 8 supersamples.
            let mut columns: Vec<usize> = (0..count).map(|_| (next() % (w as u64 + 1)) as usize).collect();
            columns.extend([0, w]);
            for i in 0..columns.len() / 2 {
                let c = columns[i];
                columns.push((c + 1).min(w));
            }
            let mut expected = columns.clone();
            expected.sort_unstable();
            expected.dedup();
            order_columns(&mut columns, &mut marks, w);
            assert_eq!(columns, expected, "case {case}");
            assert!(marks.iter().all(|&m| m == 0), "the marks are left clear");
        }
    }

    #[test]
    fn crossings_sorted_without_storage_are_the_stable_sort() {
        let mut next = numbers(11);
        for case in 0..400 {
            let count = (next() % 300) as usize;
            let mut crossings: Vec<(f64, i32, u32)> = (0..count)
                .map(|i| {
                    // Many ties, and both zeros (which compare equal).
                    let x = match next() % 5 {
                        0 => 0.0,
                        1 => -0.0,
                        _ => (next() % 40) as f64 * 0.5,
                    };
                    (x, if next() % 2 == 0 { 1 } else { -1 }, i as u32)
                })
                .collect();
            let mut expected = crossings.clone();
            expected.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            sort_crossings(&mut crossings, false);
            let bits = |v: &[(f64, i32, u32)]| v.iter().map(|c| (c.0.to_bits(), c.1, c.2)).collect::<Vec<_>>();
            assert_eq!(bits(&crossings), bits(&expected), "case {case}");
        }
    }
}
