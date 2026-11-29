// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! Variable layer height (R282): thin layers where a surface is nearly flat
//! (the top and bottom of a sphere, where steps show most), the print's own
//! layer height where walls are steep, so fine detail costs time only where
//! it shows.
//!
//! A layer of height `h` on a surface whose normal makes `|nz|` with the
//! vertical shows a surface error of about `h * (SURFACE_CONST + |nz| / 2)`
//! (PrusaSlicer's and Orca's empirical measure, R354). Each layer takes the
//! most height that keeps every face it crosses within the `step` allowed.
//! Exactly flat faces leave no step and are skipped.
//!
//! R354: the measure before was the bare cusp `h * |nz|` with a 0.01 mm
//! step, so any face more than 12 degrees off vertical thinned its layer.
//! An organic model has such a face at nearly every height, and printed
//! almost all at the thinnest layer (a Benchy: 960 layers to 3,763, its
//! print time nearly four times). Measured on the same models, this
//! measure at the new default thins only the near-flat bands.
//! Layers are never thicker than the print's own height, so the resin's
//! exposure, set for that height, stays safe on every layer.
use sc_mesh_core::Vertex;

/// What variable layers may do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AdaptiveLayers {
    /// The print's own layer height: the thickest a layer gets, mm.
    pub height_mm: f64,
    /// The thinnest a layer gets, mm.
    pub min_height_mm: f64,
    /// The first layer's height, mm.
    pub first_height_mm: f64,
    /// Bottom layers after the first keep `height_mm` (they hold the part
    /// to the plate; their long exposure is set for that height).
    pub bottom_layers: u32,
    /// The tallest step a sloped surface may show, mm.
    pub step_mm: f64,
    /// Smoothing (R291, as Orca's Smooth): the blur radius over the layer
    /// heights, in layers of `height_mm`; 0 is none.
    pub smooth_radius: u32,
    /// Smoothing never makes a layer thicker than the adaptive pass did
    /// (Orca's "Keep min"), so fine detail is never lost to the blur.
    pub keep_min: bool,
}

/// How much thicker one layer may be than the one below: heights change
/// gradually, as thinning comes back out of a detailed band.
const MAX_GROWTH: f64 = 1.3;
/// Height bins for the face limits, mm.
pub(crate) const BIN_MM: f64 = 0.002;
/// Faces flatter than this leave no step (a true flat top or floor).
const FLAT: f64 = 0.9999;
/// Faces steeper than this (within 6 degrees of vertical) never thin a
/// layer: their steps reach a tenth of the layer height sideways, far under
/// a pixel. (The measure's constant term would otherwise thin even walls
/// at the finest detail.)
const STEEP: f64 = 0.1;
/// The surface error a vertical wall still shows per mm of layer height
/// (PrusaSlicer's `SURFACE_CONST`); the slope adds half its `|nz|`.
pub const SURFACE_CONST: f64 = 0.18403;

/// The tallest layer a face whose normal has `nz` vertically allows for a
/// surface error of `step_mm`.
pub fn layer_limit(step_mm: f64, nz: f64) -> f64 {
    step_mm / (SURFACE_CONST + 0.5 * nz.abs())
}

/// The layers' tops (whole nanometres, rising) covering `top_mm` for the
/// model's world triangles. `None` for settings that make no sense.
pub fn layer_tops(triangles: &[[Vertex; 3]], top_mm: f64, s: &AdaptiveLayers) -> Option<Vec<i64>> {
    plate_layer_tops(triangles, &[], top_mm, s)
}

/// The height bins covering `top_mm`, or `None` for settings that make no
/// sense.
fn bin_count(top_mm: f64, s: &AdaptiveLayers) -> Option<usize> {
    let valid = |v: f64| v.is_finite() && v > 0.0;
    if !(valid(s.height_mm) && valid(s.min_height_mm) && valid(s.first_height_mm) && valid(s.step_mm))
        || s.min_height_mm > s.height_mm
        || !top_mm.is_finite()
    {
        return None;
    }
    let bins = ((top_mm.max(0.0) / BIN_MM).ceil() as usize).saturating_add(1);
    (bins <= 5_000_000).then_some(bins)
}

