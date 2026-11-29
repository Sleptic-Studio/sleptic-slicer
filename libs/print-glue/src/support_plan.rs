// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0

//! The support planner (docs/SUPPORT_REBUILD_PLAN.md, section 5).
//!
//! One part is sliced once on the printer's own pixels and layers (the layer
//! model, `sc_print_job::layer_model`), and its contacts are chosen to meet
//! every hard rule with the fewest, best-placed contacts for the mode:
//!
//! 1. islands: every region with nothing under it gets a contact where it
//!    starts (except specks too small for any tip, which are reported);
//! 2. overhangs: no point of an overhang farther from a contact than a fresh
//!    layer can reach unsupported (a cost-weighted cover: in the looks modes a
//!    mark on a visible detail costs far more than one on a hidden underside);
//! 3. load: as each layer peels, no contact carries more than its hold with
//!    the safety margin (contacts share the pull like the bolts of a plate,
//!    each tip loaded hardest at its rim by a pull to one side of it, and by
//!    a sideways share at the layer's height: a part off to one side of its
//!    contacts, or tall over them, needs more of them, spread out);
//! 4. necks: no thin section of the part passes on more pull than it holds.
//!
//! Then each part's tip size is the one that makes the mode's cost lowest:
//! Functional takes heavier tips and fewer contacts, Artistic light tips and
//! as many as it takes. Safety is the same in every mode.

#[path = "support_plan_cover.rs"]
mod cover;
#[path = "support_plan_loads.rs"]
pub(crate) mod loads;
#[path = "support_plan_surface.rs"]
pub(crate) mod surface;

use loads::{Grip, Physics};
use sc_mesh_core::IndexedMesh;
use sc_print_profiles::orient::PrepareMode;
use sc_print_profiles::support_settings::SupportSettings;
use surface::Spot;

use super::{SupportError, SupportPoint};

/// Removing and sanding one contact, user minutes (orient's `Rates::CONTACT`).
const CONTACT_MINUTES: f64 = 0.35;
/// Making a mark on a plain visible patch disappear, minutes (`Rates::MARK_PLAIN`).
const MARK_PLAIN_MINUTES: f64 = 0.25;
/// Repairing a mark on visible detail, minutes (`Rates::MARK_DETAIL`).
const MARK_DETAIL_MINUTES: f64 = 2.0;
/// Resin and print of a column, minutes per mm of its height.
const COLUMN_MINUTES_PER_MM: f64 = 0.002;
/// Tip the mark costs are measured for, mm.
const REFERENCE_TIP_MM: f64 = 0.4;
/// An island region at most this large (mm2) that never grows past it
/// before it joins other material (or ends) within [`TINY_HEIGHT_MM`] is too
/// small for any tip: it is reported, not supported (PrusaSlicer drops such
/// specks; a tip would be wider than the feature).
const TINY_AREA_MM2: f64 = 0.02;
/// See [`TINY_AREA_MM2`].
const TINY_HEIGHT_MM: f64 = 0.5;
/// Most contacts the load and neck checks add to one part.
const MOST_ADDED: usize = 4000;
/// Candidates tried for each added contact: the cheapest and the farthest.
const TRIED: usize = 48;

/// How one mode plans (docs/SUPPORT_REBUILD_PLAN.md, section 6).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ModeParams {
    /// How far a point of a flat underside may be from its nearest contact,
    /// mm; a slope near the support angle may be twice as far.
    pub(crate) reach_mm: f64,
    /// How far an overhang reaches from the wall it hangs from before it
    /// needs a contact of its own, mm.
    pub(crate) wall_reach_mm: f64,
    /// An overhang patch smaller than this (plan area, mm2) prints on its
    /// own (a small chamfer, a bump; Lychee's minimum overhang area).
    pub(crate) min_patch_mm2: f64,
    /// An overhang strip narrower than this prints on its own, mm (a lip
    /// bridging from its wall).
    pub(crate) narrow_mm: f64,
    /// Contacts this close to a sharp edge count as on detail, mm.
    pub(crate) edge_offset_mm: f64,
    /// Tip diameters to choose from, mm.
    pub(crate) tips_mm: Vec<f64>,
    /// Weight of each contact's removal.
    pub(crate) count_weight: f64,
    /// Weight of support resin.
    pub(crate) resin_weight: f64,
    /// Weight of marks on visible surfaces and detail.
    pub(crate) mark_weight: f64,
    /// Margin of every hold over the pull it carries.
    pub(crate) safety: f64,
    /// Sideways share of the pull counted (a tilting vat, resin flow).
    pub(crate) sideways: f64,
}

