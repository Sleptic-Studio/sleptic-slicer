// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! The Variable layer height tool in the viewport (R355), as Orca's works:
//! opening it shades the models by layer height and shows the selected
//! model's curve on a graph beside the view. Dragging on the graph paints
//! (left thicker, right thinner, Shift+left smooths, Shift+right resets,
//! the wheel sizes the brush) and the shading follows every stroke; the
//! stroke is saved as one undoable edit when the button is let go.
//! Adaptive and Smooth rewrite the curve, Reset removes it.
use super::*;
use crate::mesh_render::LayerShading;
use crate::variable_layers_tool::{graph_rows, set, set_profile, shading_samples};
use sc_print_glue::adaptive_layers::{AdaptiveLayers, PlateLayerInputs, is_marked};
use sc_print_glue::layer_profile::{self, LayerProfile, Paint};
use sc_scene::NodeId;

/// What the tool knows about the selected model and its plate, made again
/// whenever the scene, the selection or the print settings change.
pub(super) struct ToolView {
    key: String,
    id: NodeId,
    /// The model's world bottom and height, mm.
    bottom: f64,
    extent: f64,
    /// Its saved curve, if it still fits the model.
    saved: Option<LayerProfile>,
    /// What the graph shows when nothing is drawn yet: the faces' curve
    /// for a model on Adaptive at the print's step, else flat.
    shown: LayerProfile,
    inputs: PlateLayerInputs,
}

/// The tool's state between frames.
#[derive(Default)]
pub(super) struct VariableLayers {
    view: Option<ToolView>,
    /// A stroke in progress, saved when the button is let go.
    draft: Option<LayerProfile>,
    /// The brush's reach either side, mm; `None` until the tool first opens
    /// on a model (then a twelfth of its height).
    brush_mm: Option<f64>,
    /// The world height under the graph's pointer.
    hover_mm: Option<f64>,
    /// The models' shading, while the tool is open.
    pub(super) shading: Option<LayerShading>,
}

impl ViewController {
    /// Brings the tool's graph and shading up to date (and clears them
    /// while it is closed). Cheap when nothing it depends on changed.
    pub(crate) fn vlh_refresh(&self) {
        let Some(ui) = self.window.upgrade() else {
            return;
        };
        let open = ui.get_variable_tool_active() && ui.get_section() != WorkspaceSection::Slice;
        let id = self.state.document.main_chosen_node();
        let (Some(id), true) = (id, open) else {
            let mut tool = self.vlh.borrow_mut();
            tool.view = None;
            tool.draft = None;
            if tool.shading.take().is_some() {
                self.renderer.owe(Owed::REDRAW);
            }
            return;
        };
        let key = self.vlh_key(id);
        let stale = self.vlh.borrow().view.as_ref().is_none_or(|v| v.key != key);
        if stale {
            let view = self.vlh_view(id, key);
            let mut tool = self.vlh.borrow_mut();
            if tool.view.as_ref().map(|v| v.id) != view.as_ref().map(|v| v.id) {
                tool.brush_mm = None;
            }
            tool.view = view;
            tool.draft = None;
        }
        self.vlh_publish(true);
    }

    /// Everything the tool's view depends on, as text to compare.
    fn vlh_key(&self, id: NodeId) -> String {
        let doc = &self.state.document;
        format!(
            "{:?} {:?} {} {:?} {:?} {:?} {:?}",
            doc.revision(),
            id,
            doc.active_plate(),
            doc.chosen_printer(),
            doc.chosen_resin(),
            doc.chosen_first_layer(),
            doc.process_overrides.borrow(),
        )
    }

    fn vlh_view(&self, id: NodeId, key: String) -> Option<ToolView> {
        let doc = &self.state.document;
        let (printer, resin) = crate::slice_projection::load_chosen_profiles(&doc.chosen_printer()?, &doc.chosen_resin()?).ok()?;
        let overrides = doc.process_overrides.borrow().clone();
        let params = sc_print_glue::SlicingParams {
            aa_level: sc_print_primitives::AaLevel::Off,
            first_layer_height: doc.chosen_first_layer(),
            layer_height_request: None,
            process_overrides: overrides.clone(),
        };
        doc.read_scene(|s| {
            let plate = s.graph().plate_scene(doc.active_plate()).ok()?;
            let base = sc_print_glue::PlateJob::new(&plate, &printer, &resin, &params).base_profile().ok()?;
            let inputs = PlateLayerInputs::gather(&base, &plate, &overrides)?;
            let mesh = sc_scene::bake_leaf_to_world(&plate, id).ok()?;
            let (bottom, top) = layer_profile::z_extent(&mesh);
            let extent = top - bottom;
            if !(extent.is_finite() && extent > 0.0) {
                return None;
            }
            let saved = layer_profile::profile_of(&plate, id).filter(|p| p.fits(extent));
            let shown = match (&saved, inputs.faces.iter().find(|(f, _)| *f == id)) {
                (Some(p), _) => p.clone(),
                (None, Some((_, triangles))) => layer_profile::adaptive(triangles, bottom, top, &inputs.settings),
                (None, None) => LayerProfile::flat(extent, inputs.settings.height_mm),
            };
            Some(ToolView { key, id, bottom, extent, saved, shown, inputs })
        })
        .flatten()
    }

