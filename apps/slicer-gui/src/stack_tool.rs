// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! The Stack tiers tool (Scaffolding, R362): prints the active plate
//! several times over, each copy on a tray of its own on short legs
//! (`sc_print_glue::scaffold`). Opening the tool works out how many tiers
//! fit; Stack adds the copies and the trays as one undoable edit; Unstack
//! takes them away. The plan is worked out on a thread (a full plate is a
//! few million triangles) and applied only if the plate has not changed
//! meanwhile.
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sc_print_glue::scaffold::{ScaffoldError, ScaffoldSettings, StackPlan, plan_stack};
use slint::ComponentHandle;

use crate::MainWindow;
use crate::build_volume::BuildVolume;
use crate::scene_document::{Revision, SceneDocument};

type Outcome = Result<StackPlan, String>;

pub(crate) struct StackTool {
    ui: slint::Weak<MainWindow>,
    document: Rc<SceneDocument>,
    volume: Box<dyn Fn() -> BuildVolume>,
    timer: slint::Timer,
    /// The last plan worked out, with the document's revision then.
    plan: RefCell<Option<(Revision, StackPlan)>>,
}

impl StackTool {
    pub(crate) fn install(
        ui: &MainWindow,
        document: Rc<SceneDocument>,
        volume: impl Fn() -> BuildVolume + 'static,
    ) -> Rc<StackTool> {
        let tool = Rc::new(StackTool {
            ui: ui.as_weak(),
            document,
            volume: Box::new(volume),
            timer: slint::Timer::default(),
            plan: RefCell::new(None),
        });
        let t = tool.clone();
        ui.on_stack_tool_opened(move || t.work(None, false));
        let t = tool.clone();
        ui.on_stack_apply(move |tiers| t.work(Some(tiers.max(2) as u32), true));
        let t = tool.clone();
        ui.on_stack_unstack(move || t.unstack());
        tool
    }

    /// Works out the plate's stack for `tiers` tiers (as many as fit for
    /// `None`), then shows it, and with `apply` stacks the plate.
    pub(crate) fn work(self: &Rc<Self>, tiers: Option<u32>, apply: bool) {
        let Some(ui) = self.ui.upgrade() else {
            return;
        };
        if ui.get_stack_busy() {
            return;
        }
        ui.set_stack_error("".into());
        ui.set_stack_stacked(self.document.stacked_tiers() > 1);
        let revision = self.document.revision();
        let cached = self.plan.borrow().as_ref().filter(|(r, p)| *r == revision && (!apply || Some(p.tiers) == tiers)).map(|(_, p)| p.clone());
        if let Some(plan) = cached {
            self.finish(&ui, plan, apply);
            return;
        }
        let plate = self.document.active_plate();
        let Some(scene) = self.document.read_scene(|s| s.graph().plate_scene(plate).ok()).flatten() else {
            return;
        };
        let floor = raft_top(&scene);
        let v = (self.volume)();
        let volume = [f64::from(v.width_mm()), f64::from(v.depth_mm()), f64::from(v.height_mm())];
        let slot: Arc<Mutex<Option<Outcome>>> = Arc::new(Mutex::new(None));
        let worker = slot.clone();
        ui.set_stack_busy(true);
        std::thread::spawn(move || {
            let outcome = std::panic::catch_unwind(|| {
                plan_stack(&scene, floor, volume, tiers, &ScaffoldSettings::default()).map_err(|e| match e {
                    // Fill plate's default gap (3 mm) is too narrow for a leg.
                    ScaffoldError::NoRoomForPosts | ScaffoldError::OutOfReach { .. } => crate::i18n::tr!(
                        "The parts are too close together (or too wide) for the trays' legs. Set Arrange gap to at least {} mm, then Fill plate and Auto prepare again.",
                        format!("{:.1}", ScaffoldSettings::default().aisle_mm() + 0.5)
                    )
                    .to_string(),
                    other => other.to_string(),
                })
            })
            .unwrap_or_else(|_| Err(crate::i18n::tr!("Working out the stack failed.").to_string()));
            // The trays are new parts: smoothed here, not when the stack is
            // applied on the window's thread.
            if let Ok(plan) = &outcome {
                use rayon::prelude::*;
                plan.trays.par_iter().for_each(|(_, tray)| crate::mesh_render::scene_upload::smooth_ahead(tray, false));
            }
            *worker.lock().unwrap_or_else(|e| e.into_inner()) = Some(outcome);
        });
        let tool = self.clone();
        self.timer.start(slint::TimerMode::Repeated, Duration::from_millis(100), move || {
            let Some(outcome) = slot.lock().unwrap_or_else(|e| e.into_inner()).take() else {
                return;
            };
            tool.timer.stop();
            let Some(ui) = tool.ui.upgrade() else {
                return;
            };
            ui.set_stack_busy(false);
            if tool.document.revision() != revision {
                ui.set_stack_error(crate::i18n::tr!("The plate changed while the stack was worked out. Try again.").into());
                return;
            }
            match outcome {
                Ok(plan) => {
                    *tool.plan.borrow_mut() = Some((revision, plan.clone()));
                    tool.finish(&ui, plan, apply);
                }
                Err(e) => ui.set_stack_error(e.into()),
            }
        });
    }