/// The layers' tops for a plate: `triangles` of the models the tool shapes
/// by their faces (Adaptive at the print's step), and `profiles`, each a
/// model's own drawn layer heights (R355, Orca's edited profile) with the
/// world height its bottom stands at. At every height the thinnest any of
/// them asks for wins: the plate prints on one set of layers.
pub fn plate_layer_tops(
    triangles: &[[Vertex; 3]],
    profiles: &[(f64, &crate::layer_profile::LayerProfile)],
    top_mm: f64,
    s: &AdaptiveLayers,
) -> Option<Vec<i64>> {
    let bins = bin_count(top_mm, s)?;
    let mut allowed = face_allowed(triangles, bins, s);
    for &(bottom, profile) in profiles {
        for (i, slot) in allowed.iter_mut().enumerate() {
            let z = (i as f64 + 0.5) * BIN_MM - bottom;
            if (0.0..profile.extent_mm).contains(&z) {
                *slot = slot.min(profile.height_at(z).max(s.min_height_mm));
            }
        }
    }
    tops_from_allowed(&allowed, top_mm, s)
}

/// The tallest layer each height bin allows for these faces.
pub(crate) fn face_allowed(triangles: &[[Vertex; 3]], bins: usize, s: &AdaptiveLayers) -> Vec<f64> {
    let mut allowed = vec![s.height_mm; bins];
    for t in triangles {
        let [a, b, c] = t.map(|v| v.coords().map(f64::from));
        let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let w = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let n = [u[1] * w[2] - u[2] * w[1], u[2] * w[0] - u[0] * w[2], u[0] * w[1] - u[1] * w[0]];
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if len <= 0.0 {
            continue;
        }
        let nz = (n[2] / len).abs();
        if nz >= FLAT || nz < STEEP {
            continue;
        }
        let limit = layer_limit(s.step_mm, nz);
        if limit >= s.height_mm {
            continue;
        }
        let (lo, hi) = (a[2].min(b[2]).min(c[2]), a[2].max(b[2]).max(c[2]));
        let first = ((lo.max(0.0) / BIN_MM).floor() as usize).min(bins - 1);
        let last = ((hi.max(0.0) / BIN_MM).ceil() as usize).min(bins - 1);
        for slot in &mut allowed[first..=last] {
            *slot = slot.min(limit);
        }
    }
    allowed
}

/// The layers under an `allowed` curve, smoothed as `s` asks.
fn tops_from_allowed(allowed: &[f64], top_mm: f64, s: &AdaptiveLayers) -> Option<Vec<i64>> {
    let bins = allowed.len();
    let tops = march(allowed, top_mm, s)?;
    if s.smooth_radius == 0 {
        return Some(tops);
    }
    // The adaptive heights as a curve over height, blurred with a Gaussian
    // over +-radius layers; then the layers are laid out again under it.
    let mut curve = vec![s.height_mm; bins];
    let mut below = 0i64;
    for (i, &t) in tops.iter().enumerate() {
        let h = (t - below) as f64 / 1e6;
        let (from, to) = ((below as f64 / 1e6 / BIN_MM) as usize, ((t as f64 / 1e6 / BIN_MM) as usize).min(bins));
        if i > s.bottom_layers as usize {
            for slot in &mut curve[from.min(bins)..to] {
                *slot = h;
            }
        }
        below = t;
    }
    let reach = (s.smooth_radius as f64 * s.height_mm / BIN_MM).max(1.0);
    let sigma = reach / 2.0;
    let stride = (reach / 64.0).ceil().max(1.0) as usize;
    let span = reach.ceil() as isize;
    let weights: Vec<(isize, f64)> = (-span..=span)
        .step_by(stride)
        .map(|k| (k, (-(k as f64 * k as f64) / (2.0 * sigma * sigma)).exp()))
        .collect();
    let smoothed: Vec<f64> = (0..bins)
        .map(|i| {
            let (mut sum, mut total) = (0.0, 0.0);
            for &(k, w) in &weights {
                let j = i as isize + k;
                if j >= 0 && (j as usize) < bins {
                    sum += w * curve[j as usize];
                    total += w;
                }
            }
            let v = sum / total;
            let v = if s.keep_min { v.min(curve[i]) } else { v };
            v.clamp(s.min_height_mm, s.height_mm)
        })
        .collect();
    march(&smoothed, top_mm, s)
}