    /// Shows the curve (the stroke in progress, else the saved or shown
    /// one) on the graph, and shades the models by the layers it makes;
    /// `layers` false skips the layers (a hover only moves the line).
    fn vlh_publish(&self, layers: bool) {
        let Some(ui) = self.window.upgrade() else {
            return;
        };
        let mut tool = self.vlh.borrow_mut();
        let tool = &mut *tool;
        let Some(view) = &tool.view else {
            ui.set_vlh_rows(slint::ModelRc::default());
            ui.set_vlh_layers_text("".into());
            if tool.shading.take().is_some() {
                self.renderer.owe(Owed::REDRAW);
            }
            return;
        };
        let s: &AdaptiveLayers = &view.inputs.settings;
        let brush = *tool.brush_mm.get_or_insert((view.extent / 12.0).clamp(0.2, 10.0));
        let curve = tool.draft.as_ref().unwrap_or(&view.shown);
        if layers {
            ui.set_vlh_rows(slint::ModelRc::new(slint::VecModel::from(graph_rows(curve, s.height_mm))));
            ui.set_vlh_min_frac((s.min_height_mm / s.height_mm) as f32);
            ui.set_vlh_height_text(format!("{:.3} mm", s.height_mm).into());
            ui.set_vlh_min_text(format!("{:.3}", s.min_height_mm).into());
            ui.set_vlh_extent_text(format!("{:.1} mm", view.extent).into());
            ui.set_vlh_has_curve(view.saved.is_some() || tool.draft.is_some());
            // The model counts once the user has drawn or saved a curve,
            // or the tool is on for it; else the plate's layers as they are.
            let shaping = tool.draft.is_some()
                || view.saved.is_some()
                || self.state.document.read_scene(|sc| is_marked(sc.graph(), view.id)).unwrap_or(false);
            let tops = if shaping {
                view.inputs.tops(Some((view.id, view.bottom, curve)))
            } else if view.inputs.any() {
                view.inputs.tops(None)
            } else {
                None
            }
            .unwrap_or_else(|| uniform_tops(view.inputs.top_mm, s));
            let uniform = uniform_tops(view.inputs.top_mm, s).len();
            ui.set_vlh_layers_text(
                crate::i18n::tr!("{} layers on this plate (uniform: {})", tops.len(), uniform).to_string().into(),
            );
            tool.shading = Some(LayerShading {
                top_mm: view.inputs.top_mm as f32,
                height_mm: s.height_mm as f32,
                min_mm: s.min_height_mm as f32,
                hover_mm: -1.0,
                samples: shading_samples(&tops, view.inputs.top_mm),
            });
        }
        ui.set_vlh_brush_frac((brush / view.extent) as f32);
        if let Some(shading) = &mut tool.shading {
            shading.hover_mm = tool.hover_mm.map_or(-1.0, |z| z as f32);
        }
        self.renderer.owe(Owed::REDRAW);
    }

    /// A stroke on the graph at `z_frac` of the model's height (0 bottom,
    /// 1 top): 0 thicker, 1 thinner, 2 smooth, 3 back to the print's height.
    pub(crate) fn vlh_paint(&self, z_frac: f32, mode: i32) {
        if self.plate_locked() {
            return;
        }
        if self.vlh.borrow().draft.is_none() {
            self.vlh_refresh();
        }
        {
            let mut tool = self.vlh.borrow_mut();
            let tool = &mut *tool;
            let Some(view) = &tool.view else {
                return;
            };
            let how = match mode {
                1 => Paint::Thinner,
                2 => Paint::Smooth,
                3 => Paint::Reset,
                _ => Paint::Thicker,
            };
            let s = &view.inputs.settings;
            let brush = tool.brush_mm.unwrap_or(1.0);
            let draft = tool.draft.get_or_insert_with(|| view.shown.clone());
            draft.paint(f64::from(z_frac.clamp(0.0, 1.0)) * view.extent, brush, how, s.min_height_mm, s.height_mm);
            tool.hover_mm = Some(view.bottom + f64::from(z_frac.clamp(0.0, 1.0)) * view.extent);
        }
        self.vlh_publish(true);
    }

