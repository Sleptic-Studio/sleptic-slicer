// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! The 2D layer view's picture of one layer, made off the window thread.
//!
//! Scrolling a 306-part stack in 2D took ~0.4 s a layer: on the window
//! thread every step drew the layer's island overlay (two layers rasterized
//! at the printer's resolution) and built a path of every contour vertex,
//! which Slint then filled and stroked four times (three glow halos). Now a
//! worker makes the path and overlay for the newest layer asked for (a
//! request waiting behind it is replaced, never queued), and the path keeps
//! only the vertices that move its outline by a quarter of a screen pixel or
//! more at the zoom shown.

use std::sync::{Arc, Condvar, Mutex};

use sc_sl1cer::contour::{ContourLayer, ContourStack};
use sc_sl1cer::geom2d::Point2D;
use sc_sl1cer::profile::SliceProfile;
use slint::{Rgba8Pixel, SharedPixelBuffer};

/// The zoom a path is simplified for: the shown zoom rounded up to a power
/// of two (1 at or below 1, at most 16), so zooming rebuilds it only when a
/// step crosses one.
pub(crate) fn zoom_bucket(zoom: f32) -> u32 {
    if !(zoom > 1.0) {
        return 1;
    }
    (zoom.ceil() as u32).next_power_of_two().min(16)
}

/// The largest outline error in millimetres that stays under a quarter of a
/// pixel: the plate drawn `window_px` pixels across its longer side (the
/// window's width bounds it from above, so the error only gets smaller) at
/// `bucket` times the fitted zoom.
pub(crate) fn display_tolerance_mm(plate_long_mm: f64, window_px: u32, bucket: u32) -> f64 {
    if window_px == 0 || !(plate_long_mm > 0.0) {
        return 0.0;
    }
    0.25 * plate_long_mm / (f64::from(window_px) * f64::from(bucket.max(1)))
}

/// The ring's vertices to keep (indices, in order) so that every dropped
/// vertex lies within `tolerance` of the kept outline (Douglas-Peucker on the
/// closed ring, split at vertex 0 and the vertex farthest from it). A ring
/// that would keep fewer than three vertices is kept whole.
fn kept_vertices(ring: &[Point2D], tolerance: f64, keep: &mut Vec<bool>, out: &mut Vec<usize>) {
    out.clear();
    let n = ring.len();
    if n < 4 || !(tolerance > 0.0) {
        out.extend(0..n);
        return;
    }
    let square = |a: Point2D, b: Point2D| (a.x - b.x).powi(2) + (a.y - b.y).powi(2);
    let far = (1..n)
        .max_by(|&i, &j| square(ring[0], ring[i]).total_cmp(&square(ring[0], ring[j])))
        .unwrap_or(n / 2);
    keep.clear();
    keep.resize(n, false);
    keep[0] = true;
    keep[far] = true;
    let limit = tolerance * tolerance;
    // Each half of the ring, vertex 0 counted again as n at its end.
    let mut stack = vec![(0usize, far), (far, n)];
    while let Some((a, b)) = stack.pop() {
        if b <= a + 1 {
            continue;
        }
        let (p, q) = (ring[a], ring[b % n]);
        let (dx, dy) = (q.x - p.x, q.y - p.y);
        let length = dx * dx + dy * dy;
        let mut worst = (0.0, a);
        for (k, &v) in ring.iter().enumerate().take(b).skip(a + 1) {
            // Distance to the segment (to its nearer end beyond it).
            let t = if length > 0.0 { (((v.x - p.x) * dx + (v.y - p.y) * dy) / length).clamp(0.0, 1.0) } else { 0.0 };
            let d = (v.x - p.x - t * dx).powi(2) + (v.y - p.y - t * dy).powi(2);
            if d > worst.0 {
                worst = (d, k);
            }
        }
        if worst.0 > limit {
            keep[worst.1] = true;
            stack.push((a, worst.1));
            stack.push((worst.1, b));
        }
    }
    out.extend((0..n).filter(|&i| keep[i]));
    if out.len() < 3 {
        out.clear();
        out.extend(0..n);
    }
}