    /// Shows `plan` in the panel, and with `apply` stacks the plate.
    fn finish(&self, ui: &MainWindow, plan: StackPlan, apply: bool) {
        let fit = plan.layout.tiers_that_fit((self.volume)().height_mm().into());
        ui.set_stack_fit(fit as i32);
        ui.set_stack_parts_per_tier(plan.parts_per_tier as i32);
        if ui.get_stack_tiers() < 2 || ui.get_stack_tiers() > fit as i32 {
            ui.set_stack_tiers(fit as i32);
        }
        let tray_ml = plan.trays.first().map_or(0.0, |(_, m)| volume_ml(m));
        ui.set_stack_summary(
            if fit < 2 {
                crate::i18n::tr!("Only one tier fits: these parts are too tall to stack on this printer.").to_string()
            } else {
                crate::i18n::tr!(
                    "Up to {} tiers fit. Tiers stand {} mm apart; each tray (platform, legs and spokes) takes about {} mL of resin.",
                    fit,
                    format!("{:.1}", plan.layout.step_mm),
                    format!("{:.1}", tray_ml)
                )
                .to_string()
            }
            .into(),
        );
        if apply && plan.tiers >= 2 {
            match self.document.apply_stack(&plan) {
                Ok(()) => {
                    ui.set_stack_stacked(true);
                    ui.set_plate_action_message(
                        crate::i18n::tr!(
                            "Stacked {} tiers: {} parts in one print.",
                            plan.tiers,
                            plan.parts_per_tier * plan.tiers as usize
                        )
                        .into(),
                    );
                }
                Err(e) => ui.set_stack_error(refused_text(&e)),
            }
        }
    }

    fn unstack(&self) {
        let Some(ui) = self.ui.upgrade() else {
            return;
        };
        match self.document.unstack() {
            Ok(true) => ui.set_plate_action_message(crate::i18n::tr!("Unstacked: the plate is one tier again.").into()),
            Ok(false) => {}
            Err(e) => ui.set_stack_error(refused_text(&e)),
        }
        ui.set_stack_stacked(self.document.stacked_tiers() > 1);
    }
}

/// The top of the plate's rafts (where the supports stand), mm; 0 with no
/// raft.
pub(crate) fn raft_top(scene: &sc_scene::Scene) -> f64 {
    crate::auto_support_run::support_ids(scene)
        .into_iter()
        .filter(|&id| {
            scene
                .node(id)
                .and_then(|n| n.meta.as_ref())
                .and_then(|m| m.comment.as_deref())
                .is_some_and(|c| c.starts_with("sc-generated-support-raft"))
        })
        .filter_map(|id| sc_scene::bake_leaf_to_world(scene, id).ok())
        .flat_map(|m| m.vertices.into_iter().map(|v| f64::from(v[2])))
        .fold(0.0, f64::max)
}

fn volume_ml(mesh: &sc_mesh_core::IndexedMesh) -> f64 {
    mesh.faces
        .iter()
        .map(|f| {
            let [a, b, c] = f.vertices.map(|i| mesh.vertices[usize::from(i)].coords().map(f64::from));
            (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0]) + a[2] * (b[0] * c[1] - b[1] * c[0])) / 6.0
        })
        .sum::<f64>()
        .abs()
        / 1000.0
}

#[cfg(test)]
#[path = "tests_stack_tool.rs"]
mod tests;

/// A refused stack edit as a message, not Rust debug text.
fn refused_text(error: &crate::scene_document::EditRefused) -> slint::SharedString {
    match error {
        crate::scene_document::EditRefused::Empty => crate::i18n::tr!("Open a model first."),
        crate::scene_document::EditRefused::Refused(err) => {
            crate::i18n::tr!("The plate could not be stacked: {}", err)
        }
        crate::scene_document::EditRefused::Stacked => crate::auto_support_run::stacked_text(),
    }
}