/// Lays layers up to `top_mm` taking at each height the most the `allowed`
/// curve lets every bin in the layer have.
fn march(allowed: &[f64], top_mm: f64, s: &AdaptiveLayers) -> Option<Vec<i64>> {
    let bins = allowed.len();
    let nm = |mm: f64| (mm * 1e6).round() as i64;
    let mut tops = vec![nm(s.first_height_mm)];
    let mut previous = s.height_mm;
    while (*tops.last()? as f64) / 1e6 < top_mm - 1e-6 {
        let z = *tops.last()? as f64 / 1e6;
        let height = if tops.len() <= s.bottom_layers as usize {
            s.height_mm
        } else {
            // The most height whose band every face in it allows, a few
            // passes as a thinner band lets fewer faces in.
            let mut h = s.height_mm.min(previous * MAX_GROWTH);
            for _ in 0..8 {
                let from = ((z / BIN_MM).floor() as usize).min(bins - 1);
                let to = (((z + h) / BIN_MM).ceil() as usize).min(bins - 1);
                let limit = allowed[from..=to].iter().copied().fold(f64::INFINITY, f64::min);
                if limit >= h {
                    break;
                }
                h = limit.max(s.min_height_mm);
                if h <= s.min_height_mm {
                    break;
                }
            }
            h.clamp(s.min_height_mm, s.height_mm)
        };
        // Whole microns: no Z axis moves finer.
        let step = (nm(height) / 1000 * 1000).max(1000);
        tops.push(tops.last()? + step);
        previous = step as f64 / 1e6;
    }
    Some(tops)
}

/// The line a model's node comment carries when the variable layer height
/// tool is on for it (R287). Saved with the project like any comment.
pub const VARIABLE_LAYERS_TAG: &str = "sleptic:variable-layers";

/// The step used when the print sets none, mm: a balanced detail level
/// (the tool's slider in the middle; flat faces get 0.03 mm layers).
pub const DEFAULT_STEP_MM: f64 = 0.02;

/// Whether the variable layer height tool is on for `id`.
pub fn is_marked(scene: &sc_scene::Scene, id: sc_scene::NodeId) -> bool {
    scene
        .node(id)
        .and_then(|n| n.meta.as_ref())
        .and_then(|m| m.comment.as_deref())
        .is_some_and(|c| {
            c.lines()
                .any(|l| l.trim() == VARIABLE_LAYERS_TAG || l.starts_with(crate::layer_profile::PROFILE_TAG))
        })
}