impl ModeParams {
    pub(crate) fn for_mode(mode: PrepareMode) -> Self {
        match mode {
            // Not strict (the maintainer: functional parts print fast on
            // the fewest supports): every island is held, but overhangs
            // reach a little farther than PrusaSlicer's 3.2 mm default, a
            // ledge under 2 mm (Carbon's guide) or a patch under 9 mm2
            // prints on its own, the hold keeps a 1.5 margin over the
            // pull, and heavier tips carry the load, so load rarely adds
            // contacts.
            PrepareMode::Functional => Self {
                reach_mm: 3.3,
                wall_reach_mm: 2.0,
                min_patch_mm2: 9.0,
                narrow_mm: 1.0,
                edge_offset_mm: 0.0,
                tips_mm: vec![0.35, 0.45, 0.55, 0.65, 0.8],
                count_weight: 1.0,
                resin_weight: 1.0,
                mark_weight: 0.1,
                safety: 1.5,
                sideways: 0.0,
            },
            PrepareMode::Hybrid => Self {
                reach_mm: 2.6,
                wall_reach_mm: 1.5,
                min_patch_mm2: 3.0,
                narrow_mm: 1.0,
                edge_offset_mm: 0.5,
                tips_mm: vec![0.3, 0.35, 0.45, 0.55],
                count_weight: 0.7,
                resin_weight: 0.8,
                mark_weight: 1.0,
                safety: 1.75,
                sideways: 0.02,
            },
            // Fully supported, as many light contacts as it takes, where
            // they show least: closer contacts keep supported surfaces
            // crisp, light tips leave marks that sand away, the full 2
            // margin and a sideways share for tall parts.
            PrepareMode::Artistic => Self {
                reach_mm: 2.2,
                wall_reach_mm: 0.3,
                min_patch_mm2: 0.1,
                narrow_mm: 0.3,
                edge_offset_mm: 1.0,
                tips_mm: vec![0.25, 0.3, 0.35, 0.45],
                count_weight: 0.4,
                resin_weight: 0.6,
                mark_weight: 3.0,
                safety: 2.0,
                sideways: 0.03,
            },
        }
    }

    /// Whether marks are weighed by where they are.
    fn looks(&self) -> bool {
        self.mark_weight >= 0.5
    }
}

/// Why a contact is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reason {
    /// A region that starts with nothing under it.
    Island,
    /// An overhang a fresh layer cannot reach across.
    Overhang,
    /// Its part's pull needed more hold.
    Load,
    /// A thin section needed help.
    Neck,
}

/// What a plan did, for reports and the benchmark.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlanReport {
    /// Unsupported islands the part has (the raster scan's).
    pub islands: usize,
    /// Of those, specks too small for any tip: reported, not supported.
    pub too_small: usize,
    /// Islands too low for a column where the part stands (it is lifted).
    pub too_low: usize,
    /// Contacts for islands.
    pub island_contacts: usize,
    /// Contacts for overhangs.
    pub overhang_contacts: usize,
    /// Contacts added for load.
    pub load_contacts: usize,
    /// Contacts added for thin sections.
    pub neck_contacts: usize,
    /// Overhang points no usable contact reaches (they print unsupported).
    pub unreached: usize,
    /// Islands' supports standing on the part because nothing else could
    /// reach them (two marks each; the alternative was an island).
    pub on_part: usize,
    /// Layers on which a part stayed overloaded with every contact that
    /// could help used.
    pub overloaded_layers: usize,
    /// Layers pulling through a thin section that stayed too weak.
    pub weak_neck_layers: usize,
    /// Highest load share of any contact on any layer (1: at the margin).
    pub peak_load: f64,
    /// The tip chosen, mm.
    pub tip_mm: f64,
}

impl PlanReport {
    /// Adds another part's report to this one.
    pub fn add(&mut self, other: &PlanReport) {
        self.islands += other.islands;
        self.too_small += other.too_small;
        self.too_low += other.too_low;
        self.island_contacts += other.island_contacts;
        self.overhang_contacts += other.overhang_contacts;
        self.load_contacts += other.load_contacts;
        self.neck_contacts += other.neck_contacts;
        self.unreached += other.unreached;
        self.on_part += other.on_part;
        self.overloaded_layers += other.overloaded_layers;
        self.weak_neck_layers += other.weak_neck_layers;
        self.peak_load = self.peak_load.max(other.peak_load);
        self.tip_mm = self.tip_mm.max(other.tip_mm);
    }
}

/// One part's plan.
#[derive(Clone, Debug)]
pub(crate) struct ModelPlan {
    /// Its contacts, islands first.
    pub(crate) contacts: Vec<SupportPoint>,
    /// Why each contact is there.
    pub(crate) reasons: Vec<Reason>,
    /// The tip diameter chosen for the part, mm.
    pub(crate) tip_mm: f64,
    /// Each contact's tip, mm (R347: in the looks modes a contact whose mark
    /// shows takes the mode's lightest tip, the others `tip_mm`).
    pub(crate) tips: Vec<f64>,
    /// What the plan did.
    pub(crate) report: PlanReport,
    /// Islands too small for any tip, left unsupported (decision 2): the
    /// final check does not count them as islands.
    pub(crate) specks: Vec<sc_print_job::Island>,
}

/// What [`plan_model`] needs.
pub(crate) struct PlanInput<'a> {
    /// The part, placed and lifted, world mm.
    pub(crate) mesh: &'a IndexedMesh,
    /// Its own frame (as loaded) to world: how it stands when displayed.
    pub(crate) display: Option<glam::DMat3>,
    /// The plate's support settings (support angle, raft, lift, tips' shape).
    pub(crate) settings: &'a SupportSettings,
    /// The prepare mode.
    pub(crate) mode: PrepareMode,
    /// The print's slicing profile (enough layers for the part).
    pub(crate) profile: &'a sc_sl1cer::profile::SliceProfile,
    /// Accept broken meshes, as the support pass does.
    pub(crate) allow_tolerant: bool,
    /// Top of the raft under it, or the plate, mm.
    pub(crate) plate: f64,
}

/// Plans one part (see the module docs).
#[cfg(test)]
pub(crate) fn plan_model(input: &PlanInput<'_>) -> Result<ModelPlan, SupportError> {
    Ok(plan_study(&study(input)?, &[], &[]))
}

