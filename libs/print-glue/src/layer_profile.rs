// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! A model's own layer heights (R355), as Orca's variable layer height
//! tool keeps them: a curve of layer height over the model's height that
//! Adaptive fills from its faces, Smooth blurs, and the user paints thicker
//! or thinner on the tool's graph. It is saved in the model's node comment
//! (one line, [`PROFILE_TAG`]), so it travels with the project and every
//! change is one undoable edit.
//!
//! The curve runs from the model's bottom, wherever the model is lifted
//! to, so supports and a new lift keep it. It only holds while the model
//! is as tall as it was drawn for ([`LayerProfile::fits`]): a model turned
//! or scaled since then falls back to its faces, as Orca drops a profile
//! the object no longer matches.
use sc_mesh_core::IndexedMesh;

use crate::adaptive_layers::{AdaptiveLayers, VARIABLE_LAYERS_TAG, face_allowed};

/// The comment line holding a model's curve.
pub const PROFILE_TAG: &str = "sleptic:layer-profile";
/// The curve's spacing over the model's height, mm.
pub const SAMPLE_MM: f64 = 0.05;
/// The most samples a curve keeps (a 400 mm tall model).
const MAX_SAMPLES: usize = 8_000;
/// How far the model's height may drift from the curve's before the curve
/// no longer fits, mm (rounding of a moved model is far smaller).
const FIT_SLACK_MM: f64 = 0.01;

/// One model's layer heights, bottom up.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerProfile {
    /// The model's height the curve was drawn for, mm.
    pub extent_mm: f64,
    /// Layer height wanted at each sample, mm; sample `i` covers
    /// `[i, i + 1) * SAMPLE_MM` above the model's bottom.
    pub heights_mm: Vec<f64>,
}

/// How a stroke on the graph changes the curve.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paint {
    /// Toward the print's own layer height (Orca: left mouse).
    Thicker,
    /// Toward the thinnest layer (Orca: right mouse).
    Thinner,
    /// Evens the curve out under the brush (Orca: Shift + left).
    Smooth,
    /// Back to the print's own height under the brush (Shift + right).
    Reset,
}

/// Share of the height range one stroke event moves the brush's middle.
const PAINT_STEP: f64 = 0.12;

impl LayerProfile {
    /// The print's own height `height_mm` all the way up a model
    /// `extent_mm` tall: what the tool shows before anything is drawn.
    pub fn flat(extent_mm: f64, height_mm: f64) -> LayerProfile {
        let count = ((extent_mm / SAMPLE_MM).ceil() as usize).clamp(1, MAX_SAMPLES);
        LayerProfile { extent_mm, heights_mm: vec![height_mm; count] }
    }

    /// The height wanted at `z` mm above the model's bottom.
    pub fn height_at(&self, z: f64) -> f64 {
        let i = ((z / self.sample_mm()).floor().max(0.0) as usize).min(self.heights_mm.len() - 1);
        self.heights_mm[i]
    }

    /// The spacing of this curve's samples (a model over 400 mm tall has
    /// them further apart).
    pub fn sample_mm(&self) -> f64 {
        (self.extent_mm / self.heights_mm.len() as f64).max(SAMPLE_MM)
    }

    /// Whether the curve still belongs to a model `extent_mm` tall.
    pub fn fits(&self, extent_mm: f64) -> bool {
        (self.extent_mm - extent_mm).abs() <= FIT_SLACK_MM
    }

    /// Paints at `z` mm above the bottom with a brush `radius_mm` either
    /// side (a cosine falloff, full strength in the middle), keeping every
    /// sample within `[min_mm, height_mm]`.
    pub fn paint(&mut self, z: f64, radius_mm: f64, how: Paint, min_mm: f64, height_mm: f64) {
        let step = self.sample_mm();
        let radius = radius_mm.max(step);
        let range = (height_mm - min_mm).max(0.0);
        let near: Vec<(usize, f64)> = (0..self.heights_mm.len())
            .filter_map(|i| {
                let d = ((i as f64 + 0.5) * step - z).abs();
                (d < radius).then(|| (i, 0.5 * (1.0 + (std::f64::consts::PI * d / radius).cos())))
            })
            .collect();
        let mean = if near.is_empty() {
            0.0
        } else {
            let total: f64 = near.iter().map(|&(_, w)| w).sum();
            near.iter().map(|&(i, w)| w * self.heights_mm[i]).sum::<f64>() / total
        };
        for (i, w) in near {
            let h = &mut self.heights_mm[i];
            *h = match how {
                Paint::Thicker => *h + w * PAINT_STEP * range,
                Paint::Thinner => *h - w * PAINT_STEP * range,
                Paint::Smooth => *h + w * 0.5 * (mean - *h),
                Paint::Reset => *h + w * (height_mm - *h),
            }
            .clamp(min_mm, height_mm);
        }
    }