    /// The button let go: the stroke becomes one edit.
    pub(crate) fn vlh_paint_end(&self) {
        let (id, draft) = {
            let mut tool = self.vlh.borrow_mut();
            let Some(draft) = tool.draft.take() else {
                return;
            };
            let Some(view) = &tool.view else {
                return;
            };
            (view.id, draft)
        };
        self.vlh_commit(|scene| set_profile(scene, id, Some(&draft)));
    }

    /// The graph's pointer at `z_frac` of the model's height, or off the
    /// graph (negative): a line on the models at that height.
    pub(crate) fn vlh_hover(&self, z_frac: f32) {
        {
            let mut tool = self.vlh.borrow_mut();
            let hover = tool.view.as_ref().filter(|_| z_frac >= 0.0).map(|v| v.bottom + f64::from(z_frac.min(1.0)) * v.extent);
            if tool.hover_mm == hover {
                return;
            }
            tool.hover_mm = hover;
        }
        self.vlh_publish(false);
    }

    /// The wheel over the graph: the brush a fifth larger or smaller per
    /// notch.
    pub(crate) fn vlh_brush(&self, notches: i32) {
        {
            let mut tool = self.vlh.borrow_mut();
            let Some(extent) = tool.view.as_ref().map(|v| v.extent) else {
                return;
            };
            let brush = tool.brush_mm.unwrap_or(1.0) * 1.2f64.powi(notches);
            tool.brush_mm = Some(brush.clamp((extent / 200.0).max(0.1), (extent / 2.0).max(0.2)));
        }
        self.vlh_publish(false);
    }

    /// Adaptive: the model's curve from its faces, at a step of `step_mm`.
    pub(crate) fn vlh_adaptive(&self, step_mm: f32) {
        // The view as the document is now (an undo may have come since).
        self.vlh_refresh();
        let Some((id, settings)) = self.vlh.borrow().view.as_ref().map(|v| (v.id, v.inputs.settings)) else {
            return;
        };
        let settings = AdaptiveLayers { step_mm: f64::from(step_mm).max(1e-4), ..settings };
        let plate = self.state.document.active_plate();
        let profile = self
            .state
            .document
            .read_scene(|s| {
                let mesh = sc_scene::bake_leaf_to_world(s.graph(), id).ok()?;
                let (bottom, top) = layer_profile::z_extent(&mesh);
                let triangles: Vec<_> =
                    mesh.faces.iter().map(|f| f.vertices.map(|i| mesh.vertices[usize::from(i)])).collect();
                (s.graph().plate_of(id) == plate).then(|| layer_profile::adaptive(&triangles, bottom, top, &settings))
            })
            .flatten();
        if let Some(profile) = profile {
            self.vlh_commit(|scene| set_profile(scene, id, Some(&profile)));
        }
    }

    /// Smooth: the curve blurred over `radius` layers either side; with
    /// `keep_min` no layer gets thicker.
    pub(crate) fn vlh_smooth(&self, radius: i32, keep_min: bool) {
        // The view as the document is now (an undo may have come since).
        self.vlh_refresh();
        let Some((id, profile)) = self.vlh.borrow().view.as_ref().map(|v| {
            let s = &v.inputs.settings;
            (v.id, v.shown.smoothed(radius.clamp(1, 50) as u32, keep_min, s.min_height_mm, s.height_mm))
        }) else {
            return;
        };
        self.vlh_commit(|scene| set_profile(scene, id, Some(&profile)));
    }

    /// Reset: the model's curve removed and the tool off for it.
    pub(crate) fn vlh_reset(&self) {
        // The view as the document is now (an undo may have come since).
        self.vlh_refresh();
        let Some(id) = self.vlh.borrow().view.as_ref().map(|v| v.id) else {
            return;
        };
        self.vlh_commit(|scene| set(scene, id, false));
    }

    fn vlh_commit(&self, edit: impl FnOnce(&sc_scene::Scene) -> Option<SceneEdit>) {
        if self.plate_locked() {
            return;
        }
        let doc = &self.state.document;
        if let Some(edit) = doc.read_scene(|s| edit(s.graph())).flatten()
            && doc.commit_edit(edit.clone()).is_ok()
        {
            doc.record_edit(edit);
        }
        self.vlh_refresh();
    }
}

/// The print's own layers up to `top_mm`, in nanometres.
fn uniform_tops(top_mm: f64, s: &AdaptiveLayers) -> Vec<i64> {
    let (first, h) = ((s.first_height_mm * 1e6).round() as i64, (s.height_mm * 1e6).round() as i64);
    let top = (top_mm * 1e6).round() as i64;
    let mut tops = vec![first.max(1)];
    while *tops.last().unwrap() < top && h > 0 {
        tops.push(tops.last().unwrap() + h);
    }
    tops
}