/// What planning a part learns once, however many times it is planned
/// (again without spots its structure could not use): its spots, its layer
/// model and its islands' contacts.
pub(crate) struct Study {
    spots: Vec<Spot>,
    model: sc_print_job::LayerModel,
    islands: Vec<Planned>,
    /// For each of `islands`, other points of its first layer a contact
    /// could hold it from (the layer model's anchors).
    island_alternatives: Vec<Vec<[f64; 3]>>,
    specks: Vec<sc_print_job::Island>,
    report: PlanReport,
    params: ModeParams,
    physics: Physics,
    plate: f64,
    overhang_deg: f64,
    /// The part's own slices: the support pass's island checks reuse them
    /// instead of slicing the part again each pass.
    stack: sc_sl1cer::contour::ContourStack,
}

impl Study {
    /// The part's slices, as the support pass's checks slice it.
    pub(crate) fn stack(&self) -> &sc_sl1cer::contour::ContourStack {
        &self.stack
    }

    /// Other points of the first layer of the island whose contact was
    /// planned at `at` (none for any other point), nearest first.
    pub(crate) fn island_alternatives(&self, at: [f64; 3]) -> Vec<[f64; 3]> {
        let Some(k) = self
            .islands
            .iter()
            .position(|i| (0..3).map(|a| (i.position[a] - at[a]).powi(2)).sum::<f64>() < 0.05f64.powi(2))
        else {
            return Vec::new();
        };
        let mut out = self.island_alternatives[k].clone();
        let d = |p: &[f64; 3]| (p[0] - at[0]).hypot(p[1] - at[1]);
        out.sort_by(|a, b| d(a).total_cmp(&d(b)));
        out
    }

    /// The spots a contact could be planned on: the support pass checks a
    /// support can be built for each before the part is planned.
    pub(crate) fn spot_points(&self) -> Vec<SupportPoint> {
        self.spots
            .iter()
            .filter(|s| s.reachable)
            .map(|s| SupportPoint {
                position: s.position.map(|v| v as f32),
                normal: s.normal.map(|v| v as f32),
            })
            .collect()
    }

    /// The lightest tip the part's mode allows, mm.
    pub(crate) fn lightest_tip_mm(&self) -> f64 {
        self.params.tips_mm.iter().copied().fold(f64::INFINITY, f64::min)
    }
}

/// Studies one part: spots, layers and islands (see [`Study`]).
pub(crate) fn study(input: &PlanInput<'_>) -> Result<Study, SupportError> {
    let params = ModeParams::for_mode(input.mode);
    let physics = Physics {
        safety: params.safety,
        sideways: params.sideways,
        ..Physics::default()
    };
    let settings = input.settings;
    let lowest = input.plate + settings.lowest_contact_mm();
    // SLEPTIC_PROFILE_PLAN: each phase's time on stderr.
    let profiling = std::env::var_os("SLEPTIC_PROFILE_PLAN").is_some();
    let mut clock = std::time::Instant::now();
    let mut lap = |phase: &str| {
        if profiling {
            eprintln!("plan {phase}: {:.3} s", clock.elapsed().as_secs_f64());
            clock = std::time::Instant::now();
        }
    };
    // The spots and the part's slices are independent: made at once (the
    // maintainer: Auto prepare as fast as PreForm). The spots' error, if
    // both fail, is the one returned, as when they came first.
    let (spots, stack) = rayon::join(
        || {
            surface::spots(&surface::SurfaceInput {
                mesh: input.mesh,
                overhang_deg: settings.overhang_angle_deg,
                plate: input.plate,
                lowest,
                wall_reach: params.wall_reach_mm,
                min_patch_mm2: params.min_patch_mm2,
                narrow_mm: params.narrow_mm,
                edge_offset: params.edge_offset_mm,
                looks: params.looks(),
                display: input.display,
            })
        },
        || slice_part(input.mesh, input.profile, input.allow_tolerant),
    );
    let spots = spots?;
    let stack = stack?;
    lap("spots and slice");
    let queries: Vec<[f64; 3]> = spots.iter().map(|s| s.position).collect();
    let model = sc_print_job::layer_model(&stack, input.profile, &queries);
    lap("layers");
    let mut report = PlanReport {
        islands: model.islands.len(),
        ..PlanReport::default()
    };
    let map = input.profile.pixel_map();
    let mut islands: Vec<Planned> = Vec::new();
    let mut island_alternatives: Vec<Vec<[f64; 3]>> = Vec::new();
    let mut specks = Vec::new();
    for (island, &component) in model.islands.iter().zip(&model.island_components) {
        let layer = island.layer as u32;
        let z = model.layers[island.layer].z_mm;
        if z <= lowest {
            report.too_low += 1;
            continue;
        }
        if too_small(&model, layer, component) {
            report.too_small += 1;
            specks.push(island.clone());
            continue;
        }
        let p = map.pixel_to_mm(island.contact_px);
        islands.push(Planned {
            position: [p.x, p.y, z],
            normal: [0.0, 0.0, -1.0],
            at: Some((layer, component)),
            spot: None,
            reason: Reason::Island,
        });
        island_alternatives.push(
            model
                .component(layer, component)
                .anchors_mm
                .iter()
                .filter(|a| (a[0] - p.x).hypot(a[1] - p.y) > 0.05)
                .map(|a| [a[0], a[1], z])
                .collect(),
        );
    }
    report.island_contacts = islands.len();
    Ok(Study {
        spots,
        model,
        islands,
        island_alternatives,
        specks,
        report,
        params,
        physics,
        plate: input.plate,
        overhang_deg: settings.overhang_angle_deg,
        stack,
    })
}