    /// Blurs the curve over `radius_layers` layers of `height_mm` either
    /// side (Orca's Smooth); with `keep_min` no sample gets thicker.
    pub fn smoothed(&self, radius_layers: u32, keep_min: bool, min_mm: f64, height_mm: f64) -> LayerProfile {
        let step = self.sample_mm();
        let reach = (f64::from(radius_layers) * height_mm / step).max(1.0);
        let sigma = reach / 2.0;
        let span = reach.ceil() as isize;
        let n = self.heights_mm.len() as isize;
        let heights_mm = (0..n)
            .map(|i| {
                let (mut sum, mut total) = (0.0, 0.0);
                for k in -span..=span {
                    let j = i + k;
                    if (0..n).contains(&j) {
                        let w = (-(k as f64 * k as f64) / (2.0 * sigma * sigma)).exp();
                        sum += w * self.heights_mm[j as usize];
                        total += w;
                    }
                }
                let v = sum / total;
                let v = if keep_min { v.min(self.heights_mm[i as usize]) } else { v };
                v.clamp(min_mm, height_mm)
            })
            .collect();
        LayerProfile { extent_mm: self.extent_mm, heights_mm }
    }

    /// The comment line: `PROFILE_TAG`, the height in microns, then each
    /// sample in microns, runs of one value as `value*count`.
    pub fn to_line(&self) -> String {
        let mut out = format!("{PROFILE_TAG} {}", (self.extent_mm * 1000.0).round() as i64);
        let microns: Vec<i64> = self.heights_mm.iter().map(|h| (h * 1000.0).round() as i64).collect();
        let mut i = 0;
        while i < microns.len() {
            let run = microns[i..].iter().take_while(|&&m| m == microns[i]).count();
            out.push(' ');
            out.push_str(&microns[i].to_string());
            if run > 1 {
                out.push('*');
                out.push_str(&run.to_string());
            }
            i += run;
        }
        out
    }

    /// Reads [`LayerProfile::to_line`]'s line; `None` for anything else.
    pub fn from_line(line: &str) -> Option<LayerProfile> {
        let mut words = line.strip_prefix(PROFILE_TAG)?.split_whitespace();
        let extent_mm = words.next()?.parse::<i64>().ok().filter(|&e| e > 0)? as f64 / 1000.0;
        let mut heights_mm = Vec::new();
        for word in words {
            let (value, run) = match word.split_once('*') {
                Some((v, r)) => (v, r.parse::<usize>().ok()?),
                None => (word, 1),
            };
            let microns = value.parse::<i64>().ok().filter(|&m| m > 0)?;
            if heights_mm.len() + run > MAX_SAMPLES {
                return None;
            }
            heights_mm.extend(std::iter::repeat_n(microns as f64 / 1000.0, run));
        }
        (!heights_mm.is_empty()).then_some(LayerProfile { extent_mm, heights_mm })
    }
}

/// The curve Adaptive gives a model: at each sample the tallest layer its
/// faces there allow (see `adaptive_layers`). `triangles` are the model's
/// world triangles, standing from `bottom` to `top` mm.
pub fn adaptive(triangles: &[[sc_mesh_core::Vertex; 3]], bottom: f64, top: f64, s: &AdaptiveLayers) -> LayerProfile {
    let extent = (top - bottom).max(SAMPLE_MM);
    let mut profile = LayerProfile::flat(extent, s.height_mm);
    let bin = crate::adaptive_layers::BIN_MM;
    let bins = ((top.max(0.0) / bin).ceil() as usize).saturating_add(1);
    if bins > 5_000_000 {
        return profile;
    }
    let allowed = face_allowed(triangles, bins, s);
    let step = profile.sample_mm();
    for (i, h) in profile.heights_mm.iter_mut().enumerate() {
        let lo = (((bottom + i as f64 * step).max(0.0) / bin).floor() as usize).min(bins - 1);
        let hi = (((bottom + (i + 1) as f64 * step).max(0.0) / bin).ceil() as usize).min(bins - 1);
        let least = allowed[lo..=hi].iter().copied().fold(f64::INFINITY, f64::min);
        *h = least.clamp(s.min_height_mm, s.height_mm);
    }
    profile
}

/// The lowest and highest world height of a baked mesh.
pub fn z_extent(mesh: &IndexedMesh) -> (f64, f64) {
    mesh.vertices.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
        let z = f64::from(v[2]);
        (lo.min(z), hi.max(z))
    })
}

/// The curve saved on `id`, if any.
pub fn profile_of(scene: &sc_scene::Scene, id: sc_scene::NodeId) -> Option<LayerProfile> {
    scene
        .node(id)?
        .meta
        .as_ref()?
        .comment
        .as_deref()?
        .lines()
        .find_map(|l| LayerProfile::from_line(l.trim()))
}

/// `meta` with its curve set (which also turns the tool on for the model)
/// or, for `None`, with the curve and the tool's line both taken out; the
/// rest of the comment is kept.
pub fn with_profile(meta: Option<&sc_scene::SceneMetadata>, profile: Option<&LayerProfile>) -> Option<sc_scene::SceneMetadata> {
    let mut meta = meta.cloned().unwrap_or_default();
    let line = profile.map(LayerProfile::to_line);
    let mut lines: Vec<&str> = meta
        .comment
        .as_deref()
        .unwrap_or("")
        .lines()
        .filter(|l| l.trim() != VARIABLE_LAYERS_TAG && !l.starts_with(PROFILE_TAG))
        .collect();
    if let Some(line) = &line {
        lines.push(VARIABLE_LAYERS_TAG);
        lines.push(line);
    }
    meta.comment = (!lines.is_empty()).then(|| lines.join("\n"));
    (meta != sc_scene::SceneMetadata::default()).then_some(meta)
}

#[cfg(test)]
#[path = "tests_layer_profile.rs"]
mod tests;