/// [`crate::slice_cap::layer_path_commands`] keeping only the vertices that
/// move each ring's outline by `tolerance` mm or more; a `tolerance` of 0
/// gives exactly its text.
pub(crate) fn simplified_path_commands(layer: &ContourLayer, plate_w: f64, plate_h: f64, tolerance: f64) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let (mut keep, mut kept) = (Vec::new(), Vec::new());
    for polygon in layer.polygons() {
        for ring in std::iter::once(polygon.outer()).chain(polygon.holes()) {
            let vertices = ring.vertices();
            kept_vertices(vertices, tolerance, &mut keep, &mut kept);
            for (i, &k) in kept.iter().enumerate() {
                let p = vertices[k];
                let x = p.x + plate_w / 2.0;
                let y = plate_h / 2.0 - p.y;
                let _ = write!(out, "{}{x:.3} {y:.3} ", if i == 0 { "M" } else { "L" });
            }
            out.push_str("Z ");
        }
    }
    out
}

/// One layer to picture: the held slice's contours (shared, not copied),
/// the profile it was made with, the plate in millimetres, the outline
/// tolerance and the display cap's size (`None` for a plate without area).
pub(crate) struct LayerViewJob {
    pub(crate) stack: Arc<ContourStack>,
    pub(crate) profile: SliceProfile,
    pub(crate) layer: u32,
    pub(crate) plate_w: f64,
    pub(crate) plate_h: f64,
    pub(crate) tolerance: f64,
    pub(crate) cap: Option<(u32, u32)>,
}

/// The layer's path and its island overlay (`None` when no island shows:
/// the overlay would be all transparent).
pub(crate) struct LayerView {
    pub(crate) path: String,
    pub(crate) overlay: Option<SharedPixelBuffer<Rgba8Pixel>>,
}

/// The picture of `job`'s layer: what the window thread drew before, the
/// path simplified to `job.tolerance`.
pub(crate) fn layer_view(job: &LayerViewJob) -> LayerView {
    let Some(layer) = job.stack.layers().get(job.layer as usize) else {
        return LayerView { path: String::new(), overlay: None };
    };
    let path = simplified_path_commands(layer, job.plate_w, job.plate_h, job.tolerance);
    let overlay = job.cap.and_then(|cap| {
        let (spans, w, h) = crate::scene_document::island_spans_of(&job.stack, &job.profile, job.layer)?;
        let islands = crate::slice_cap::scale_spans(&spans, (w, h), cap);
        (!islands.is_empty()).then(|| crate::slice_cap::island_overlay_sized(cap, &islands))
    });
    LayerView { path, overlay }
}

/// A thread that works on the newest job it is given: a job submitted while
/// another waits replaces it (scrolling asks for many layers; only the last
/// one is worth making). Dropping the worker stops the thread after the job
/// in hand.
pub(crate) struct LatestWorker<J: Send + 'static> {
    shared: Arc<(Mutex<(Option<J>, bool)>, Condvar)>,
}

impl<J: Send + 'static> LatestWorker<J> {
    pub(crate) fn new(name: &str, work: impl Fn(J) + Send + 'static) -> Self {
        let shared: Arc<(Mutex<(Option<J>, bool)>, Condvar)> = Arc::new((Mutex::new((None, false)), Condvar::new()));
        let theirs = shared.clone();
        let spawned = std::thread::Builder::new().name(name.to_owned()).spawn(move || {
            let (lock, ready) = &*theirs;
            loop {
                let job = {
                    let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        if state.1 {
                            return;
                        }
                        if let Some(job) = state.0.take() {
                            break job;
                        }
                        state = ready.wait(state).unwrap_or_else(|e| e.into_inner());
                    }
                };
                work(job);
            }
        });
        if let Err(error) = spawned {
            eprintln!("warning: the {name} thread could not start: {error}");
        }
        LatestWorker { shared }
    }

    /// Hands `job` over, replacing a job not yet started.
    pub(crate) fn submit(&self, job: J) {
        let (lock, ready) = &*self.shared;
        lock.lock().unwrap_or_else(|e| e.into_inner()).0 = Some(job);
        ready.notify_one();
    }
}

impl<J: Send + 'static> Drop for LatestWorker<J> {
    fn drop(&mut self) {
        let (lock, ready) = &*self.shared;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        state.0 = None;
        state.1 = true;
        ready.notify_one();
    }
}

#[cfg(test)]
#[path = "tests_layer_view.rs"]
mod tests;
