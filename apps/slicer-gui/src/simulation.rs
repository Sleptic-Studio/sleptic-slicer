// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! The print as the printer runs it (R282, Preview > Simulation): for every
//! layer the screen cures it, the light goes off, the plate peels the layer
//! off the film in its lift stages, waits, comes back down one layer higher
//! than before and settles. [`Timeline`] turns each layer's moves (the same
//! [`NativeLayer`]s a printer's own file records) into one clock, and
//! [`Timeline::at`] says what the printer is doing at any second of it.
use crate::i18n::tr;
use sc_sla_formats::native::NativeLayer;

/// What the printer is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    /// The screen is on: the layer cures against the film.
    Exposing,
    /// Light off and the waits before the plate moves.
    Resting,
    /// The plate rises, peeling the layer off the film.
    Lifting,
    /// The plate waits at the top.
    WaitingUp,
    /// The plate comes back down to the next layer.
    Retracting,
    /// The plate waits on the film before the next cure.
    Settling,
}

impl Phase {
    pub(crate) fn label(self) -> slint::SharedString {
        match self {
            Phase::Exposing => tr!("Curing"),
            Phase::Resting => tr!("Light off"),
            Phase::Lifting => tr!("Lifting"),
            Phase::WaitingUp => tr!("Waiting at the top"),
            Phase::Retracting => tr!("Lowering"),
            Phase::Settling => tr!("Settling"),
        }
    }
}

/// One stretch of the clock: from `start_s` for `duration_s`, the plate
/// moving from `from_mm` to `to_mm` above the film.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Step {
    layer: usize,
    phase: Phase,
    start_s: f64,
    duration_s: f64,
    from_mm: f64,
    to_mm: f64,
}

/// The printer at one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Moment {
    /// The layer being printed, from 0.
    pub layer: usize,
    pub phase: Phase,
    /// Seconds into this phase and its whole length.
    pub phase_s: f64,
    pub phase_length_s: f64,
    /// The plate's height above the film; the printed part's tip touches the
    /// film at the cured layer's height.
    pub plate_mm: f64,
    /// How tall the part is so far: this layer's top once its cure starts.
    pub printed_mm: f64,
}

/// The whole print, layer after layer.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Timeline {
    steps: Vec<Step>,
    tops_mm: Vec<f64>,
    total_s: f64,
}

impl Timeline {
    /// The clock of `layers`, in printing order. Layer `i` cures with the
    /// plate standing its `z_mm` (the layer's top) above the film.
    pub(crate) fn new(layers: &[NativeLayer]) -> Self {
        let mut steps = Vec::new();
        let mut at = 0.0f64;
        let mut push = |steps: &mut Vec<Step>, layer, phase, duration: f64, from: f64, to: f64| {
            let duration = if duration.is_finite() { duration.max(0.0) } else { 0.0 };
            if duration > 0.0 {
                steps.push(Step { layer, phase, start_s: at, duration_s: duration, from_mm: from, to_mm: to });
                at += duration;
            }
        };
        let tops_mm: Vec<f64> = layers.iter().map(|l| f64::from(l.z_mm)).collect();
        for (i, layer) in layers.iter().enumerate() {
            let z = tops_mm[i];
            let next = tops_mm.get(i + 1).copied().unwrap_or(z);
            let f = f64::from;
            push(&mut steps, i, Phase::Exposing, f(layer.exposure_s), z, z);
            push(&mut steps, i, Phase::Resting, f(layer.light_off_s) + f(layer.wait_before_lift_s), z, z);
            let mut height = z;
            for stage in layer.lift {
                let distance = f(stage.distance_mm);
                if distance > 0.0 && stage.speed_mm_min > 0.0 {
                    push(&mut steps, i, Phase::Lifting, distance / f(stage.speed_mm_min) * 60.0, height, height + distance);
                    height += distance;
                }
            }
            push(&mut steps, i, Phase::WaitingUp, f(layer.wait_after_lift_s), height, height);
            // The plate comes down to the next layer's height: the lift less
            // one layer. The last layer's plate stays up.
            if i + 1 < layers.len() {
                let travel: f64 = layer.retract.iter().map(|s| f(s.distance_mm)).sum();
                let drop = height - next;
                for stage in layer.retract {
                    let share = if travel > 0.0 { f(stage.distance_mm) / travel } else { 0.0 };
                    let distance = drop * share;
                    if distance > 0.0 && stage.speed_mm_min > 0.0 {
                        push(&mut steps, i, Phase::Retracting, distance / f(stage.speed_mm_min) * 60.0, height, height - distance);
                        height -= distance;
                    }
                }
                push(&mut steps, i, Phase::Settling, f(layer.wait_after_retract_s), next, next);
            }
        }
        Timeline { steps, tops_mm, total_s: at }
    }