/// `meta` with the tool's line added or removed, the rest of the comment
/// (a name the file gave it, other tags) kept.
pub fn marked_meta(meta: Option<&sc_scene::SceneMetadata>, on: bool) -> Option<sc_scene::SceneMetadata> {
    let mut meta = meta.cloned().unwrap_or_default();
    let mut lines: Vec<&str> = meta
        .comment
        .as_deref()
        .unwrap_or("")
        .lines()
        .filter(|l| l.trim() != VARIABLE_LAYERS_TAG)
        .collect();
    if on {
        lines.push(VARIABLE_LAYERS_TAG);
    }
    meta.comment = (!lines.is_empty()).then(|| lines.join("
"));
    (meta != sc_scene::SceneMetadata::default()).then_some(meta)
}

/// What a plate's variable layers are made from (R355): the settings, the
/// faces of each model the tool shapes by Adaptive, and each model's own
/// drawn curve with the height its bottom stands at. Gathered once, so the
/// tool's graph can redraw the layers on every stroke without baking the
/// models again.
#[derive(Clone, Debug)]
pub struct PlateLayerInputs {
    /// The layer limits and the print's own heights.
    pub settings: AdaptiveLayers,
    /// The highest point on the plate, mm: the layers cover it.
    pub top_mm: f64,
    /// World triangles of each model shaped by its faces.
    pub faces: Vec<(sc_scene::NodeId, Vec<[Vertex; 3]>)>,
    /// Each model's drawn curve with the world height of its bottom.
    pub drawn: Vec<(sc_scene::NodeId, f64, crate::layer_profile::LayerProfile)>,
}

impl PlateLayerInputs {
    /// The plate's inputs for `profile`'s layers; `None` when the scene
    /// cannot be walked or the settings make no sense. Models the tool is
    /// off for, and supports, never shape the layers (a support tip's cone
    /// is sloped at every height and would thin every layer).
    pub fn gather(
        profile: &sc_sl1cer::profile::SliceProfile,
        scene: &sc_scene::Scene,
        overrides: &sc_print_profiles::scene_overrides::SceneOverrides,
    ) -> Option<PlateLayerInputs> {
        let step = overrides.variable_layer_step_mm.map_or(DEFAULT_STEP_MM, |s| s.value());
        let schedule = profile.layer_schedule();
        let height = schedule.nominal_height_mm();
        let settings = AdaptiveLayers {
            height_mm: height,
            min_height_mm: overrides.variable_layer_min_mm.map_or(height / 5.0, |m| m.value()).min(height),
            first_height_mm: schedule.first_layer_height_mm(),
            bottom_layers: profile.accuracy().bottom_layers,
            step_mm: step,
            smooth_radius: overrides.variable_layer_smooth_radius.unwrap_or(0).min(50),
            keep_min: overrides.variable_layer_keep_min.unwrap_or(false),
        };
        let leaves = scene.reachable_leaves(sc_scene::CsgPolicy::Descend, sc_scene::ReferencePolicy::Skip).ok()?;
        let mut inputs = PlateLayerInputs { settings, top_mm: 0.0, faces: Vec::new(), drawn: Vec::new() };
        for id in leaves {
            let Ok(mesh) = sc_scene::bake_leaf_to_world(scene, id) else { continue };
            let (lo, hi) = crate::layer_profile::z_extent(&mesh);
            if !hi.is_finite() {
                continue;
            }
            inputs.top_mm = inputs.top_mm.max(hi);
            let support = scene
                .node(id)
                .and_then(|n| n.meta.as_ref())
                .and_then(|m| m.comment.as_deref())
                .is_some_and(|c| c.starts_with("sc-generated-support"));
            if support || !is_marked(scene, id) {
                continue;
            }
            // A model's own drawn heights (R355) when they still fit it;
            // else its faces decide, as Adaptive would.
            match crate::layer_profile::profile_of(scene, id).filter(|p| p.fits(hi - lo)) {
                Some(p) => inputs.drawn.push((id, lo, p)),
                None => inputs
                    .faces
                    .push((id, mesh.faces.iter().map(|f| f.vertices.map(|i| mesh.vertices[usize::from(i)])).collect())),
            }
        }
        Some(inputs)
    }

    /// Whether any model shapes the layers.
    pub fn any(&self) -> bool {
        !self.faces.is_empty() || !self.drawn.is_empty()
    }

    /// The layers' tops, with `id`'s curve replaced by `draft` (standing
    /// from `bottom`) when given: the tool's stroke in progress.
    pub fn tops(&self, draft: Option<(sc_scene::NodeId, f64, &crate::layer_profile::LayerProfile)>) -> Option<Vec<i64>> {
        let skip = draft.map(|(id, _, _)| id);
        let triangles: Vec<[Vertex; 3]> = self
            .faces
            .iter()
            .filter(|(id, _)| Some(*id) != skip)
            .flat_map(|(_, t)| t.iter().copied())
            .collect();
        let mut drawn: Vec<(f64, &crate::layer_profile::LayerProfile)> =
            self.drawn.iter().filter(|(id, _, _)| Some(*id) != skip).map(|(_, z, p)| (*z, p)).collect();
        if let Some((_, bottom, p)) = draft {
            drawn.push((bottom, p));
        }
        plate_layer_tops(&triangles, &drawn, self.top_mm, &self.settings)
    }
}

/// `profile` on variable layers when a model on the plate has the variable
/// layer height tool on (`is_marked`); otherwise `profile` as it is. Only
/// the marked models shape the layers (the printer has one layer stack for
/// the whole plate, so the heights apply to everything on it), each by its
/// own drawn curve (R355) or else its faces; supports never do. The step is
/// `overrides.variable_layer_step_mm` (else [`DEFAULT_STEP_MM`]); bottom
/// layers, the first layer and the print's own layer height come from
/// `profile`.
pub fn with_variable_layers(
    profile: sc_sl1cer::profile::SliceProfile,
    scene: &sc_scene::Scene,
    overrides: &sc_print_profiles::scene_overrides::SceneOverrides,
) -> sc_sl1cer::profile::SliceProfile {
    let Some(inputs) = PlateLayerInputs::gather(&profile, scene, overrides).filter(PlateLayerInputs::any) else {
        return profile;
    };
    let Some(tops) = inputs.tops(None) else {
        return profile;
    };
    let Ok(nominal) = sc_print_primitives::PositiveFiniteMm::new(inputs.settings.height_mm) else {
        return profile;
    };
    match sc_sl1cer::profile::VariableSchedule::new(tops, nominal) {
        Some(variable) => profile.with_schedule(sc_sl1cer::profile::LayerSchedule::Variable(variable)),
        None => profile,
    }
}

#[cfg(test)]
#[path = "tests_adaptive_layers.rs"]
mod tests;