/// Plans a studied part, not using the spots within 0.05 mm of `excluded`,
/// and holding each island planned at the first point of a pair in `moves`
/// from the second instead (its first contact could not be built).
pub(crate) fn plan_study(study: &Study, excluded: &[[f64; 3]], moves: &[([f64; 3], [f64; 3])]) -> ModelPlan {
    let Study {
        model,
        params,
        physics,
        plate,
        ..
    } = study;
    let plate = *plate;
    let mut spots = study.spots.clone();
    for spot in &mut spots {
        if excluded.iter().any(|e| {
            (0..3).map(|a| (e[a] - spot.position[a]).powi(2)).sum::<f64>() < 0.05f64.powi(2)
        }) {
            spot.reachable = false;
        }
    }
    let mut report = study.report.clone();
    // 1. Islands.
    let close = |a: [f64; 3], b: [f64; 3]| (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f64>() < 0.05f64.powi(2);
    let mut planned: Vec<Planned> = study
        .islands
        .iter()
        .map(|island| match moves.iter().find(|(from, _)| close(*from, island.position)) {
            Some(&(_, to)) => Planned { position: to, ..*island },
            None => *island,
        })
        .collect();
    report.island_contacts = planned.len();
    // 2. Overhangs: a cost-weighted cover, the islands' contacts already in.
    let cover_tip = params.tips_mm[params.tips_mm.len() / 2];
    let critical = (90.0 - study.overhang_deg).max(1.0);
    let demand: Vec<usize> = (0..spots.len()).filter(|&i| spots[i].overhang && !spots[i].by_wall).collect();
    let demand_points: Vec<[f64; 3]> = demand.iter().map(|&i| spots[i].position).collect();
    // The reach is a promise for every point of the overhang, not only the
    // sampled ones: a point lies within the spots' own spacing radius (s /
    // sqrt 3 on a hexagonal grid) of a spot, so spots are covered that much
    // closer.
    let between = surface::FINE_MM / 3f64.sqrt();
    let reach: Vec<f64> = demand
        .iter()
        .map(|&i| params.reach_mm * (1.0 + (spots[i].slope_deg / critical).min(1.0).powi(2)) - between)
        .collect();
    let mut candidates: Vec<[f64; 3]> = spots.iter().map(|s| s.position).collect();
    let mut cost: Vec<f64> = spots.iter().map(|s| spot_cost(s, params, cover_tip, plate)).collect();
    let chosen: Vec<usize> = (0..planned.len()).map(|k| spots.len() + k).collect();
    for p in &planned {
        candidates.push(p.position);
        cost.push(0.0);
    }
    let (picked, waived) = cover::cover(&cover::Cover {
        demand: &demand_points,
        reach: &reach,
        candidates: &candidates,
        cost: &cost,
        chosen: &chosen,
    });
    report.unreached = waived.len();
    for c in picked.into_iter().filter(|&c| c < spots.len()) {
        planned.push(Planned {
            position: spots[c].position,
            normal: spots[c].normal,
            at: model.queries[c],
            spot: Some(c),
            reason: Reason::Overhang,
        });
    }
    report.overhang_contacts = planned.len() - report.island_contacts;
    // 3-4. Load and necks, for each tip the mode allows; the tip whose plan
    // costs least wins.
    use rayon::prelude::*;
    let outcomes: Vec<Sweep> = params
        .tips_mm
        .par_iter()
        .map(|&tip| sweep(model, &spots, &planned, tip, physics, params, plate))
        .collect();
    let best = outcomes
        .into_iter()
        .min_by(|a, b| a.objective.total_cmp(&b.objective).then(a.tip.total_cmp(&b.tip)))
        .expect("every mode has a tip");
    report.load_contacts = best.added.iter().filter(|a| a.reason == Reason::Load).count();
    report.neck_contacts = best.added.iter().filter(|a| a.reason == Reason::Neck).count();
    report.overloaded_layers = best.overloaded;
    report.weak_neck_layers = best.weak;
    report.peak_load = best.peak;
    report.tip_mm = best.tip;
    let mut contacts = Vec::new();
    let mut reasons = Vec::new();
    for p in planned.iter().chain(&best.added) {
        contacts.push(SupportPoint {
            position: p.position.map(|c| c as f32),
            normal: p.normal.map(|c| c as f32),
        });
        reasons.push(p.reason);
    }
    ModelPlan {
        contacts,
        reasons,
        tip_mm: best.tip,
        tips: best.tips,
        report,
        specks: study.specks.clone(),
    }
}

/// A contact the plan has placed.
#[derive(Clone, Copy, Debug)]
struct Planned {
    position: [f64; 3],
    normal: [f64; 3],
    /// The layer and component it holds, if it is on the part's pixels.
    at: Option<(u32, u32)>,
    /// The spot it is on, if any (islands' contacts are not on spots).
    spot: Option<usize>,
    reason: Reason,
}

/// How much a contact's mark has to show (its surface's share of the viewing
/// directions, more on detail) to take the light tip.
const SHOWN_MARK: f64 = 0.1;

/// The tip of an overhang's contact on `spot` (none: an island's contact) in
/// a plan whose tip is `tip` (R347): in the looks modes one whose mark people
/// see (a seen surface, or detail) takes the mode's lightest tip and the
/// others `tip`. Contacts added for the load or a neck keep `tip` wherever
/// they are (they are there for their hold; the cost of a heavy mark sends
/// them to hidden spots first). So the load is carried by heavy tips where
/// nobody looks and the marks that show are small. With one tip per part
/// the load decided for every contact: Artistic took its heaviest tip on 52%
/// of tilted contacts.
fn contact_tip_mm(spot: Option<&Spot>, tip: f64, params: &ModeParams) -> f64 {
    let light = params.tips_mm.iter().copied().fold(f64::INFINITY, f64::min);
    match spot {
        Some(s) if params.looks() && s.visible * (1.0 + s.detail) >= SHOWN_MARK => light.min(tip),
        _ => tip,
    }
}

/// What a contact at `spot` costs, in user minutes, with tips of `tip` mm.
fn spot_cost(spot: &Spot, params: &ModeParams, tip: f64, plate: f64) -> f64 {
    if !spot.reachable {
        return f64::INFINITY;
    }
    let removal = params.count_weight * CONTACT_MINUTES * if spot.blocked { 2.0 } else { 1.0 };
    let column = params.resin_weight * COLUMN_MINUTES_PER_MM * (spot.position[2] - plate).max(0.0);
    let mark = params.mark_weight
        * (MARK_PLAIN_MINUTES + MARK_DETAIL_MINUTES * spot.detail)
        * spot.visible
        * (tip / REFERENCE_TIP_MM).powi(2);
    removal + column + mark
}

/// Whether the island `(layer, component)` is a speck too small for any tip:
/// it stays within [`TINY_AREA_MM2`] until it joins other material or ends,
/// within [`TINY_HEIGHT_MM`].
fn too_small(model: &sc_print_job::LayerModel, layer: u32, component: u32) -> bool {
    let first = model.component(layer, component);
    if first.area_mm2 > TINY_AREA_MM2 {
        return false;
    }
    let top = first_layer_above(model, model.layers[layer as usize].z_mm + TINY_HEIGHT_MM);
    let mut set = vec![component];
    for k in layer as usize + 1..top.min(model.layers.len()) {
        let next: Vec<u32> = model.layers[k]
            .components
            .iter()
            .enumerate()
            .filter(|(_, c)| c.below.iter().any(|b| set.contains(b)))
            .map(|(i, _)| i as u32)
            .collect();
        if next.is_empty() {
            return true;
        }
        let mut joined = false;
        for &n in &next {
            let c = &model.layers[k].components[n as usize];
            if c.below.iter().any(|b| !set.contains(b)) {
                // It met other material here: the speck ends in it.
                joined = true;
            } else if c.area_mm2 > TINY_AREA_MM2 {
                return false;
            }
        }
        if joined {
            return true;
        }
        set = next;
    }
    false
}

/// The first layer cut at or above `z`.
fn first_layer_above(model: &sc_print_job::LayerModel, z: f64) -> usize {
    model.layers.partition_point(|l| l.z_mm < z)
}

/// The part alone, sliced as the plate is.
fn slice_part(
    mesh: &IndexedMesh,
    profile: &sc_sl1cer::profile::SliceProfile,
    allow_tolerant: bool,
) -> Result<sc_sl1cer::contour::ContourStack, SupportError> {
    let mut scene = sc_scene::Scene::new();
    let id = scene
        .add_leaf(
            None,
            sc_mesh_core::transform::Transform3D::Identity,
            sc_scene::LeafPayload::Mesh(std::sync::Arc::new(mesh.clone())),
        )
        .map_err(SupportError::Scene)?;
    scene.add_root(id).map_err(SupportError::Scene)?;
    let outcome = sc_sl1cer::api::slice_scene_with_fallback(
        &scene,
        profile,
        &sc_sl1cer::CancelToken::new(),
        |_| {},
        allow_tolerant,
    )
    .map_err(|e| SupportError::Slice(format!("{e:?}")))?;
    let sc_sl1cer::SliceOutcome::Completed(leaves) = outcome else {
        unreachable!("fresh token is never cancelled");
    };
    sc_sl1cer::contour::merge_stacks(leaves.into_iter().map(|l| l.into_stack()).collect())
        .map_err(|e| SupportError::Slice(format!("{e:?}")))
}

/// One run of the load and neck checks with one tip size.
struct Sweep {
    tip: f64,
    /// Each contact's tip, the planned ones first, then `added`.
    tips: Vec<f64>,
    added: Vec<Planned>,
    objective: f64,
    overloaded: usize,
    weak: usize,
    peak: f64,
}

/// A stretch of the part between merges: the layers it spans since it began
/// (or since two stretches met in it), the narrowest of them, the contacts
/// holding it, and the stretches that met to start it.
struct Stretch {
    /// Layers and areas that could be its weakest section for a pull from
    /// above: each narrower than every later one (a later, narrower
    /// section is weaker for any pull, whatever the contacts).
    narrows: Vec<(u32, f64)>,
    /// Stretches that met to start it.
    branches: Vec<usize>,
    /// Contacts on it: layer, grip.
    grips: Vec<(u32, Grip)>,
    /// Stands on the plate.
    plate: bool,
    /// Spots on it a contact could still go to: (layer, spot).
    pool: Vec<(u32, usize)>,
}

#[allow(clippy::too_many_arguments)]
fn sweep(
    model: &sc_print_job::LayerModel,
    spots: &[Spot],
    planned: &[Planned],
    tip: f64,
    physics: &Physics,
    params: &ModeParams,
    plate: f64,
) -> Sweep {
    // Each overhang contact's tip and hold (R347); contacts added for the
    // load or a neck have the plan's tip.
    let tip_of = |spot: usize| contact_tip_mm(Some(&spots[spot]), tip, params);
    let hold_of = |spot: usize| physics.tip_hold(tip_of(spot));
    let hold = physics.tip_hold(tip);
    let added_hold = |_: usize| hold;
    // What a contact added at each spot costs: the plan's tip, the same for
    // the whole sweep, so worked out once here, not again each time a spot
    // is compared.
    let added_cost: Vec<f64> = spots.iter().map(|s| spot_cost(s, params, tip, plate)).collect();
    let layers = model.layers.len();
    // Contacts and spare spots by the layer they join the part on.
    let mut contacts_at: Vec<Vec<(u32, [f64; 3], f64)>> = vec![Vec::new(); layers];
    for p in planned {
        if let Some((layer, component)) = p.at {
            let hold = p.spot.map_or(physics.tip_hold(tip), hold_of);
            contacts_at[layer as usize].push((component, p.position, hold));
        }
    }
    let used: std::collections::HashSet<usize> = planned.iter().filter_map(|p| p.spot).collect();
    let mut spare_at: Vec<Vec<(u32, usize)>> = vec![Vec::new(); layers];
    for (i, s) in spots.iter().enumerate() {
        if s.reachable && !used.contains(&i) && let Some((layer, component)) = model.queries[i] {
            spare_at[layer as usize].push((component, i));
        }
    }
    let mut stretches: Vec<Stretch> = Vec::new();
    let mut parent: Vec<usize> = Vec::new();
    let mut stretch_of: Vec<Vec<usize>> = Vec::with_capacity(layers);
    let mut added: Vec<Planned> = Vec::new();
    // The spots already given an added contact, by spot (a set of spot
    // numbers hashed every spot of a pool for every added contact).
    let mut taken = vec![false; spots.len()];
    let mut scratch = PoolScratch::default();
    let (mut overloaded, mut weak, mut peak) = (0, 0, 0.0f64);
    for (k, layer) in model.layers.iter().enumerate() {
        let mut own = Vec::with_capacity(layer.components.len());
        for c in &layer.components {
            let mut roots: Vec<usize> = c
                .below
                .iter()
                .map(|&b| root(&mut parent, stretch_of[k - 1][b as usize]))
                .collect();
            roots.sort_unstable();
            roots.dedup();
            let id = match roots.len() {
                1 => roots[0],
                _ => {
                    let id = stretches.len();
                    let plate_here = roots.is_empty() && (k == 0 || layer.z_mm <= plate + 1e-6);
                    let on_plate = plate_here || roots.iter().any(|&r| stretches[r].plate);
                    stretches.push(Stretch {
                        narrows: Vec::new(),
                        branches: roots.clone(),
                        grips: Vec::new(),
                        plate: on_plate,
                        pool: Vec::new(),
                    });
                    parent.push(id);
                    for r in roots {
                        parent[r] = id;
                    }
                    id
                }
            };
            own.push(id);
        }
        stretch_of.push(own);
        for &(component, position, hold) in &contacts_at[k] {
            let s = stretch_of[k][component as usize];
            stretches[s].grips.push((k as u32, grip(position, hold)));
        }
        for &(component, spot) in &spare_at[k] {
            let s = stretch_of[k][component as usize];
            stretches[s].pool.push((k as u32, spot));
        }
        // This layer's pull on each body, and where it acts.
        let mut bodies: std::collections::BTreeMap<usize, (f64, [f64; 2], f64)> = Default::default();
        for (i, c) in layer.components.iter().enumerate() {
            let r = root(&mut parent, stretch_of[k][i]);
            let force = physics.peel(c.area_mm2, c.perimeter_mm, c.sealed_mm2);
            let entry = bodies.entry(r).or_insert((0.0, [0.0; 2], 0.0));
            entry.0 += force;
            entry.1[0] += force * c.centroid_mm[0];
            entry.1[1] += force * c.centroid_mm[1];
            entry.2 += c.area_mm2;
        }
        for (&body, &(force, moment, area)) in &bodies {
            if force <= 0.0 {
                continue;
            }
            let at = [moment[0] / force, moment[1] / force];
            let z = layer.z_mm;
            let mut grips = tree_grips(&stretches, body);
            let plate_held = tree_plate(&stretches, body);
            if grips.is_empty() && !plate_held {
                // An island no contact holds (too small, too low): reported
                // where it was found.
                continue;
            }
            if !plate_held {
                // Load.
                let mut u = loads::utilization(&grips, force, at, z, tip / 2.0, physics);
                while u > 1.0 && added.len() < MOST_ADDED {
                    let Some((spot, layer_of)) = best_addition(&stretches, body, &grips, spots, &taken, &added_cost, &added_hold, |g| {
                        loads::utilization(g, force, at, z, tip / 2.0, physics)
                    }, u, &mut scratch) else {
                        break;
                    };
                    add(&mut stretches, &mut taken, &mut added, &mut grips, spots, model, &stretch_of, spot, layer_of, hold, Reason::Load);
                    u = loads::utilization(&grips, force, at, z, tip / 2.0, physics);
                }
                if u > 1.0 {
                    overloaded += 1;
                }
                peak = peak.max(u);
            }
            // Necks: the weakest way the pull can take to what holds it. A
            // body whose narrowest section alone holds the pull has none.
            let need = physics.safety * force;
            if physics.section_hold(narrowest(&stretches, body)) >= need {
                continue;
            }
            let mut cut = weakest(&stretches, body, k as u32, physics);
            while cut.0 < need && added.len() < MOST_ADDED {
                // A contact above the weak section: on the stretch whose
                // section it is, above it, or on the body's top stretch.
                let above = cut.1;
                let pick = cheapest_above(&stretches, body, above, &taken, &added_cost);
                let Some((spot, layer_of)) = pick else {
                    break;
                };
                add(&mut stretches, &mut taken, &mut added, &mut grips, spots, model, &stretch_of, spot, layer_of, hold, Reason::Neck);
                cut = weakest(&stretches, body, k as u32, physics);
            }
            if cut.0 < need {
                weak += 1;
            }
            let _ = area;
        }
        // Record this layer's sections as possible weak points for the
        // layers above.
        for (&body, &(_, _, area)) in &bodies {
            let narrows = &mut stretches[body].narrows;
            while narrows.last().is_some_and(|&(_, a)| a >= area) {
                narrows.pop();
            }
            narrows.push((k as u32, area));
        }
    }
    let planned_tip = |p: &Planned| p.spot.map_or(tip, tip_of);
    let cost = |p: &Planned, t: f64| match p.spot {
        Some(s) => spot_cost(&spots[s], params, t, plate).min(1e6),
        None => params.count_weight * CONTACT_MINUTES,
    };
    let mut objective: f64 =
        planned.iter().map(|p| cost(p, planned_tip(p))).sum::<f64>() + added.iter().map(|p| cost(p, tip)).sum::<f64>();
    let tips = planned.iter().map(planned_tip).chain(added.iter().map(|_| tip)).collect();
    // A plan that leaves a part overloaded loses to any that does not.
    objective += 1e5 * overloaded as f64 + 1e3 * weak as f64;
    Sweep {
        tip,
        tips,
        added,
        objective,
        overloaded,
        weak,
        peak,
    }
}

fn root(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

fn grip(position: [f64; 3], hold: f64) -> Grip {
    Grip {
        x: position[0],
        y: position[1],
        z: position[2],
        hold,
    }
}

/// Every contact holding the body whose top stretch is `top`.
fn tree_grips(stretches: &[Stretch], top: usize) -> Vec<Grip> {
    let mut out = Vec::new();
    let mut stack = vec![top];
    while let Some(s) = stack.pop() {
        out.extend(stretches[s].grips.iter().map(|(_, g)| *g));
        stack.extend(&stretches[s].branches);
    }
    out
}

/// Whether the body whose top stretch is `top` stands on the plate.
fn tree_plate(stretches: &[Stretch], top: usize) -> bool {
    stretches[top].plate
}

/// The narrowest section anywhere in the body topped by `top`, mm2 (each
/// stretch's first narrow is its narrowest).
fn narrowest(stretches: &[Stretch], top: usize) -> f64 {
    let mut least = f64::INFINITY;
    let mut stack = vec![top];
    while let Some(s) = stack.pop() {
        if let Some(&(_, area)) = stretches[s].narrows.first() {
            least = least.min(area);
        }
        stack.extend(&stretches[s].branches);
    }
    least
}

/// The weakest way a pull at layer `k` on the body topped by `top` can take
/// to what holds it (N, before the safety margin), and where it is: a
/// section of a stretch (its stretch and layer: contacts above it help), or
/// `None` when it is the contacts themselves.
fn weakest(stretches: &[Stretch], top: usize, k: u32, physics: &Physics) -> (f64, Option<(usize, u32)>) {
    fn capacity(stretches: &[Stretch], s: usize, below: Option<u32>, physics: &Physics) -> (f64, Option<(usize, u32)>) {
        let stretch = &stretches[s];
        let mut best = (f64::INFINITY, None);
        // The stretch's contacts by layer, with what those above each hold.
        let mut held: Vec<(u32, f64)> = stretch.grips.iter().map(|(l, g)| (*l, g.hold)).collect();
        held.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let mut from: Vec<f64> = vec![0.0; held.len() + 1];
        for i in (0..held.len()).rev() {
            from[i] = from[i + 1] + held[i].1;
        }
        for &(layer, area) in &stretch.narrows {
            if below.is_some_and(|k| layer >= k) {
                continue;
            }
            let above = from[held.partition_point(|&(l, _)| l <= layer)];
            let v = physics.section_hold(area) + above;
            if v < best.0 {
                best = (v, Some((s, layer)));
            }
        }
        let mut all: f64 = stretch.grips.iter().map(|(_, g)| g.hold).sum();
        let mut culprit = None;
        if stretch.plate && stretch.branches.is_empty() {
            all = f64::INFINITY;
        }
        let mut weakest_branch = f64::INFINITY;
        for &b in &stretch.branches {
            let (v, at) = capacity(stretches, b, None, physics);
            all += v;
            if v < weakest_branch {
                weakest_branch = v;
                culprit = at;
            }
        }
        if all < best.0 {
            best = (all, culprit);
        }
        best
    }
    capacity(stretches, top, Some(k), physics)
}


/// The first `k` of `items` in `order`, which must be total (no two items
/// equal): exactly what sorting all of them and taking `k` gives, without
/// sorting the rest.
fn first_sorted<T>(items: &mut [T], k: usize, mut order: impl FnMut(&T, &T) -> std::cmp::Ordering) -> &[T] {
    if k < items.len() {
        items.select_nth_unstable_by(k, &mut order);
    }
    let count = k.min(items.len());
    let first = &mut items[..count];
    first.sort_by(order);
    first
}

/// Lists [`best_addition`] fills for each call, kept for a whole sweep: a
/// body's pool is tens of thousands of spots, and allocating its lists for
/// every call grew slow once the heap was fragmented (21 s of planning in a
/// long benchmark run against 11 s alone).
#[derive(Default)]
struct PoolScratch {
    by_cost: Vec<(f64, usize, u32)>,
    by_far: Vec<(f64, usize, u32)>,
    stack: Vec<usize>,
}

/// The spot whose contact lowers `measure` (the highest load share) the most
/// per minute of cost (`costs`, by spot); `None` when none helps. Tried: the
/// cheapest spots and those farthest from the contacts (which steady a pull
/// to one side most). Only those are put in order (the maintainer: Auto
/// prepare twice as fast, the same result; every added contact sorted the
/// body's whole pool, most of the planner's time on a 450-contact part).
#[allow(clippy::too_many_arguments)]
fn best_addition(
    stretches: &[Stretch],
    top: usize,
    grips: &[Grip],
    spots: &[Spot],
    taken: &[bool],
    costs: &[f64],
    hold_of: &dyn Fn(usize) -> f64,
    measure: impl Fn(&[Grip]) -> f64,
    now: f64,
    scratch: &mut PoolScratch,
) -> Option<(usize, u32)> {
    // And the farthest from the contacts' centre, which steady most.
    let (cx, cy) = if grips.is_empty() {
        (0.0, 0.0)
    } else {
        (
            grips.iter().map(|g| g.x).sum::<f64>() / grips.len() as f64,
            grips.iter().map(|g| g.y).sum::<f64>() / grips.len() as f64,
        )
    };
    let far = |spot: usize| {
        let p = spots[spot].position;
        (p[0] - cx).powi(2) + (p[1] - cy).powi(2)
    };
    // The spots of the body's stretches not yet used (its pool), each with
    // its keys looked up once, beside it, not again per comparison.
    let PoolScratch { by_cost, by_far, stack } = scratch;
    by_cost.clear();
    by_far.clear();
    stack.clear();
    stack.push(top);
    while let Some(s) = stack.pop() {
        for &(layer, spot) in &stretches[s].pool {
            if !taken[spot] {
                by_cost.push((costs[spot], spot, layer));
                by_far.push((far(spot), spot, layer));
            }
        }
        stack.extend(&stretches[s].branches);
    }
    if by_cost.is_empty() {
        return None;
    }
    // A spot is in a body's pool once, so its index settles every tie.
    let cheapest = first_sorted(by_cost, TRIED, |a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut tried: Vec<(u32, usize)> = cheapest.iter().map(|&(_, s, l)| (l, s)).collect();
    let by_far = first_sorted(by_far, TRIED, |a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    for &(_, s, l) in by_far {
        if !tried.iter().any(|&(_, t)| t == s) {
            tried.push((l, s));
        }
    }
    let mut best: Option<(f64, usize, u32)> = None;
    let mut trial = grips.to_vec();
    for &(layer, spot) in &tried {
        let c = costs[spot];
        if !c.is_finite() {
            continue;
        }
        trial.push(grip(spots[spot].position, hold_of(spot)));
        let after = measure(&trial);
        trial.pop();
        let gain = now - after;
        if gain <= 1e-9 {
            continue;
        }
        let score = gain / c.max(1e-6);
        if best.is_none_or(|(b, s, _)| score > b || (score == b && spot < s)) {
            best = Some((score, spot, layer));
        }
    }
    best.map(|(_, spot, layer)| (spot, layer))
}

/// The cheapest spot above the weak section `above` (its stretch and layer)
/// or on the body's top stretch, by `costs` (by spot).
fn cheapest_above(
    stretches: &[Stretch],
    top: usize,
    above: Option<(usize, u32)>,
    taken: &[bool],
    costs: &[f64],
) -> Option<(usize, u32)> {
    let mut options: Vec<(u32, usize)> = stretches[top]
        .pool
        .iter()
        .filter(|(_, s)| !taken[*s])
        .copied()
        .collect();
    if let Some((stretch, layer)) = above
        && stretch != top
    {
        options.extend(
            stretches[stretch]
                .pool
                .iter()
                .filter(|(l, s)| *l > layer && !taken[*s])
                .copied(),
        );
    } else if let Some((_, layer)) = above {
        options.retain(|(l, _)| *l > layer);
    }
    options
        .into_iter()
        .map(|(l, s)| (costs[s], s, l))
        .filter(|(c, _, _)| c.is_finite())
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
        .map(|(_, s, l)| (s, l))
}

/// Places a contact at `spot` (on layer `layer`) for `reason`.
#[allow(clippy::too_many_arguments)]
fn add(
    stretches: &mut [Stretch],
    taken: &mut [bool],
    added: &mut Vec<Planned>,
    grips: &mut Vec<Grip>,
    spots: &[Spot],
    model: &sc_print_job::LayerModel,
    stretch_of: &[Vec<usize>],
    spot: usize,
    layer: u32,
    hold: f64,
    reason: Reason,
) {
    taken[spot] = true;
    let at = model.queries[spot];
    let g = grip(spots[spot].position, hold);
    if let Some((l, component)) = at {
        let s = stretch_of[l as usize][component as usize];
        stretches[s].grips.push((layer, g));
    }
    grips.push(g);
    added.push(Planned {
        position: spots[spot].position,
        normal: spots[spot].normal,
        at,
        spot: Some(spot),
        reason,
    });
}

#[cfg(test)]
#[path = "tests_support_plan.rs"]
mod tests;