    pub(crate) fn total_s(&self) -> f64 {
        self.total_s
    }

    pub(crate) fn layers(&self) -> usize {
        self.tops_mm.len()
    }

    /// When layer `index`'s cure starts.
    pub(crate) fn layer_start_s(&self, index: usize) -> f64 {
        let at = self.steps.partition_point(|s| s.layer < index);
        self.steps.get(at).map_or(self.total_s, |s| s.start_s)
    }

    /// The printer at `t_s` seconds (clamped to the print).
    pub(crate) fn at(&self, t_s: f64) -> Option<Moment> {
        let last = self.steps.last()?;
        let t = if t_s.is_finite() { t_s.clamp(0.0, self.total_s) } else { 0.0 };
        let index = self.steps.partition_point(|s| s.start_s + s.duration_s <= t).min(self.steps.len() - 1);
        let step = if t >= self.total_s { last } else { &self.steps[index] };
        let into = (t - step.start_s).clamp(0.0, step.duration_s);
        let share = into / step.duration_s;
        Some(Moment {
            layer: step.layer,
            phase: step.phase,
            phase_s: into,
            phase_length_s: step.duration_s,
            plate_mm: step.from_mm + (step.to_mm - step.from_mm) * share,
            printed_mm: self.tops_mm[step.layer],
        })
    }
}

/// The part's side outline for the simulation: for each layer its lit
/// span along X (`[x0, x1]` in mm, `None` when the layer is empty) and its
/// top. The path is in mm, X across, Y down from the plate (the part hangs
/// from it); runs of non-empty layers become one closed shape each.
pub(crate) fn side_outline(spans: &[Option<[f64; 2]>], tops_mm: &[f64]) -> String {
    let mut path = String::new();
    let mut run: Vec<(f64, f64, [f64; 2])> = Vec::new();
    let flush = |run: &mut Vec<(f64, f64, [f64; 2])>, path: &mut String| {
        if run.is_empty() {
            return;
        }
        use std::fmt::Write;
        let (b, _, [x0, _]) = run[0];
        let _ = write!(path, "M {x0:.3} {b:.3} ");
        for &(bottom, top, [x0, _]) in run.iter() {
            let _ = write!(path, "L {x0:.3} {bottom:.3} L {x0:.3} {top:.3} ");
        }
        for &(bottom, top, [_, x1]) in run.iter().rev() {
            let _ = write!(path, "L {x1:.3} {top:.3} L {x1:.3} {bottom:.3} ");
        }
        path.push_str("Z ");
        run.clear();
    };
    for (i, span) in spans.iter().enumerate() {
        let bottom = if i == 0 { 0.0 } else { tops_mm[i - 1] };
        let top = tops_mm[i];
        match span {
            Some(span) if span[1] > span[0] => run.push((bottom, top, *span)),
            _ => flush(&mut run, &mut path),
        }
    }
    flush(&mut run, &mut path);
    path.trim_end().to_string()
}

/// Everything the Simulation view draws for the held slice.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Simulation {
    pub timeline: Timeline,
    /// The part's side outline ([`side_outline`]) and its frame in mm.
    pub outline: String,
    pub x0_mm: f64,
    pub width_mm: f64,
    pub height_mm: f64,
    /// The tallest lift, mm: how far above the part the view reaches.
    pub lift_mm: f64,
}

impl Simulation {
    /// The held slice of `doc` as the printer runs it; `None` without a
    /// slice or a resin that resolves.
    pub(crate) fn of(doc: &crate::scene_document::SceneDocument) -> Option<Self> {
        let (stack, profile) = doc.slice_export_data()?;
        let settings = crate::slice_export::prepare_job_export(doc).ok()?;
        let moves = crate::slice_export::layer_moves(&settings, profile.layer_schedule());
        Some(Self::from_moves(&stack, &moves))
    }

    pub(crate) fn from_moves(stack: &sc_sl1cer::contour::ContourStack, moves: &[NativeLayer]) -> Self {
        let spans: Vec<Option<[f64; 2]>> = stack
            .layers()
            .iter()
            .map(|layer| {
                layer
                    .polygons()
                    .iter()
                    .flat_map(|p| p.outer().vertices())
                    .fold(None, |span: Option<[f64; 2]>, v| {
                        Some(span.map_or([v.x, v.x], |[a, b]| [a.min(v.x), b.max(v.x)]))
                    })
            })
            .collect();
        let tops: Vec<f64> = moves.iter().map(|l| f64::from(l.z_mm)).collect();
        let count = spans.len().min(tops.len());
        let outline = side_outline(&spans[..count], &tops[..count]);
        let (x0, x1) = spans
            .iter()
            .flatten()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), s| (a.min(s[0]), b.max(s[1])));
        let (x0_mm, width_mm) = if x1 > x0 { (x0, x1 - x0) } else { (0.0, 1.0) };
        let lift_mm = moves
            .iter()
            .map(|l| l.lift.iter().map(|s| f64::from(s.distance_mm)).sum::<f64>())
            .fold(0.0, f64::max);
        Simulation {
            timeline: Timeline::new(moves),
            outline,
            x0_mm,
            width_mm,
            height_mm: tops.last().copied().unwrap_or(0.0).max(0.001),
            lift_mm,
        }
    }
}

/// Seconds as the timeline shows them: `1:02:03` or `2:03`.
pub(crate) fn clock(seconds: f64) -> String {
    let s = if seconds.is_finite() { seconds.max(0.0).round() as u64 } else { 0 };
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// The speeds the clock runs at (the window's speed list).
pub(crate) const SPEEDS: [f64; 4] = [1.0, 10.0, 60.0, 600.0];

/// Runs the Simulation view: holds the held slice's [`Simulation`], its
/// clock, and the frame timer while playing.
pub(crate) struct Player {
    ui: slint::Weak<crate::MainWindow>,
    doc: std::rc::Rc<crate::scene_document::SceneDocument>,
    /// Redraws the layer image after the shown layer changes.
    layer_changed: Box<dyn Fn()>,
    sim: std::cell::RefCell<Option<Simulation>>,
    t_s: std::cell::Cell<f64>,
    last_frame: std::cell::Cell<Option<std::time::Instant>>,
    timer: slint::Timer,
}

impl Player {
    pub(crate) fn new(
        ui: slint::Weak<crate::MainWindow>,
        doc: std::rc::Rc<crate::scene_document::SceneDocument>,
        layer_changed: impl Fn() + 'static,
    ) -> std::rc::Rc<Self> {
        std::rc::Rc::new(Player {
            ui,
            doc,
            layer_changed: Box::new(layer_changed),
            sim: Default::default(),
            t_s: Default::default(),
            last_frame: Default::default(),
            timer: slint::Timer::default(),
        })
    }

    /// The view opened: the held slice from the start of the layer shown.
    pub(crate) fn open(&self) {
        self.stop();
        let Some(ui) = self.ui.upgrade() else { return };
        let sim = Simulation::of(&self.doc);
        let Some(sim) = sim.filter(|s| s.timeline.layers() > 0) else {
            *self.sim.borrow_mut() = None;
            ui.set_sim_phase_text(tr!("Slice the plate to simulate it"));
            ui.set_sim_layer_text("".into());
            ui.set_sim_time_text("".into());
            return;
        };
        ui.set_sim_outline(sim.outline.as_str().into());
        ui.set_sim_part_x0_mm(sim.x0_mm as f32);
        ui.set_sim_part_w_mm(sim.width_mm as f32);
        ui.set_sim_part_h_mm(sim.height_mm as f32);
        ui.set_sim_lift_mm(sim.lift_mm as f32);
        let layer = (ui.get_layer_shown().max(0.0) as usize).min(sim.timeline.layers() - 1);
        self.t_s.set(sim.timeline.layer_start_s(layer));
        *self.sim.borrow_mut() = Some(sim);
        self.show(&ui);
    }

    /// Play or pause; playing from the end starts over.
    pub(crate) fn toggle(self: &std::rc::Rc<Self>) {
        let Some(ui) = self.ui.upgrade() else { return };
        if ui.get_sim_playing() {
            return self.stop();
        }
        let Some(total) = self.sim.borrow().as_ref().map(|s| s.timeline.total_s()) else { return };
        if self.t_s.get() >= total {
            self.t_s.set(0.0);
        }
        ui.set_sim_playing(true);
        self.last_frame.set(Some(std::time::Instant::now()));
        let me = std::rc::Rc::downgrade(self);
        self.timer.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(33), move || {
            if let Some(me) = me.upgrade() {
                me.frame();
            }
        });
    }

    pub(crate) fn stop(&self) {
        self.timer.stop();
        self.last_frame.set(None);
        if let Some(ui) = self.ui.upgrade() {
            ui.set_sim_playing(false);
        }
    }

    /// Jump to `fraction` (0 to 1) of the print.
    pub(crate) fn seek(&self, fraction: f32) {
        let Some(total) = self.sim.borrow().as_ref().map(|s| s.timeline.total_s()) else { return };
        self.t_s.set(f64::from(fraction.clamp(0.0, 1.0)) * total);
        if let Some(ui) = self.ui.upgrade() {
            self.show(&ui);
        }
    }

    fn frame(&self) {
        let Some(ui) = self.ui.upgrade() else { return self.stop() };
        if !ui.get_preview_sim() || ui.get_section() != crate::WorkspaceSection::Slice {
            return self.stop();
        }
        let now = std::time::Instant::now();
        let dt = self.last_frame.replace(Some(now)).map_or(0.0, |then| (now - then).as_secs_f64());
        let speed = SPEEDS[usize::try_from(ui.get_sim_speed_index()).unwrap_or(0).min(SPEEDS.len() - 1)];
        let Some(total) = self.sim.borrow().as_ref().map(|s| s.timeline.total_s()) else { return self.stop() };
        let t = (self.t_s.get() + dt * speed).min(total);
        self.t_s.set(t);
        self.show(&ui);
        if t >= total {
            self.stop();
        }
    }

    /// Shows the moment at the clock.
    fn show(&self, ui: &crate::MainWindow) {
        let sim = self.sim.borrow();
        let Some(sim) = sim.as_ref() else { return };
        let t = self.t_s.get();
        let Some(m) = sim.timeline.at(t) else { return };
        let total = sim.timeline.total_s();
        ui.set_sim_slider(if total > 0.0 { (t / total * 1000.0) as f32 } else { 0.0 });
        ui.set_sim_time_text(format!("{} / {}", clock(t), clock(total)).into());
        ui.set_sim_phase_text(
            format!("{}  {:.1} / {:.1} s", m.phase.label(), m.phase_s, m.phase_length_s).into(),
        );
        ui.set_sim_layer_text(
            tr!("Layer {} of {}, {} mm", m.layer + 1, sim.timeline.layers(), format!("{:.2}", m.printed_mm)),
        );
        ui.set_sim_plate_mm(m.plate_mm as f32);
        ui.set_sim_printed_mm(m.printed_mm as f32);
        ui.set_sim_uv(m.phase == Phase::Exposing);
        if ui.get_layer_shown().max(0.0) as usize != m.layer {
            ui.set_layer_shown(m.layer as f32);
            (self.layer_changed)();
        }
    }
}

#[cfg(test)]
#[path = "tests_simulation.rs"]
mod tests;
