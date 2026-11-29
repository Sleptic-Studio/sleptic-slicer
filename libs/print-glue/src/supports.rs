// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0

//! Deterministic world-space resin support geometry.
//!
//! Callers supply a placed, lifted mesh. Shafts obstructed by lower model geometry
//! along their centreline are skipped. Full swept-radius clearance is not tested.
//! Raster-island completion is a separate application pass, not implied by this
//! geometric sampler. All generated meshes are independent closed scene leaves.

use sc_mesh_core::geometry::compute_normal_from_triangle_vertices;
use sc_mesh_core::{IndexedMesh, IndexedTriangle, Vertex};
use sc_print_profiles::support_settings::{InvalidSupportSettings, SupportSettings};

#[path = "supports_standard.rs"]
mod standard;

#[path = "support_plan.rs"]
pub(crate) mod plan;
pub use plan::PlanReport;

/// A contact on the lifted mesh surface, in world millimetres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SupportPoint {
    /// Surface position.
    pub position: [f32; 3],
    /// Outward geometric unit normal.
    pub normal: [f32; 3],
}

/// Closed columns or shared branching trunks, and an optional closed raft.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SupportStructure {
    /// All accepted contacts. Leading entries identify each column or trunk.
    pub points: Vec<SupportPoint>,
    /// One mesh per column or trunk, containing closed overlapping branch shells.
    pub columns: Vec<IndexedMesh>,
    /// Chamfered slab under the base footprint plus margin.
    pub raft: Option<IndexedMesh>,
    /// The branches of the trees in `columns`.
    pub(crate) paths: Vec<BranchPath>,
    /// The plate contact the model needs from a lattice raft, mm2 (R105).
    pub(crate) raft_target_mm2: f64,
    /// What the support planner did, when it planned these supports.
    pub(crate) plan: Option<PlanReport>,
    /// Contacts whose tip is not the part's, by position (R347).
    pub(crate) contact_tips: ContactTips,
    /// Where columns standing on a part meet it with their lower tip, with
    /// that surface's normal (R348): tips too, for what may touch the part.
    pub(crate) feet: Vec<SupportPoint>,
}

impl SupportStructure {
    /// How far each tree branch leans from vertical, in degrees.
    pub fn branch_inclinations_deg(&self) -> Vec<f64> {
        self.paths.iter().map(|p| p.inclination_deg).collect()
    }

    /// The support planner's report for these supports (`None` when the
    /// classic overhang grid made them).
    pub fn plan_report(&self) -> Option<&PlanReport> {
        self.plan.as_ref()
    }

    /// The tip of the contact at `point`, mm, when it is not its part's
    /// (the support planner's light tips where marks show, R347).
    pub fn contact_tip_mm(&self, point: &SupportPoint) -> Option<f64> {
        self.contact_tips.get(&point.position.map(f32::to_bits)).copied()
    }
}

/// Contacts' own tips, mm, by position bits (R347).
pub(crate) type ContactTips = std::collections::HashMap<[u32; 3], f64>;

/// The settings a contact with a tip of `tip` mm builds with: that tip and
/// the depth that goes with it (never under two 50 um layers, R84);
/// everything else as `settings`.
pub(crate) fn tip_settings(settings: &SupportSettings, tip: f64) -> SupportSettings {
    SupportSettings {
        tip_contact_diameter_mm: tip,
        contact_depth_mm: (0.1 + 0.1 * (tip - 0.3) / 0.5).max(0.1),
        ..*settings
    }
}

/// The settings `point` builds with: its own tip in `tips`, else `settings`.
fn contact_settings(settings: &SupportSettings, tips: &ContactTips, point: &SupportPoint) -> SupportSettings {
    match tips.get(&point.position.map(f32::to_bits)) {
        Some(&tip) => tip_settings(settings, tip),
        None => *settings,
    }
}

/// Invalid input or a requested sampling workload too large to allocate safely.
#[derive(Clone, Debug, PartialEq)]
pub enum SupportError {
    /// Invalid process settings.
    Settings(InvalidSupportSettings),
    /// Mesh is nonfinite or has invalid faces.
    InvalidMesh,
    /// Contact is nonfinite, has no normal, or leaves no room for a column.
    InvalidContact,
    /// Sampling would exceed one million grid candidates in total.
    SamplingLimit,
    /// Dimensions lose precision when converted to the mesh's f32 coordinates.
    UnrepresentableGeometry,
    /// Scene expansion or editing failed.
    Scene(sc_scene::SceneError),
    /// Slicing or contour merge failed during island completion.
    Slice(String),
}

impl std::fmt::Display for SupportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SupportError::Settings(err) => write!(f, "{err}"),
            SupportError::InvalidMesh => write!(f, "invalid support input mesh"),
            SupportError::InvalidContact => write!(f, "invalid support contact"),
            SupportError::SamplingLimit => write!(f, "support sampling limit exceeded"),
            SupportError::UnrepresentableGeometry => {
                write!(f, "support dimensions cannot be represented by the mesh")
            }
            SupportError::Scene(err) => write!(f, "{err}"),
            SupportError::Slice(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for SupportError {}

/// How auto supports treat one model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    /// Prints as it stands: no lift, no supports.
    Direct,
    /// Flat base on the plate: stays down; only real overhangs get columns,
    /// standing on the plate (or on the model below), with no raft.
    Anchored,
    /// No usable base: lifted by `lift_mm` onto supports and a raft.
    Lifted,
}

/// Decide [`Placement`] for one world-space model. With a profile, "direct"
/// also needs the raster check to find no islands.
pub fn placement(
    mesh: &IndexedMesh,
    settings: &SupportSettings,
    profile: Option<&sc_sl1cer::profile::SliceProfile>,
) -> Placement {
    if crate::orient::prints_without_supports(mesh, settings.overhang_angle_deg)
        && profile.is_none_or(|profile| direct_on_grid(mesh, profile))
    {
        Placement::Direct
    } else if crate::orient::anchored_on_plate(mesh) {
        Placement::Anchored
    } else {
        Placement::Lifted
    }
}

type Placements = std::collections::BTreeMap<sc_scene::NodeId, Placement>;

/// Per-model automatic support outcome for frontend result messages.
#[derive(Clone, Debug)]
pub struct ModelSupportResult {
    /// Scene display name, if present.
    pub name: String,
    /// Generated contacts owned by this model.
    pub contacts: usize,
    /// Generated column meshes, excluding small bridges.
    pub columns: usize,
    /// Short bridges whose height is below the normal base and tip length.
    pub small: usize,
    /// Model remains on the plate with no lift or raft.
    pub direct: bool,
}

/// The model leaves [`model_results`] reports, in the same order.
pub fn model_ids(scene: &sc_scene::Scene) -> Vec<sc_scene::NodeId> {
    scene
        .reachable_leaves(
            sc_scene::CsgPolicy::Descend,
            sc_scene::ReferencePolicy::Skip,
        )
        .unwrap_or_default()
        .into_iter()
        .filter(|&id| {
            scene.node(id).is_some_and(|n| {
                !n.meta
                    .as_ref()
                    .and_then(|m| m.comment.as_deref())
                    .is_some_and(|s| s.starts_with("sc-generated-support"))
                    && sc_scene::bake_leaf_to_world(scene, id).is_ok()
            })
        })
        .collect()
}

/// Report direct models alongside supported neighbours, using actual ownership.
pub fn model_results(
    scene: &sc_scene::Scene,
    structure: &SupportStructure,
    settings: &SupportSettings,
) -> Vec<ModelSupportResult> {
    let owners = support_owners(scene, &structure.points);
    scene
        .reachable_leaves(
            sc_scene::CsgPolicy::Descend,
            sc_scene::ReferencePolicy::Skip,
        )
        .unwrap_or_default()
        .into_iter()
        .filter_map(|id| {
            let node = scene.node(id)?;
            if node
                .meta
                .as_ref()
                .and_then(|m| m.comment.as_deref())
                .is_some_and(|s| s.starts_with("sc-generated-support"))
            {
                return None;
            }
            sc_scene::bake_leaf_to_world(scene, id).ok()?;
            Some(ModelSupportResult {
                name: node
                    .meta
                    .as_ref()
                    .and_then(|m| m.name.clone())
                    .unwrap_or_else(|| format!("Model {}", id.get())),
                contacts: owners.iter().filter(|owner| **owner == Some(id)).count(),
                columns: structure
                    .columns
                    .iter()
                    .enumerate()
                    .filter(|(i, m)| {
                        owners.get(*i) == Some(&Some(id)) && !small_support(m, settings)
                    })
                    .count(),
                small: structure
                    .columns
                    .iter()
                    .enumerate()
                    .filter(|(i, m)| {
                        owners.get(*i) == Some(&Some(id)) && small_support(m, settings)
                    })
                    .count(),
                // Nothing generated for it: it prints on the plate as it is
                // (a flat-based part whose overhangs were all too low or
                // bridged reads "0 supports" otherwise).
                direct: !owners.contains(&Some(id)),
            })
        })
        .collect()
}

/// Lift a copy of a placed scene and add automatic columns and raft as new
/// leaves. The input stays unchanged on success and on error. This is geometric
/// placement only; callers must complete and verify raster islands separately.
pub fn geometric_supported_scene(
    source: &sc_scene::Scene,
    settings: &SupportSettings,
) -> Result<(sc_scene::Scene, SupportStructure), SupportError> {
    geometric_supported_scene_on_grid(source, settings, None, &Default::default())
}

fn geometric_supported_scene_on_grid(
    source: &sc_scene::Scene,
    settings: &SupportSettings,
    profile: Option<&sc_sl1cer::profile::SliceProfile>,
    lift: &std::collections::BTreeSet<sc_scene::NodeId>,
) -> Result<(sc_scene::Scene, SupportStructure), SupportError> {
    let (scene, placements) = lifted_scene(source, settings, profile, lift)?;
    geometric_supported_lifted(
        scene,
        &placements,
        settings,
        &PartSettings::new(),
        profile,
        &IndexCache::default(),
    )
}

/// Support settings tuned to each part (R343): Auto prepare sizes each part's
/// tips and shafts to that part, so a small part beside a large one keeps
/// fine supports. A part not listed uses the plate's settings.
pub type PartSettings = std::collections::BTreeMap<sc_scene::NodeId, SupportSettings>;

/// The settings a part's columns are built with: its own tips, tip length,
/// contact depth and shafts, and the plate's for everything they share (the
/// raft, lift, spacing, overhang angle, trees and bases), so the plate's
/// parts stand on one raft at one height.
fn part_settings(plate: &SupportSettings, parts: &PartSettings, owner: sc_scene::NodeId) -> SupportSettings {
    let Some(own) = parts.get(&owner) else {
        return *plate;
    };
    SupportSettings {
        tip_contact_diameter_mm: own.tip_contact_diameter_mm,
        tip_length_mm: own.tip_length_mm,
        contact_depth_mm: own.contact_depth_mm,
        shaft_diameter_mm: own.shaft_diameter_mm,
        min_column_diameter_mm: own.min_column_diameter_mm,
        max_column_diameter_mm: own.max_column_diameter_mm,
        ..*plate
    }
}

/// [`geometric_supported_scene_on_grid`] on a scene already placed by
/// [`lifted_scene`]: the support pass places it once (R92; it was placed
/// twice, and placing slices every part that might print on the plate).
fn geometric_supported_lifted(
    mut scene: sc_scene::Scene,
    placements: &Placements,
    settings: &SupportSettings,
    parts: &PartSettings,
    profile: Option<&sc_sl1cer::profile::SliceProfile>,
    cache: &IndexCache,
) -> Result<(sc_scene::Scene, SupportStructure), SupportError> {
    let mut sampling = *settings;
    sampling.symmetric_supports = false;
    let mut points = Vec::new();
    let fills = fill_copies(&scene);
    for (&id, &place) in placements {
        if place == Placement::Direct || fills.contains_key(&id) {
            continue;
        }
        let mesh = sc_scene::bake_leaf_to_world(&scene, id).map_err(SupportError::Scene)?;
        points.extend(sample_overhangs(&mesh, &sampling)?);
    }
    apply_painted_regions(&scene, settings, &mut points)?;
    if settings.symmetric_supports {
        mirror_scene_contacts(&scene, &mut points)?;
        apply_painted_regions(&scene, settings, &mut points)?;
    }
    let (structure, rafts) =
        build_per_model(&scene, placements, &points, &ContactTips::new(), settings, parts, 1e-4, profile, cache)?;
    append_structure(&mut scene, &structure, &rafts, placements, settings)?;
    Ok((scene, structure))
}

/// Overhang contacts of a model that is not printing directly: the sampler
/// without [`sample_contacts`]'s whole-model "prints directly" early out.
pub fn sample_overhang_contacts(
    mesh: &IndexedMesh,
    settings: &SupportSettings,
) -> Result<Vec<SupportPoint>, SupportError> {
    sample_contacts_inner(mesh, settings, None, None)
}

/// [`sample_contacts`] without its whole-model "prints directly" early out:
/// an anchored model is not direct, but still has overhangs to sample.
fn sample_overhangs(
    mesh: &IndexedMesh,
    settings: &SupportSettings,
) -> Result<Vec<SupportPoint>, SupportError> {
    sample_contacts_inner(mesh, settings, None, None)
}

/// Build each model's columns (and, for lifted models, its own raft) from the
/// contacts it owns. Anchored models stand on the plate with no raft; contacts
/// too low for a column on them are dropped (those overhangs sit on the base).
/// Rafts are kept inside the profile's plate when one is given.
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
fn build_per_model(
    scene: &sc_scene::Scene,
    placements: &Placements,
    contacts: &[SupportPoint],
    tips: &ContactTips,
    settings: &SupportSettings,
    parts: &PartSettings,
    tolerance: f64,
    profile: Option<&sc_sl1cer::profile::SliceProfile>,
    cache: &IndexCache,
) -> Result<(SupportStructure, Vec<(sc_scene::NodeId, IndexedMesh)>), SupportError> {
    let owners = support_owners(scene, contacts);
    let fills = fill_copies(scene);
    let mut groups: std::collections::BTreeMap<sc_scene::NodeId, Vec<SupportPoint>> =
        std::collections::BTreeMap::new();
    for (point, owner) in contacts.iter().zip(owners) {
        // A Fill plate copy gets its part's supports pasted below.
        if let Some(owner) = owner.filter(|o| !fills.contains_key(o)) {
            groups.entry(owner).or_default().push(*point);
        }
    }
    // Per part: its columns, and its trees' other contacts in `extra`.
    let mut built: std::collections::BTreeMap<
        sc_scene::NodeId,
        (std::ops::Range<usize>, std::ops::Range<usize>),
    > = std::collections::BTreeMap::new();
    let mut merged = SupportStructure::default();
    // Each column's own contact goes at the column's index in `points`
    // ([`append_structure`] labels column i, and records its part, from
    // `points[i]`); the trees' other contacts go after all of them. Appended
    // part by part, the first part's tree contacts took the second part's
    // first column indices, so its supports said they held the first part.
    let mut extra: Vec<SupportPoint> = Vec::new();
    let mut rafts = Vec::new();
    // Each part's lattice raft target, for its fill copies.
    let mut targets: std::collections::BTreeMap<sc_scene::NodeId, f64> = Default::default();
    // Columns are checked against every model on the plate, so one standing
    // under another model lands on it instead of drilling through it.
    let plate_index = match cache.plate.get() {
        Some(index) => index.clone(),
        None => {
            let Some(all_models) = scene.merge_meshes().map_err(SupportError::Scene)? else {
                return Ok((merged, rafts));
            };
            let index = std::rc::Rc::new(ModelIndex::new(&all_models)?);
            let _ = cache.plate.set(index.clone());
            index
        }
    };
    for (owner, mut points) in groups {
        // Raster completion can still find an island on a "direct" model
        // (sub-pixel neck); support it from the plate like an anchored one.
        let place = placements.get(&owner).copied().unwrap_or(Placement::Lifted);
        let mut own = part_settings(settings, parts, owner);
        own.raft = settings.raft && place == Placement::Lifted;
        let floor = if own.raft { own.raft_thickness_mm } else { 0.0 };
        points.retain(|p| f64::from(p.position[2]) > floor + own.lowest_contact_mm());
        if points.is_empty() {
            continue;
        }
        let cached = cache.own.borrow().get(&owner).cloned();
        let own_index = match cached {
            Some(index) => index,
            None => {
                let model =
                    sc_scene::bake_leaf_to_world(scene, owner).map_err(SupportError::Scene)?;
                // A plate of this one model: the plate's index holds the same
                // triangles in the same order, bit for bit, so its trees are
                // the ones this model's would be; used instead of building
                // them again (the maintainer: Auto prepare as fast as PreForm).
                let same = |plate: &&std::rc::Rc<ModelIndex>| {
                    triangles(&model).is_ok_and(|tris| {
                        tris.len() == plate.tris.len()
                            && tris.iter().zip(&plate.tris).all(|(a, b)| {
                                (0..3).all(|k| a[k].coords().map(f32::to_bits) == b[k].coords().map(f32::to_bits))
                            })
                    })
                };
                let index = match cache.plate.get().filter(same) {
                    Some(plate) => plate.clone(),
                    None => std::rc::Rc::new(ModelIndex::new(&model)?),
                };
                cache.own.borrow_mut().insert(owner, index.clone());
                index
            }
        };
        let plate = profile.map(|profile| {
            let volume = profile.build_volume();
            [volume.x_mm() / 2.0, volume.y_mm() / 2.0]
        });
        let mut structure = build_supports_indexed(
            &plate_index,
            Some(&own_index),
            &points,
            tips,
            &own,
            tolerance,
            plate,
        )?;
        if let Some(profile) = profile {
            let volume = profile.build_volume();
            keep_bases_on_plate(
                &mut structure.columns,
                [volume.x_mm() / 2.0, volume.y_mm() / 2.0],
                &own,
            );
        }
        // Columns and contacts are counted apart: a tree has fewer columns
        // than contacts, and copies took the next part's columns (R84).
        let leading = structure.columns.len().min(structure.points.len());
        built.insert(
            owner,
            (
                merged.columns.len()..merged.columns.len() + structure.columns.len(),
                extra.len()..extra.len() + structure.points.len() - leading,
            ),
        );
        let feet = raft_feet(&structure.columns, floor);
        let target = structure.raft_target_mm2;
        targets.insert(owner, target);
        merged.columns.extend(structure.columns);
        merged.points.extend(structure.points[..leading].iter().copied());
        extra.extend(structure.points[leading..].iter().copied());
        merged.paths.extend(structure.paths);
        if let Some(raft) = structure.raft {
            let raft = match profile {
                Some(profile) if !feet.is_empty() => {
                    let volume = profile.build_volume();
                    make_raft(
                        &feet,
                        &own,
                        Some([volume.x_mm() / 2.0, volume.y_mm() / 2.0]),
                        target,
                    )?
                }
                _ => raft,
            };
            rafts.push((owner, raft));
        }
    }
    // Fill plate copies: the part's columns, moved onto each copy (Sleptic:
    // work a filled plate's part out once and copy the result). Each copy's
    // raft is its own footprint, so it still stays on the plate.
    for (copy, (part, place)) in &fills {
        let Some((columns, others)) = built.get(part).cloned() else {
            continue;
        };
        let shift = |p: SupportPoint| place.point(p);
        let first_column = merged.columns.len();
        for k in columns {
            let mut column = merged.columns[k].clone();
            place.mesh(&mut column);
            merged.columns.push(column);
            if let Some(&own) = merged.points.get(k) {
                merged.points.push(shift(own));
            }
        }
        let moved: Vec<SupportPoint> = others.map(|k| shift(extra[k])).collect();
        extra.extend(moved);
        let copy_feet = raft_feet(
            &merged.columns[first_column..],
            if settings.raft {
                settings.raft_thickness_mm
            } else {
                0.0
            },
        );
        if let Some(raft) = rafts
            .iter()
            .find(|(o, _)| o == part)
            .map(|(_, r)| r.clone())
        {
            let mut own = *settings;
            own.raft = true;
            let raft = match profile {
                Some(profile) if !copy_feet.is_empty() => {
                    let volume = profile.build_volume();
                    make_raft(
                        &copy_feet,
                        &own,
                        Some([volume.x_mm() / 2.0, volume.y_mm() / 2.0]),
                        targets.get(part).copied().unwrap_or(0.0),
                    )?
                }
                _ => {
                    // On the plate whatever the copy's height.
                    let mut raft = raft;
                    let heights: Vec<f32> = raft.vertices.iter().map(|v| v[2]).collect();
                    place.mesh(&mut raft);
                    for (v, was) in raft.vertices.iter_mut().zip(&heights) {
                        *v = Vertex::new([v[0], v[1], *was]);
                    }
                    raft
                }
            };
            rafts.push((*copy, raft));
        }
    }
    merged.points.extend(extra);
    merged.raft = merge_meshes(rafts.iter().map(|(_, m)| m));
    Ok((merged, rafts))
}

/// Moves the base of each column standing on the plate inward until it is
/// on the plate (`half`: plate half width and depth, scene XY is
/// plate-centred). A part as deep as the plate had 4 mm base pads under
/// overhangs at its edges reaching 1.3 mm past it (Sleptic's motor mount: red
/// walls after Auto prepare). Only the base and the trunk's foot move (the
/// shaft leans a little); the contact stays where it is. Whatever is still
/// past the edge (a wide shaft right at the part's edge) is cut flat at it,
/// as the printer's screen would: nothing cures past the plate.
fn keep_bases_on_plate(columns: &mut [IndexedMesh], half: [f64; 2], settings: &SupportSettings) {
    // The base pad, and a tree trunk's foot and branch roots, all sit at or
    // below the base top (plus the trunk's 0.1 mm collar).
    let top = settings.base_height_mm + 0.1 + 1e-3;
    for column in columns {
        let low = || column.vertices.iter().filter(|v| f64::from(v[2]) <= top);
        let on_plate = column
            .vertices
            .iter()
            .map(|v| f64::from(v[2]))
            .fold(f64::INFINITY, f64::min)
            <= 1e-3;
        let mut shift = [0.0f64; 2];
        for axis in (0..2).filter(|_| on_plate) {
            let lo = low()
                .map(|v| f64::from(v[axis]))
                .fold(f64::INFINITY, f64::min);
            let hi = low()
                .map(|v| f64::from(v[axis]))
                .fold(f64::NEG_INFINITY, f64::max);
            if hi - lo > 2.0 * half[axis] {
                continue;
            }
            if lo < -half[axis] {
                shift[axis] = -half[axis] - lo;
            } else if hi > half[axis] {
                shift[axis] = half[axis] - hi;
            }
        }
        // Past the plate by more than a base: the column itself is off the
        // plate, which moving its foot does not fix.
        if shift.iter().any(|d| d.abs() > settings.base_diameter_mm) {
            shift = [0.0, 0.0];
        }
        let off = |v: &Vertex| (0..2).any(|axis| f64::from(v[axis]).abs() > half[axis]);
        if shift == [0.0, 0.0] && !column.vertices.iter().any(off) {
            continue;
        }
        let vertices = column
            .vertices
            .iter()
            .map(|v| {
                let d = if f64::from(v[2]) <= top {
                    shift
                } else {
                    [0.0, 0.0]
                };
                Vertex::new([
                    (f64::from(v[0]) + d[0]).clamp(-half[0], half[0]) as f32,
                    (f64::from(v[1]) + d[1]).clamp(-half[1], half[1]) as f32,
                    v[2],
                ])
            })
            .collect();
        let faces = column
            .faces
            .iter()
            .map(|f| f.vertices.map(|i| i.get()))
            .collect();
        // Leaning faces get fresh normals.
        if let Ok(moved) = recompute_mesh(vertices, faces) {
            *column = moved;
        }
    }
}

/// Where a copy is from its part: turned about the build axis (`turn`, its
/// cosine and sine) and moved (`offset`), world point `p` of the part being
/// `turn * p + offset` on the copy. A copy that is only moved has the turn
/// `[1, 0]`, and is moved with the same arithmetic as before turns were
/// allowed ([`Self::moved_only`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CopyPlace {
    /// Cosine and sine of the turn about the build axis.
    pub turn: [f64; 2],
    /// The move after the turn, mm.
    pub offset: [f64; 3],
}

impl CopyPlace {
    /// Moved by `offset`, not turned.
    pub fn shift(offset: [f64; 3]) -> Self {
        Self { turn: [1.0, 0.0], offset }
    }

    /// Only moved, not turned.
    pub fn moved_only(&self) -> bool {
        self.turn == [1.0, 0.0]
    }

    /// Part point -> copy point.
    pub fn apply(&self, p: [f64; 3]) -> [f64; 3] {
        let [c, s] = self.turn;
        [c * p[0] - s * p[1] + self.offset[0], s * p[0] + c * p[1] + self.offset[1], p[2] + self.offset[2]]
    }

    /// Copy point -> part point.
    pub fn undo(&self, p: [f64; 3]) -> [f64; 3] {
        let [c, s] = self.turn;
        let (x, y) = (p[0] - self.offset[0], p[1] - self.offset[1]);
        [c * x + s * y, -s * x + c * y, p[2] - self.offset[2]]
    }

    /// A part direction on the copy.
    pub fn turn_vector(&self, n: [f64; 3]) -> [f64; 3] {
        let [c, s] = self.turn;
        [c * n[0] - s * n[1], s * n[0] + c * n[1], n[2]]
    }

    /// A support point of the part on the copy.
    fn point(&self, mut p: SupportPoint) -> SupportPoint {
        if self.moved_only() {
            for (axis, offset) in self.offset.iter().enumerate() {
                p.position[axis] += *offset as f32;
            }
            return p;
        }
        p.position = self.apply(p.position.map(f64::from)).map(|v| v as f32);
        p.normal = self.turn_vector(p.normal.map(f64::from)).map(|v| v as f32);
        p
    }

    /// A support mesh of the part on the copy.
    fn mesh(&self, mesh: &mut IndexedMesh) {
        let d = self.offset;
        if self.moved_only() {
            for v in &mut mesh.vertices {
                *v = Vertex::new([v[0] + d[0] as f32, v[1] + d[1] as f32, v[2] + d[2] as f32]);
            }
            return;
        }
        for v in &mut mesh.vertices {
            let p = self.apply(v.coords().map(f64::from));
            *v = Vertex::new(p.map(|c| c as f32));
        }
        for f in &mut mesh.faces {
            f.normal = sc_mesh_core::Normal::new(self.turn_vector(f.normal.coords().map(f64::from)).map(|c| c as f32));
        }
    }
}

/// Fill plate copies (tagged by Fill plate, see `FILL_COPY_TAG` in the GUI):
/// copy -> (the part it copies, where the copy is from it). Only a copy that
/// still has its part's mesh, scale and tilt counts: moved, or turned about
/// the build axis too (a row Fill plate turns a quarter; Sleptic: those were
/// planned on their own and held by other supports than the rest). One the
/// user has tilted or scaled since is supported on its own.
pub fn fill_copies(
    scene: &sc_scene::Scene,
) -> std::collections::BTreeMap<sc_scene::NodeId, (sc_scene::NodeId, CopyPlace)> {
    use sc_mesh_core::transform::Transform3D;
    let mut out = std::collections::BTreeMap::new();
    let Ok(leaves) = scene.reachable_leaves(
        sc_scene::CsgPolicy::Descend,
        sc_scene::ReferencePolicy::Skip,
    ) else {
        return out;
    };
    let pose = |id: sc_scene::NodeId| {
        let mesh = std::sync::Arc::as_ptr(scene.leaf_mesh_arc(id)?) as usize;
        Some(match scene.world_transform_of(id).ok()? {
            Transform3D::Affine(a) => (mesh, *a.linear(), *a.translation()),
            Transform3D::Identity => (
                mesh,
                [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                [0.0; 3],
            ),
        })
    };
    for &copy in &leaves {
        let Some(part) = scene
            .node(copy)
            .and_then(|n| n.meta.as_ref())
            .and_then(|m| m.comment.as_deref())
            .and_then(|c| c.lines().find_map(|l| l.strip_prefix("sc-fill-copy-of = ")))
            .and_then(|v| v.trim().parse::<u32>().ok())
            .and_then(|n| {
                leaves
                    .iter()
                    .copied()
                    .find(|id| id.get() == n && *id != copy)
            })
        else {
            continue;
        };
        let (Some((m1, l1, t1)), Some((m2, l2, t2))) = (pose(part), pose(copy)) else {
            continue;
        };
        if m1 != m2 {
            continue;
        }
        if (0..3).all(|r| (0..3).all(|c| (l1[r][c] - l2[r][c]).abs() < 1e-9)) {
            out.insert(copy, (part, CopyPlace::shift([t2[0] - t1[0], t2[1] - t1[1], t2[2] - t1[2]])));
            continue;
        }
        // Turned about the build axis: rows x and y of the copy's linear part
        // are the part's turned, row z is the same.
        let norm: f64 = (0..3).map(|j| l1[0][j] * l1[0][j] + l1[1][j] * l1[1][j]).sum();
        if norm <= 0.0 {
            continue;
        }
        let c = (0..3).map(|j| l2[0][j] * l1[0][j] + l2[1][j] * l1[1][j]).sum::<f64>() / norm;
        let s = (0..3).map(|j| l2[1][j] * l1[0][j] - l2[0][j] * l1[1][j]).sum::<f64>() / norm;
        let unit = ((c * c + s * s) - 1.0).abs() < 1e-9;
        let same = (0..3).all(|j| {
            (l2[0][j] - (c * l1[0][j] - s * l1[1][j])).abs() < 1e-9
                && (l2[1][j] - (s * l1[0][j] + c * l1[1][j])).abs() < 1e-9
                && (l2[2][j] - l1[2][j]).abs() < 1e-9
        });
        if unit && same {
            let offset = [t2[0] - (c * t1[0] - s * t1[1]), t2[1] - (s * t1[0] + c * t1[1]), t2[2] - t1[2]];
            out.insert(copy, (part, CopyPlace { turn: [c, s], offset }));
        }
    }
    out
}

/// Per model, the offsets to its identical copies: models with the same
/// mesh, turn and scale, placed the same way.
fn identical_copies(
    scene: &sc_scene::Scene,
    placements: &Placements,
) -> std::collections::BTreeMap<sc_scene::NodeId, Vec<[f64; 3]>> {
    use sc_mesh_core::transform::Transform3D;
    let pose = |id: sc_scene::NodeId| {
        let mesh = std::sync::Arc::as_ptr(scene.leaf_mesh_arc(id)?) as usize;
        Some(match scene.world_transform_of(id).ok()? {
            Transform3D::Affine(a) => (mesh, *a.linear(), *a.translation()),
            Transform3D::Identity => (
                mesh,
                [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
                [0.0; 3],
            ),
        })
    };
    let poses: Vec<_> = placements
        .iter()
        .filter_map(|(&id, &place)| Some((id, place, pose(id)?)))
        .collect();
    let mut out = std::collections::BTreeMap::new();
    for (id, place, (mesh, linear, t)) in &poses {
        let offsets: Vec<[f64; 3]> = poses
            .iter()
            .filter(|(other, other_place, (other_mesh, other_linear, _))| {
                other != id
                    && other_place == place
                    && other_mesh == mesh
                    && (0..3)
                        .all(|r| (0..3).all(|c| (linear[r][c] - other_linear[r][c]).abs() < 1e-9))
            })
            .map(|(_, _, (_, _, u))| [u[0] - t[0], u[1] - t[1], u[2] - t[2]])
            .collect();
        if !offsets.is_empty() {
            out.insert(*id, offsets);
        }
    }
    out
}

/// `scene` without the Fill plate copies and the supports they own: the
/// island checks look at each filled part once, not at every copy.
fn without_copies(
    scene: &sc_scene::Scene,
    fills: &std::collections::BTreeMap<sc_scene::NodeId, (sc_scene::NodeId, CopyPlace)>,
) -> Result<sc_scene::Scene, SupportError> {
    if fills.is_empty() {
        return Ok(scene.clone());
    }
    let mut out = scene.clone();
    let leaves = scene
        .reachable_leaves(
            sc_scene::CsgPolicy::Descend,
            sc_scene::ReferencePolicy::Skip,
        )
        .map_err(SupportError::Scene)?;
    for id in leaves.into_iter().rev() {
        let owner = scene
            .node(id)
            .and_then(|n| n.meta.as_ref())
            .and_then(|m| m.comment.as_deref())
            .filter(|c| c.starts_with("sc-generated-support"))
            .and_then(|c| c.lines().find_map(|l| l.strip_prefix("owner = ")))
            .and_then(|v| v.trim().parse::<u32>().ok());
        let copy =
            fills.contains_key(&id) || owner.is_some_and(|o| fills.keys().any(|k| k.get() == o));
        if copy {
            out.remove_leaf(id).map_err(SupportError::Scene)?;
        }
    }
    Ok(out)
}

/// Several closed meshes as one mesh (shells stay separate).
pub(crate) fn merge_meshes<'a>(meshes: impl Iterator<Item = &'a IndexedMesh>) -> Option<IndexedMesh> {
    let mut vertices = Vec::new();
    let mut faces = Vec::new();
    for mesh in meshes {
        let offset = vertices.len() as u32;
        vertices.extend(mesh.vertices.iter().copied());
        faces.extend(mesh.faces.iter().map(|f| {
            IndexedTriangle::from_raw_indices(f.normal, f.vertices.map(|i| i.get() + offset))
        }));
    }
    (!faces.is_empty()).then(|| IndexedMesh::new(None, vertices, faces))
}

fn direct_on_grid(mesh: &IndexedMesh, profile: &sc_sl1cer::profile::SliceProfile) -> bool {
    let mut scene = sc_scene::Scene::new();
    let Ok(id) = scene.add_leaf(
        None,
        sc_mesh_core::transform::Transform3D::Identity,
        sc_scene::LeafPayload::Mesh(std::sync::Arc::new(mesh.clone())),
    ) else {
        return false;
    };
    if scene.add_root(id).is_err() {
        return false;
    }
    let Ok(sc_sl1cer::SliceOutcome::Completed(leaves)) = sc_sl1cer::api::slice_scene_with_fallback(
        &scene,
        profile,
        &sc_sl1cer::CancelToken::new(),
        |_| {},
        true,
    ) else {
        return false;
    };
    let Ok(stack) =
        sc_sl1cer::contour::merge_stacks(leaves.into_iter().map(|l| l.into_stack()).collect())
    else {
        return false;
    };
    sc_print_job::find_islands(&stack, profile).is_empty()
}

/// `force_lift`: models lifted onto supports whatever their placement check
/// says (their islands sit too low to support where they stand).
fn lifted_scene(
    source: &sc_scene::Scene,
    settings: &SupportSettings,
    profile: Option<&sc_sl1cer::profile::SliceProfile>,
    force_lift: &std::collections::BTreeSet<sc_scene::NodeId>,
) -> Result<(sc_scene::Scene, Placements), SupportError> {
    use sc_mesh_core::transform::{AffineTransform3D, Transform3D};

    settings.validate().map_err(SupportError::Settings)?;
    let mut scene = source.clone();
    let mut placements = Placements::new();
    let lift = Transform3D::Affine(AffineTransform3D::from_translation([
        0.0,
        0.0,
        settings.lift_mm,
    ]));
    let fills = fill_copies(source);
    let mut roots = source
        .reachable_leaves(
            sc_scene::CsgPolicy::Descend,
            sc_scene::ReferencePolicy::Skip,
        )
        .map_err(SupportError::Scene)?;
    // Parts first, so each Fill plate copy takes its part's placement
    // instead of repeating the check (it slices the part on a profile).
    roots.sort_by_key(|id| fills.contains_key(id));
    for root in &roots {
        // Direct and flat-based models stay at their real Z; only models
        // with no usable base are lifted onto supports and a raft.
        let place = match fills.get(root).and_then(|(part, _)| placements.get(part)) {
            Some(&place) => place,
            None if force_lift.contains(root) => Placement::Lifted,
            None => {
                let mesh =
                    sc_scene::bake_leaf_to_world(source, *root).map_err(SupportError::Scene)?;
                placement(&mesh, settings, profile)
            }
        };
        placements.insert(*root, place);
        if place != Placement::Lifted {
            continue;
        }
        let current = source
            .node(*root)
            .ok_or(SupportError::InvalidMesh)?
            .local_transform;
        let world = source
            .world_transform_of(*root)
            .map_err(SupportError::Scene)?;
        let parent = world.compose(&current.inverse().map_err(|_| SupportError::InvalidMesh)?);
        let after = parent
            .inverse()
            .map_err(|_| SupportError::InvalidMesh)?
            .compose(&lift)
            .compose(&world);
        scene
            .set_local_transform(*root, after)
            .map_err(SupportError::Scene)?;
    }
    Ok((scene, placements))
}

fn small_support(mesh: &IndexedMesh, settings: &SupportSettings) -> bool {
    let lo = mesh
        .vertices
        .iter()
        .map(|v| v[2])
        .fold(f32::INFINITY, f32::min);
    let hi = mesh
        .vertices
        .iter()
        .map(|v| v[2])
        .fold(f32::NEG_INFINITY, f32::max);
    f64::from(hi - lo) < settings.base_height_mm + settings.tip_length_mm
}

fn append_structure(
    scene: &mut sc_scene::Scene,
    structure: &SupportStructure,
    rafts: &[(sc_scene::NodeId, IndexedMesh)],
    placements: &Placements,
    settings: &SupportSettings,
) -> Result<(), SupportError> {
    use sc_mesh_core::transform::Transform3D;
    use sc_scene::LeafPayload;
    use std::sync::Arc;
    let owners = support_owners(scene, &structure.points);
    // Removal lowers a model by the lift recorded on its supports: anchored
    // models were never lifted, so they record 0.
    let lift_of = |owner: Option<sc_scene::NodeId>| {
        if owner.and_then(|o| placements.get(&o)) == Some(&Placement::Lifted) {
            settings.lift_mm
        } else {
            0.0
        }
    };
    for (index, mesh) in structure.columns.iter().enumerate() {
        let point = structure.points[index];
        let meta = sc_scene::node::SceneMetadata {
            name: Some(format!("Support {}", index + 1)),
            comment: Some(format!(
                "sc-generated-support\nposition = {:?}\nnormal = {:?}\nlift_mm = {}\nowner = {}\nsmall = {}\n",
                point.position,
                point.normal,
                lift_of(owners[index]),
                owners[index].map_or(0, |id| id.get()),
                small_support(mesh, settings)
            )),
        };
        let leaf = scene
            .add_leaf(
                Some(meta),
                Transform3D::Identity,
                LeafPayload::Mesh(Arc::new(mesh.clone())),
            )
            .map_err(SupportError::Scene)?;
        scene.add_root(leaf).map_err(SupportError::Scene)?;
    }
    for (owner, raft) in rafts {
        let meta = sc_scene::SceneMetadata {
            name: Some("Support raft".into()),
            // The model's lift is recorded on its columns (3MF projects keep
            // only the owner on rafts).
            comment: Some(format!(
                "sc-generated-support-raft\nowner = {}\n",
                owner.get()
            )),
        };
        let leaf = scene
            .add_leaf(
                Some(meta),
                Transform3D::Identity,
                LeafPayload::Mesh(Arc::new(raft.clone())),
            )
            .map_err(SupportError::Scene)?;
        scene.add_root(leaf).map_err(SupportError::Scene)?;
    }
    Ok(())
}

/// Generate geometric supports, then complete raster islands with spaced seeds.
/// A final unrestricted safety pass retains mandatory coverage. The resolved grid is retained; its layer count is extended if a
/// geometric direct pose needs lift after raster verification. The returned islands
/// are the final verification result; callers must not assume convergence.
pub fn auto_supported_scene(
    source: &sc_scene::Scene,
    settings: &SupportSettings,
    profile: &sc_sl1cer::profile::SliceProfile,
) -> Result<(sc_scene::Scene, SupportStructure, Vec<sc_print_job::Island>), SupportError> {
    let (scene, structure, analysis) = auto_supported_scene_analyzed(source, settings, profile)?;
    Ok((scene, structure, analysis.islands))
}

/// Like [`auto_supported_scene`], retaining the final raster analysis so callers
/// can report islands and estimate volume without rasterizing the same scene again.
/// The same grid must be used for final export, with the layer count derived
/// from the returned scene if raster verification required an additional lift.
pub fn auto_supported_scene_analyzed(
    source: &sc_scene::Scene,
    settings: &SupportSettings,
    profile: &sc_sl1cer::profile::SliceProfile,
) -> Result<
    (
        sc_scene::Scene,
        SupportStructure,
        sc_print_job::LayerAnalysis,
    ),
    SupportError,
> {
    auto_supported_scene_analyzed_with_fallback(source, settings, profile, false)
}

/// Retain support-completion analysis while optionally recovering non-manifold leaves.
pub fn auto_supported_scene_analyzed_with_fallback(
    source: &sc_scene::Scene,
    settings: &SupportSettings,
    profile: &sc_sl1cer::profile::SliceProfile,
    allow_tolerant: bool,
) -> Result<
    (
        sc_scene::Scene,
        SupportStructure,
        sc_print_job::LayerAnalysis,
    ),
    SupportError,
> {
    auto_supported_parts_analyzed_with_fallback(source, settings, &PartSettings::new(), profile, allow_tolerant)
}

/// [`auto_supported_scene_analyzed_with_fallback`] with each listed part's
/// columns built to its own tuned settings (R343, Auto prepare).
pub fn auto_supported_parts_analyzed_with_fallback(
    source: &sc_scene::Scene,
    settings: &SupportSettings,
    parts: &PartSettings,
    profile: &sc_sl1cer::profile::SliceProfile,
    allow_tolerant: bool,
) -> Result<
    (
        sc_scene::Scene,
        SupportStructure,
        sc_print_job::LayerAnalysis,
    ),
    SupportError,
> {
    // Islands are found with the same overhang angle the contacts use.
    let profile = &profile
        .clone()
        .with_support_overhang_angle(settings.overhang_angle_deg);
    // A part standing on the plate whose islands sit below the shortest
    // column it could have there kept them unsupported (Sleptic's priority
    // one: the part must be held; a drone camera mount was left with two).
    // Such parts are lifted onto supports and a raft, and the plate is
    // supported again.
    let mut low = std::collections::BTreeSet::new();
    if let Some(mode) = settings.planned {
        let first = planned_pass(source, settings, parts, profile, allow_tolerant, &Default::default(), &mut low, mode)?;
        if low.is_empty() {
            return Ok(first);
        }
        return planned_pass(source, settings, parts, profile, allow_tolerant, &low, &mut Default::default(), mode);
    }
    let first = auto_supported_pass(
        source,
        settings,
        parts,
        profile,
        allow_tolerant,
        &Default::default(),
        &mut low,
    )?;
    if low.is_empty() {
        return Ok(first);
    }
    auto_supported_pass(
        source,
        settings,
        parts,
        profile,
        allow_tolerant,
        &low,
        &mut Default::default(),
    )
}

fn auto_supported_pass(
    source: &sc_scene::Scene,
    settings: &SupportSettings,
    parts: &PartSettings,
    profile: &sc_sl1cer::profile::SliceProfile,
    allow_tolerant: bool,
    lift: &std::collections::BTreeSet<sc_scene::NodeId>,
    low: &mut std::collections::BTreeSet<sc_scene::NodeId>,
) -> Result<
    (
        sc_scene::Scene,
        SupportStructure,
        sc_print_job::LayerAnalysis,
    ),
    SupportError,
> {
    let (base, placements) = lifted_scene(source, settings, Some(profile), lift)?;
    let has_models = !placements.is_empty();
    let fills = fill_copies(&base);
    // The models' search structures, built once for every pass below.
    let cache = IndexCache::default();
    let (mut scene, mut structure) =
        geometric_supported_lifted(base.clone(), &placements, settings, parts, Some(profile), &cache)?;
    // A subpixel neck can fail raster verification after geometric planning.
    // Keep its resolved grid and extend the layer count to cover the required
    // lift; application exports derive their final schedule from the result.
    // Supports are worked out on uniform layers at the print's own height,
    // variable layers (R282) included: what holds a part does not depend
    // on its thin layers.
    let schedule = profile.layer_schedule();
    let (layer_height, first_height) = (schedule.nominal_height_mm(), schedule.first_layer_height_mm());
    let height = base
        .aabb()
        .map_err(SupportError::Scene)?
        .map_or(0.0, |bb| f64::from(bb.max()[2]));
    let needed = crate::projection::total_layers_for_height(height, layer_height, first_height)
        .map_err(|e| SupportError::Slice(e.to_string()))?;
    let uniform = matches!(schedule, sc_sl1cer::profile::LayerSchedule::Uniform(_));
    let extended;
    let profile = if !uniform || needed.get() > schedule.total_layers() {
        extended = sc_sl1cer::profile::SliceProfile::new(
            *profile.build_volume(),
            *profile.pixel_resolution(),
            sc_sl1cer::profile::LayerSchedule::uniform(layer_height, first_height, needed.get())
            .map_err(|e| SupportError::Slice(format!("{e:?}")))?,
            profile.mirror(),
            profile.aa_level(),
            profile.packing_mode(),
        )
        .with_accuracy(profile.accuracy())
        .with_calibration(profile.calibration())
        .with_support_overhang_angle(profile.support_overhang_angle_deg());
        &extended
    } else {
        profile
    };
    let b = profile.build_volume();
    let map = sc_sl1cer::raster::pixel_map::PixelMap::new(
        b.x(),
        b.y(),
        *profile.pixel_resolution(),
        profile.mirror(),
    );
    // Each model is checked for raster islands with its own corner on the
    // pixel grid (a nudge under one pixel), so a part rasterises the same
    // wherever it sits and copies of it come out the same on their own; a
    // plate position half a pixel over used to add or drop an island (Sleptic:
    // identical arranged parts got different supports). Contacts found are
    // moved back by the same nudge. Fill plate copies are left out of these
    // checks: they get their part's supports.
    let mut shifts = pixel_alignment(&base, &placements, &map)?;
    // The nudges only keep identical copies alike; with none on the plate
    // they only cost a second full slice (a part with no supports took
    // 6 s, half of it this pass).
    if identical_copies(&without_copies(&base, &fills)?, &placements).is_empty() {
        shifts.clear();
    }
    let mut aligned_base = without_copies(&shifted_scene(&base, &shifts)?, &fills)?;
    const COMPLETION_PASSES: usize = 12;
    // R327: a pass whose new contacts could not all be built can leave the
    // supports exactly as they were; slicing them again finds the same
    // islands (a Goblin ran all 12 passes on 7 islands, 5 of its 14 s).
    let mut stalled = false;
    for pass in 0..=COMPLETION_PASSES {
        let aligned = without_copies(&shifted_scene(&scene, &shifts)?, &fills)?;
        let (stack, analysis) = analyze(&aligned, profile, allow_tolerant)?;
        let done = analysis.islands.is_empty() || pass == COMPLETION_PASSES || !has_models || stalled;
        if done {
            // Then one safety check at the parts' real positions: a contact
            // moved back by its nudge can leave a pixel island beside it.
            if !shifts.is_empty() && pass < COMPLETION_PASSES && has_models {
                shifts.clear();
                aligned_base = without_copies(&base, &fills)?;
                continue;
            }
            return Ok(report(
                scene,
                structure,
                analysis,
                &shifts,
                &fills,
                profile,
                allow_tolerant,
            )?);
        }
        let mut contacts = structure.points.clone();
        // An island too low for a column (inside the raft/base/tip zone) cannot
        // be supported: it stays a reported island instead of failing the whole
        // job. A model hanging past the plate edge produces these where the
        // raster clips it (vice grips: islands at x = +/-96 mm).
        let lowest = settings.lowest_contact_mm();
        let before = contacts.len();
        // Complete the earliest spaced seeds, then re-slice. Adding every
        // future-layer island in one batch creates redundant pins: supporting
        // an early seed often connects those later regions through the model.
        let mut completion_seeds: Vec<[f32; 3]> = Vec::new();
        for island in &analysis.islands {
            let p = map.pixel_to_mm(island.contact_px);
            let z = stack.layers()[island.layer].z_mm();
            let mut position = [p.x as f32, p.y as f32, z as f32];
            // An island thinner than a pixel lights a pixel whose centre is
            // off the part: no model owned the contact, no column was built,
            // and the same pixel came back every pass (a drone camera mount
            // kept two islands). Move it onto the part.
            if support_owners(
                &aligned_base,
                &[SupportPoint {
                    position,
                    normal: [0.0, 0.0, -1.0],
                }],
            )[0]
            .is_none()
                && let Some(on) = snap_onto_model(&aligned_base, position)
            {
                position = on;
            }
            if z <= lowest {
                // Too low for a column under a part on the plate: note the
                // part so the plate is redone with it lifted.
                let point = SupportPoint {
                    position,
                    normal: [0.0, 0.0, -1.0],
                };
                if let Some(owner) = support_owners(&aligned_base, &[point])[0]
                    && placements.get(&owner) != Some(&Placement::Lifted)
                {
                    low.insert(owner);
                }
                continue;
            }
            let spacing = (pass + 1 < COMPLETION_PASSES).then_some(settings.spacing_mm);
            if !new_completion_contact(&contacts[..before], &completion_seeds, position, spacing) {
                continue;
            }
            completion_seeds.push(position);
            contacts.push(SupportPoint {
                position,
                normal: [0.0, 0.0, -1.0],
            });
        }
        if contacts.len() == before {
            return Ok(report(
                scene,
                structure,
                analysis,
                &shifts,
                &fills,
                profile,
                allow_tolerant,
            )?);
        }
        // An island on one part is on every identical copy of it: the
        // raster saw it on one copy only because their positions round a
        // couple of microns differently (six arranged copies, one got an
        // extra contact). Each copy gets the contact at the same spot.
        let copies = identical_copies(&aligned_base, &placements);
        if !copies.is_empty() {
            let found = contacts[before..].to_vec();
            for (point, owner) in found.iter().zip(support_owners(&aligned_base, &found)) {
                for d in owner.and_then(|o| copies.get(&o)).into_iter().flatten() {
                    let mut copy = *point;
                    for (axis, offset) in d.iter().enumerate() {
                        copy.position[axis] += *offset as f32;
                    }
                    let near = |q: &SupportPoint| {
                        (0..3)
                            .map(|a| f64::from(q.position[a] - copy.position[a]).powi(2))
                            .sum::<f64>()
                            < 0.05f64.powi(2)
                    };
                    if !contacts.iter().any(near) {
                        contacts.push(copy);
                    }
                }
            }
        }
        let owners = support_owners(&aligned_base, &contacts[before..]);
        for (point, owner) in contacts[before..].iter_mut().zip(owners) {
            if let Some(d) = owner.and_then(|o| shifts.get(&o)) {
                point.position[0] -= d[0];
                point.position[1] -= d[1];
            }
        }
        let grid = profile.layer_schedule();
        apply_painted_regions(&base, settings, &mut contacts)?;
        if settings.symmetric_supports {
            mirror_scene_contacts(&base, &mut contacts)?;
            apply_painted_regions(&base, settings, &mut contacts)?;
        }
        let (rebuilt, rafts) = build_per_model(
            &base,
            &placements,
            &contacts,
            &ContactTips::new(),
            settings,
            parts,
            grid.nominal_height_mm().max(grid.first_layer_height_mm()) + 1e-4,
            Some(profile),
            &cache,
        )?;
        let same = |a: &[SupportPoint], b: &[SupportPoint]| {
            a.len() == b.len() && a.iter().zip(b).all(|(p, q)| p.position == q.position)
        };
        stalled = same(&rebuilt.points, &structure.points);
        structure = rebuilt;
        scene = base.clone();
        append_structure(&mut scene, &structure, &rafts, &placements, settings)?;
    }
    unreachable!()
}

/// The uniform layers the support passes slice on: the print's own height
/// (variable layers included, R282: what holds a part does not depend on its
/// thin layers), enough of them for everything on `base`.
fn support_profile(
    base: &sc_scene::Scene,
    profile: &sc_sl1cer::profile::SliceProfile,
) -> Result<sc_sl1cer::profile::SliceProfile, SupportError> {
    let schedule = profile.layer_schedule();
    let (layer_height, first_height) = (schedule.nominal_height_mm(), schedule.first_layer_height_mm());
    let height = base
        .aabb()
        .map_err(SupportError::Scene)?
        .map_or(0.0, |bb| f64::from(bb.max()[2]));
    let needed = crate::projection::total_layers_for_height(height, layer_height, first_height)
        .map_err(|e| SupportError::Slice(e.to_string()))?;
    let uniform = matches!(schedule, sc_sl1cer::profile::LayerSchedule::Uniform(_));
    if uniform && needed.get() <= schedule.total_layers() {
        return Ok(profile.clone());
    }
    Ok(sc_sl1cer::profile::SliceProfile::new(
        *profile.build_volume(),
        *profile.pixel_resolution(),
        sc_sl1cer::profile::LayerSchedule::uniform(layer_height, first_height, needed.get())
            .map_err(|e| SupportError::Slice(format!("{e:?}")))?,
        profile.mirror(),
        profile.aa_level(),
        profile.packing_mode(),
    )
    .with_accuracy(profile.accuracy())
    .with_calibration(profile.calibration())
    .with_support_overhang_angle(profile.support_overhang_angle_deg()))
}

/// A part's support settings with tips of `tip` mm: the tip's length and how
/// deep it sinks in follow its width as in [`choose_supports_for_mode`]
/// (never under two 50 um layers deep, R84).
fn with_tip(mut settings: SupportSettings, tip: f64) -> SupportSettings {
    let by_tip = (tip - 0.3) / 0.5;
    settings.tip_contact_diameter_mm = tip;
    // The lift must leave room for a shaft over the base and raft.
    let room = settings.lift_mm
        - settings.base_height_mm
        - if settings.raft { settings.raft_thickness_mm } else { 0.0 }
        - 0.5;
    settings.tip_length_mm = (1.5 + by_tip).max(1.2).min(room).max(settings.tip_length_mm.min(room));
    settings.contact_depth_mm = (0.1 + 0.1 * by_tip).max(0.1);
    settings.min_column_diameter_mm = settings.min_column_diameter_mm.max(tip);
    settings.shaft_diameter_mm = settings.shaft_diameter_mm.max(settings.min_column_diameter_mm);
    settings.max_column_diameter_mm = settings.max_column_diameter_mm.max(settings.shaft_diameter_mm);
    settings
}

/// For each model that is an identical copy of an earlier one on the plate
/// (same mesh, turn and scale, placed the same way): that model and the
/// offset from it.
fn copy_sources(
    scene: &sc_scene::Scene,
    placements: &Placements,
) -> std::collections::BTreeMap<sc_scene::NodeId, (sc_scene::NodeId, [f64; 3])> {
    use sc_mesh_core::transform::Transform3D;
    let pose = |id: sc_scene::NodeId| {
        let mesh = std::sync::Arc::as_ptr(scene.leaf_mesh_arc(id)?) as usize;
        Some(match scene.world_transform_of(id).ok()? {
            Transform3D::Affine(a) => (mesh, *a.linear(), *a.translation()),
            Transform3D::Identity => (mesh, [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], [0.0; 3]),
        })
    };
    let mut firsts: Vec<(sc_scene::NodeId, Placement, (usize, [[f64; 3]; 3], [f64; 3]))> = Vec::new();
    let mut out = std::collections::BTreeMap::new();
    for (&id, &place) in placements {
        let Some((mesh, linear, t)) = pose(id) else {
            continue;
        };
        let same = firsts.iter().find(|(_, p, (m, l, _))| {
            *p == place && *m == mesh && (0..3).all(|r| (0..3).all(|c| (linear[r][c] - l[r][c]).abs() < 1e-9))
        });
        match same {
            Some(&(first, _, (_, _, u))) => {
                out.insert(id, (first, [t[0] - u[0], t[1] - u[1], t[2] - u[2]]));
            }
            None => firsts.push((id, place, (mesh, linear, t))),
        }
    }
    out
}

/// How far a structure's supports reach into the models ([`support_clipping`]).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Clipping {
    /// The deepest any support goes past what its tips may sink, mm.
    pub deepest_mm: f64,
    /// Where, in scene coordinates.
    pub at: [f64; 3],
    /// Columns reaching more than [`CLIP_TOLERANCE_MM`] past it.
    pub columns: usize,
    /// At the deepest, how deep into the part, mm.
    pub depth_mm: f64,
    /// At the deepest, how far from the nearest tip's contact or foot, mm.
    pub from_tip_mm: f64,
    /// That contact's position inside the part (negative: outside), mm.
    pub contact_inside_mm: f64,
    /// The angle between that contact's normal and its face's, degrees.
    pub normal_off_deg: f64,
    /// The angle between that contact's normal and the face nearest the
    /// deepest point, degrees (large: another face, an inside corner).
    pub face_off_deg: f64,
    /// The angle between that contact's normal and the way from it to the
    /// deepest point, degrees (near 90: along its own surface).
    pub along_deg: f64,
    /// How far out along that contact's normal it is clear of the part, mm
    /// (2 when clear that far): small where a face is right below it.
    pub free_mm: f64,
    /// How close the part comes beside that contact, mm: the nearest of
    /// eight points 0.4 mm out along its surface and 0.1 mm off it
    /// (negative: inside the part).
    pub beside_mm: f64,
    /// Columns passing closer to a part than [`CROWD_GAP_MM`] away from
    /// their tips (R349): they cure into it.
    pub crowded: usize,
    /// The least gap between a part and a support away from its tips, mm
    /// (the column gap when none comes closer).
    pub least_gap_mm: f64,
    /// Where that is.
    pub gap_at: [f64; 3],
}

/// Whether `point`'s support keeps [`CROWD_GAP_MM`] from the parts past its
/// tip's cone (R349): in the planner's strict check (`islands` given), unless
/// it is one of the islands' contacts given the last resort there.
fn keeps_gap(islands: &Option<std::collections::HashSet<[u32; 3]>>, point: &SupportPoint) -> bool {
    islands.as_ref().is_some_and(|set| !set.contains(&point.position.map(f32::to_bits)))
}

/// How close a support may come to a part away from its tips' cones, mm
/// (R349): the planner's check and the builders' near the tips (shafts keep
/// [`COLUMN_GAP_MM`]); light bleeding past a lit pixel cures a support closer
/// than that into the part.
pub const CROWD_GAP_MM: f64 = 0.2;

/// The share of a tip's length from its contact where its cone may come down
/// to the part (R349): past it, the cone, its base and what it joins keep
/// [`CROWD_GAP_MM`].
pub(crate) const CONE_SHARE: f64 = 0.7;

/// How far past its allowance a support may reach before it counts as
/// clipping the part, mm ([`support_clipping`]).
pub const CLIP_TOLERANCE_MM: f64 = 0.03;

/// How far `structure`'s supports reach into the models of the supported
/// `scene`, past what their tips may sink (R348's measure of clipping, for
/// the prepare benchmark and tests): a tip's end sinks its contact depth
/// within its own radius of its axis (its contact's, or a column's foot's on
/// a part); anywhere else, any depth into a part is clipping. Corners and
/// points every 0.05 mm along each edge near a part are measured.
pub fn support_clipping(
    scene: &sc_scene::Scene,
    structure: &SupportStructure,
    settings: &SupportSettings,
) -> Result<Clipping, SupportError> {
    use glam::DVec3;
    use rayon::prelude::*;
    let mut models = Vec::new();
    for id in scene
        .reachable_leaves(sc_scene::CsgPolicy::Descend, sc_scene::ReferencePolicy::Skip)
        .map_err(SupportError::Scene)?
    {
        if scene
            .node(id)
            .and_then(|n| n.meta.as_ref())
            .and_then(|m| m.comment.as_deref())
            .is_some_and(|s| s.starts_with("sc-generated-support"))
        {
            continue;
        }
        if let Ok(mesh) = sc_scene::bake::bake_leaf_to_world(scene, id) {
            models.push(mesh);
        }
    }
    let Some(all) = merge_meshes(models.iter()) else {
        return Ok(Clipping::default());
    };
    let index = ModelIndex::new(&all)?;
    let solid = &index.solid;
    // The planner builds a contact without a tip of its own with the plan's.
    let base = match structure.plan_report() {
        Some(plan) if plan.tip_mm > 0.0 => tip_settings(settings, plan.tip_mm),
        _ => *settings,
    };
    // Each tip's buried end: its centre on the surface, depth, radius and
    // the way out of the part.
    let mut tips: Vec<(DVec3, f64, f64, DVec3)> = structure
        .points
        .iter()
        .map(|p| {
            let own = contact_settings(&base, &structure.contact_tips, p);
            let n = DVec3::from_array(p.normal.map(f64::from)).normalize_or(DVec3::NEG_Z);
            (DVec3::from_array(p.position.map(f64::from)), own.contact_depth_mm, own.tip_contact_diameter_mm / 2.0, n)
        })
        .collect();
    // Feet on a part: tips too.
    for foot in &structure.feet {
        let n = DVec3::from_array(foot.normal.map(f64::from)).normalize_or(DVec3::Z);
        tips.push((
            DVec3::from_array(foot.position.map(f64::from)),
            base.contact_depth_mm,
            base.tip_contact_diameter_mm / 2.0,
            n,
        ));
    }
    // Within a tip's own width of its axis, from the depth its end may
    // follow a curve down to ([`CONFORM_REACH_MM`]) up to as far out: its
    // own buried end.
    let allowed = |q: DVec3| {
        tips.iter()
            .filter(|(c, depth, radius, n)| {
                let along = (q - *c).dot(*n);
                let across = ((q - *c) - *n * along).length();
                across <= radius + 0.05 && along >= -(depth + CONFORM_REACH_MM + 0.05) && along <= CONFORM_REACH_MM + 0.05
            })
            .map(|(_, depth, _, _)| *depth)
            .fold(0.0, f64::max)
    };
    // Inside seen along +X and +Z both: a mesh with holes makes one ray's
    // answer wrong (two models had points in the air in front of a contact
    // counted 0.5 and 1.2 mm deep).
    let past = |q: DVec3| -> f64 {
        if !solid.near(q, 2.0) || !solid.inside(q) || !solid.inside_along(q, DVec3::Z) {
            return 0.0;
        }
        let mut depth = 2.0;
        solid.nearest(q, &mut depth);
        depth - allowed(q)
    };
    // Away from a tip's cone, a support keeps a gap from the parts: the cone
    // alone comes down to the part, and only on the way to its own contact
    // (its last 70% of a tip's length; past that, its base and what it joins
    // keep the gap: a pillar under a steep tip touched the surface it held).
    let tip_reach = base.tip_length_mm * 0.7;
    let near_a_tip = |q: DVec3| tips.iter().any(|(c, _, _, _)| (q - *c).length() <= tip_reach);
    let gap_of = |q: DVec3| -> f64 {
        let mut gap = COLUMN_GAP_MM;
        solid.nearest(q, &mut gap);
        gap
    };
    let measured: Vec<((f64, DVec3), (f64, DVec3))> = structure
        .columns
        .par_iter()
        .map(|column| {
            let corner = |i: u32| DVec3::from_array(column.vertices[i as usize].coords().map(f64::from));
            let mut worst = (0.0, DVec3::ZERO);
            let mut least = (COLUMN_GAP_MM, DVec3::ZERO);
            let mut seen = std::collections::HashSet::new();
            for face in &column.faces {
                let v = face.vertices.map(u32::from);
                for k in 0..3 {
                    let (i, j) = (v[k], v[(k + 1) % 3]);
                    if !seen.insert((i.min(j), i.max(j))) {
                        continue;
                    }
                    let (a, b) = (corner(i), corner(j));
                    let length = (b - a).length();
                    if !solid.near((a + b) / 2.0, length / 2.0 + COLUMN_GAP_MM) {
                        continue;
                    }
                    let steps = (length / 0.05).ceil().max(1.0) as usize;
                    for s in 0..=steps {
                        let q = a + (b - a) * (s as f64 / steps as f64);
                        let excess = past(q);
                        if excess > worst.0 {
                            worst = (excess, q);
                        }
                        if excess <= 0.0 && !near_a_tip(q) && !solid.inside(q) {
                            let gap = gap_of(q);
                            if gap < least.0 {
                                least = (gap, q);
                            }
                        }
                    }
                }
            }
            (worst, least)
        })
        .collect();
    let worst: Vec<(f64, DVec3)> = measured.iter().map(|(w, _)| *w).collect();
    let gaps: Vec<(f64, DVec3)> = measured.iter().map(|(_, g)| *g).collect();
    let mut clipping = Clipping::default();
    let describe = |q: DVec3, clipping: &mut Clipping| {
        let mut depth = 2.0;
        solid.nearest(q, &mut depth);
        clipping.depth_mm = depth;
        let (nearest, from) = tips
            .iter()
            .enumerate()
            .map(|(i, (c, _, _, _))| (i, (q - *c).length()))
            .fold((0, f64::INFINITY), |a, b| if b.1 < a.1 { b } else { a });
        clipping.from_tip_mm = from;
        if let Some(point) = structure.points.get(nearest) {
            let c = DVec3::from_array(point.position.map(f64::from));
            let mut off = 2.0;
            solid.nearest(c, &mut off);
            clipping.contact_inside_mm = if solid.inside(c) { off } else { -off };
            let n = DVec3::from_array(point.normal.map(f64::from)).normalize_or_zero();
            let mut face: Option<(f64, DVec3)> = None;
            index.heights.visit(&index.tris, c.x, c.y, &mut |t, at| {
                let [a, b, cc] = index.tris[t].map(|v| DVec3::from_array(v.coords().map(f64::from)));
                let fnormal = (b - a).cross(cc - a).normalize_or_zero();
                let gap = (at - c.z).abs();
                if face.is_none_or(|(g, _)| gap < g) {
                    face = Some((gap, fnormal));
                }
            });
            if let Some((_, fnormal)) = face {
                clipping.normal_off_deg = n.dot(fnormal).clamp(-1.0, 1.0).acos().to_degrees();
            }
            let angle = |a: DVec3, b: DVec3| a.normalize_or_zero().dot(b.normalize_or_zero()).clamp(-1.0, 1.0).acos().to_degrees();
            clipping.along_deg = angle(n, q - c);
            // The face nearest the deepest point (one point: every face).
            let closest = |p: DVec3, [a, b, c]: [DVec3; 3]| {
                // Nearest point on the triangle (Ericson, Real-Time Collision
                // Detection 5.1.5).
                let (ab, ac, ap) = (b - a, c - a, p - a);
                let (d1, d2) = (ab.dot(ap), ac.dot(ap));
                if d1 <= 0.0 && d2 <= 0.0 { return a; }
                let bp = p - b;
                let (d3, d4) = (ab.dot(bp), ac.dot(bp));
                if d3 >= 0.0 && d4 <= d3 { return b; }
                let vc = d1 * d4 - d3 * d2;
                if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 { return a + ab * (d1 / (d1 - d3)); }
                let cp = p - c;
                let (d5, d6) = (ab.dot(cp), ac.dot(cp));
                if d6 >= 0.0 && d5 <= d6 { return c; }
                let vb = d5 * d2 - d1 * d6;
                if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 { return a + ac * (d2 / (d2 - d6)); }
                let va = d3 * d6 - d5 * d4;
                if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
                    return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
                }
                let denom = 1.0 / (va + vb + vc);
                a + ab * (vb * denom) + ac * (vc * denom)
            };
            let mut best = (f64::INFINITY, DVec3::ZERO);
            for t in &index.tris {
                let tri = t.map(|v| DVec3::from_array(v.coords().map(f64::from)));
                let d = (closest(q, tri) - q).length();
                if d < best.0 {
                    best = (d, (tri[1] - tri[0]).cross(tri[2] - tri[0]));
                }
            }
            clipping.face_off_deg = angle(n, best.1);
            clipping.free_mm = (1..=40)
                .map(|k| f64::from(k) * 0.05)
                .find(|&t| solid.inside(c + n * t))
                .unwrap_or(2.0);
            let u = n.any_orthonormal_vector();
            let v = n.cross(u);
            clipping.beside_mm = (0..8)
                .map(|k| {
                    let a = f64::from(k) * std::f64::consts::TAU / 8.0;
                    let q = c + (u * a.cos() + v * a.sin()) * 0.4 + n * 0.1;
                    let mut d = 2.0;
                    solid.nearest(q, &mut d);
                    if solid.inside(q) { -d } else { d }
                })
                .fold(f64::INFINITY, f64::min);
        }
    };
    for (excess, at) in &worst {
        if *excess > CLIP_TOLERANCE_MM {
            clipping.columns += 1;
        }
        if *excess > clipping.deepest_mm {
            clipping.deepest_mm = *excess;
            clipping.at = at.to_array();
        }
    }
    if clipping.deepest_mm > 0.0 {
        let at = DVec3::from_array(clipping.at);
        describe(at, &mut clipping);
    }
    clipping.least_gap_mm = COLUMN_GAP_MM;
    for (gap, at) in &gaps {
        if *gap < CROWD_GAP_MM {
            clipping.crowded += 1;
        }
        if *gap < clipping.least_gap_mm {
            clipping.least_gap_mm = *gap;
            clipping.gap_at = at.to_array();
        }
    }
    // SLEPTIC_CLIP_DETAIL: every clipping or crowding column.
    if std::env::var_os("SLEPTIC_CLIP_DETAIL").is_some() {
        for (i, (gap, at)) in gaps.iter().enumerate() {
            if *gap < CROWD_GAP_MM {
                let low = structure.columns[i].vertices.iter().map(|v| v[2]).fold(f32::INFINITY, f32::min);
                let (from, tip_normal) = tips
                    .iter()
                    .map(|(c, _, _, n)| ((*at - *c).length(), *n))
                    .fold((f64::INFINITY, DVec3::ZERO), |a, b| if b.0 < a.0 { b } else { a });
                // How the part's surface there faces, and whether a column
                // near it runs up or across it.
                let mut best = (f64::INFINITY, DVec3::ZERO);
                for t in &index.tris {
                    let tri = t.map(|v| DVec3::from_array(v.coords().map(f64::from)));
                    let (e1, e2) = (tri[1] - tri[0], tri[2] - tri[0]);
                    let centre = (tri[0] + tri[1] + tri[2]) / 3.0;
                    let d = (centre - *at).length();
                    if d < best.0 {
                        best = (d, e1.cross(e2).normalize_or_zero());
                    }
                }
                eprintln!(
                    "CROWDCOL {i}: low {low:.2} gap {gap:.3} at {:.3?} from tip {from:.2} face normal {:.2?} off the tip's {:.0} deg, tip facing down {:.2}",
                    at.to_array(),
                    best.1.to_array(),
                    best.1.dot(tip_normal).clamp(-1.0, 1.0).acos().to_degrees(),
                    -tip_normal.z
                );
            }
        }
        for (i, (excess, at)) in worst.iter().enumerate() {
            if *excess > CLIP_TOLERANCE_MM {
                let mut one = Clipping { deepest_mm: *excess, at: at.to_array(), ..Clipping::default() };
                describe(*at, &mut one);
                let low = structure.columns[i].vertices.iter().map(|v| v[2]).fold(f32::INFINITY, f32::min);
                eprintln!("CLIPCOL {i}: low {low:.2} {one:.3?}");
                // The nearest tip: where, which way, how wide and deep.
                if let Some((c, depth, radius, n)) =
                    tips.iter().min_by(|a, b| (*at - a.0).length().total_cmp(&(*at - b.0).length()))
                {
                    eprintln!("  tip at {:.3?} normal {:.3?} radius {radius:.3} depth {depth:.3}", c.to_array(), n.to_array());
                }
            }
        }
    }
    Ok(clipping)
}

/// How much of the part's surface at each of `points` people see when the
/// part `id` stands as loaded (its own frame), 0 to 1: the support planner's
/// visibility (rays toward the viewing directions, weighted toward eye
/// level, blocked by the part itself), for reports and the prepare benchmark.
pub fn contact_visibility(
    scene: &sc_scene::Scene,
    id: sc_scene::NodeId,
    points: &[SupportPoint],
) -> Result<Vec<f64>, SupportError> {
    use glam::DVec3;
    let mesh = sc_scene::bake_leaf_to_world(scene, id).map_err(SupportError::Scene)?;
    let solid = crate::hollow::Tree::from_mesh(&mesh);
    let views = plan::surface::views(display_frame(scene, id).unwrap_or(glam::DMat3::IDENTITY));
    Ok(points
        .iter()
        .map(|p| {
            let n = DVec3::from_array(p.normal.map(f64::from)).normalize_or_zero();
            if n == DVec3::ZERO {
                return 1.0;
            }
            plan::surface::visibility(&solid, DVec3::from_array(p.position.map(f64::from)), n, &views)
        })
        .collect())
}

fn display_frame(scene: &sc_scene::Scene, id: sc_scene::NodeId) -> Option<glam::DMat3> {
    match scene.world_transform_of(id).ok()? {
        sc_mesh_core::transform::Transform3D::Affine(a) => {
            Some(glam::DMat3::from_cols_array_2d(a.linear()).transpose())
        }
        sc_mesh_core::transform::Transform3D::Identity => Some(glam::DMat3::IDENTITY),
    }
}

/// A support standing on the part, for an island's contact nothing else can
/// hold (no straight drop, no arm, no branch to another support reaches the
/// plate, as a tooth over the other jaw): a pillar with a contact tip at each
/// end, from the part surface below the contact up to it. Supports stand on
/// the plate wherever they can (R325); an island left unsupported prints as
/// loose flakes, which is worse than a second mark, so the planner allows it
/// only there, last (docs/SUPPORT_REBUILD_PLAN.md, decision 1). `None` when
/// there is no surface below, or the pillar would run into the part.
fn on_part_column(
    index: &ModelIndex,
    point: &SupportPoint,
    settings: &SupportSettings,
    floor: f64,
) -> Result<Option<(IndexedMesh, SupportPoint)>, SupportError> {
    use glam::DVec3;
    let [x, y, z] = point.position.map(f64::from);
    // Its tip goes straight up into the contact (R348).
    if -f64::from(point.normal[2]) < MIN_TIP_FACING * f64::from(glam::Vec3::from_array(point.normal).length()) {
        return Ok(None);
    }
    let mut below: Option<f64> = None;
    index.heights.visit(&index.tris, x, y, &mut |_, h| {
        if h > floor + 1e-5 && h < z - 0.2 {
            below = Some(below.map_or(h, |m: f64| m.max(h)));
        }
    });
    let Some(bottom) = below else {
        return Ok(None);
    };
    let gap = z - bottom;
    let tip_radius = settings.tip_contact_diameter_mm / 2.0;
    let shaft = settings.min_column_diameter_mm.max(settings.tip_contact_diameter_mm) / 2.0;
    let tip = tip_length_above(settings, gap / 2.0);
    let end = tip_end_radius(settings, tip, shaft);
    // Tip down into the surface below, the shaft, tip up into the contact;
    // each tip meets the part at its own width (R346).
    let below_normal = normal_at(&index.tris, &index.heights, x, y, bottom);
    let mut tips = Vec::new();
    let mut rings = Vec::new();
    if gap > 2.0 * tip + 0.2 {
        rings.extend([(bottom + tip, end), (bottom + tip + (shaft - end), shaft)]);
        rings.extend([(z - tip - (shaft - end), shaft), (z - tip, end)]);
        if !bar_clear(&index.solid, [x, y, bottom + tip + (shaft - end)], [x, y, z - tip - (shaft - end)], shaft + COLUMN_GAP_MM) {
            return Ok(None);
        }
        tips.push(contact_tip(DVec3::new(x, y, bottom), below_normal, DVec3::new(x, y, bottom + tip), end, settings, Some(&index.solid))?);
        tips.push(contact_tip(
            DVec3::new(x, y, z),
            DVec3::from_array(point.normal.map(f64::from)),
            DVec3::new(x, y, z - tip),
            end,
            settings,
            Some(&index.solid),
        )?);
    } else {
        // Too short for a shaft: a rod of the tip's width between the two.
        rings.extend([(bottom + 0.02 - settings.contact_depth_mm, tip_radius), (z + settings.contact_depth_mm, tip_radius)]);
    }
    let mut ordered: Vec<(f64, f64)> = Vec::with_capacity(rings.len());
    for ring in rings {
        if ordered.last().is_none_or(|last| ring.0 > last.0 + 1e-6) {
            ordered.push(ring);
        }
    }
    let sides = sides_for(shaft);
    let vertices = ordered
        .iter()
        .flat_map(|(height, radius)| {
            (0..sides).map(move |i| {
                let a = f64::from(i) * std::f64::consts::TAU / f64::from(sides);
                Vertex::new([(x + radius * a.cos()) as f32, (y + radius * a.sin()) as f32, *height as f32])
            })
        })
        .collect();
    tips.insert(0, closed_rings(vertices, sides)?);
    let mesh = merge_meshes(tips.iter()).ok_or(SupportError::UnrepresentableGeometry)?;
    let foot = SupportPoint {
        position: [x as f32, y as f32, bottom as f32],
        normal: below_normal.to_array().map(|v| v as f32),
    };
    Ok(Some((mesh, foot)))
}

/// Whether a support for `point` alone reaches the plate: a pillar
/// straight down or an arm to a clear drop (the builder's head), or a column
/// leaning to the plate where no part is below. (Branching off another
/// support is not tried: that depends on the others.)
fn reaches_plate_alone(
    index: &ModelIndex,
    point: &SupportPoint,
    settings: &SupportSettings,
    floor: f64,
    plate: Option<[f64; 2]>,
) -> bool {
    let wanted = column_diameter(settings, 0.0);
    let thinnest = settings.min_column_diameter_mm.min(wanted);
    if standard::head(&index.solid, &index.heights, &index.tris, 0, point, wanted, thinnest, settings, floor, plate, true)
        .is_some()
    {
        return true;
    }
    let [x, y, z] = point.position.map(f64::from);
    !index.heights.any_between(&index.tris, x, y, floor + 1e-5, z - 1e-4)
        && lean_route(
            &index.solid,
            &index.heights,
            &index.tris,
            [x, y, z],
            glam::DVec3::from_array(point.normal.map(f64::from)),
            &[wanted, thinnest],
            settings,
            floor,
            plate,
            Onto::Plate,
            true,
        )
        .is_some()
}

/// Whether a support for `point` can stand on the part below it, touching
/// it only at its two tips ([`on_part_column`], as [`stand_on_part`] builds it).
fn stands_on_part_alone(
    index: &ModelIndex,
    point: &SupportPoint,
    settings: &SupportSettings,
    floor: f64,
) -> Result<bool, SupportError> {
    Ok(match on_part_column(index, point, settings, floor)? {
        Some((mesh, foot)) => {
            model_touches_holding(std::slice::from_ref(&mesh), &[*point, foot], index.islands.borrow().as_ref(), &index.solid, settings).is_empty()
        }
        None => false,
    })
}

/// Whether a support can be built for the contact `point` (not an
/// island's) before the structure is: nothing of the part below it (a
/// pillar), or the builder's head (a tip and pillar, or an arm at most 45
/// degrees from vertical to a clear drop). A branch off another support
/// needs the same, an arm from below the contact to a point the plate can
/// be reached from, so a contact the head cannot hold is never built either
/// (no support starts on the part, R325), and the planner leaves it out up
/// front. (Only room for the branch's first stretch was not enough: 3 mm
/// over a block, every arm out runs into it.)
fn plannable(
    solid: &crate::hollow::Tree,
    heights: &HeightTree,
    tris: &[[Vertex; 3]],
    point: &SupportPoint,
    settings: &SupportSettings,
    floor: f64,
    plate: Option<[f64; 2]>,
) -> bool {
    let [x, y, z] = point.position.map(f64::from);
    if !heights.any_between(tris, x, y, floor + 1e-5, z - 1e-4) {
        return true;
    }
    let wanted = column_diameter(settings, 0.0);
    let thinnest = settings.min_column_diameter_mm.min(wanted);
    standard::head(solid, heights, tris, 0, point, wanted, thinnest, settings, floor, plate, true).is_some()
}

/// Rounds of leaving out planned contacts no support can be built for
/// ([`plannable`]) and planning the part again, before the first build.
const SCREENS: usize = 4;

/// Islands' contacts the structure left out, stood on the part instead
/// ([`on_part_column`]) where the column touches the part only at its two
/// tips; where a straight column would touch it on the way down, a column
/// leaning at most 40 degrees onto the part ([`lean_route`], R347: hard
/// models' boxed-in islands had no other way). Returns how many.
#[allow(clippy::too_many_arguments)]
fn stand_on_part(
    structure: &mut SupportStructure,
    wanted: &[SupportPoint],
    tips: &ContactTips,
    index: &ModelIndex,
    settings: &SupportSettings,
    floor: f64,
    plate: Option<[f64; 2]>,
) -> Result<usize, SupportError> {
    let key = |p: &SupportPoint| p.position.map(f32::to_bits);
    let made: std::collections::HashSet<[u32; 3]> = structure.points.iter().map(key).collect();
    let mut stood = 0;
    let debug = std::env::var_os("SLEPTIC_DEBUG_PLAN").is_some();
    for point in wanted.iter().filter(|p| !made.contains(&key(p))) {
        let point = &on_surface(index, point);
        let own_tip = contact_settings(settings, tips, point);
        let settings = &own_tip;
        if let Some((mesh, foot)) = on_part_column(index, point, settings, floor)?
            && model_touches_holding(std::slice::from_ref(&mesh), &[*point, foot], index.islands.borrow().as_ref(), &index.solid, settings).is_empty()
        {
            // Each column's own contact sits at its index in `points` (the
            // trees' other contacts follow them).
            structure.points.insert(structure.columns.len(), *point);
            structure.columns.push(mesh);
            structure.feet.push(foot);
            stood += 1;
            continue;
        }
        let [x, y, z] = point.position.map(f64::from);
        let wanted_d = column_diameter(settings, 0.0);
        let thinnest = settings.min_column_diameter_mm.min(wanted_d);
        let normal = glam::DVec3::from_array(point.normal.map(f64::from));
        let keep_gap = keeps_gap(&index.islands.borrow(), point);
        if let Some(lean) = lean_route(
            &index.solid,
            &index.heights,
            &index.tris,
            [x, y, z],
            normal,
            &[wanted_d, thinnest],
            settings,
            floor,
            plate,
            Onto::Part,
            keep_gap,
        ) {
            let (mesh, _) = lean_column(&lean, [x, y, z], normal, &index.solid, settings, floor)?;
            let mut touching = vec![*point];
            if let Some(h) = lean.lower {
                touching.push(SupportPoint {
                    position: [lean.knee[0] as f32, lean.knee[1] as f32, h as f32],
                    normal: [0.0, 0.0, 1.0],
                });
            }
            if model_touches_holding(std::slice::from_ref(&mesh), &touching, index.islands.borrow().as_ref(), &index.solid, settings).is_empty() {
                structure.points.insert(structure.columns.len(), *point);
                structure.columns.push(mesh);
                structure.feet.extend(touching.get(1).copied());
                stood += 1;
                continue;
            }
        }
        if !debug {
            continue;
        }
        match on_part_column(index, point, settings, floor)? {
            Some(_) => eprintln!("plan debug: on-part column at {:.2?} touches the part", point.position),
            None => {
                let mut below = Vec::new();
                index.heights.visit(&index.tris, x, y, &mut |_, h| {
                    if h < z {
                        below.push(h);
                    }
                });
                below.sort_by(|a, b| b.total_cmp(a));
                below.truncate(4);
                eprintln!("plan debug: no on-part column at ({x:.2}, {y:.2}, {z:.2}), surfaces below {below:.2?}");
            }
        }
    }
    Ok(stood)
}

/// The columns standing on a part (R347): their lowest point is a tip sunk
/// into a part's surface above the floor. That covers every way one gets
/// there: an island's column stood on the part ([`stand_on_part`], a straight
/// or a leaning one), and an island repair's column started on the surface
/// below it, which the report did not count before. Parts printing on the
/// plate are left out (their feet are on the plate, at 0).
pub(crate) fn columns_on_parts(columns: &[IndexedMesh], index: &ModelIndex, floor: f64) -> usize {
    use glam::DVec3;
    columns
        .iter()
        .filter(|column| {
            let low = column.vertices.iter().map(|v| v.coords()).min_by(|a, b| a[2].total_cmp(&b[2]));
            low.is_some_and(|v| {
                let p = DVec3::from_array(v.map(f64::from));
                // A tip is sunk at most 0.2 mm (the heaviest tip's depth).
                p.z > floor + 0.05 && index.solid.near(p, 0.3)
            })
        })
        .count()
}

/// [`auto_supported_pass`] with the support planner (`plan`,
/// docs/SUPPORT_REBUILD_PLAN.md): each part is planned once on its own
/// layers and pixels (an identical copy takes its part's contacts), built,
/// planned again without any spot the structure could not build, and then
/// checked once with the same island scan; anything still unsupported gets
/// a contact where it starts, at most twice, as the classic pass does.
#[allow(clippy::too_many_arguments)]
fn planned_pass(
    source: &sc_scene::Scene,
    settings: &SupportSettings,
    parts: &PartSettings,
    profile: &sc_sl1cer::profile::SliceProfile,
    allow_tolerant: bool,
    lift: &std::collections::BTreeSet<sc_scene::NodeId>,
    low: &mut std::collections::BTreeSet<sc_scene::NodeId>,
    mode: crate::orient::PrepareMode,
) -> Result<
    (
        sc_scene::Scene,
        SupportStructure,
        sc_print_job::LayerAnalysis,
    ),
    SupportError,
> {
    let setup = std::time::Instant::now();
    let setup_note = |step: &str| {
        if std::env::var_os("SLEPTIC_PROFILE_PLAN").is_some() {
            eprintln!("pass setup {step}: {:.3} s", setup.elapsed().as_secs_f64());
        }
    };
    let (base, placements) = lifted_scene(source, settings, Some(profile), lift)?;
    setup_note("lifted");
    let fills = fill_copies(&base);
    let cache = IndexCache::default();
    let profile = &support_profile(&base, profile)?;
    let raft_top = if settings.raft { settings.raft_thickness_mm } else { 0.0 };
    let alone = without_copies(&base, &fills)?;
    let copies = copy_sources(&alone, &placements);
    let mut plans: std::collections::BTreeMap<sc_scene::NodeId, plan::ModelPlan> = Default::default();
    // Each part is studied once (its spots and layers); a second attempt
    // only plans it again without the spots its structure could not use.
    let mut studies: std::collections::BTreeMap<sc_scene::NodeId, plan::Study> = Default::default();
    let mut tuned = parts.clone();
    let mut excluded: std::collections::BTreeMap<sc_scene::NodeId, Vec<[f64; 3]>> = Default::default();
    // Spots left out before any build: no support could be built there.
    let mut screened: std::collections::BTreeMap<sc_scene::NodeId, Vec<[f64; 3]>> = Default::default();
    // The plate's models, to check planned contacts before building them
    // (and for the builds), and the parts' studies (their spots and layers),
    // made at once: they do not depend on each other (the maintainer: Auto
    // prepare as fast as PreForm). Each study's outcome is taken, its error
    // returned, where the first attempt below used to make it.
    let study_part = |id: sc_scene::NodeId, place: Placement| -> Result<plan::Study, SupportError> {
        let own = part_settings(settings, parts, id);
        let mesh = sc_scene::bake_leaf_to_world(&base, id).map_err(SupportError::Scene)?;
        plan::study(&plan::PlanInput {
            mesh: &mesh,
            display: display_frame(&base, id),
            settings: &own,
            mode,
            profile,
            allow_tolerant,
            plate: if place == Placement::Lifted { raft_top } else { 0.0 },
        })
    };
    let to_study: Vec<(sc_scene::NodeId, Placement)> = placements
        .iter()
        .filter(|(id, place)| **place != Placement::Direct && !fills.contains_key(id) && !copies.contains_key(id))
        .map(|(&id, &place)| (id, place))
        .collect();
    setup_note("copies and profile");
    let (plate_index, early_studies) = rayon::join(
        || -> Result<Option<ModelIndex>, SupportError> {
            match base.merge_meshes().map_err(SupportError::Scene)? {
                Some(all_models) => Ok(Some(ModelIndex::new(&all_models)?)),
                None => Ok(None),
            }
        },
        || -> std::collections::BTreeMap<sc_scene::NodeId, Result<plan::Study, SupportError>> {
            to_study.iter().map(|&(id, place)| (id, study_part(id, place))).collect()
        },
    );
    let mut early_studies = early_studies;
    if let Some(index) = plate_index? {
        let _ = cache.plate.set(std::rc::Rc::new(index));
    }
    setup_note("plate index and studies");
    let plate_half = {
        let volume = profile.build_volume();
        Some([volume.x_mm() / 2.0, volume.y_mm() / 2.0])
    };
    // Islands held from another point of their first layer: (planned, now).
    let mut moves: std::collections::BTreeMap<sc_scene::NodeId, Vec<([f64; 3], [f64; 3])>> = Default::default();
    let key = |p: &SupportPoint| p.position.map(f32::to_bits);
    // SLEPTIC_PROFILE_PLAN: each step's time on stderr.
    let profiling = std::env::var_os("SLEPTIC_PROFILE_PLAN").is_some();
    let started = std::time::Instant::now();
    let note = |step: &str| {
        if profiling {
            eprintln!("pass {step}: {:.3} s", started.elapsed().as_secs_f64());
        }
    };
    let mut built = None;
    // Islands' contacts, which must be held (on the part if nothing else
    // reaches), and how many stood on the part.
    let mut must_hold: Vec<SupportPoint> = Vec::new();
    let mut on_part = 0;
    // Contacts whose tip is not their part's (R347).
    let mut tips = ContactTips::new();
    for attempt in 0..2 {
        for (&id, &place) in &placements {
            if place == Placement::Direct || fills.contains_key(&id) || copies.contains_key(&id) {
                continue;
            }
            if attempt > 0 && !excluded.contains_key(&id) {
                continue;
            }
            let own = part_settings(settings, parts, id);
            if !studies.contains_key(&id) {
                let study = match early_studies.remove(&id) {
                    Some(study) => study?,
                    None => study_part(id, place)?,
                };
                studies.insert(id, study);
            }
            // Spots no support could be built for even with the mode's
            // lightest tip (the part right below, no arm to a clear drop, no
            // room for a branch) are left out before the part is planned, so
            // the cover holds what it can reach instead of picking spots the
            // structure would drop (and then their neighbours, which fail
            // the same way).
            if !screened.contains_key(&id)
                && let Some(index) = cache.plate.get()
            {
                use rayon::prelude::*;
                let floor = if place == Placement::Lifted { raft_top } else { 0.0 };
                let check = with_tip(own, studies[&id].lightest_tip_mm());
                let (solid, heights, tris) = (&index.solid, &index.heights, &index.tris[..]);
                let unbuildable: Vec<[f64; 3]> = studies[&id]
                    .spot_points()
                    .par_iter()
                    .filter(|c| !plannable(solid, heights, tris, c, &check, floor, plate_half))
                    .map(|c| c.position.map(f64::from))
                    .collect();
                screened.insert(id, unbuildable);
                note("screened");
            }
            let plan_without = |screened: &[[f64; 3]]| {
                let mut left_out = screened.to_vec();
                left_out.extend(excluded.get(&id).into_iter().flatten().copied());
                plan::plan_study(&studies[&id], &left_out, moves.get(&id).map_or(&[], Vec::as_slice))
            };
            let mut planned = plan_without(screened.get(&id).map_or(&[], Vec::as_slice));
            note("first plan");
            // With the tip the plan chose (heavier than the lightest), its
            // contacts no support could be built for are left out too and the
            // part planned again, before anything is built.
            if let Some(index) = cache.plate.get() {
                let floor = if place == Placement::Lifted { raft_top } else { 0.0 };
                for _ in 0..SCREENS {
                    let check = with_tip(own, planned.tip_mm);
                    let unbuildable: Vec<[f64; 3]> = planned
                        .contacts
                        .iter()
                        .zip(&planned.reasons)
                        .filter(|(c, r)| {
                            **r != plan::Reason::Island
                                && !plannable(&index.solid, &index.heights, &index.tris, c, &check, floor, plate_half)
                        })
                        .map(|(c, _)| c.position.map(f64::from))
                        .collect();
                    if unbuildable.is_empty() {
                        break;
                    }
                    screened.entry(id).or_default().extend(unbuildable);
                    planned = plan_without(&screened[&id]);
                }
            }
            if planned.report.too_low > 0 && place != Placement::Lifted {
                low.insert(id);
            }
            tuned.insert(id, with_tip(own, planned.tip_mm));
            plans.insert(id, planned);
            note("part planned");
        }
        let mut contacts = Vec::new();
        let mut island = Vec::new();
        tips.clear();
        for plan in plans.values() {
            contacts.extend(plan.contacts.iter().copied());
            island.extend(plan.reasons.iter().map(|r| *r == plan::Reason::Island));
            for (c, &t) in plan.contacts.iter().zip(&plan.tips) {
                if t != plan.tip_mm {
                    tips.insert(key(c), t);
                }
            }
        }
        for (copy, (part, d)) in &copies {
            let Some(plan) = plans.get(part) else {
                continue;
            };
            if let Some(&s) = tuned.get(part) {
                tuned.insert(*copy, s);
            }
            for (c, &t) in plan.contacts.iter().zip(&plan.tips) {
                let mut c = *c;
                for (axis, offset) in d.iter().enumerate() {
                    c.position[axis] += *offset as f32;
                }
                if t != plan.tip_mm {
                    tips.insert(key(&c), t);
                }
                contacts.push(c);
            }
            island.extend(plan.reasons.iter().map(|r| *r == plan::Reason::Island));
        }
        // An island thinner than a pixel lights a pixel whose centre is off
        // the part (as in the classic completion): moved onto it. Where each
        // was planned is kept, to tell the plan which it could not build.
        let owners = support_owners(&alone, &contacts);
        let mut planned_at: std::collections::HashMap<[u32; 3], [f32; 3]> = Default::default();
        for (c, owner) in contacts.iter_mut().zip(owners) {
            if owner.is_none()
                && let Some(on) = snap_onto_model(&alone, c.position)
            {
                planned_at.insert(on.map(f32::to_bits), c.position);
                if let Some(t) = tips.remove(&key(c)) {
                    tips.insert(on.map(f32::to_bits), t);
                }
                c.position = on;
            }
        }
        // Islands' contacts onto the surface itself, and the others where
        // their tips have room (R348). An island's contact stays on its
        // island: moved, the island it held was left (Jaw_Assm tilted, 19
        // islands to 27).
        if let Some(index) = cache.plate.get() {
            let owners = support_owners(&alone, &contacts);
            for ((c, owner), &on_island) in contacts.iter_mut().zip(owners).zip(&island) {
                let mut settled = settle_onto_surface(index, c);
                if !on_island {
                    let tip = tips
                        .get(&key(c))
                        .copied()
                        .or_else(|| owner.and_then(|o| tuned.get(&o)).map(|s| s.tip_contact_diameter_mm))
                        .unwrap_or(settings.tip_contact_diameter_mm);
                    settled = tip_room(index, &settled, tip / 2.0);
                }
                if settled.position != c.position {
                    let (old, new) = (key(c), key(&settled));
                    if let Some(t) = tips.remove(&old) {
                        tips.insert(new, t);
                    }
                    let planned = planned_at.remove(&old).unwrap_or(c.position);
                    planned_at.insert(new, planned);
                }
                *c = settled;
            }
        }
        must_hold = contacts.iter().zip(&island).filter(|(_, i)| **i).map(|(c, _)| *c).collect();
        // Every support is first built to touch the part only with its tips'
        // own ends (R348).
        if let Some(index) = cache.plate.get() {
            *index.islands.borrow_mut() = Some(Default::default());
        }
        apply_painted_regions(&base, settings, &mut contacts)?;
        if settings.symmetric_supports {
            mirror_scene_contacts(&base, &mut contacts)?;
            apply_painted_regions(&base, settings, &mut contacts)?;
        }
        // Painting may have taken an island's contact away: it stays away.
        let kept: std::collections::HashSet<[u32; 3]> = contacts.iter().map(key).collect();
        must_hold.retain(|c| kept.contains(&key(c)));
        note("planned");
        let (mut structure, rafts) =
            build_per_model(&base, &placements, &contacts, &tips, settings, &tuned, 1e-4, Some(profile), &cache)?;
        note("built");
        // Contacts the structure could not build: their spots are left out,
        // and an island is held from the nearest other point of its first
        // layer a support reaches the plate from, or, when its own contact
        // cannot stand on the part either, from one that can (decision 1:
        // on the part only when nothing reaches from the plate); their part
        // is planned again, once.
        if attempt == 0 {
            let made: std::collections::HashSet<[u32; 3]> = structure.points.iter().map(key).collect();
            let islands: std::collections::HashSet<[u32; 3]> = plans
                .values()
                .flat_map(|p| {
                    p.contacts
                        .iter()
                        .zip(&p.reasons)
                        .filter(|(_, r)| **r == plan::Reason::Island)
                        .map(|(c, _)| key(c))
                })
                .collect();
            let dropped: Vec<SupportPoint> = contacts.iter().filter(|c| !made.contains(&key(c))).copied().collect();
            let index = cache.plate.get();
            for (c, owner) in dropped.iter().zip(support_owners(&alone, &dropped)) {
                let Some(owner) = owner.filter(|o| plans.contains_key(o)) else {
                    continue;
                };
                let at = planned_at.get(&key(c)).copied().unwrap_or(c.position);
                if !islands.contains(&at.map(f32::to_bits)) {
                    excluded.entry(owner).or_default().push(at.map(f64::from));
                    continue;
                }
                let (Some(index), Some(own)) = (index, tuned.get(&owner)) else {
                    continue;
                };
                let down = |p: [f64; 3]| SupportPoint {
                    position: p.map(|v| v as f32),
                    normal: [0.0, 0.0, -1.0],
                };
                let options = studies[&owner].island_alternatives(at.map(f64::from));
                let mut chosen = None;
                for &option in &options {
                    if reaches_plate_alone(index, &down(option), own, raft_top, plate_half) {
                        chosen = Some(option);
                        break;
                    }
                }
                if chosen.is_none() && !stands_on_part_alone(index, c, own, raft_top)? {
                    for &option in &options {
                        if stands_on_part_alone(index, &down(option), own, raft_top)? {
                            chosen = Some(option);
                            break;
                        }
                    }
                }
                if let Some(option) = chosen {
                    moves.entry(owner).or_default().push((at.map(f64::from), option));
                    excluded.entry(owner).or_default();
                }
            }
            if !excluded.is_empty() {
                continue;
            }
        }
        if let Some(index) = cache.plate.get() {
            on_part = stand_on_part(&mut structure, &must_hold, &tips, index, settings, raft_top, plate_half)?;
        }
        built = Some((contacts, structure, rafts));
        break;
    }
    let (mut contacts, mut structure, mut rafts) = built.expect("the second attempt always builds");
    let mut summary = PlanReport::default();
    for plan in plans.values() {
        summary.add(&plan.report);
    }
    summary.on_part = on_part;
    // Specks too small for a tip (decision 2) are reported by the plan, not
    // repaired, and not counted as islands.
    let specks: Vec<(usize, (f64, f64))> = plans
        .values()
        .flat_map(|p| p.specks.iter().map(|i| (i.layer, i.contact_px)))
        .collect();
    let speck_within = |island: &sc_print_job::Island, reach: f64| {
        specks.iter().any(|&(layer, (x, y))| {
            layer == island.layer && (x - island.contact_px.0).abs() <= reach && (y - island.contact_px.1).abs() <= reach
        })
    };
    let is_speck = |island: &sc_print_job::Island| speck_within(island, 1.0);
    // A copy's speck, moved onto its part: its lit pixel can be one over
    // from the part's (another place on the pixel grid).
    let is_copy_speck = |island: &sc_print_job::Island| speck_within(island, 1.5);
    // A region on the plate's outermost pixels is cut off by the plate's
    // edge, not unsupported: what holds it is past the edge, and the layout
    // (which moves or leaves out a part whose supports leave the plate) deals
    // with that, not an island contact (a filled plate of Benchies: the
    // copies' supports in the row at the edge, before the layout left that
    // row out, said "Some islands remain").
    let at_plate_edge = |island: &sc_print_job::Island| cut_by_plate_edge(profile, island);
    // The whole plate is checked below, so the report needs no second check.
    let no_fills: std::collections::BTreeMap<sc_scene::NodeId, (sc_scene::NodeId, CopyPlace)> = Default::default();
    let mut scene = base.clone();
    append_structure(&mut scene, &structure, &rafts, &placements, settings)?;
    // The same pixels the island scan used (calibration included).
    let map = profile.pixel_map();
    let grid = profile.layer_schedule();
    let tolerance = grid.nominal_height_mm().max(grid.first_layer_height_mm()) + 1e-4;
    let lowest = settings.lowest_contact_mm();
    const REPAIRS: usize = 2;
    // The parts' slices, from their studies.
    let mut known: KnownSlices = studies.iter().map(|(&id, study)| (id, study.stack().clone())).collect();
    // Islands' contacts allowed to brush the part near their tips (R348).
    let mut last_resort: std::collections::HashSet<[u32; 3]> = Default::default();
    for pass in 0..=REPAIRS {
        // The whole plate, Fill plate copies included: a copy sits elsewhere
        // on the pixel grid and can print an island its part does not (a
        // filled plate of Benchies, once its copies took their part's
        // supports: "Some islands remain"). An island on a copy is moved
        // onto its part (`analysis`), which every copy takes, so the copies
        // stay identical; `real` keeps where it is, for the report. Without
        // copies this is the part check as before.
        // An identical copy that is not a Fill plate copy (a row Fill
        // turned a quarter: the first of it is planned, the rest take its
        // contacts) builds its own supports where its islands are, but its
        // specks are its first's, found where that one is on the grid.
        let (stack, mut analysis) = analyze_known(&scene, profile, allow_tolerant, &mut known)?;
        let mut real = analysis.clone();
        let on_fill = islands_on_copies(&base, &fills, &map, &analysis.islands);
        let twins: std::collections::BTreeMap<sc_scene::NodeId, (sc_scene::NodeId, CopyPlace)> =
            copies.iter().map(|(&copy, &(part, d))| (copy, (part, CopyPlace::shift(d)))).collect();
        let on_twin = islands_on_copies(&base, &twins, &map, &analysis.islands);
        let edge: Vec<bool> = analysis.islands.iter().map(at_plate_edge).collect();
        let keep: Vec<bool> = analysis
            .islands
            .iter_mut()
            .zip(on_fill.iter().zip(&on_twin))
            .zip(&edge)
            .map(|((island, (fill, twin)), &edge)| {
                if edge {
                    false
                } else if let Some(d) = fill {
                    *island = shifted_island(island, *d, &map);
                    !is_copy_speck(island)
                } else if let Some(d) = twin {
                    !is_copy_speck(&shifted_island(island, *d, &map))
                } else {
                    !is_speck(island)
                }
            })
            .collect();
        let mut kept = keep.iter();
        analysis.islands.retain(|_| *kept.next().unwrap_or(&true));
        let mut kept = keep.iter();
        real.islands.retain(|_| *kept.next().unwrap_or(&true));
        note("checked");
        // SLEPTIC_DEBUG_PLAN: each island still left, and whether a planned
        // contact near it was left unbuilt.
        if std::env::var_os("SLEPTIC_DEBUG_PLAN").is_some() {
            let made: std::collections::HashSet<[u32; 3]> = structure.points.iter().map(key).collect();
            for island in &analysis.islands {
                let p = map.pixel_to_mm(island.contact_px);
                let z = stack.layers()[island.layer].z_mm();
                let near = contacts
                    .iter()
                    .map(|c| {
                        let d = ((f64::from(c.position[0]) - p.x).powi(2)
                            + (f64::from(c.position[1]) - p.y).powi(2)
                            + (f64::from(c.position[2]) - z).powi(2))
                        .sqrt();
                        (d, made.contains(&key(c)), c.normal)
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0));
                eprintln!(
                    "plan debug pass {pass}: island left at ({:.2}, {:.2}, {z:.2}) area {:.4}, nearest contact {:?}",
                    p.x, p.y, island.area_mm2, near
                );
            }
        }
        if analysis.islands.is_empty() || pass == REPAIRS || placements.is_empty() {
            if let Some(index) = cache.plate.get() {
                summary.on_part = columns_on_parts(&structure.columns, index, raft_top);
            }
            structure.plan = Some(summary);
            structure.contact_tips = tips.clone();
            if profiling {
                eprintln!("support builder steps (CPU s): {}", build_step_report());
            }
            note("summarised");
            let (scene, structure, analysis) =
                report(scene, structure, real, &Shifts::new(), &no_fills, profile, allow_tolerant)?;
            note("reported");
            return Ok((scene, structure, analysis));
        }
        let before = contacts.len();
        let mut seeds: Vec<[f32; 3]> = Vec::new();
        for island in &analysis.islands {
            let p = map.pixel_to_mm(island.contact_px);
            let z = stack.layers()[island.layer].z_mm();
            let mut position = [p.x as f32, p.y as f32, z as f32];
            let probe = SupportPoint {
                position,
                normal: [0.0, 0.0, -1.0],
            };
            if support_owners(&alone, &[probe])[0].is_none()
                && let Some(on) = snap_onto_model(&alone, position)
            {
                position = on;
            }
            if z <= lowest {
                let point = SupportPoint {
                    position,
                    normal: [0.0, 0.0, -1.0],
                };
                if let Some(owner) = support_owners(&alone, &[point])[0]
                    && placements.get(&owner) != Some(&Placement::Lifted)
                {
                    low.insert(owner);
                }
                continue;
            }
            let mut contact = SupportPoint {
                position,
                normal: [0.0, 0.0, -1.0],
            };
            // On the surface itself (R348).
            if let Some(index) = cache.plate.get() {
                contact = settle_onto_surface(index, &contact);
            }
            if !new_completion_contact(&contacts[..before], &seeds, contact.position, Some(settings.spacing_mm)) {
                continue;
            }
            seeds.push(contact.position);
            contacts.push(contact);
        }
        // Islands are left: the islands' contacts the build so far could not
        // hold cleanly may now brush the part near their tips, a last resort
        // (R348: an island prints as loose flakes; allowed from the first
        // build, it let a Functional 0.8 mm tip sink 0.4 mm into an assembly
        // where a clean support was there too). Each is tried so once.
        let made: std::collections::HashSet<[u32; 3]> = structure.points.iter().map(key).collect();
        let unheld: std::collections::HashSet<[u32; 3]> =
            must_hold.iter().map(key).filter(|k| !made.contains(k) && !last_resort.contains(k)).collect();
        if contacts.len() == before && unheld.is_empty() {
            if let Some(index) = cache.plate.get() {
                summary.on_part = columns_on_parts(&structure.columns, index, raft_top);
            }
            structure.plan = Some(summary);
            structure.contact_tips = tips.clone();
            let (scene, structure, analysis) =
                report(scene, structure, real, &Shifts::new(), &no_fills, profile, allow_tolerant)?;
            return Ok((scene, structure, analysis));
        }
        // The same contact on every identical copy (as the classic pass).
        let found = contacts[before..].to_vec();
        let offsets = identical_copies(&alone, &placements);
        for (point, owner) in found.iter().zip(support_owners(&alone, &found)) {
            for d in owner.and_then(|o| offsets.get(&o)).into_iter().flatten() {
                let mut copy = *point;
                for (axis, offset) in d.iter().enumerate() {
                    copy.position[axis] += *offset as f32;
                }
                let near = |q: &SupportPoint| {
                    (0..3).map(|a| f64::from(q.position[a] - copy.position[a]).powi(2)).sum::<f64>() < 0.05f64.powi(2)
                };
                if !contacts.iter().any(near) {
                    contacts.push(copy);
                }
            }
        }
        // Repair contacts are islands' too, and get the last resort with the
        // contacts left unheld.
        must_hold.extend(contacts[before..].iter().copied());
        last_resort.extend(unheld);
        last_resort.extend(contacts[before..].iter().map(key));
        if let Some(index) = cache.plate.get() {
            *index.islands.borrow_mut() = Some(last_resort.clone());
        }
        note("repairs placed");
        let (rebuilt, more) =
            build_per_model(&base, &placements, &contacts, &tips, settings, &tuned, tolerance, Some(profile), &cache)?;
        structure = rebuilt;
        rafts = more;
        note("rebuilt");
        if let Some(index) = cache.plate.get() {
            summary.on_part = stand_on_part(&mut structure, &must_hold, &tips, index, settings, raft_top, plate_half)?;
        }
        scene = base.clone();
        append_structure(&mut scene, &structure, &rafts, &placements, settings)?;
    }
    unreachable!()
}

/// Whether `island` lies on the plate's outermost pixels: cut off there by
/// the plate's edge, held by what is past it ([`planned_pass`]).
pub(crate) fn cut_by_plate_edge(profile: &sc_sl1cer::profile::SliceProfile, island: &sc_print_job::Island) -> bool {
    let map = profile.pixel_map();
    let resolution = profile.resolution();
    let pitch = [
        map.plate_x_mm() / f64::from(resolution.x()),
        map.plate_y_mm() / f64::from(resolution.y()),
    ];
    let p = map.pixel_to_mm(island.contact_px);
    p.x.abs() > map.plate_x_mm() / 2.0 - pitch[0] || p.y.abs() > map.plate_y_mm() / 2.0 - pitch[1]
}

/// For each island, the offset from its part to the copy it is on, among
/// `copies` (copy -> (its part, offset)), or `None` when it is on no copy. An
/// island is on the copy whose footprint (its part's, offset) holds its
/// contact. A copy at another height than its part is left out (its layers
/// are not the part's).
fn islands_on_copies(
    base: &sc_scene::Scene,
    copies: &std::collections::BTreeMap<sc_scene::NodeId, (sc_scene::NodeId, CopyPlace)>,
    map: &sc_sl1cer::raster::pixel_map::PixelMap,
    islands: &[sc_print_job::Island],
) -> Vec<Option<CopyPlace>> {
    if copies.is_empty() || islands.is_empty() {
        return vec![None; islands.len()];
    }
    let mut footprints: std::collections::BTreeMap<sc_scene::NodeId, Option<([f64; 2], [f64; 2])>> = Default::default();
    for (part, _) in copies.values() {
        footprints.entry(*part).or_insert_with(|| {
            let mesh = sc_scene::bake_leaf_to_world(base, *part).ok()?;
            let mut lo = [f64::INFINITY; 2];
            let mut hi = [f64::NEG_INFINITY; 2];
            for v in &mesh.vertices {
                for axis in 0..2 {
                    lo[axis] = lo[axis].min(f64::from(v[axis]));
                    hi[axis] = hi[axis].max(f64::from(v[axis]));
                }
            }
            (lo[0] <= hi[0]).then_some((lo, hi))
        });
    }
    // A lit pixel's centre can sit just past the mesh's own bounds.
    const SLACK_MM: f64 = 0.1;
    islands
        .iter()
        .map(|island| {
            let p = map.pixel_to_mm(island.contact_px);
            copies
                .values()
                .find(|(part, place)| {
                    let on_part = place.undo([p.x, p.y, 0.0]);
                    place.offset[2] == 0.0
                        && footprints.get(part).copied().flatten().is_some_and(|(lo, hi)| {
                            (0..2).all(|axis| {
                                let c = on_part[axis];
                                c >= lo[axis] - SLACK_MM && c <= hi[axis] + SLACK_MM
                            })
                        })
                })
                .map(|(_, place)| *place)
        })
        .collect()
}

/// `island` moved from a copy onto its part.
fn shifted_island(
    island: &sc_print_job::Island,
    place: CopyPlace,
    map: &sc_sl1cer::raster::pixel_map::PixelMap,
) -> sc_print_job::Island {
    let shift = |px: (f64, f64)| {
        let q = map.pixel_to_mm(px);
        let on_part = place.undo([q.x, q.y, 0.0]);
        map.mm_to_pixel(sc_sl1cer::geom2d::Point2D::new(on_part[0], on_part[1]))
    };
    sc_print_job::Island {
        contact_px: shift(island.contact_px),
        centroid_px: shift(island.centroid_px),
        ..island.clone()
    }
}

/// Whether a completion pass adds a contact at `position` for an island:
/// not within `spacing` (when given) of a seed this pass already added, and
/// not at the spot of a contact already built (`existing`). R327: a contact
/// built there did not hold the island, and the same contact again only
/// stacked another column on it (Body26 added one at one spot ten passes
/// running, 12 of its 21 s).
pub(crate) fn new_completion_contact(
    existing: &[SupportPoint],
    seeds: &[[f32; 3]],
    position: [f32; 3],
    spacing: Option<f64>,
) -> bool {
    let distance = |a: [f32; 3]| {
        (0..3)
            .map(|i| f64::from(a[i] - position[i]).powi(2))
            .sum::<f64>()
            .sqrt()
    };
    !spacing.is_some_and(|s| seeds.iter().any(|&seed| distance(seed) < s))
        && !existing.iter().any(|q| distance(q.position) < 0.05)
}

#[cfg(test)]
thread_local! {
    /// Slice-and-scan passes run on this thread (tests count the completion
    /// loop's passes with it).
    pub(crate) static ANALYZE_PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

type Shifts = std::collections::BTreeMap<sc_scene::NodeId, [f32; 2]>;

/// Per model, the XY nudge (under one pixel) that puts its bounding-box
/// corner on the pixel grid of `map`.
fn pixel_alignment(
    base: &sc_scene::Scene,
    placements: &Placements,
    map: &sc_sl1cer::raster::pixel_map::PixelMap,
) -> Result<Shifts, SupportError> {
    let mut shifts = Shifts::new();
    for &id in placements.keys() {
        let mesh = sc_scene::bake_leaf_to_world(base, id).map_err(SupportError::Scene)?;
        let (mut x, mut y) = (f64::INFINITY, f64::INFINITY);
        for v in &mesh.vertices {
            x = x.min(f64::from(v[0]));
            y = y.min(f64::from(v[1]));
        }
        if !x.is_finite() {
            continue;
        }
        let (px, py) = map.mm_to_pixel(sc_sl1cer::geom2d::Point2D::new(x, y));
        let snapped = map.pixel_to_mm((px.round(), py.round()));
        shifts.insert(id, [(snapped.x - x) as f32, (snapped.y - y) as f32]);
    }
    Ok(shifts)
}

/// `scene` with every model, and the supports it owns, moved by its nudge.
fn shifted_scene(
    scene: &sc_scene::Scene,
    shifts: &Shifts,
) -> Result<sc_scene::Scene, SupportError> {
    use sc_mesh_core::transform::{AffineTransform3D, Transform3D};
    let mut out = scene.clone();
    let leaves = scene
        .reachable_leaves(
            sc_scene::CsgPolicy::Descend,
            sc_scene::ReferencePolicy::Skip,
        )
        .map_err(SupportError::Scene)?;
    for id in leaves {
        let owner = scene
            .node(id)
            .and_then(|n| n.meta.as_ref())
            .and_then(|m| m.comment.as_deref())
            .and_then(|c| c.lines().find_map(|l| l.strip_prefix("owner = ")))
            .and_then(|v| v.trim().parse::<u32>().ok());
        let shift = match owner {
            Some(owner) => shifts
                .iter()
                .find(|(k, _)| k.get() == owner)
                .map(|(_, d)| *d),
            None => shifts.get(&id).copied(),
        };
        let Some([dx, dy]) = shift.filter(|d| d[0] != 0.0 || d[1] != 0.0) else {
            continue;
        };
        let current = scene
            .node(id)
            .ok_or(SupportError::InvalidMesh)?
            .local_transform;
        let world = scene.world_transform_of(id).map_err(SupportError::Scene)?;
        let parent = world.compose(&current.inverse().map_err(|_| SupportError::InvalidMesh)?);
        let moved = parent
            .inverse()
            .map_err(|_| SupportError::InvalidMesh)?
            .compose(&Transform3D::Affine(AffineTransform3D::from_translation([
                f64::from(dx),
                f64::from(dy),
                0.0,
            ])))
            .compose(&world);
        out.set_local_transform(id, moved)
            .map_err(SupportError::Scene)?;
    }
    Ok(out)
}

/// A support pass's slices of the parts, by leaf: a part does not change
/// between the passes of one run, only the supports do, so each pass slices
/// the supports alone and takes the parts' slices from here (seeded from the
/// planner's own study of each part). Slicing a part again each pass was
/// up to three more slicings of the largest mesh on the plate.
pub(crate) type KnownSlices = std::collections::HashMap<sc_scene::NodeId, sc_sl1cer::contour::ContourStack>;

/// [`analyze`], slicing only the leaves `known` does not hold; the parts
/// (any leaf that is not a support) it slices are kept there for the next
/// pass. The stacks are merged in the scene's leaf order, as slicing them
/// all together does, so the result is the same.
pub(crate) fn analyze_known(
    scene: &sc_scene::Scene,
    profile: &sc_sl1cer::profile::SliceProfile,
    allow_tolerant: bool,
    known: &mut KnownSlices,
) -> Result<
    (
        sc_sl1cer::contour::ContourStack,
        sc_print_job::LayerAnalysis,
    ),
    SupportError,
> {
    let profiling = std::env::var_os("SLEPTIC_PROFILE_PLAN").is_some();
    let started = std::time::Instant::now();
    let ids = sc_sl1cer::api::sliceable_leaves(scene).map_err(|e| SupportError::Slice(format!("{e:?}")))?;
    let todo: Vec<sc_scene::NodeId> = ids.iter().copied().filter(|id| !known.contains_key(id)).collect();
    let outcome = sc_sl1cer::api::slice_leaves_with_fallback(
        scene,
        &todo,
        profile,
        &sc_sl1cer::CancelToken::new(),
        |_| {},
        allow_tolerant,
    )
    .map_err(|e| SupportError::Slice(format!("{e:?}")))?;
    let sc_sl1cer::SliceOutcome::Completed(leaves) = outcome else {
        unreachable!("fresh token is never cancelled");
    };
    let mut sliced: std::collections::HashMap<sc_scene::NodeId, sc_sl1cer::contour::ContourStack> =
        leaves.into_iter().map(|l| (l.leaf(), l.into_stack())).collect();
    let is_support = |id: sc_scene::NodeId| {
        scene
            .node(id)
            .and_then(|n| n.meta.as_ref())
            .and_then(|m| m.comment.as_deref())
            .is_some_and(|c| c.starts_with("sc-generated-support"))
    };
    let mut stacks = Vec::with_capacity(ids.len());
    for id in &ids {
        if let Some(stack) = known.get(id) {
            stacks.push(stack.clone());
        } else if let Some(stack) = sliced.remove(id) {
            if !is_support(*id) {
                known.insert(*id, stack.clone());
            }
            stacks.push(stack);
        }
    }
    let stack = sc_sl1cer::contour::merge_stacks(stacks).map_err(|e| SupportError::Slice(format!("{e:?}")))?;
    let sliced_s = started.elapsed().as_secs_f64();
    let analysis = sc_print_job::analyze_islands(&stack, profile);
    if profiling {
        eprintln!(
            "analyze: sliced {sliced_s:.3} s ({} of {} leaves), islands {:.3} s",
            todo.len(),
            ids.len(),
            started.elapsed().as_secs_f64() - sliced_s
        );
    }
    #[cfg(test)]
    ANALYZE_PASSES.with(|n| n.set(n.get() + 1));
    Ok((stack, analysis))
}

pub(crate) fn analyze(
    scene: &sc_scene::Scene,
    profile: &sc_sl1cer::profile::SliceProfile,
    allow_tolerant: bool,
) -> Result<
    (
        sc_sl1cer::contour::ContourStack,
        sc_print_job::LayerAnalysis,
    ),
    SupportError,
> {
    // SLEPTIC_PROFILE_PLAN: the slicing and the island scan apart.
    let profiling = std::env::var_os("SLEPTIC_PROFILE_PLAN").is_some();
    let started = std::time::Instant::now();
    let outcome = sc_sl1cer::api::slice_scene_with_fallback(
        scene,
        profile,
        &sc_sl1cer::CancelToken::new(),
        |_| {},
        allow_tolerant,
    )
    .map_err(|e| SupportError::Slice(format!("{e:?}")))?;
    let sc_sl1cer::SliceOutcome::Completed(leaves) = outcome else {
        unreachable!("fresh token is never cancelled");
    };
    let stack =
        sc_sl1cer::contour::merge_stacks(leaves.into_iter().map(|l| l.into_stack()).collect())
            .map_err(|e| SupportError::Slice(format!("{e:?}")))?;
    let sliced = started.elapsed().as_secs_f64();
    let analysis = sc_print_job::analyze_islands(&stack, profile);
    if profiling {
        eprintln!("analyze: sliced {sliced:.3} s, islands {:.3} s", started.elapsed().as_secs_f64() - sliced);
    }
    #[cfg(test)]
    ANALYZE_PASSES.with(|n| n.set(n.get() + 1));
    Ok((stack, analysis))
}

/// The finished job, with its island report taken at the parts' real
/// positions (the aligned check is only for placing contacts).
fn report(
    scene: sc_scene::Scene,
    structure: SupportStructure,
    aligned: sc_print_job::LayerAnalysis,
    shifts: &Shifts,
    fills: &std::collections::BTreeMap<sc_scene::NodeId, (sc_scene::NodeId, CopyPlace)>,
    profile: &sc_sl1cer::profile::SliceProfile,
    allow_tolerant: bool,
) -> Result<
    (
        sc_scene::Scene,
        SupportStructure,
        sc_print_job::LayerAnalysis,
    ),
    SupportError,
> {
    let analysis = if fills.is_empty() && shifts.values().all(|d| d[0] == 0.0 && d[1] == 0.0) {
        aligned
    } else {
        analyze(&scene, profile, allow_tolerant)?.1
    };
    Ok((scene, structure, analysis))
}

fn triangles(mesh: &IndexedMesh) -> Result<Vec<[Vertex; 3]>, SupportError> {
    if mesh
        .vertices
        .iter()
        .any(|v| v.iter().any(|c| !c.is_finite()))
        || mesh.validate_faces().is_err()
    {
        return Err(SupportError::InvalidMesh);
    }
    Ok(mesh
        .faces
        .iter()
        .map(|f| f.vertices.map(|i| mesh.vertices[i.get() as usize]))
        .collect())
}

// Vertical ray intersection, including shared triangle edges. Degenerate XY
// projections (vertical faces) cannot obstruct a vertical column's centreline.
fn height_at(t: &[Vertex; 3], x: f64, y: f64) -> Option<f64> {
    let [a, b, c] = t.map(|v| v.to_f64().coords());
    let denominator = (b[1] - c[1]) * (a[0] - c[0]) + (c[0] - b[0]) * (a[1] - c[1]);
    if denominator.abs() < 1e-12 {
        return None;
    }
    let u = ((b[1] - c[1]) * (x - c[0]) + (c[0] - b[0]) * (y - c[1])) / denominator;
    let v = ((c[1] - a[1]) * (x - c[0]) + (a[0] - c[0]) * (y - c[1])) / denominator;
    let w = 1.0 - u - v;
    (u >= -1e-8 && v >= -1e-8 && w >= -1e-8).then_some(u * a[2] + v * b[2] + w * c[2])
}

/// How far (mm) past its faces' corner heights a node's height test may still
/// find a face ([`HeightTree::any_between`]): the barycentric slack (1e-8 of
/// a face's height) and rounding are far below it.
const HEIGHT_MARGIN_MM: f64 = 1e-4;

// A vertical-query BVH: exact triangle tests, bounded storage, no duplicated
// triangle references for large faces. Branch clearance visits nearby surfaces.
//
// Flat (R327): nodes in one array, leaves ranges of one index array. Built
// per orientation finalist, the boxed tree with a Vec per node spent most of
// its time allocating while finalists built theirs at once. Splits and
// visiting order are unchanged, so every query answers as before.
struct HeightTree {
    nodes: Vec<HeightNode>,
    indices: Vec<u32>,
}

/// Bounds as f32 (minima and maxima of f32 vertices, so the same values
/// widened) and u32 indices: half the memory each orientation finalist's
/// tree took (the maintainer: Auto prepare twice as fast, the same result).
#[derive(Clone, Copy)]
struct HeightNode {
    lo: [f32; 2],
    hi: [f32; 2],
    /// The lowest and highest corner of its faces.
    z: [f32; 2],
    /// Children's node indices, or (for a leaf) `first..end` of `indices`.
    a: u32,
    b: u32,
    leaf: bool,
}

/// A triangle as the height tree's build moves it: its index, its centre
/// (times three) on X and Y as the split compares them, and its bounds, side
/// by side, so each level reads them in order (the maintainer: Auto prepare
/// as fast as PreForm; read through the index array, every level of every
/// orientation finalist's tree jumped about the whole mesh).
#[derive(Clone, Copy)]
struct HeightRecord {
    index: u32,
    centre: [f32; 2],
    lo: [f32; 3],
    hi: [f32; 3],
}

impl HeightTree {
    fn new(tris: &[[Vertex; 3]]) -> Self {
        let mut records: Vec<HeightRecord> = tris
            .iter()
            .enumerate()
            .map(|(i, t)| HeightRecord {
                index: i as u32,
                centre: [0, 1].map(|axis| t.iter().map(|v| v[axis]).sum::<f32>()),
                lo: [0, 1, 2].map(|axis| t.iter().map(|v| v[axis]).fold(f32::INFINITY, f32::min)),
                hi: [0, 1, 2].map(|axis| t.iter().map(|v| v[axis]).fold(f32::NEG_INFINITY, f32::max)),
            })
            .collect();
        let empty = HeightNode { lo: [0.0; 2], hi: [0.0; 2], z: [0.0; 2], a: 0, b: 0, leaf: true };
        let mut nodes = vec![empty; crate::hollow::subtree_nodes(tris.len())];
        Self::build(&mut records, 0, &mut nodes, 0);
        Self { nodes, indices: records.iter().map(|r| r.index).collect() }
    }
    /// Writes the subtree over `records` into `nodes` (exactly its size, its
    /// root first at index `base`, then its lower half's, then its upper's),
    /// a big one's halves at once: node for node the tree built a half at a
    /// time (as the solid's, [`crate::hollow::Tree`]). The records are split
    /// by the same comparisons an index array was, so they end in its order.
    fn build(records: &mut [HeightRecord], offset: usize, nodes: &mut [HeightNode], base: u32) {
        let mut lo = [f32::INFINITY; 2];
        let mut hi = [f32::NEG_INFINITY; 2];
        let mut z = [f32::INFINITY, f32::NEG_INFINITY];
        for r in records.iter() {
            for axis in 0..2 {
                lo[axis] = lo[axis].min(r.lo[axis]);
                hi[axis] = hi[axis].max(r.hi[axis]);
            }
            z = [z[0].min(r.lo[2]), z[1].max(r.hi[2])];
        }
        let count = records.len();
        if count <= 8 {
            nodes[0] = HeightNode {
                lo,
                hi,
                z,
                a: offset as u32,
                b: (offset + count) as u32,
                leaf: true,
            };
            return;
        }
        let axis = usize::from(f64::from(hi[1]) - f64::from(lo[1]) > f64::from(hi[0]) - f64::from(lo[0]));
        let middle = count / 2;
        records.select_nth_unstable_by(middle, |a, b| {
            a.centre[axis].total_cmp(&b.centre[axis]).then(a.index.cmp(&b.index))
        });
        let (low, high) = records.split_at_mut(middle);
        let (root, rest) = nodes.split_first_mut().expect("a node per subtree");
        let (lower, upper) = rest.split_at_mut(crate::hollow::subtree_nodes(middle));
        let (a, b) = (base + 1, base + 1 + lower.len() as u32);
        *root = HeightNode { lo, hi, z, a, b, leaf: false };
        if count >= crate::hollow::PARALLEL_BUILD_MIN {
            rayon::join(|| Self::build(low, offset, lower, a), || Self::build(high, offset + middle, upper, b));
        } else {
            Self::build(low, offset, lower, a);
            Self::build(high, offset + middle, upper, b);
        }
    }
    fn reaches(node: &HeightNode, x: f64, y: f64) -> bool {
        let (lo, hi) = (node.lo.map(f64::from), node.hi.map(f64::from));
        let padding = 2e-8 * (hi[0] - lo[0]).max(hi[1] - lo[1]) + 1e-7;
        !(x < lo[0] - padding
            || x > hi[0] + padding
            || y < lo[1] - padding
            || y > hi[1] + padding)
    }
    /// Whether a face over (`x`, `y`) lies strictly between heights `lo` and
    /// `hi` there: `any(tris, x, y, &|h| h > lo && h < hi)`, without visiting
    /// the nodes whose faces all lie above `hi` or below `lo` (a face's height
    /// over a point is within its corners', give or take its barycentric
    /// slack, far below [`HEIGHT_MARGIN_MM`]). The supports' "is the part
    /// under this point" test walked every face over the point, all the way
    /// up through the part above (the maintainer: Auto prepare twice as fast,
    /// the same result).
    fn any_between(&self, tris: &[[Vertex; 3]], x: f64, y: f64, lo: f64, hi: f64) -> bool {
        self.between_at(0, tris, x, y, lo, hi)
    }
    fn between_at(&self, at: u32, tris: &[[Vertex; 3]], x: f64, y: f64, lo: f64, hi: f64) -> bool {
        let node = &self.nodes[at as usize];
        if !Self::reaches(node, x, y)
            || f64::from(node.z[0]) - HEIGHT_MARGIN_MM >= hi
            || f64::from(node.z[1]) + HEIGHT_MARGIN_MM <= lo
        {
            return false;
        }
        if !node.leaf {
            self.between_at(node.a, tris, x, y, lo, hi) || self.between_at(node.b, tris, x, y, lo, hi)
        } else {
            self.indices[node.a as usize..node.b as usize]
                .iter()
                .filter_map(|&i| height_at(&tris[i as usize], x, y))
                .any(|h| h > lo && h < hi)
        }
    }
    #[cfg(test)]
    fn any(&self, tris: &[[Vertex; 3]], x: f64, y: f64, predicate: &impl Fn(f64) -> bool) -> bool {
        self.any_at(0, tris, x, y, predicate)
    }
    #[cfg(test)]
    fn any_at(&self, at: u32, tris: &[[Vertex; 3]], x: f64, y: f64, predicate: &impl Fn(f64) -> bool) -> bool {
        let node = &self.nodes[at as usize];
        if !Self::reaches(node, x, y) {
            return false;
        }
        if !node.leaf {
            self.any_at(node.a, tris, x, y, predicate) || self.any_at(node.b, tris, x, y, predicate)
        } else {
            self.indices[node.a as usize..node.b as usize]
                .iter()
                .filter_map(|&i| height_at(&tris[i as usize], x, y))
                .any(predicate)
        }
    }
    /// Every triangle a vertical line at (x, y) crosses, with the height.
    /// Replaces scanning all triangles per support column (Sleptic: auto
    /// supports were "often very slow"; a Benchy scanned ~225k triangles
    /// for each of hundreds of columns, on every completion pass).
    fn visit(&self, tris: &[[Vertex; 3]], x: f64, y: f64, f: &mut impl FnMut(usize, f64)) {
        self.visit_at(0, tris, x, y, f);
    }
    fn visit_at(&self, at: u32, tris: &[[Vertex; 3]], x: f64, y: f64, f: &mut impl FnMut(usize, f64)) {
        let node = &self.nodes[at as usize];
        if !Self::reaches(node, x, y) {
            return;
        }
        if !node.leaf {
            self.visit_at(node.a, tris, x, y, f);
            self.visit_at(node.b, tris, x, y, f);
        } else {
            for &i in &self.indices[node.a as usize..node.b as usize] {
                if let Some(h) = height_at(&tris[i as usize], x, y) {
                    f(i as usize, h);
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "tests_support_height.rs"]
mod tests_height;

#[cfg(test)]
#[path = "tests_support_speed.rs"]
mod tests_speed;

/// Sample downward faces on a world-aligned XY grid and include local minimum
/// vertices. Grid placement does not depend on triangle size or stored normals.
/// Each connected, equal-height minimum plateau receives one mandatory contact,
/// even when a different minimum is closer than the configured grid spacing.
pub fn sample_contacts(
    mesh: &IndexedMesh,
    settings: &SupportSettings,
) -> Result<Vec<SupportPoint>, SupportError> {
    settings.validate().map_err(SupportError::Settings)?;
    if crate::orient::prints_without_supports(mesh, settings.overhang_angle_deg) {
        return Ok(Vec::new());
    }
    sample_contacts_inner(mesh, settings, None, None)
}

/// [`sample_contacts`] for a model whose surface tree the caller already
/// has: `access` is that tree in the model's own coordinates with the
/// rotation and shift that place it as `mesh` is placed. Auto orient scores
/// dozens of poses of one model; building the tree again for each took most
/// of its time (R86).
pub(crate) fn sample_contacts_placed(
    mesh: &IndexedMesh,
    settings: &SupportSettings,
    access: (&crate::hollow::Tree, glam::DQuat, glam::DVec3),
    topology: Option<&ContactTopology>,
) -> Result<Vec<SupportPoint>, SupportError> {
    settings.validate().map_err(SupportError::Settings)?;
    if crate::orient::prints_without_supports(mesh, settings.overhang_angle_deg) {
        return Ok(Vec::new());
    }
    sample_contacts_inner(mesh, settings, Some(access), topology)
}

/// Connectivity is unchanged by a finalist's placement. Preserve face/edge
/// insertion order, including duplicate neighbours on non-manifold meshes.
/// Only the geometry-dependent predicates are repeated for each pose.
pub(crate) struct ContactTopology {
    neighbours: Vec<Vec<usize>>,
    /// Edges shared by exactly two faces: (end, end, face, face).
    edges: Vec<(u32, u32, usize, usize)>,
}
impl ContactTopology {
    pub(crate) fn new(mesh: &IndexedMesh) -> Self {
        Self {
            neighbours: vertex_neighbours(mesh),
            edges: face_edges(mesh),
        }
    }
}

fn vertex_neighbours(mesh: &IndexedMesh) -> Vec<Vec<usize>> {
    let mut neighbours = vec![Vec::new(); mesh.vertices.len()];
    for face in &mesh.faces {
        let [a, b, c] = face.vertices.map(|i| i.get() as usize);
        for (u, v) in [(a, b), (b, c), (c, a)] {
            neighbours[u].push(v);
            neighbours[v].push(u);
        }
    }
    neighbours
}

/// The edges shared by exactly two faces, as (end, end, face, face): the
/// only ones a wall can be found on (R327: a list, not the hash map it was,
/// which every finalist pose walked).
///
/// From a sorted list of every face's edges (each edge's faces then follow
/// one another, in face order): the map of lists it was built with before
/// took most of this for a large mesh, and gave the edges in a random order
/// each run (so no caller depends on their order; sorted they come the same
/// every time).
fn face_edges(mesh: &IndexedMesh) -> Vec<(u32, u32, usize, usize)> {
    let mut ends: Vec<(u32, u32, u32)> = Vec::with_capacity(mesh.faces.len() * 3);
    for (f, face) in mesh.faces.iter().enumerate() {
        let [a, b, c] = face.vertices.map(|i| i.get());
        for (u, v) in [(a, b), (b, c), (c, a)] {
            ends.push((u.min(v), u.max(v), f as u32));
        }
    }
    if ends.len() >= crate::hollow::PARALLEL_BUILD_MIN {
        use rayon::prelude::*;
        ends.par_sort_unstable();
    } else {
        ends.sort_unstable();
    }
    ends.chunk_by(|x, y| (x.0, x.1) == (y.0, y.1))
        .filter_map(|faces| match faces {
            &[(u, v, f), (_, _, g)] => Some((u, v, f as usize, g as usize)),
            _ => None,
        })
        .collect()
}

/// Overhang-only sampling with connectivity shared by orientation finalists.
pub(crate) fn sample_overhang_contacts_indexed(
    mesh: &IndexedMesh,
    settings: &SupportSettings,
    topology: &ContactTopology,
) -> Result<Vec<SupportPoint>, SupportError> {
    sample_contacts_inner(mesh, settings, None, Some(topology))
}

fn sample_contacts_inner(
    mesh: &IndexedMesh,
    settings: &SupportSettings,
    access: Option<(&crate::hollow::Tree, glam::DQuat, glam::DVec3)>,
    topology: Option<&ContactTopology>,
) -> Result<Vec<SupportPoint>, SupportError> {
    settings.validate().map_err(SupportError::Settings)?;
    let tris = triangles(mesh)?;
    let mut points = Vec::new();
    let spacing = settings.spacing_mm;
    // A face counts as an overhang only clearly past the overhang angle: a
    // face right at it (a part turned exactly 45 degrees) otherwise flipped
    // either way on float rounding, which differs between copies of the same
    // part placed apart, so identical copies got different supports.
    let threshold = settings.overhang_angle_deg.to_radians().cos() + 1e-5;
    let mut remaining_candidates = 1_000_000.0;
    let mut minima = vec![true; mesh.vertices.len()];
    // Vertices at the same height joined into flat patches, one array
    // (R327: a list per vertex, rebuilt for every orientation finalist,
    // left 24 threads waiting on the allocator).
    let mut parent: Vec<usize> = (0..mesh.vertices.len()).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let mut minimum_normals = vec![None; mesh.vertices.len()];
    for face in &mesh.faces {
        let t = face.vertices.map(|i| mesh.vertices[i.get() as usize]);
        let normal = compute_normal_from_triangle_vertices(&t).ok();
        for index in face.vertices {
            let i = index.get() as usize;
            for j in face.vertices {
                let j = j.get() as usize;
                if i != j && (mesh.vertices[i][2] - mesh.vertices[j][2]).abs() <= 1e-5 {
                    let (a, b) = (root(&mut parent, i), root(&mut parent, j));
                    if a != b {
                        parent[a.max(b)] = a.min(b);
                    }
                }
            }
            if let Some(n) = normal
                && n[2] < 0.0
                && minimum_normals[i].is_none_or(|old: sc_mesh_core::Normal| n[2] < old[2])
            {
                minimum_normals[i] = Some(n);
            }
            if face
                .vertices
                .iter()
                .any(|j| mesh.vertices[j.get() as usize][2] < mesh.vertices[i][2] - 1e-5)
            {
                minima[i] = false;
            }
        }
    }
    let persistence = match topology {
        Some(t) => minimum_persistence_indexed(mesh, &t.neighbours),
        None => minimum_persistence(mesh),
    };
    // Lowest points first so the grid cannot replace a true bottom contact.
    // Per flat patch: all its vertices minima, how long it lasts, and its
    // lowest-index vertex with a downward face.
    let count = mesh.vertices.len();
    let mut patch_minimum = vec![true; count];
    let mut patch_lasts = vec![0.0f64; count];
    let mut patch_rep: Vec<Option<usize>> = vec![None; count];
    for i in 0..count {
        let r = root(&mut parent, i);
        patch_minimum[r] &= minima[i];
        patch_lasts[r] = patch_lasts[r].max(persistence[i]);
        if minimum_normals[i].is_some() && patch_rep[r].is_none_or(|old| i < old) {
            patch_rep[r] = Some(i);
        }
    }
    let mut candidates = Vec::new();
    for r in 0..count {
        // A dip that rejoins lower material within MIN_ISLAND_HEIGHT_MM
        // never prints as an island (tessellation noise, a shallow bump):
        // no pin for it. Real islands the raster sees are still completed.
        if parent[r] == r
            && patch_minimum[r]
            && patch_lasts[r] >= MIN_ISLAND_HEIGHT_MM
            && let Some(i) = patch_rep[r]
        {
            candidates.push((i, &mesh.vertices[i]));
        }
    }
    candidates.sort_by(|(_, a), (_, b)| {
        a[2].total_cmp(&b[2])
            .then(a[0].total_cmp(&b[0]))
            .then(a[1].total_cmp(&b[1]))
    });
    for (i, v) in candidates {
        if let Some(normal) = minimum_normals[i] {
            points.push(SupportPoint {
                position: v.coords(),
                normal: normal.coords(),
            });
        }
    }
    // Contacts before this are island bottoms: a part needs them wherever
    // they are. The overhang grid after it only improves a surface.
    let mandatory = points.len();
    let narrow = narrow_overhang_faces(mesh, threshold);
    // The grid is anchored to the model's own centre, not the plate: a
    // plate-aligned grid gave every copy of the same part a different
    // pattern, depending on where it sat (Sleptic: six identical arranged
    // parts got different supports).
    let (grid_x, grid_y) = model_grid_origin(mesh);
    // Hexagonal grid with the square grid's worst gap: no overhang point is
    // farther than spacing / sqrt(2) from a contact, as on a square grid of
    // `spacing`, with about 23% fewer contacts (Sleptic: properly support with
    // the fewest contacts touching the part).
    let point_pitch = spacing * 1.5f64.sqrt();
    let row_pitch = point_pitch * 3f64.sqrt() / 2.0;
    // A wall the overhang hangs from holds it along its whole edge, like a
    // line of contacts. A grid point this close to such an edge adds
    // nothing: the gap between the wall and the next row stays within the
    // grid's own worst gap without it.
    let wall_reach = 2.0 * spacing / 2f64.sqrt() - row_pitch;
    let walls = WallEdges::new(mesh, threshold, wall_reach, topology);
    let edges = (settings.edge_clearance_mm > 0.0)
        .then(|| SharpEdges::new(mesh, &tris, threshold, settings.edge_clearance_mm, topology));
    for (face, t) in tris.iter().enumerate() {
        let Ok(normal) = compute_normal_from_triangle_vertices(t) else {
            continue;
        };
        if f64::from(-normal[2]) < threshold || narrow[face] {
            continue;
        }
        let min_x = t
            .iter()
            .map(|v| f64::from(v[0]))
            .fold(f64::INFINITY, f64::min);
        let max_x = t
            .iter()
            .map(|v| f64::from(v[0]))
            .fold(f64::NEG_INFINITY, f64::max);
        let min_y = t
            .iter()
            .map(|v| f64::from(v[1]))
            .fold(f64::INFINITY, f64::min);
        let max_y = t
            .iter()
            .map(|v| f64::from(v[1]))
            .fold(f64::NEG_INFINITY, f64::max);
        let y0 = ((min_y - grid_y) / row_pitch).ceil();
        let y1 = ((max_y - grid_y) / row_pitch).floor();
        let ny = (y1 - y0 + 1.0).max(0.0);
        let nx = ((max_x - min_x) / point_pitch).floor() + 1.0;
        if ny == 0.0 {
            continue;
        }
        if nx * ny > remaining_candidates {
            return Err(SupportError::SamplingLimit);
        }
        remaining_candidates -= nx * ny;
        for iy in 0..ny as i64 {
            let row = y0 as i64 + iy;
            let y = grid_y + row as f64 * row_pitch;
            // Odd rows sit half a pitch over (a hexagonal pattern).
            let offset = if row.rem_euclid(2) == 1 { 0.5 } else { 0.0 };
            let x0 = ((min_x - grid_x) / point_pitch - offset).ceil() as i64;
            let x1 = ((max_x - grid_x) / point_pitch - offset).floor() as i64;
            for ix in x0..=x1 {
                let x = grid_x + (ix as f64 + offset) * point_pitch;
                if let Some(z) = height_at(t, x, y)
                    && !walls.near([x, y, z])
                {
                    let (position, normal) = match &edges {
                        Some(edges) => edges.clear(&tris, [x, y, z], normal.coords().map(f64::from)),
                        None => ([x, y, z], normal.coords().map(f64::from)),
                    };
                    add_spaced(
                        &mut points,
                        SupportPoint {
                            position: position.map(|v| v as f32),
                            normal: normal.map(|v| v as f32),
                        },
                        spacing,
                    );
                }
            }
        }
    }
    // Sleptic: auto supports sometimes land where nobody could remove them.
    // An overhang-grid contact with the part all round it (no tool can
    // approach sideways, the same test auto orient scores access with) is
    // left out; the surface there prints unsupported rather than with a
    // support that cannot come off. Island bottoms always stay, and the
    // raster check still supports any island the slicer finds.
    if points.len() > mandatory {
        let own;
        let (tree, rotation, shift) = match access {
            Some(access) => access,
            None => {
                own = crate::hollow::Tree::from_mesh(mesh);
                (&own, glam::DQuat::IDENTITY, glam::DVec3::ZERO)
            }
        };
        let inverse = rotation.inverse();
        let mut index = 0;
        points.retain(|p| {
            index += 1;
            index <= mandatory || !unreachable(tree, p, inverse, shift)
        });
    }
    if settings.symmetric_supports {
        mirror_contacts(mesh, &mut points);
    }
    // A bed-level minimum is attached to the plate, including on mixed plates.
    points.retain(|p| p.position[2] > 0.02);
    Ok(points)
}

/// Sharp edges a support mark would round off: edges where the faces either
/// side meet at more than SHARP_EDGE_DEG and at least one faces down past
/// the overhang angle (a crease in the underside, or the rim of a ledge),
/// with the overhang faces bucketed in plan so a contact moved off an edge
/// can find the surface it lands on.
struct SharpEdges {
    clearance: f64,
    cell: f64,
    edges: Vec<(glam::DVec3, glam::DVec3)>,
    edge_cells: std::collections::HashMap<(i64, i64), Vec<usize>>,
    faces: Vec<(usize, [f64; 3])>,
    face_cells: std::collections::HashMap<(i64, i64), Vec<usize>>,
}

/// Faces meeting at more than this read as an edge rather than a curve.
const SHARP_EDGE_DEG: f64 = 30.0;

impl SharpEdges {
    fn new(
        mesh: &IndexedMesh,
        tris: &[[Vertex; 3]],
        threshold: f64,
        clearance: f64,
        topology: Option<&ContactTopology>,
    ) -> Self {
        use glam::DVec3;
        let cell = clearance.max(0.25) * 2.0;
        let key = |x: f64, y: f64| ((x / cell).floor() as i64, (y / cell).floor() as i64);
        let normals: Vec<Option<[f64; 3]>> = tris
            .iter()
            .map(|t| compute_normal_from_triangle_vertices(t).ok().map(|n| n.coords().map(f64::from)))
            .collect();
        let overhang = |f: usize| normals.get(f).copied().flatten().is_some_and(|n| -n[2] >= threshold);
        let own;
        let pairs = match topology {
            Some(t) => &t.edges,
            None => {
                own = face_edges(mesh);
                &own
            }
        };
        let vertex = |i: u32| DVec3::from_array(mesh.vertices[i as usize].coords().map(f64::from));
        let sharp = SHARP_EDGE_DEG.to_radians().cos();
        let mut edges = Vec::new();
        let mut edge_cells: std::collections::HashMap<(i64, i64), Vec<usize>> = Default::default();
        for &(u, v, f, g) in pairs {
            let (Some(a), Some(b)) = (normals.get(f).copied().flatten(), normals.get(g).copied().flatten())
            else {
                continue;
            };
            if !(overhang(f) || overhang(g)) || DVec3::from_array(a).dot(DVec3::from_array(b)) > sharp {
                continue;
            }
            let (p, q) = (vertex(u), vertex(v));
            let (lo, hi) = (p.min(q) - DVec3::splat(clearance), p.max(q) + DVec3::splat(clearance));
            let (k0, k1) = (key(lo.x, lo.y), key(hi.x, hi.y));
            if (k1.0 - k0.0 + 1) * (k1.1 - k0.1 + 1) > 4096 {
                continue;
            }
            for i in k0.0..=k1.0 {
                for j in k0.1..=k1.1 {
                    edge_cells.entry((i, j)).or_default().push(edges.len());
                }
            }
            edges.push((p, q));
        }
        let mut faces = Vec::new();
        let mut face_cells: std::collections::HashMap<(i64, i64), Vec<usize>> = Default::default();
        for (f, t) in tris.iter().enumerate() {
            let Some(n) = normals[f].filter(|_| overhang(f)) else {
                continue;
            };
            let (mut x0, mut x1, mut y0, mut y1) =
                (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
            for v in t {
                x0 = x0.min(f64::from(v[0]));
                x1 = x1.max(f64::from(v[0]));
                y0 = y0.min(f64::from(v[1]));
                y1 = y1.max(f64::from(v[1]));
            }
            let (k0, k1) = (key(x0, y0), key(x1, y1));
            if (k1.0 - k0.0 + 1) * (k1.1 - k0.1 + 1) > 4096 {
                continue;
            }
            for i in k0.0..=k1.0 {
                for j in k0.1..=k1.1 {
                    face_cells.entry((i, j)).or_default().push(faces.len());
                }
            }
            faces.push((f, n));
        }
        Self { clearance, cell, edges, edge_cells, faces, face_cells }
    }

    fn key(&self, x: f64, y: f64) -> (i64, i64) {
        ((x / self.cell).floor() as i64, (y / self.cell).floor() as i64)
    }

    /// The nearest sharp-edge point to `p` closer than the clearance, if any.
    fn nearest(&self, p: glam::DVec3) -> Option<(f64, glam::DVec3)> {
        let ids = self.edge_cells.get(&self.key(p.x, p.y))?;
        ids.iter()
            .map(|&i| {
                let (a, b) = self.edges[i];
                let d = b - a;
                let t = ((p - a).dot(d) / d.length_squared().max(1e-18)).clamp(0.0, 1.0);
                let q = a + d * t;
                (q.distance(p), q)
            })
            .filter(|(d, _)| *d < self.clearance)
            .min_by(|a, b| a.0.total_cmp(&b.0))
    }

    /// `p` (on a face with normal `n`) moved in plan straight away from the
    /// nearest sharp edge until it is the clearance away from every edge,
    /// onto the overhang surface there: the same surface (within the
    /// clearance in height) and still facing down past the overhang angle.
    /// It is tried at a quarter, half, three quarters and all of the
    /// distance still missing, so it moves no further than it must. A point
    /// no edge is near, or one that cannot get clear on that surface, stays
    /// where it is.
    fn clear(&self, tris: &[[Vertex; 3]], p: [f64; 3], n: [f64; 3]) -> ([f64; 3], [f64; 3]) {
        let here = glam::DVec3::from_array(p);
        let Some((distance, edge)) = self.nearest(here) else {
            return (p, n);
        };
        let away = (here - edge).truncate();
        if away.length() <= 1e-6 {
            return (p, n);
        }
        let away = away.normalize();
        let missing = self.clearance - distance;
        for step in 1..=4 {
            let xy = here.truncate() + away * (missing * step as f64 / 4.0 + 1e-3);
            let Some(ids) = self.face_cells.get(&self.key(xy.x, xy.y)) else {
                continue;
            };
            let landed = ids
                .iter()
                .filter_map(|&i| {
                    let (f, normal) = self.faces[i];
                    height_at(&tris[f], xy.x, xy.y).map(|z| (z, normal))
                })
                .filter(|(z, _)| (z - here.z).abs() <= self.clearance)
                .min_by(|a, b| (a.0 - here.z).abs().total_cmp(&(b.0 - here.z).abs()));
            if let Some((z, normal)) = landed {
                let moved = glam::DVec3::new(xy.x, xy.y, z);
                if self.nearest(moved).is_none() {
                    return (moved.to_array(), normal);
                }
            }
        }
        (p, n)
    }
}

/// Edges where an overhang face meets a face going down from it (a wall
/// holding the overhang up), bucketed by `reach`-sized cells for
/// [`WallEdges::near`]. An edge whose neighbour rises from it is a free rim
/// and is not a wall.
struct WallEdges {
    reach: f64,
    /// Only looked up, never iterated: hashed fast ([`LookupHasher`]).
    cells: std::collections::HashMap<(i64, i64, i64), Vec<(glam::DVec3, glam::DVec3)>, std::hash::BuildHasherDefault<LookupHasher>>,
}

impl WallEdges {
    fn new(
        mesh: &IndexedMesh,
        threshold: f64,
        reach: f64,
        topology: Option<&ContactTopology>,
    ) -> Self {
        use glam::DVec3;
        let mut cells: std::collections::HashMap<_, Vec<_>, std::hash::BuildHasherDefault<LookupHasher>> = Default::default();
        let mut walls = Self {
            reach,
            cells: Default::default(),
        };
        if reach <= 0.0 {
            return walls;
        }
        let vertex = |i: u32| DVec3::from_array(mesh.vertices[i as usize].coords().map(f64::from));
        // Each face's overhang flag once (R327: it was worked out for every
        // edge, three times per face).
        let overhangs: Vec<bool> = mesh
            .faces
            .iter()
            .map(|face| {
                let t = face.vertices.map(|i| mesh.vertices[i.get() as usize]);
                compute_normal_from_triangle_vertices(&t).is_ok_and(|n| f64::from(-n[2]) >= threshold)
            })
            .collect();
        let overhang = |f: usize| overhangs[f];
        let own;
        let edges = match topology {
            Some(t) => &t.edges,
            None => {
                own = face_edges(mesh);
                &own
            }
        };
        let cell = |p: DVec3| {
            (
                (p.x / reach).floor() as i64,
                (p.y / reach).floor() as i64,
                (p.z / reach).floor() as i64,
            )
        };
        for &(u, v, f, g) in edges {
            let other = match (overhang(f), overhang(g)) {
                (true, false) => g,
                (false, true) => f,
                _ => continue,
            };
            let (a, b) = (vertex(u), vertex(v));
            let Some(&third) = mesh.faces[other]
                .vertices
                .iter()
                .find(|i| i.get() != u && i.get() != v)
            else {
                continue;
            };
            if vertex(third.get()).z >= a.z.min(b.z) - 1e-4 {
                continue;
            }
            // A segment whose reach spans more than 4096 cells is left out,
            // as it always was.
            let (lo, hi) = (
                cell(a.min(b) - DVec3::splat(reach)),
                cell(a.max(b) + DVec3::splat(reach)),
            );
            if (hi.0 - lo.0 + 1) * (hi.1 - lo.1 + 1) * (hi.2 - lo.2 + 1) > 4096 {
                continue;
            }
            // Filed in the cells its own bounds touch (a hair wider, for the
            // rounding of a point on it to its cell); [`WallEdges::near`]
            // looks in the cells round a point. Filed in every cell within
            // reach, each wall edge took 27 or more map entries, for every
            // orient finalist (the maintainer: Auto prepare as fast as
            // PreForm).
            let (lo, hi) = (
                cell(a.min(b) - DVec3::splat(WALL_FILE_SLACK_MM)),
                cell(a.max(b) + DVec3::splat(WALL_FILE_SLACK_MM)),
            );
            for i in lo.0..=hi.0 {
                for j in lo.1..=hi.1 {
                    for k in lo.2..=hi.2 {
                        cells.entry((i, j, k)).or_default().push((a, b));
                    }
                }
            }
        }
        walls.cells = cells;
        walls
    }

    /// Whether `p` is within reach of a wall edge.
    fn near(&self, p: [f64; 3]) -> bool {
        let p = glam::DVec3::from_array(p);
        let key = (
            (p.x / self.reach).floor() as i64,
            (p.y / self.reach).floor() as i64,
            (p.z / self.reach).floor() as i64,
        );
        // A segment within reach of `p` has a point within reach of it, in
        // a cell at most one away from `p`'s on each axis (cells are as
        // wide as the reach), where the segment is filed.
        (-1..=1).any(|i| {
            (-1..=1).any(|j| {
                (-1..=1).any(|k| {
                    self.cells.get(&(key.0 + i, key.1 + j, key.2 + k)).is_some_and(|segments| {
                        segments.iter().any(|&(a, b)| {
                            let d = b - a;
                            let t = ((p - a).dot(d) / d.length_squared().max(1e-18)).clamp(0.0, 1.0);
                            (a + d * t).distance(p) <= self.reach
                        })
                    })
                })
            })
        })
    }
}

/// How much wider (mm) than its own bounds a wall segment is filed
/// ([`WallEdges::new`]): far more than the rounding of a coordinate divided
/// by the cell size, which could put a point just over a cell's edge.
const WALL_FILE_SLACK_MM: f64 = 1e-6;

/// Origin of a model's overhang sampling grid: its XY bounding-box centre,
/// offset half a step so grid lines do not run along a symmetric part's
/// centre edges. Moving a part moves its grid with it.
fn model_grid_origin(mesh: &IndexedMesh) -> (f64, f64) {
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    for v in &mesh.vertices {
        for axis in 0..2 {
            lo[axis] = lo[axis].min(f64::from(v[axis]));
            hi[axis] = hi[axis].max(f64::from(v[axis]));
        }
    }
    if !lo[0].is_finite() {
        return (0.0, 0.0);
    }
    (0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1]))
}

/// Whether a support at `point` could not be reached to remove it: just
/// under the contact, the part blocks every sideways approach within 8 mm
/// (the access test of [`orientation_access_indexed`]).
fn unreachable(
    tree: &crate::hollow::Tree,
    point: &SupportPoint,
    inverse: glam::DQuat,
    shift: glam::DVec3,
) -> bool {
    use glam::DVec3;
    // The tree is in the model's own coordinates: the placed point and the
    // four sideways directions are taken back there.
    let approach =
        inverse * (DVec3::from_array(point.position.map(f64::from)) - DVec3::Z * 0.25 - shift);
    [DVec3::X, -DVec3::X, DVec3::Y, -DVec3::Y]
        .into_iter()
        .all(|direction| tree.ray_any(approach, inverse * direction, 0.05, 8.0))
}

/// A local minimum whose patch rejoins lower material within this height
/// (mm) is not an island worth a support (Sleptic: auto supports
/// "overcompensate on super small overhangs").
const MIN_ISLAND_HEIGHT_MM: f64 = 0.1;

/// Overhang regions narrower than this (mm) print fine without supports:
/// a small lip or chamfer bridges from the wall it hangs off.
const MIN_OVERHANG_WIDTH_MM: f64 = 1.0;

/// How long (mm of height) each vertex's local-minimum patch stays a
/// separate island: a bottom-up sweep joins each vertex to its lower
/// neighbours; when two patches meet, the younger one (higher birth)
/// ends there. `INFINITY` for each shell's lowest patch, 0 for vertices
/// that start no patch.
fn minimum_persistence(mesh: &IndexedMesh) -> Vec<f64> {
    minimum_persistence_indexed(mesh, &vertex_neighbours(mesh))
}

fn minimum_persistence_indexed(mesh: &IndexedMesh, neighbours: &[Vec<usize>]) -> Vec<f64> {
    let n = mesh.vertices.len();
    let z = |i: usize| f64::from(mesh.vertices[i][2]);
    let mut order: Vec<usize> = (0..n).collect();
    // A total order (height, then index), so sorting on several threads gives
    // the same order (a large mesh's finalists sort a million vertices each).
    if n >= crate::hollow::PARALLEL_BUILD_MIN {
        use rayon::prelude::*;
        order.par_sort_unstable_by(|&a, &b| z(a).total_cmp(&z(b)).then(a.cmp(&b)));
    } else {
        order.sort_by(|&a, &b| z(a).total_cmp(&z(b)).then(a.cmp(&b)));
    }
    let mut rank = vec![0; n];
    for (r, &i) in order.iter().enumerate() {
        rank[i] = r;
    }
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let mut persistence = vec![0.0; n];
    let mut alive = vec![false; n];
    for &v in &order {
        let mut root: Option<usize> = None;
        for &u in &neighbours[v] {
            if rank[u] > rank[v] {
                continue;
            }
            let ru = find(&mut parent, u);
            match root {
                None => root = Some(ru),
                Some(r) if r != ru => {
                    // Roots are birth vertices: the older (lower) survives.
                    let (old, young) = if rank[r] < rank[ru] { (r, ru) } else { (ru, r) };
                    persistence[young] = z(v) - z(young);
                    alive[young] = false;
                    parent[young] = old;
                    root = Some(old);
                }
                _ => {}
            }
        }
        match root {
            Some(r) => parent[v] = r,
            None => alive[v] = true,
        }
    }
    for i in 0..n {
        if alive[i] {
            persistence[i] = f64::INFINITY;
        }
    }
    persistence
}

/// Overhang faces (facing down past the overhang angle) in connected
/// regions narrower than `MIN_OVERHANG_WIDTH_MM`, measured as twice the
/// region's plan area over its outline length (a strip's width).
fn narrow_overhang_faces(mesh: &IndexedMesh, threshold: f64) -> Vec<bool> {
    narrow_overhang_faces_within(mesh, threshold, MIN_OVERHANG_WIDTH_MM)
}

/// [`narrow_overhang_faces`] narrower than `width` mm (the support planner's
/// modes choose their own).
pub(crate) fn narrow_overhang_faces_within(mesh: &IndexedMesh, threshold: f64, width: f64) -> Vec<bool> {
    use rayon::prelude::*;
    let n = mesh.faces.len();
    let big = n >= crate::hollow::PARALLEL_BUILD_MIN;
    let corners = |f: usize| mesh.faces[f].vertices.map(|i| i.get());
    let facing = |f: usize| {
        let t = corners(f).map(|i| mesh.vertices[i as usize]);
        compute_normal_from_triangle_vertices(&t).is_ok_and(|nm| f64::from(-nm[2]) >= threshold)
    };
    let over: Vec<bool> = if big { (0..n).into_par_iter().map(facing).collect() } else { (0..n).map(facing).collect() };
    // Each overhang face's edges by their ends, sorted: an edge's faces
    // together, in face order (as a map of lists had them, R-speed: building
    // that map was most of this on a large mesh, for every orient finalist).
    let mut edges: Vec<(u32, u32, u32)> = Vec::new();
    for f in (0..n).filter(|&f| over[f]) {
        let [a, b, c] = corners(f);
        for (u, v) in [(a, b), (b, c), (c, a)] {
            edges.push((u.min(v), u.max(v), f as u32));
        }
    }
    if big {
        edges.par_sort_unstable();
    } else {
        edges.sort_unstable();
    }
    let groups = || edges.chunk_by(|x, y| (x.0, x.1) == (y.0, y.1));
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for faces in groups() {
        for pair in faces.windows(2) {
            let (a, b) = (find(&mut parent, pair[0].2 as usize), find(&mut parent, pair[1].2 as usize));
            if a != b {
                parent[a.max(b)] = a.min(b);
            }
        }
    }
    let xy = |i: u32| {
        let v = mesh.vertices[i as usize];
        [f64::from(v[0]), f64::from(v[1])]
    };
    // Each region's plan area and outline, by its root face.
    let mut area = vec![0.0f64; n];
    let mut outline = vec![0.0f64; n];
    for f in (0..n).filter(|&f| over[f]) {
        let [a, b, c] = corners(f).map(xy);
        let root = find(&mut parent, f);
        area[root] += ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])).abs() / 2.0;
    }
    for faces in groups() {
        if let [(u, v, f)] = faces {
            let (a, b) = (xy(*u), xy(*v));
            let root = find(&mut parent, *f as usize);
            outline[root] += (b[0] - a[0]).hypot(b[1] - a[1]);
        }
    }
    (0..n)
        .map(|f| {
            over[f] && {
                let root = find(&mut parent, f);
                let p = outline[root];
                p > 0.0 && 2.0 * area[root] / p < width
            }
        })
        .collect()
}

/// Detect a vertical mirror plane through the surface-area centre. Candidates
/// include XY axes, principal axes and horizontal face normals. Reflected
/// vertices, edge midpoints and face centres must lie within 0.01 mm of the
/// actual surface, using the existing distance BVH (independent of tessellation).
/// Returns the horizontal unit normal and plane offset, `dot(normal, xy) = offset`.
pub fn symmetry_plane(mesh: &IndexedMesh) -> Option<([f32; 2], f32)> {
    use glam::DVec3;
    let tris = triangles(mesh).ok()?;
    if tris.is_empty() {
        return None;
    }
    let tree = crate::hollow::Tree::from_mesh(mesh);
    let mut centre = DVec3::ZERO;
    let mut total = 0.0;
    let mut candidates = vec![[1.0_f64, 0.0], [0.0, 1.0]];
    for t in &tris {
        let [a, b, c] = t.map(|v| DVec3::from_array(v.coords().map(f64::from)));
        let n = (b - a).cross(c - a);
        let area = n.length();
        centre += (a + b + c) / 3.0 * area;
        total += area;
        let horizontal = n.truncate();
        if horizontal.length_squared() > 1e-12 && candidates.len() < 66 {
            let n = horizontal.normalize();
            let v = [n.x, n.y];
            if candidates
                .iter()
                .all(|p| (p[0] * v[1] - p[1] * v[0]).abs() > 1e-4)
            {
                candidates.push(v);
            }
        }
    }
    if total <= 0.0 {
        return None;
    }
    centre /= total;
    let mut moments = [0.0; 3];
    for v in &mesh.vertices {
        let x = f64::from(v[0]) - centre.x;
        let y = f64::from(v[1]) - centre.y;
        moments[0] += x * x;
        moments[1] += x * y;
        moments[2] += y * y;
    }
    let angle = 0.5 * (2.0 * moments[1]).atan2(moments[0] - moments[2]);
    candidates.extend([[angle.cos(), angle.sin()], [-angle.sin(), angle.cos()]]);
    for n in candidates {
        let normal = DVec3::new(n[0], n[1], 0.0);
        let offset = normal.dot(centre);
        let matches = tris.iter().all(|t| {
            let [a, b, c] = t.map(|v| DVec3::from_array(v.coords().map(f64::from)));
            [
                a,
                b,
                c,
                (a + b) * 0.5,
                (a + c) * 0.5,
                (b + c) * 0.5,
                (a + b + c) / 3.0,
            ]
            .into_iter()
            .all(|p| tree.near(p - normal * (2.0 * (normal.dot(p) - offset)), 0.01))
        });
        if matches {
            return Some(([n[0] as f32, n[1] as f32], offset as f32));
        }
    }
    None
}

fn mirror_contacts(mesh: &IndexedMesh, points: &mut Vec<SupportPoint>) {
    if let Some((n, offset)) = symmetry_plane(mesh) {
        for mut p in points.clone() {
            let distance = 2.0 * (n[0] * p.position[0] + n[1] * p.position[1] - offset);
            let direction = 2.0 * (n[0] * p.normal[0] + n[1] * p.normal[1]);
            for (axis, component) in n.iter().enumerate() {
                p.position[axis] -= distance * component;
                p.normal[axis] -= direction * component;
            }
            add_spaced(points, p, 0.01);
        }
    }
}

// Detect each model independently, so a pair of asymmetric models cannot
// accidentally qualify as one symmetric assembly.
fn mirror_scene_contacts(
    scene: &sc_scene::Scene,
    points: &mut Vec<SupportPoint>,
) -> Result<(), SupportError> {
    let owners = support_owners(scene, points);
    let distinct: std::collections::BTreeSet<_> = owners.iter().flatten().copied().collect();
    for id in distinct {
        let mesh = sc_scene::bake_leaf_to_world(scene, id).map_err(SupportError::Scene)?;
        let mut local: Vec<_> = points
            .iter()
            .zip(&owners)
            .filter_map(|(p, owner)| (*owner == Some(id)).then_some(*p))
            .collect();
        mirror_contacts(&mesh, &mut local);
        for point in local {
            add_spaced(points, point, 0.01);
        }
    }
    Ok(())
}

/// Shaft diameter for a contact carrying the given island area. The reference
/// area is one spacing cell; growth follows radius squared, with explicit bounds.
pub fn column_diameter(settings: &SupportSettings, area_mm2: f64) -> f64 {
    (settings.shaft_diameter_mm * (area_mm2 / settings.spacing_mm.powi(2)).sqrt()).clamp(
        settings.min_column_diameter_mm,
        settings.max_column_diameter_mm,
    )
}

fn add_spaced(points: &mut Vec<SupportPoint>, point: SupportPoint, spacing: f64) {
    if points.iter().all(|p| {
        let dx = f64::from(p.position[0] - point.position[0]);
        let dy = f64::from(p.position[1] - point.position[1]);
        let dz = f64::from(p.position[2] - point.position[2]);
        dx * dx + dy * dy + dz * dz >= spacing * spacing * 0.999
    }) {
        points.push(point);
    }
}

/// Build ten-sided, closed support columns. Contacts obstructed below are skipped.
/// The tip penetrates the surface by 0.02 mm to avoid a coplanar slicing seam.
/// Input mesh and contacts must already include the process lift.
pub fn build_supports(
    mesh: &IndexedMesh,
    contacts: &[SupportPoint],
    settings: &SupportSettings,
) -> Result<SupportStructure, SupportError> {
    build_supports_with_tolerance(mesh, None, contacts, settings, 1e-4)
}

/// `mesh` is everything columns must not drill through (every model on the
/// plate); `own`, when given, is the supported model alone, whose downward
/// faces set each column's load.
pub(crate) fn build_supports_with_tolerance(
    mesh: &IndexedMesh,
    own: Option<&IndexedMesh>,
    contacts: &[SupportPoint],
    settings: &SupportSettings,
    surface_tolerance: f64,
) -> Result<SupportStructure, SupportError> {
    build_supports_on_plate(mesh, own, contacts, settings, surface_tolerance, None)
}

/// The search structures support building reads from a mesh: its
/// triangles, the height tree under them and the solid for clearance checks.
/// Built once per support pass and reused by every island pass, since the
/// models do not move between passes (R92: rebuilding them for a 225k
/// triangle Benchy was most of each pass's build).
pub(crate) struct ModelIndex {
    tris: Vec<[Vertex; 3]>,
    heights: HeightTree,
    pub(crate) solid: crate::hollow::Tree,
    /// Supports already checked against these models (R325), by their
    /// geometry: island passes rebuild most supports unchanged.
    touches: std::cell::RefCell<std::collections::HashMap<u64, bool>>,
    /// The strict check ([`model_touches_holding`]) and the islands' contacts
    /// it lets brush the part as before, by position bits: the support
    /// planner's, set before each build. `None` (manual supports, the classic
    /// passes) keeps the reach every contact had before R348: strict, the
    /// classic completion left 6 more islands on 60 models tilted (74 to 80).
    islands: std::cell::RefCell<Option<std::collections::HashSet<[u32; 3]>>>,
}

impl ModelIndex {
    pub(crate) fn new(mesh: &IndexedMesh) -> Result<Self, SupportError> {
        let tris = triangles(mesh)?;
        // A big mesh's two trees are built at once (they are independent).
        let (heights, solid) = if mesh.faces.len() >= crate::hollow::PARALLEL_BUILD_MIN {
            rayon::join(|| HeightTree::new(&tris), || crate::hollow::Tree::from_mesh(mesh))
        } else {
            (HeightTree::new(&tris), crate::hollow::Tree::from_mesh(mesh))
        };
        Ok(Self {
            tris,
            heights,
            solid,
            touches: Default::default(),
            islands: Default::default(),
        })
    }
}

/// Indexes kept for one support pass: every model on the plate together, and
/// each supported model alone (for its contacts' loads).
#[derive(Default)]
pub(crate) struct IndexCache {
    plate: std::cell::OnceCell<std::rc::Rc<ModelIndex>>,
    own: std::cell::RefCell<std::collections::BTreeMap<sc_scene::NodeId, std::rc::Rc<ModelIndex>>>,
}

/// [`build_supports_with_tolerance`] on a plate of half-size `plate`
/// (scene XY is plate-centred): leaning columns keep their feet on it.
pub(crate) fn build_supports_on_plate(
    mesh: &IndexedMesh,
    own: Option<&IndexedMesh>,
    contacts: &[SupportPoint],
    settings: &SupportSettings,
    surface_tolerance: f64,
    plate: Option<[f64; 2]>,
) -> Result<SupportStructure, SupportError> {
    settings.validate().map_err(SupportError::Settings)?;
    let index = ModelIndex::new(mesh)?;
    let own = own.map(ModelIndex::new).transpose()?;
    build_supports_indexed(
        &index,
        own.as_ref(),
        contacts,
        &ContactTips::new(),
        settings,
        surface_tolerance,
        plate,
    )
}

/// [`build_supports_on_plate`] from indexes already built.
/// SLEPTIC_PROFILE_ORIENT / SLEPTIC_PROFILE_PLAN: the support builder's
/// steps, CPU time summed over threads, nanoseconds ([`build_step_report`]).
static BUILD_STEPS: [std::sync::atomic::AtomicU64; 9] = [const { std::sync::atomic::AtomicU64::new(0) }; 9];
const BUILD_STEP_NAMES: [&str; 9] = ["loads", "head", "contacts", "grow", "touching", "branches", "braces", "extras", "raft"];

fn profiling_build() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var_os("SLEPTIC_PROFILE_ORIENT").is_some() || std::env::var_os("SLEPTIC_PROFILE_PLAN").is_some()
    })
}

/// The builder's step times since the last report, and reset.
pub(crate) fn build_step_report() -> String {
    BUILD_STEPS
        .iter()
        .zip(BUILD_STEP_NAMES)
        .map(|(t, name)| format!("{name} {:.2}", t.swap(0, std::sync::atomic::Ordering::Relaxed) as f64 / 1e9))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Laps of the support builder's steps into [`BUILD_STEPS`].
struct BuildLaps(Option<std::time::Instant>);

impl BuildLaps {
    fn new() -> Self {
        Self(profiling_build().then(std::time::Instant::now))
    }
    fn lap(&mut self, step: usize) {
        if let Some(at) = self.0 {
            BUILD_STEPS[step].fetch_add(at.elapsed().as_nanos() as u64, std::sync::atomic::Ordering::Relaxed);
            self.0 = Some(std::time::Instant::now());
        }
    }
}

pub(crate) fn build_supports_indexed(
    index: &ModelIndex,
    own: Option<&ModelIndex>,
    contacts: &[SupportPoint],
    tips: &ContactTips,
    settings: &SupportSettings,
    surface_tolerance: f64,
    plate: Option<[f64; 2]>,
) -> Result<SupportStructure, SupportError> {
    use glam::DVec3;
    settings.validate().map_err(SupportError::Settings)?;
    let (tris, heights, solid) = (&index.tris, &index.heights, &index.solid);
    // Which contacts' supports keep the gap from the parts (R349).
    let islands = index.islands.borrow().clone();
    let keep_gap = |p: &SupportPoint| keeps_gap(&islands, p);
    // Tips follow the part's own surface (R348).
    let refined: Vec<SupportPoint> = contacts.iter().map(|p| on_surface(index, p)).collect();
    let contacts = &refined[..];
    let floor = if settings.raft {
        settings.raft_thickness_mm
    } else {
        0.0
    };
    let mut result = SupportStructure::default();
    // Each column's tips' wider bases (TIP_TAPER), added last.
    let mut extras: Vec<Vec<IndexedMesh>> = Vec::new();
    let mut laps = BuildLaps::new();
    // Loads come from the supported model's own faces: scanning every model
    // on a filled plate each pass cost more than the part's own supports.
    let loads = match own {
        Some(own) => contact_island_loads(&own.tris, &own.heights, contacts, false),
        None => contact_island_loads(tris, heights, contacts, false),
    };
    laps.lap(0);
    // Per built column: XY, stands on the plate, shaft bottom / top, diameter.
    let mut shafts: Vec<([f64; 2], bool, f64, f64, f64)> = Vec::new();
    // Contacts with a clear way straight down: built as standard pillars and
    // trees once all are known (R86).
    let mut free = Vec::new();
    // Contacts no column can reach from the plate (R325).
    let mut deferred: Vec<usize> = Vec::new();
    for (index, (point, (_, area))) in contacts.iter().zip(&loads).enumerate() {
        // The contact's own tip (R347); the rest is the part's.
        let own_tip = contact_settings(settings, tips, point);
        let settings = &own_tip;
        let mut diameter = column_diameter(settings, *area);
        let [x, y, z] = point.position.map(f64::from);
        if point
            .position
            .iter()
            .chain(point.normal.iter())
            .any(|c| !c.is_finite())
            || point.normal.iter().map(|v| v * v).sum::<f32>() < 1e-12
            || z <= floor + settings.lowest_contact_mm()
        {
            return Err(SupportError::InvalidContact);
        }
        let head = standard::head(
            &solid,
            &heights,
            &tris,
            index,
            point,
            diameter,
            settings.min_column_diameter_mm.min(diameter),
            settings,
            floor,
            plate,
            keep_gap(point),
        );
        laps.lap(1);
        if let Some(head) = head {
            free.push(head);
            continue;
        }
        let mut lower_surface: Option<f64> = None;
        heights.visit(&tris, x, y, &mut |_, h| {
            if h > floor + 1e-5 && h < z - surface_tolerance {
                lower_surface = Some(lower_surface.map_or(h, |m: f64| m.max(h)));
            }
        });
        // R325: a support never starts on the part. Over the part, the
        // contact leans to the plate or branches off another support below.
        if lower_surface.is_some() && surface_tolerance <= 1e-4 {
            deferred.push(index);
            continue;
        }
        // Mandatory raster contacts may land on the highest model surface
        // below the island. Starting there avoids drilling a plate column
        // through an existing solid. Short gaps shorten both transitions.
        let column_floor = lower_surface.map_or(floor, |h| h - 0.02);
        let base_height = settings.base_height_mm.min((z - column_floor) / 3.0);
        let tip_length = tip_length_above(settings, z - column_floor);
        // A column whose shaft runs into a model would be fused into it and
        // could not be removed (Sleptic: a Benchy got columns half inside its
        // bow and cabin wall). Beside a wall the shaft narrows to fit, down
        // to the thinnest column; a geometric contact that still does not
        // fit is dropped. A raster island contact keeps the thinnest column,
        // since an island must be held. The tips, meant to touch, are not
        // checked.
        let shaft_bottom = column_floor
            + if lower_surface.is_some() {
                tip_length
            } else {
                base_height
            };
        let fits = |d: f64| {
            let top = z - tip_length - d;
            (top <= shaft_bottom
                || bar_clear(
                    &solid,
                    [x, y, shaft_bottom],
                    [x, y, top],
                    d / 2.0 + COLUMN_GAP_MM,
                ))
                // Its top and the cone's last stretch keep the gap too (R349).
                && (!keep_gap(point)
                    || bar_clear(
                        &solid,
                        [x, y, top.max(shaft_bottom)],
                        [x, y, z - tip_length * CONE_SHARE],
                        d / 2.0 + CROWD_GAP_MM,
                    ))
        };
        let wanted = diameter;
        let thinnest = settings.min_column_diameter_mm.min(diameter);
        while !fits(diameter) && diameter > thinnest + 1e-9 {
            diameter = (diameter * 0.8).max(thinnest);
        }
        // Its tip goes straight up into the contact (R348).
        let facing = -f64::from(point.normal[2]) >= MIN_TIP_FACING * f64::from(glam::Vec3::from_array(point.normal).length());
        let straight = fits(diameter) && facing;
        // A column that would stand on the part (two contact marks) or does
        // not fit straight down leans away from the part instead, as far as
        // the branch angle allows, and drops to the plate where it can: one
        // contact, clear of the part (Sleptic, R83). Standing on the part, it
        // keeps clear of it too.
        if (lower_surface.is_some() || !straight)
            && let Some(lean) = lean_route(
                &solid,
                &heights,
                &tris,
                [x, y, z],
                DVec3::from_array(point.normal.map(f64::from)),
                &[wanted, thinnest],
                settings,
                floor,
                plate,
                // R325: to the plate only, never onto the part.
                Onto::Plate,
                keep_gap(point),
            )
        {
            let (mesh, extra) = lean_column(&lean, [x, y, z], DVec3::from_array(point.normal.map(f64::from)), &solid, settings, floor)?;
            result.columns.push(mesh);
            extras.push(extra);
            result.points.push(*point);
            // The leaning part, from the contact to the knee, is a member
            // like a branch: kept within MAX_LEAN_DEG (R91).
            let (dx, dy, dz) = (lean.knee[0] - x, lean.knee[1] - y, lean.knee[2] - z);
            result.paths.push(BranchPath {
                length_mm: (dx * dx + dy * dy + dz * dz).sqrt(),
                rise_mm: dz.abs(),
                inclination_deg: dx.hypot(dy).atan2(dz.abs()).to_degrees(),
            });
            shafts.push((
                [lean.knee[0], lean.knee[1]],
                lean.lower.is_none(),
                lean.lower
                    .map_or(floor + settings.base_height_mm, |h| h + lean.tip_length),
                lean.knee[2],
                lean.diameter,
            ));
            continue;
        }
        // R325: over the part, or with a shaft that would run into it, the
        // contact is held from another support instead (no column stands on
        // the part, none is fused into it).
        if lower_surface.is_some() || !straight {
            deferred.push(index);
            continue;
        }
        // Its base pad narrows the same way beside a part on the plate.
        let mut base_radius = settings.base_diameter_mm / 2.0;
        while lower_surface.is_none()
            && base_height > 0.02
            && base_radius > diameter / 2.0 + 1e-9
            && !bar_clear(
                &solid,
                [x, y, column_floor + 0.01],
                [x, y, column_floor + base_height],
                base_radius + COLUMN_GAP_MM,
            )
        {
            base_radius = (base_radius * 0.8).max(diameter / 2.0);
        }
        // A column standing on the model ends in a contact tip there too,
        // as in Chitubox / Lychee: a wide base pad fused to the part left a
        // scar the size of the pad (R58).
        // Each tip ends where a full tip of its length would (R104); a 45
        // degree shoulder widens it back to the shaft.
        let end = tip_end_radius(settings, tip_length, diameter / 2.0);
        // The wider base, where it clears (TIP_TAPER): an extra piece added
        // last. A column with a tip below it too keeps its tips as planned.
        let built = if lower_surface.is_some() {
            end
        } else {
            built_tip_end(
                settings,
                end,
                f64::INFINITY,
                DVec3::new(x, y, z),
                DVec3::new(x, y, z - tip_length),
                Member::Shoulder { down: DVec3::NEG_Z, radius: diameter / 2.0 },
                &solid,
            )
        };
        let column_extras = tip_extras(DVec3::new(x, y, z), DVec3::new(x, y, z - tip_length), settings, end, built)?;
        let shoulder = diameter / 2.0 - end;
        // The shaft's rings end where the tips start; each tip meets the part
        // at its own width (R346).
        let mut rings = match lower_surface {
            Some(_) => vec![
                (column_floor + tip_length, end),
                (column_floor + tip_length + shoulder, diameter / 2.0),
            ],
            None => foot_rings(column_floor, base_radius, column_floor + base_height, diameter / 2.0),
        };
        rings.extend([(z - tip_length - shoulder, diameter / 2.0), (z - tip_length, end)]);
        // Short columns have no room for both shoulders: keep the rings in
        // order (a ring at or below the one before it is dropped).
        let mut ordered: Vec<(f64, f64)> = Vec::with_capacity(rings.len());
        for ring in rings {
            if ordered.last().is_none_or(|last| ring.0 > last.0 + 1e-6) {
                ordered.push(ring);
            }
        }
        if ordered.len() < 2 {
            let top = ordered.last().map_or(z - tip_length, |r| r.0);
            ordered = vec![(top - 0.01, end), (top, end)];
        }
        let rings = ordered;
        let mut pieces = vec![contact_tip(
            DVec3::new(x, y, z),
            DVec3::from_array(point.normal.map(f64::from)),
            DVec3::new(x, y, z - tip_length),
            end,
            settings,
            Some(solid),
        )?];
        if let Some(h) = lower_surface {
            pieces.push(contact_tip(
                DVec3::new(x, y, h),
                normal_at(tris, heights, x, y, h),
                DVec3::new(x, y, column_floor + tip_length),
                end,
                settings,
                Some(solid),
            )?);
        }
        let vertices = rings
            .iter()
            .flat_map(|(height, radius)| {
                (0..ROUND_SIDES).map(move |i| {
                    let a = f64::from(i) * std::f64::consts::TAU / f64::from(ROUND_SIDES);
                    Vertex::new([
                        (x + radius * a.cos()) as f32,
                        (y + radius * a.sin()) as f32,
                        *height as f32,
                    ])
                })
            })
            .collect();
        // The shaft first: its lowest ring is the foot the raft is laid under.
        pieces.insert(0, closed_rings(vertices, ROUND_SIDES)?);
        result
            .columns
            .push(merge_meshes(pieces.iter()).ok_or(SupportError::UnrepresentableGeometry)?);
        extras.push(column_extras);
        result.points.push(*point);
        shafts.push((
            [x, y],
            lower_surface.is_none(),
            column_floor + base_height,
            z - tip_length,
            diameter,
        ));
    }
    // One contact per column first, then the other contacts of the trees.
    // Per column, the contacts it holds besides its leading one (a tree's).
    laps.lap(2);
    let mut held: Vec<Vec<SupportPoint>> = vec![Vec::new(); result.columns.len()];
    for built in standard::grow(&free, &solid, settings, floor)? {
        result.columns.push(built.mesh);
        extras.push(built.extras);
        result.points.push(contacts[built.contacts[0]]);
        held.push(built.contacts[1..].iter().map(|&i| contacts[i]).collect());
        let (xy, lo, hi, diameter) = built.shaft;
        shafts.push((xy, true, lo, hi, diameter));
        result.paths.extend(built.paths);
    }
    // R325: a contact over the part, or with no clear way down, branches off
    // the nearest support standing on the plate.
    let mut waiting: Vec<SupportPoint> = deferred.iter().map(|&i| contacts[i]).collect();
    // R325: a support touches the models only at its own contacts. Any other
    // that would (a shaft run into a part, a foot on one) is dropped, and the
    // contacts it held branch off another support instead where they can.
    laps.lap(3);
    let touching: std::collections::BTreeSet<usize> =
        touching_cached(index, &result.columns, contacts, settings);
    laps.lap(4);
    for &i in touching.iter().rev() {
        result.columns.remove(i);
        extras.remove(i);
        waiting.push(result.points.remove(i));
        waiting.extend(held.remove(i));
        shafts.remove(i);
    }
    for point in waiting {
        if let Some((mesh, path, extra)) = branch_to_support(&point, &shafts, &solid, &contact_settings(settings, tips, &point), keep_gap(&point))?
            && model_touches_holding(std::slice::from_ref(&mesh), contacts, index.islands.borrow().as_ref(), solid, settings).is_empty()
        {
            result.columns.push(mesh);
            extras.push(extra);
            result.points.push(point);
            held.push(Vec::new());
            result.paths.push(path);
            // Not a shaft of its own: nothing braces to a branch.
            shafts.push(([f64::NAN; 2], false, 0.0, 0.0, 0.0));
        }
    }
    result.points.extend(held.into_iter().flatten());
    laps.lap(5);
    // Tall pillars and trunks are braced into one network (R84).
    let before = result.columns.len();
    brace_columns(&mut result, &shafts, &solid, settings, floor, plate)?;
    let braces = result.columns.split_off(before);
    let bad = touching_cached(index, &braces, contacts, settings);
    result.columns.extend(braces.into_iter().enumerate().filter(|(i, _)| !bad.contains(i)).map(|(_, m)| m));
    laps.lap(6);
    // The tips' wider bases (TIP_TAPER), last: each piece joins its column
    // only where it passes the touching check the columns did, so every
    // support, contact and branch is exactly as planned with or without
    // them.
    let pieces: Vec<(usize, IndexedMesh)> =
        extras.into_iter().enumerate().flat_map(|(i, e)| e.into_iter().map(move |m| (i, m))).collect();
    if !pieces.is_empty() {
        let meshes: Vec<IndexedMesh> = pieces.iter().map(|(_, m)| m.clone()).collect();
        let refused: std::collections::BTreeSet<usize> =
            model_touches_holding(&meshes, contacts, islands.as_ref(), solid, settings).into_iter().map(|(k, _)| k).collect();
        for (k, (i, piece)) in pieces.into_iter().enumerate() {
            if !refused.contains(&k) {
                result.columns[i] = merge_meshes([&result.columns[i], &piece].into_iter()).ok_or(SupportError::UnrepresentableGeometry)?;
            }
        }
    }
    laps.lap(7);
    let feet = raft_feet(&result.columns, floor);
    result.raft_target_mm2 = raft_target_area(&own.unwrap_or(index).tris);
    if settings.raft && !feet.is_empty() {
        result.raft = Some(make_raft(&feet, settings, None, result.raft_target_mm2)?);
    }
    laps.lap(8);
    Ok(result)
}

/// Shafts at least this tall (mm) get cross-braced to a neighbour.
const BRACE_MIN_SHAFT_MM: f64 = 10.0;
/// Neighbours farther apart than this (mm) are not braced together.
const BRACE_MAX_GAP_MM: f64 = 10.0;
/// A plate-standing shaft at least this tall (mm) with no neighbour to brace
/// to gets a companion pillar beside it (Lychee's first reinforcement: any
/// support over 20 mm needs bracing).
const LONE_MIN_SHAFT_MM: f64 = 20.0;
/// How far (mm) the companion stands from the shaft it steadies, at least:
/// with wide feet it moves out so the two feet stay [`FOOT_APART_MM`] apart.
const COMPANION_GAP_MM: f64 = 7.0;
/// The least gap (mm) between two feet.
const FOOT_APART_MM: f64 = 2.0;
/// The companion rises this share of the shaft it steadies.
const COMPANION_SHARE: f64 = 0.75;

/// Cross-bracing as in Chitubox / Lychee: each tall plate-standing column is
/// tied to its nearest tall neighbour by thin rods zig-zagging up at about
/// 45 degrees, so slender columns cannot sway or snap under the peel force.
/// Each rod is a closed shell added to the lower-index column's mesh, so the
/// column count (one mesh per contact) is unchanged.
fn brace_columns(
    result: &mut SupportStructure,
    shafts: &[([f64; 2], bool, f64, f64, f64)],
    solid: &crate::hollow::Tree,
    settings: &SupportSettings,
    floor: f64,
    plate: Option<[f64; 2]>,
) -> Result<(), SupportError> {
    let tall: Vec<usize> = (0..shafts.len())
        .filter(|&i| shafts[i].1 && shafts[i].3 - shafts[i].2 >= BRACE_MIN_SHAFT_MM)
        .collect();
    // One network, not loose pairs: the shortest links joining every tall
    // column within reach (a minimum spanning forest over the trunks). It
    // always holds each column's link to its nearest neighbour,
    // the pairs braced before (R84).
    let mut edges = Vec::new();
    for (k, &i) in tall.iter().enumerate() {
        for &j in &tall[k + 1..] {
            let d = (shafts[j].0[0] - shafts[i].0[0]).hypot(shafts[j].0[1] - shafts[i].0[1]);
            if (1.0..=BRACE_MAX_GAP_MM).contains(&d) {
                edges.push((d, i, j));
            }
        }
    }
    edges.sort_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
    let mut parent: Vec<usize> = (0..shafts.len()).collect();
    let root = |parent: &mut Vec<usize>, mut i: usize| {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    };
    let mut pairs = std::collections::BTreeSet::new();
    for (_, i, j) in edges {
        let (ri, rj) = (root(&mut parent, i), root(&mut parent, j));
        if ri != rj {
            parent[ri] = rj;
            pairs.insert((i, j));
        }
    }
    let mut braced = vec![false; shafts.len()];
    for &(a, b) in &pairs {
        braced[a] = true;
        braced[b] = true;
    }
    for &i in &tall {
        if !braced[i] && shafts[i].3 - shafts[i].2 >= LONE_MIN_SHAFT_MM {
            companion(result, i, shafts[i], solid, settings, floor, plate)?;
        }
    }
    for (a, b) in pairs {
        let (pa, _, lo_a, hi_a, da) = shafts[a];
        let (pb, _, lo_b, hi_b, db) = shafts[b];
        let gap = (pb[0] - pa[0]).hypot(pb[1] - pa[1]);
        let lo = lo_a.max(lo_b) + 1.0;
        let hi = hi_a.min(hi_b) - 1.0;
        let radius = (da.min(db) * 0.3).max(0.25);
        let mut shells = Vec::new();
        let mut z = lo;
        let mut from_a = true;
        while z + gap <= hi {
            let (p, q) = if from_a { (pa, pb) } else { (pb, pa) };
            let (from, to) = ([p[0], p[1], z], [q[0], q[1], z + gap]);
            // A rod that would pass close to a part is left out.
            if bar_clear(solid, from, to, radius + COLUMN_GAP_MM) {
                shells.push(rod(from, to, radius)?);
            }
            z += gap;
            from_a = !from_a;
        }
        if !shells.is_empty() {
            let mut meshes = vec![result.columns[a].clone()];
            meshes.extend(shells);
            if let Some(merged) = merge_meshes(meshes.iter()) {
                result.columns[a] = merged;
            }
        }
    }
    Ok(())
}

/// A companion pillar beside lone tall shaft `index`, braced to it with
/// zigzag rods: it touches no part, so it costs no contact mark, and it
/// stops a slender pillar with nothing near it from swaying. Left out when
/// no spot around the shaft is clear.
fn companion(
    result: &mut SupportStructure,
    index: usize,
    shaft: ([f64; 2], bool, f64, f64, f64),
    solid: &crate::hollow::Tree,
    settings: &SupportSettings,
    floor: f64,
    plate: Option<[f64; 2]>,
) -> Result<(), SupportError> {
    let ([x, y], _, lo, hi, diameter) = shaft;
    let radius = (diameter * 0.4).max(settings.min_column_diameter_mm / 2.0);
    let top = lo + (hi - lo) * COMPANION_SHARE;
    let base = settings.base_diameter_mm / 2.0;
    let foot_top = floor + settings.base_height_mm;
    let gap = COMPANION_GAP_MM.max(settings.base_diameter_mm + FOOT_APART_MM);
    for k in 0..8 {
        let a = f64::from(k) * std::f64::consts::TAU / 8.0;
        let (cx, cy) = (x + gap * a.cos(), y + gap * a.sin());
        if let Some(half) = plate
            && (cx.abs() > half[0] - base || cy.abs() > half[1] - base)
        {
            continue;
        }
        if !bar_clear(
            solid,
            [cx, cy, floor + 0.01],
            [cx, cy, top + radius],
            base + COLUMN_GAP_MM,
        ) {
            continue;
        }
        let mut parts = vec![result.columns[index].clone()];
        let rod_radius = (radius * 0.6).max(0.25);
        let mut z = lo + 1.0;
        let mut out = true;
        // The highest place a brace meets the companion: it ends there
        // (R326: it ran on above its last brace, holding nothing).
        let mut highest = f64::NEG_INFINITY;
        while z + gap <= top {
            let (p, q) = if out {
                ([x, y], [cx, cy])
            } else {
                ([cx, cy], [x, y])
            };
            let (from, to) = ([p[0], p[1], z], [q[0], q[1], z + gap]);
            if bar_clear(solid, from, to, rod_radius + COLUMN_GAP_MM) {
                parts.push(rod(from, to, rod_radius)?);
                highest = highest.max(if out { z + gap } else { z });
            }
            z += gap;
            out = !out;
        }
        if highest.is_finite() {
            let mut rings = foot_rings(floor, base, foot_top, radius);
            rings.push((highest + rod_radius, radius));
            let vertices = rings
                .iter()
                .flat_map(|&(z, r)| {
                    (0..ROUND_SIDES).map(move |i| {
                        let a = f64::from(i) * std::f64::consts::TAU / f64::from(ROUND_SIDES);
                        Vertex::new([
                            (cx + r * a.cos()) as f32,
                            (cy + r * a.sin()) as f32,
                            z as f32,
                        ])
                    })
                })
                .collect();
            parts.push(closed_rings(vertices, ROUND_SIDES)?);
        }
        // A companion with no brace to its shaft steadies nothing: left out
        // (wide feet push it too far away for a short shaft, R89).
        if parts.len() < 3 {
            return Ok(());
        }
        if let Some(merged) = merge_meshes(parts.iter()) {
            result.columns[index] = merged;
        }
        return Ok(());
    }
    Ok(())
}

/// A closed six-sided rod between two points (axis to axis).
pub(crate) fn rod(from: [f64; 3], to: [f64; 3], radius: f64) -> Result<IndexedMesh, SupportError> {
    let d = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
    let sides = sides_for(radius);
    let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    if len < 1e-6 {
        return Err(SupportError::UnrepresentableGeometry);
    }
    let w = [d[0] / len, d[1] / len, d[2] / len];
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let helper = if w[2].abs() < 0.9 {
        [0.0, 0.0, 1.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let u = cross(helper, w);
    let ul = (u[0] * u[0] + u[1] * u[1] + u[2] * u[2]).sqrt();
    let u = [u[0] / ul, u[1] / ul, u[2] / ul];
    // u x v = w, so each ring winds counter-clockwise about the rod axis,
    // the same way the vertical columns' rings do about +Z.
    let v = cross(w, u);
    let vertices = [from, to]
        .iter()
        .flat_map(|c| {
            (0..sides).map(move |i| {
                let a = f64::from(i) * std::f64::consts::TAU / f64::from(sides);
                let (s, k) = a.sin_cos();
                Vertex::new([
                    (c[0] + radius * (u[0] * k + v[0] * s)) as f32,
                    (c[1] + radius * (u[1] * k + v[1] * s)) as f32,
                    (c[2] + radius * (u[2] * k + v[2] * s)) as f32,
                ])
            })
        })
        .collect();
    closed_rings(vertices, sides)
}

/// Sides of every round support part (pillars, tubes, rods, balls). Fewer
/// read as faceted in the viewer (R88: 10 and 12 looked low resolution).
pub(crate) const ROUND_SIDES: u32 = 48;
/// The longest facet (mm) round a small part: tips, branches, balls and
/// rods get as many sides as keep their facets this short, up to
/// [`ROUND_SIDES`], so a thin part is as smooth to the eye as a pillar
/// without the pillar's triangle count (R89: 24 sides on every part doubled
/// the prepare benchmark's time).
const FACET_MM: f64 = 0.08;

thread_local! {
    /// Set while auto orient measures a candidate pose's supports.
    static COARSE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `f` with small round parts (tips, branches, balls, rods) built with
/// 8 sides: auto orient builds every finalist pose's supports only to
/// measure them (footprint, branch lengths, contact areas), and 48-sided
/// balls were most of that time (R90). Pillars and their feet keep full
/// detail, so contact areas read the same. Support building never leaves the
/// calling thread, so a thread-local flag reaches all of it.
pub(crate) fn with_coarse_meshes<R>(f: impl FnOnce() -> R) -> R {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            COARSE.with(|c| c.set(self.0));
        }
    }
    let _reset = Reset(COARSE.with(|c| c.replace(true)));
    f()
}

/// Sides for a round part of `radius`: a multiple of four, 8 to
/// [`ROUND_SIDES`]; 8 while orient measures poses ([`with_coarse_meshes`]).
pub(crate) fn sides_for(radius: f64) -> u32 {
    if COARSE.with(std::cell::Cell::get) {
        return 8;
    }
    let wanted = (std::f64::consts::TAU * radius / FACET_MM).ceil();
    let wanted = if wanted.is_finite() {
        wanted as u32
    } else {
        ROUND_SIDES
    };
    (wanted.div_ceil(4) * 4).clamp(8, ROUND_SIDES)
}

/// The most any support member leans from vertical (degrees), whatever the
/// branch angle setting: a bar leaning further has an underside that is
/// itself an overhang, a support that would need supporting (R91). Resin
/// slicers keep support sticks to the resin's 45 degrees (PrusaSlicer's
/// critical angle).
/// A tip near the plate gets this share of its height over the floor, at
/// most the full tip length (R104: a third made low tips stubby).
pub(crate) const TIP_SHARE: f64 = 0.45;

/// The tip length for a contact `height` mm over what its column stands on.
/// Where support `columns` touch the models other than with their contact
/// tips (R325): along a tip (within a tip length of its contact) a support
/// may be in a part at most the contact depth (plus the rim of a leaning
/// tip); anywhere else it may not be in one at all. Every edge of every column is sampled (every 0.5 mm, every
/// 0.2 mm near a contact); samples near a part's surface, and every corner,
/// are tested. Returns (column index, the point) for each column touching.
#[cfg(test)]
pub(crate) fn model_touches(
    columns: &[IndexedMesh],
    contacts: &[SupportPoint],
    solid: &crate::hollow::Tree,
    settings: &SupportSettings,
) -> Vec<(usize, [f64; 3])> {
    model_touches_holding(columns, contacts, None, solid, settings)
}

/// Which `columns` reach into the models where they may not. Strict (with
/// `islands` given): only a tip's own end, as deep as its contact depth, and
/// near the tips of the contacts in `islands` (by position bits) the reach
/// every contact had before R348: the contact depth plus its tip's radius
/// times sin 45 degrees, anywhere within a tip's length of them. Without
/// `islands`, every contact has that reach ([`model_touches`]). The last resort for islands left after a strict build: an island
/// left unheld prints as loose flakes, worse than a support brushing the
/// part. On an assembly whose bodies leave gaps under a tip's width
/// (Jaw_Assm tilted) the strict check alone left 22 more islands, and the
/// contact depth alone as this reach 19 to 25 more in every mode. Everywhere
/// else the strict rule holds.
pub(crate) fn model_touches_holding(
    columns: &[IndexedMesh],
    contacts: &[SupportPoint],
    islands: Option<&std::collections::HashSet<[u32; 3]>>,
    solid: &crate::hollow::Tree,
    settings: &SupportSettings,
) -> Vec<(usize, [f64; 3])> {
    use glam::DVec3;
    // Each contact's tip end: where it is and the way out of the part.
    let ends: Vec<(DVec3, DVec3)> = contacts
        .iter()
        .map(|c| {
            (
                DVec3::from_array(c.position.map(f64::from)),
                DVec3::from_array(c.normal.map(f64::from)).normalize_or(DVec3::NEG_Z),
            )
        })
        .collect();
    let radius = settings.tip_contact_diameter_mm / 2.0;
    let depth = settings.contact_depth_mm;
    // Near a tip edges are sampled finer.
    let tip_zone = settings.tip_length_mm + radius + depth;
    // A tip's own end: within its width of its axis, as deep as it may
    // follow a curve ([`contact_tip`]). Anywhere else a support may not
    // reach into a part (R348: within a tip's length of a contact the
    // contact depth plus a lean were allowed everywhere, and the nubs and
    // cones of contacts beside a wall, over a face just below or on a curve
    // reached up to 0.3 mm into the part, 102 columns on 60 models tilted).
    // It reaches this far from the contact at most.
    let own_reach = (depth + CONFORM_REACH_MM + 0.05).max(CONFORM_REACH_MM + 0.05).hypot(radius + 0.05);
    let held: Vec<DVec3> = contacts
        .iter()
        .filter(|c| islands.is_none_or(|set| set.contains(&c.position.map(f32::to_bits))))
        .map(|c| DVec3::from_array(c.position.map(f64::from)))
        .collect();
    let lean = radius * std::f64::consts::FRAC_1_SQRT_2;
    // Strict, a support keeps a gap from the parts away from its tips' cones
    // (R349, the maintainer: columns merged into the part in the sliced view;
    // 80 columns on 60 models tilted passed within 0.2 mm of it, 15 of them
    // touching, light bleeding the rest together): a cone comes down to the
    // part only on its way to its own contact, its first 70% of a tip's
    // length from it.
    let cone_reach = settings.tip_length_mm * CONE_SHARE;
    // Every point a column's check tests lies within the column's bounds
    // (its corners, and points between two of them), so a contact farther
    // from those bounds than the reach of every test below answers none of
    // them: each column is tested against the contacts near it only, with
    // exactly the same tests (the maintainer: Auto prepare twice as fast,
    // the same result; scanning every contact for every sample was a sixth
    // of auto orient's time on a detailed figure).
    let reach_all = tip_zone.max(cone_reach).max(own_reach) + 1e-6;
    // R327: columns are checked in parallel (they are independent); one at
    // a time this check was most of every island pass's rebuild.
    use rayon::prelude::*;
    let check = |column: &IndexedMesh| -> Option<DVec3> {
        let (mut lo, mut hi) = (DVec3::INFINITY, DVec3::NEG_INFINITY);
        for v in &column.vertices {
            let q = DVec3::from_array(v.coords().map(f64::from));
            lo = lo.min(q);
            hi = hi.max(q);
        }
        let around = |c: DVec3, reach: f64| c.cmpge(lo - reach).all() && c.cmple(hi + reach).all();
        let ends: Vec<(DVec3, DVec3)> = ends.iter().filter(|(c, _)| around(*c, reach_all)).copied().collect();
        let held: Vec<DVec3> = held.iter().filter(|c| around(**c, tip_zone + 1e-6)).copied().collect();
        let near_tip = |q: DVec3| ends.iter().any(|(c, _)| (*c - q).length() <= tip_zone);
        let in_own_end = |q: DVec3| {
            ends.iter().any(|(c, n)| {
                let along = (q - *c).dot(*n);
                let across = ((q - *c) - *n * along).length();
                across <= radius + 0.05 && along >= -(depth + CONFORM_REACH_MM + 0.05) && along <= CONFORM_REACH_MM + 0.05
            })
        };
        let near_island = |q: DVec3| held.iter().any(|c| (*c - q).length() <= tip_zone);
        let near_a_cone = |q: DVec3| ends.iter().any(|(c, _)| (*c - q).length() <= cone_reach);
        let too_deep = |q: DVec3, corner: bool| {
            if !corner && !solid.near(q, 0.6) {
                return false;
            }
            // Whether `q` is in a part, found once (it was found twice for a
            // point the gap rule tried).
            let inside = std::cell::OnceCell::new();
            let in_part = || *inside.get_or_init(|| solid.inside(q));
            // It crowds the part.
            if islands.is_some() && !near_a_cone(q) && !near_island(q) && solid.near(q, CROWD_GAP_MM) && !in_part() {
                return true;
            }
            let allowed = if near_island(q) {
                depth + lean + TOUCH_SLACK_MM
            } else if in_own_end(q) {
                depth + TOUCH_SLACK_MM
            } else {
                TOUCH_SLACK_MM
            };
            // In a part (rare: tested first), deeper than allowed.
            in_part() && !solid.near(q, allowed)
        };
        let corner = |i: u32| DVec3::from_array(column.vertices[i as usize].coords().map(f64::from));
        // Whether any of `points` could be near a part: one query for a
        // bounding sphere round them (most of a support is far from any).
        let reachable = |points: &mut dyn Iterator<Item = DVec3>| {
            let points: Vec<DVec3> = points.collect();
            let centre = points.iter().copied().sum::<DVec3>() / points.len().max(1) as f64;
            let radius = points.iter().map(|p| (*p - centre).length()).fold(0.0, f64::max);
            solid.near(centre, radius + 0.6)
        };
        let mut edges = std::collections::BTreeSet::new();
        for chunk in column.faces.chunks(64) {
            if !reachable(&mut chunk.iter().flat_map(|f| f.vertices.map(u32::from)).map(corner)) {
                continue;
            }
            for face in chunk {
                let v = face.vertices.map(u32::from);
                for k in 0..3 {
                    let (a, b) = (v[k], v[(k + 1) % 3]);
                    edges.insert((a.min(b), a.max(b)));
                }
            }
        }
        let corners: Vec<u32> = (0..column.vertices.len() as u32)
            .collect::<Vec<_>>()
            .chunks(64)
            .filter(|chunk| reachable(&mut chunk.iter().map(|&i| corner(i))))
            .flatten()
            .copied()
            .collect();
        // An edge is halved until it is short; a piece nowhere near a part
        // is skipped whole, so long shafts cost a few queries, not one per
        // half millimetre (R325: checking every sample quadrupled support
        // time on a 500-contact part).
        fn scan(a: DVec3, b: DVec3, step: f64, near: &dyn Fn(DVec3, f64) -> bool, deep: &dyn Fn(DVec3) -> Option<DVec3>) -> Option<DVec3> {
            let half = (b - a).length() / 2.0;
            let mid = (a + b) / 2.0;
            // A sample is tested as it is: `deep` asks first whether it is
            // within 0.6 mm of a part, which the reach below (more than 0.6)
            // only repeated (the same answer with one query fewer per sample,
            // of the two most of this check's time).
            if half * 2.0 <= step {
                return deep(mid);
            }
            if !near(mid, half + 0.6) {
                return None;
            }
            scan(a, mid, step, near, deep).or_else(|| scan(mid, b, step, near, deep))
        }
        let near = |q: DVec3, r: f64| solid.near(q, r);
        let deep = |q: DVec3| too_deep(q, false).then_some(q);
        // Corners near a part, each edge longer than a step between them,
        // and one corner tested outright (a support wholly inside a part is
        // near no surface at all).
        let found = column
            .vertices
            .first()
            .map(|_| corner(0))
            .filter(|&q| too_deep(q, true))
            .or_else(|| corners.iter().map(|&i| corner(i)).find(|&q| too_deep(q, false)))
            .or_else(|| {
                edges.into_iter().find_map(|(a, b)| {
                    let (a, b) = (corner(a), corner(b));
                    let step = if near_tip(a) || near_tip(b) { 0.2 } else { 0.5 };
                    if (b - a).length() <= step {
                        return None;
                    }
                    scan(a, b, step, &near, &deep)
                })
            });
        found
    };
    columns
        .par_iter()
        .enumerate()
        .filter_map(|(index, column)| check(column).map(|q| (index, q.to_array())))
        .collect()
}

/// [`model_touches`] for `columns`, each looked up first by its geometry in
/// `cache` (R325: island passes rebuild most supports unchanged).
fn touching_cached(
    index: &ModelIndex,
    columns: &[IndexedMesh],
    contacts: &[SupportPoint],
    settings: &SupportSettings,
) -> std::collections::BTreeSet<usize> {
    use std::hash::{Hash, Hasher};
    let cache = &index.touches;
    let islands = index.islands.borrow();
    // The check's mode, and an island's contact near a column, change what
    // it may touch.
    let reach = settings.tip_length_mm + settings.tip_contact_diameter_mm + settings.contact_depth_mm;
    let held: Vec<[f32; 3]> = contacts
        .iter()
        .filter(|c| islands.as_ref().is_some_and(|set| set.contains(&c.position.map(f32::to_bits))))
        .map(|c| c.position)
        .collect();
    let key = |m: &IndexedMesh| {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
        for v in &m.vertices {
            v.coords().map(f32::to_bits).hash(&mut h);
            for a in 0..3 {
                lo[a] = lo[a].min(v[a]);
                hi[a] = hi[a].max(v[a]);
            }
        }
        m.faces.len().hash(&mut h);
        let near = held
            .iter()
            .any(|c| (0..3).all(|a| f64::from(c[a]) >= f64::from(lo[a]) - reach && f64::from(c[a]) <= f64::from(hi[a]) + reach));
        near.hash(&mut h);
        islands.is_some().hash(&mut h);
        h.finish()
    };
    let keys: Vec<u64> = columns.iter().map(key).collect();
    let unknown: Vec<usize> = (0..columns.len()).filter(|&i| !cache.borrow().contains_key(&keys[i])).collect();
    let checked: Vec<IndexedMesh> = unknown.iter().map(|&i| columns[i].clone()).collect();
    let found: std::collections::BTreeSet<usize> = model_touches_holding(&checked, contacts, islands.as_ref(), &index.solid, settings)
        .into_iter()
        .map(|(i, _)| unknown[i])
        .collect();
    let mut cache = cache.borrow_mut();
    for &i in &unknown {
        cache.insert(keys[i], found.contains(&i));
    }
    (0..columns.len()).filter(|&i| cache.get(&keys[i]).copied().unwrap_or(false)).collect()
}

/// How far (mm) inside a model a support sample may be before it counts as
/// touching it: rounding of faceted parts and rings, not a real overlap.
pub(crate) const TOUCH_SLACK_MM: f64 = 0.03;

/// A branch holding `point` from the nearest support standing on the plate
/// (R325: a contact over the part, or with no clear way down, is never
/// held by a column standing on the part). A tip straight down, a ball, and
/// a limb at no more than the branch angle down into that support's shaft,
/// all clear of the models; `None` when no shaft is in reach.
pub(crate) fn branch_to_support(
    point: &SupportPoint,
    shafts: &[([f64; 2], bool, f64, f64, f64)],
    solid: &crate::hollow::Tree,
    settings: &SupportSettings,
    keep_gap: bool,
) -> Result<Option<(IndexedMesh, BranchPath, Vec<IndexedMesh>)>, SupportError> {
    use glam::DVec3;
    const REACH_MM: f64 = 30.0;
    if !branch_start_clear(point, solid, settings, keep_gap) {
        return Ok(None);
    }
    let p = DVec3::from_array(point.position.map(f64::from));
    let tip_length = settings.tip_length_mm;
    let joint = p - DVec3::Z * tip_length;
    let limb = (settings.shaft_diameter_mm * 0.7).max(settings.tip_contact_diameter_mm * 1.5) / 2.0;
    let end = tip_end_radius(settings, tip_length, limb);
    let tan = settings.branch_angle_deg.min(MAX_LEAN_DEG).to_radians().tan();
    let mut order: Vec<(f64, usize)> = shafts
        .iter()
        .enumerate()
        .filter(|(_, s)| s.1 && s.0[0].is_finite())
        .map(|(i, s)| ((s.0[0] - joint.x).hypot(s.0[1] - joint.y), i))
        .filter(|&(d, _)| d > 1e-6 && d <= REACH_MM)
        .collect();
    order.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (distance, i) in order {
        let ([x, y], _, bottom, top, diameter) = shafts[i];
        // Into the shaft's axis, at the branch angle.
        let z = joint.z - distance / tan;
        if z > top || z < bottom + diameter {
            continue;
        }
        let target = DVec3::new(x, y, z);
        // Clear up to the shaft's skin; inside it the limb is fused.
        let skin = target + (joint - target).with_z(0.0).normalize_or_zero() * (diameter / 2.0);
        let skin = DVec3::new(skin.x, skin.y, z + (joint.z - z) * (diameter / 2.0) / distance);
        if !bar_clear(solid, joint.to_array(), skin.to_array(), limb + COLUMN_GAP_MM) {
            continue;
        }
        // Built with the wider base where it clears (TIP_TAPER): the ball
        // takes the wider, and the limb narrows away from it.
        let tip = contact_tip(p, DVec3::from_array(point.normal.map(f64::from)), joint, end, settings, Some(solid))?;
        let knot = ball(joint.to_array(), limb)?;
        let arm = standard::tube(joint, limb, target, limb)?;
        let mesh = merge_meshes([&tip, &knot, &arm].into_iter()).ok_or(SupportError::UnrepresentableGeometry)?;
        // The wider base, where it clears (TIP_TAPER): added last by the caller.
        let built = built_tip_end(settings, end, f64::INFINITY, p, joint, Member::Bar { to: skin, radius: limb }, solid);
        let extra = tip_extras(p, joint, settings, end, built)?;
        let (dx, dy, dz) = (target.x - joint.x, target.y - joint.y, target.z - joint.z);
        return Ok(Some((
            mesh,
            BranchPath {
                length_mm: (dx * dx + dy * dy + dz * dz).sqrt(),
                rise_mm: dz.abs(),
                inclination_deg: dx.hypot(dy).atan2(dz.abs()).to_degrees(),
            },
            extra,
        )));
    }
    Ok(None)
}

/// Whether a branch off another support could start at `point`: its tip
/// goes straight down from the contact to a joint and keeps clear of the
/// part except where it holds it (as [`branch_to_support`] builds it), so
/// the part right below the contact rules a branch out.
fn branch_start_clear(point: &SupportPoint, solid: &crate::hollow::Tree, settings: &SupportSettings, keep_gap: bool) -> bool {
    use glam::DVec3;
    let p = DVec3::from_array(point.position.map(f64::from));
    let n = DVec3::from_array(point.normal.map(f64::from)).normalize_or_zero();
    // Its tip goes straight down: not on a surface facing more sideways
    // than that allows (R348).
    if -n.z < MIN_TIP_FACING {
        return false;
    }
    let tip_length = settings.tip_length_mm;
    let joint = p - DVec3::Z * tip_length;
    let limb = (settings.shaft_diameter_mm * 0.7).max(settings.tip_contact_diameter_mm * 1.5) / 2.0;
    let end = tip_end_radius(settings, tip_length, limb);
    let away = (-n.z).max(0.2);
    let r = settings.tip_contact_diameter_mm / 2.0;
    let mut s = tip_length * 0.5;
    while s <= tip_length + 1e-9 {
        // Past the cone's first 70%, the gap (R349).
        let check = if keep_gap && s >= tip_length * CONE_SHARE {
            r + (end - r).max(0.0) * s / tip_length + CROWD_GAP_MM
        } else {
            (0.9 * s * away).min(end + COLUMN_GAP_MM)
        };
        if solid.near(p - DVec3::Z * s, check) {
            return false;
        }
        s += 0.1;
    }
    !solid.near(joint, limb.max(end) + COLUMN_GAP_MM)
}

pub(crate) fn tip_length_above(settings: &SupportSettings, height: f64) -> f64 {
    settings.tip_length_mm.min(height * TIP_SHARE).max(0.0)
}

/// The radius where a tip of `length` ends, under a column or arm of
/// radius `neck`: a short tip is a full tip cut short, not squashed, so it
/// widens at the same rate and ends narrower (R104: low tips widened six
/// times faster and sat fat and buried in the part). The cone, the ball under
/// it and an arm leaving it all meet at this radius, so no lip sticks out.
pub(crate) fn tip_end_radius(settings: &SupportSettings, length: f64, neck: f64) -> f64 {
    let contact = settings.tip_contact_diameter_mm / 2.0;
    let share = (length / settings.tip_length_mm.max(1e-6)).clamp(0.0, 1.0);
    (contact + (neck - contact).max(0.0) * share).max(contact)
}

/// What a tip's base meets below it, from its joint: a 45 degree shoulder
/// narrowing to `radius` along `down` (a column), or a bar narrowing to
/// `radius` at `to` (a branch or an arm).
#[derive(Clone, Copy)]
pub(crate) enum Member {
    Shoulder { down: glam::DVec3, radius: f64 },
    Bar { to: glam::DVec3, radius: f64 },
}

/// The base radius a tip is built with (the maintainer: tips should come to
/// a point): `planned`, every check's width, widened to `TIP_TAPER` contacts
/// (a tip cut short widens in proportion, never past `cap`) where the wider
/// cone past its first `CONE_SHARE`, its ball and the first stretch of the
/// member under it keep their gaps from the parts ([`CROWD_GAP_MM`] along
/// the cone, [`COLUMN_GAP_MM`] beyond). Planning never sees the wider base:
/// widened while planning, near walls it pushed supports onto the part and
/// dropped contacts (benchmark: 32 to 66 columns on a part, 5 more islands).
pub(crate) fn built_tip_end(
    settings: &SupportSettings,
    planned: f64,
    cap: f64,
    contact: glam::DVec3,
    joint: glam::DVec3,
    member: Member,
    solid: &crate::hollow::Tree,
) -> f64 {
    // Orient only measures each finalist's supports (footprint, branch
    // lengths, contact areas), none of which a tip's base changes: it builds
    // them as planned and skips the clearance checks.
    if COARSE.with(std::cell::Cell::get) {
        return planned;
    }
    let r = settings.tip_contact_diameter_mm / 2.0;
    let length = (joint - contact).length();
    let share = (length / settings.tip_length_mm.max(1e-6)).clamp(0.0, 1.0);
    let wide = (r + (TIP_TAPER * r - r) * share).min(cap);
    if !(wide > planned + 1e-6) {
        return planned;
    }
    let cone_clear = [CONE_SHARE, 0.8, 0.9, 1.0].into_iter().all(|t| {
        !solid.near(contact + (joint - contact) * t, r + (wide - r) * t + CROWD_GAP_MM)
    });
    let member_clear = match member {
        Member::Shoulder { down, radius } => [0.0, 0.5, 1.0].into_iter().all(|t| {
            let reach = (wide - radius).max(0.0);
            !solid.near(joint + down * reach * t, wide - reach * t + COLUMN_GAP_MM)
        }),
        Member::Bar { to, radius } => [0.0, 0.25, 0.5, 0.75].into_iter().all(|t| {
            !solid.near(joint + (to - joint) * t, wide + (radius - wide) * t + COLUMN_GAP_MM)
        }),
    };
    if cone_clear && member_clear { wide } else { planned }
}

/// The extra piece that gives a tip its wider base (`built`, from
/// [`built_tip_end`]): a flare from [`CONE_SHARE`] of the way from the
/// contact `point` to the `joint`, just inside the planned cone there, out to
/// `built` at the joint, and a ball of that width at the joint. The support
/// itself is built exactly as planned and every decision about it (which
/// supports touch a part, which contacts branch elsewhere or stand on the
/// part) is made on that; the piece is added last, only where it passes the
/// same touching check ([`build_supports_indexed`]). Widening the cone
/// itself changed what was sliced at the contact (5 more islands on the
/// benchmark), and widening the built support changed which supports that
/// check dropped (4 more columns on a part). Empty when the tip keeps its
/// planned width.
pub(crate) fn tip_extras(
    point: glam::DVec3,
    joint: glam::DVec3,
    settings: &SupportSettings,
    planned: f64,
    built: f64,
) -> Result<Vec<IndexedMesh>, SupportError> {
    if !(built > planned + 1e-6) {
        return Ok(Vec::new());
    }
    let r = settings.tip_contact_diameter_mm / 2.0;
    let mid = point + (joint - point) * CONE_SHARE;
    let inside = (r + (planned - r).max(0.0) * CONE_SHARE) * 0.98;
    let flare = standard::tube(mid, inside, joint, built)?;
    let knot = ball(joint.to_array(), built)?;
    Ok(vec![merge_meshes([&flare, &knot].into_iter()).ok_or(SupportError::UnrepresentableGeometry)?])
}

/// The least a tip's base may be against its contact, in diameters: every
/// tip narrows to at most half its base, so it comes to a point (the
/// maintainer: heavy parts' 0.8 mm tips sat on 1.2 mm branches, ended nearly
/// as wide as the branch and did not come to a point). The contact keeps its
/// width and hold. Only the tip's base widens, and only when the support is
/// built, where it clears the parts ([`built_tip_end`]): the branch, arm or
/// column under it keeps its own width and meets the wider base with a taper
/// (a first version widened whole columns, and a small part's supports used
/// as much resin as a large part's).
pub(crate) const TIP_TAPER: f64 = 2.0;

/// The least a tip's axis may face its surface (the cosine of the angle
/// between them), 81 degrees off the normal, in every builder: a tip running
/// nearly along its surface lies on the part. A 60 degree limit was tried
/// (R348) and measured: on 60 models it held 97 fewer contacts and left 2,035
/// columns clipping the part against 2,062 (`support_clipping`), so steep
/// tips were not what clipped.
pub(crate) const MIN_TIP_FACING: f64 = 0.15;


/// The tip from `from` (radius `end`) to the contact at `point`, meeting the
/// part at exactly the tip's diameter (R346). Its last stretch is a nub of the
/// tip's own width along the surface's outward `normal`, from the contact
/// depth inside the part to clear of it, and the cone widens only past that.
/// A cone sunk into the part along its own axis crossed the surface wider
/// than the tip, and wider still where the axis met the surface at a slant
/// (an oval up to 1 / cos of the slant long): the mark was larger than the
/// tip chosen, and a contact stronger than planned can tear the part before
/// the support breaks off.
pub(crate) fn contact_tip(
    point: glam::DVec3,
    normal: glam::DVec3,
    from: glam::DVec3,
    end: f64,
    settings: &SupportSettings,
    surface: Option<&crate::hollow::Tree>,
) -> Result<IndexedMesh, SupportError> {
    use glam::DVec3;
    let r = settings.tip_contact_diameter_mm / 2.0;
    let n = if normal.length_squared() > 1e-12 {
        normal.normalize()
    } else {
        (from - point).normalize_or(DVec3::NEG_Z)
    };
    // The cone makes the contact (R349, the maintainer: a nub of the tip's
    // width standing out of the part along its normal, the cone meeting it at
    // an angle, was the support's weakest section above the surface; the
    // support broke at that kink and left the nub on the part). The cone runs
    // from its base straight to the contact ring on the surface, its
    // narrowest section there, so the support breaks right at the part. Under
    // the ring, inside the part, a plug of the tip's width along the normal,
    // the contact depth deep: the contact is the tip's own size (R346: a cone
    // sunk along its own axis met the surface wider than the tip). One solid
    // through four rings: the plug's two (at half the tip's width and at it),
    // the contact ring and the cone's base (two solids meeting in one flat
    // disc left an empty layer where the disc fell on a slicing height, R346).
    let w = (from - point).normalize_or(n);
    // The cone's base is square to the cone, unless its rim would then reach
    // back under the surface's plane (a wide base at a steep slant): turned
    // toward the surface's normal just far enough to stay over it. A ball
    // joins it there whatever its tilt (a circle of the ball's radius about
    // its centre lies on it); a pillar's top ring is square to a straight
    // tip, which needs no turn unless the slant is past 70 degrees or so.
    let height = (from - point).dot(n);
    let base_radius = end.max(r);
    let base_normal = {
        let need = (1.0 - (height / base_radius).clamp(0.0, 1.0).powi(2)).sqrt();
        let across = w - n * w.dot(n);
        if height <= 0.0 || w.dot(n) >= need || across.length_squared() < 1e-12 {
            w
        } else {
            n * need + across.normalize() * (1.0 - need * need).max(0.0).sqrt()
        }
    };
    let helper = if n.z.abs() < 0.9 { DVec3::Z } else { DVec3::X };
    // u x v is the way along: each ring winds counter-clockwise about it, as
    // the tubes' rings do.
    let u = helper.cross(n).normalize();
    let v = n.cross(u);
    let u2 = {
        let projected = u - base_normal * u.dot(base_normal);
        if projected.length_squared() > 1e-9 {
            projected.normalize()
        } else {
            helper.cross(base_normal).normalize()
        }
    };
    let v2 = base_normal.cross(u2);
    let sides = sides_for(r.max(end));
    let ring = |c: DVec3, radius: f64, u: DVec3, v: DVec3| {
        (0..sides).map(move |i| {
            let (s, k) = (f64::from(i) * std::f64::consts::TAU / f64::from(sides)).sin_cos();
            let p = c + (u * k + v * s) * radius;
            Vertex::new([p.x as f32, p.y as f32, p.z as f32])
        })
    };
    // The plug and the contact ring follow the surface under each of their
    // points (R348): a flat buried disc on a curve sank its rim past the
    // contact depth into a hollow (0.03 to 0.05 mm, on 16 of 60 models
    // tilted) and held a dome by less than its own width. Each plug point is
    // the contact depth under the surface straight along the normal from it,
    // each contact ring point on the surface; where no surface is within
    // 0.3 mm (past an edge) the point stays on the contact's plane.
    // The surface is the exit nearest the contact's plane that leads out of
    // the part: a body overlapping it has faces inside it too (an inner face
    // 0.3 mm in sank a tip's rim there, on 12 of a figure's contacts).
    let mut exits = Vec::new();
    let mut offset = |q: DVec3| -> f64 {
        let Some(solid) = surface else {
            return 0.0;
        };
        let start = q - n * CONFORM_REACH_MM;
        exits.clear();
        solid.ray_exits(start, n, 0.0, 2.0 * CONFORM_REACH_MM, &mut exits);
        exits.sort_by(|a, b| (a - CONFORM_REACH_MM).abs().total_cmp(&(b - CONFORM_REACH_MM).abs()));
        let outside = |hit: f64| exits.len() == 1 || !solid.inside(start + n * (hit + 0.01));
        exits.iter().copied().find(|&hit| outside(hit)).map_or(0.0, |hit| hit - CONFORM_REACH_MM)
    };
    // The plug has a ring at half its width too: fanned from its centre to
    // its rim alone, it sagged a quarter of the rim's height under a dome
    // (0.03 to 0.05 mm past the contact depth for 0.55 to 0.8 mm tips).
    let mut vertices = Vec::with_capacity(4 * sides as usize);
    let mut buried = Vec::with_capacity(sides as usize);
    let mut contact = Vec::with_capacity(sides as usize);
    let at = |q: DVec3, t: f64| Vertex::new([(q.x + n.x * t) as f32, (q.y + n.y * t) as f32, (q.z + n.z * t) as f32]);
    for i in 0..sides {
        let (s, k) = (f64::from(i) * std::f64::consts::TAU / f64::from(sides)).sin_cos();
        let side = u * k + v * s;
        let half = point + side * (r / 2.0);
        let t_half = offset(half);
        vertices.push(at(half, t_half - settings.contact_depth_mm));
        let q = point + side * r;
        let t = offset(q);
        buried.push(at(q, t - settings.contact_depth_mm));
        contact.push(at(q, t));
    }
    vertices.extend(buried);
    vertices.extend(contact);
    vertices.extend(ring(from, base_radius, u2, v2));
    let buried = point - n * settings.contact_depth_mm;
    let cone = from;
    closed_rings_capped_at(
        vertices,
        sides,
        Some(Vertex::new([buried.x as f32, buried.y as f32, buried.z as f32])),
        Some(Vertex::new([cone.x as f32, cone.y as f32, cone.z as f32])),
    )
}

/// How far either way along its normal a tip's nub looks for the surface
/// under each of its points, mm ([`contact_tip`]).
const CONFORM_REACH_MM: f64 = 0.3;

/// `point` with the outward normal of the part's underside where it is,
/// when it carries only a plain straight-down one (islands', repairs' and
/// moved islands' contacts) (R348): a tip's nub along straight down into a
/// sloped underside sank its radius times the slope deeper on the uphill
/// side, into the part. A point not on a downward face keeps its normal.
fn on_surface(index: &ModelIndex, point: &SupportPoint) -> SupportPoint {
    match underside_at(index, point) {
        Some((_, n)) => SupportPoint { normal: n.to_array().map(|c| c as f32), ..*point },
        None => *point,
    }
}

/// The downward face nearest in height to `point`, within 0.3 mm straight
/// above or below it: its height there and outward normal. Only for a point
/// carrying a plain straight-down normal (the ones placed without a surface).
fn underside_at(index: &ModelIndex, point: &SupportPoint) -> Option<(f64, glam::DVec3)> {
    if point.normal != [0.0, 0.0, -1.0] {
        return None;
    }
    let [x, y, z] = point.position.map(f64::from);
    outer_face_at(index, x, y, z, 0.3, -1e-6)
}

/// The face over (`x`, `y`) nearest in height to `z`, within `reach`, facing
/// down at least `facing` (its normal's z at most that), whose outside is
/// outside the models: its height there and outward normal (R348). A body
/// overlapping another has faces inside it; a contact put on one (Body18 and
/// a city model tilted, where the part went on right past the contact) was
/// held by a tip buried in the part.
fn outer_face_at(index: &ModelIndex, x: f64, y: f64, z: f64, reach: f64, facing: f64) -> Option<(f64, glam::DVec3)> {
    use glam::DVec3;
    let mut faces: Vec<(f64, f64, DVec3)> = Vec::new();
    index.heights.visit(&index.tris, x, y, &mut |t, at| {
        let [a, b, c] = index.tris[t].map(|v| DVec3::from_array(v.coords().map(f64::from)));
        let n = (b - a).cross(c - a).normalize_or_zero();
        let off = (at - z).abs();
        if n.z < facing && off < reach {
            faces.push((off, at, n));
        }
    });
    faces.sort_by(|a, b| a.0.total_cmp(&b.0));
    let outer = |at: f64, n: DVec3| faces.len() == 1 || !index.solid.inside(DVec3::new(x, y, at) + n * 0.02);
    faces.iter().find(|(_, at, n)| outer(*at, *n)).map(|(_, at, n)| (*at, *n))
}

/// `point` moved onto the part's underside where it is, with that surface's
/// normal, when it carries only a plain straight-down one (R348): islands'
/// and repairs' contacts sit at the height of the layer the island first
/// lights, up to a layer inside the part, so their tips sank that much
/// deeper than the contact depth (0.24 mm for a 0.2 mm depth on a part tilted
/// 35 degrees). A point with no downward face within 0.3 mm stays.
pub(crate) fn settle_onto_surface(index: &ModelIndex, point: &SupportPoint) -> SupportPoint {
    match underside_at(index, point) {
        Some((at, n)) => SupportPoint {
            position: [point.position[0], point.position[1], at as f32],
            normal: n.to_array().map(|c| c as f32),
        },
        None => *point,
    }
}

/// How far out of the part a tip's room is checked, mm ([`tip_room`]): its
/// nub and the start of its cone, where the builders' own checks allow it
/// near the part (they start halfway along the tip).
const TIP_ROOM_MM: [f64; 3] = [0.1, 0.3, 0.6];

/// How far along its surface a contact may move to find its tip room, mm.
const TIP_ROOM_REACH_MM: [f64; 6] = [0.1, 0.2, 0.3, 0.45, 0.6, 0.8];

/// Whether a tip of `radius` at `point` facing `n` has room: points round its
/// axis at [`TIP_ROOM_MM`] out of the part, as wide as the tip widening at
/// 0.3 mm a mm plus a 0.03 mm gap, and the axis itself, are all outside the
/// part. Returns the way out of whatever is in the way (zero when clear).
pub(crate) fn tip_blocked(solid: &crate::hollow::Tree, point: glam::DVec3, n: glam::DVec3, radius: f64) -> Option<glam::DVec3> {
    use glam::DVec3;
    // Nothing but its own surface near: clear. Every point checked lies
    // within `reach` of the axis at its furthest, and its own surface is the
    // furthest's height away from it (one query, not 27).
    let top = TIP_ROOM_MM[TIP_ROOM_MM.len() - 1];
    let reach = TIP_ROOM_MM
        .iter()
        .map(|&h| (top - h).hypot(radius + 0.3 * h + 0.03))
        .fold(0.0, f64::max);
    if reach < top - 0.01 {
        let mut nearest = top - 0.01;
        solid.nearest(point + n * top, &mut nearest);
        if nearest >= top - 0.01 {
            return None;
        }
    }
    let u = n.any_orthonormal_vector();
    let v = n.cross(u);
    let mut away = DVec3::ZERO;
    let mut blocked = false;
    for h in TIP_ROOM_MM {
        let axis = point + n * h;
        if solid.inside(axis) {
            blocked = true;
        }
        let ring = radius + 0.3 * h + 0.03;
        for k in 0..8 {
            let a = f64::from(k) * std::f64::consts::TAU / 8.0;
            let side = u * a.cos() + v * a.sin();
            if solid.inside(axis + side * ring) {
                blocked = true;
                away -= side;
            }
        }
    }
    blocked.then_some(away)
}

/// `point` moved along its surface (at most 0.8 mm, the least that works,
/// first the way out of what is in the way) to where its tip of `radius` has
/// room ([`tip_blocked`]), with that spot's normal (R348); for the planner's
/// contacts other than islands' (an island may be smaller). Artistic placed
/// contacts within a tip's width of a wall rising beside them, or over a face
/// just below them: the tip's nub and cone ran into it, 0.1 to 0.3 mm deep,
/// on 16 of 60 models tilted. A contact keeps its place where no spot within
/// reach has room, and contacts on surfaces facing sideways more than down
/// are left (their tips leave along the surface's own slope).
pub(crate) fn tip_room(index: &ModelIndex, point: &SupportPoint, radius: f64) -> SupportPoint {
    use glam::DVec3;
    let c = DVec3::from_array(point.position.map(f64::from));
    let n = DVec3::from_array(point.normal.map(f64::from)).normalize_or_zero();
    if n.z > -0.3 {
        return *point;
    }
    let Some(away) = tip_blocked(&index.solid, c, n, radius) else {
        return *point;
    };
    // The ways along the surface, the way out first.
    let u = n.any_orthonormal_vector();
    let v = n.cross(u);
    let mut ways: Vec<DVec3> = (0..16)
        .map(|k| {
            let a = f64::from(k) * std::f64::consts::TAU / 16.0;
            u * a.cos() + v * a.sin()
        })
        .collect();
    ways.sort_by(|a, b| b.dot(away).total_cmp(&a.dot(away)));
    for reach in TIP_ROOM_REACH_MM {
        for way in &ways {
            let q = c + *way * reach;
            // The underside there: the downward face nearest in height.
            let Some((at, fnormal)) = outer_face_at(index, q.x, q.y, q.z, 0.3, -0.3) else {
                continue;
            };
            let on = DVec3::new(q.x, q.y, at);
            if tip_blocked(&index.solid, on, fnormal, radius).is_none() {
                return SupportPoint {
                    position: on.to_array().map(|c| c as f32),
                    normal: fnormal.to_array().map(|c| c as f32),
                };
            }
        }
    }
    *point
}

/// The outward normal of the top face under (`x`, `y`) at height `h` (the
/// surface a support stands on), straight up when none is found there.
fn normal_at(tris: &[[Vertex; 3]], heights: &HeightTree, x: f64, y: f64, h: f64) -> glam::DVec3 {
    use glam::DVec3;
    let mut best: Option<(f64, DVec3)> = None;
    heights.visit(tris, x, y, &mut |t, at| {
        let [a, b, c] = tris[t].map(|v| DVec3::from_array(v.coords().map(f64::from)));
        let n = (b - a).cross(c - a).normalize_or_zero();
        if n.z > 1e-6 && best.is_none_or(|(d, _)| (at - h).abs() < d) {
            best = Some(((at - h).abs(), n));
        }
    });
    best.filter(|(d, _)| *d < 1e-3).map_or(DVec3::Z, |(_, n)| n)
}

pub(crate) const MAX_LEAN_DEG: f64 = 45.0;

/// A support foot's rings (height, radius) from `floor` up to `top`, where it
/// has narrowed to `shaft`. Standing on the plate itself (no raft), it ends
/// in the same cliff as the rafts (R282): an upright lip a little narrower
/// than the foot, then a 45 degree lean out to the full `base`, so a scraper
/// pries under its rim. On a raft the raft's own edge does that.
pub(crate) fn foot_rings(floor: f64, base: f64, top: f64, shaft: f64) -> Vec<(f64, f64)> {
    let lip = crate::cliff::LIP_MM;
    let undercut = (base - shaft).min(base * 0.3).min((top - floor - lip) / 2.0);
    if floor.abs() > 1e-9 || undercut < 0.05 {
        return vec![(floor, base), (top, shaft)];
    }
    vec![
        (floor, base - undercut),
        (floor + lip, base - undercut),
        (floor + lip + undercut, base),
        (top, shaft),
    ]
}

/// Standard resin-slicer raft: a slab following the outline of the column
/// bases (their convex hull grown by `margin`, with rounded corners), not the
/// bounding rectangle of every support on the plate. Its edge is a cliff
/// (R282, `cliff.rs`): an upright lip, then the full slope (30 degrees from
/// the plate, R292) outward,
/// so the top overhangs the plate and a scraper pries under it. The top keeps
/// the full outline, so it covers every foot (R89).
pub(crate) fn footprint_raft(
    points: &[SupportPoint],
    margin: f64,
    thickness: f64,
    plate: Option<[f64; 2]>,
) -> Result<IndexedMesh, SupportError> {
    let core = convex_hull(
        points
            .iter()
            .map(|p| [f64::from(p.position[0]), f64::from(p.position[1])])
            .collect(),
    );
    let outline = clipped(rounded_offset(&core, margin), plate);
    cliff_raft(&[outline], thickness, crate::cliff::full_undercut(thickness))
}

/// A dimple raft's plate contact never goes under this share of its foot
/// (R282): fewer, smaller squares would let a heavy part tear loose.
const DIMPLE_MIN_SHARE: f64 = 0.35;
/// Above this share the grooves would be too few to matter: the raft is
/// solid instead.
const DIMPLE_MAX_SHARE: f64 = 0.8;
/// Grooves are at least this wide, mm, so the long bottom exposure's light
/// bleed cannot cure them shut.
const DIMPLE_GROOVE_MM: f64 = 0.6;
/// The smallest contact square, mm.
const DIMPLE_MIN_ISLAND_MM: f64 = 1.0;

/// A solid raft that is easy to take off (R282). The top is the solid raft's,
/// with the same cliff edge; under it, the upright lip is cut into square
/// contact islands by grooves that run out to the edge.
///
/// Why squares between grooves and not round dimples: prying, the force
/// peaks where the most stuck-down length lies along the crack's front. A
/// straight line between rows of round dimples is fully stuck, so dimples do
/// not lower that peak; every line through a grid of squares crosses grooves,
/// so the peak drops to the square root of the contact share. And grooves
/// that reach the edge let air in under the raft, where sealed dimples hold
/// liquid resin and suction. The contact share is what the model needs
/// (`target`, the lattice raft's figure), at least [`DIMPLE_MIN_SHARE`];
/// over [`DIMPLE_MAX_SHARE`] the raft stays solid.
pub(crate) fn dimple_raft(
    points: &[SupportPoint],
    margin: f64,
    thickness: f64,
    plate: Option<[f64; 2]>,
    target: f64,
) -> Result<IndexedMesh, SupportError> {
    use crate::cliff::{Shape, area, foot_of, intersect, slab, union};
    let core = convex_hull(
        points
            .iter()
            .map(|p| [f64::from(p.position[0]), f64::from(p.position[1])])
            .collect(),
    );
    let outline = clipped(rounded_offset(&core, margin), plate);
    let shapes = union(std::slice::from_ref(&outline));
    let lip = crate::cliff::LIP_MM.min(thickness / 2.0);
    let undercut = crate::cliff::full_undercut(thickness);
    let feet: Vec<Shape> = shapes.iter().map(|s| foot_of(s, undercut)).collect();
    let foot_area: f64 = feet.iter().map(area).sum();
    let share = (target / foot_area).max(DIMPLE_MIN_SHARE);
    if feet.is_empty() || !(share <= DIMPLE_MAX_SHARE) {
        return cliff_raft(&[outline], thickness, crate::cliff::full_undercut(thickness));
    }
    let (island, pitch) = dimple_grid(share);
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for p in feet.iter().flat_map(|f| f.outer.iter()) {
        for axis in 0..2 {
            lo[axis] = lo[axis].min(p[axis]);
            hi[axis] = hi[axis].max(p[axis]);
        }
    }
    // Squares on a fixed world grid, grooves centred on its lines.
    let groove = pitch - island;
    let span = |axis: usize| (lo[axis] / pitch).floor() as i64..=(hi[axis] / pitch).ceil() as i64;
    let mut squares = Vec::new();
    for i in span(0) {
        for j in span(1) {
            let (x, y) = (i as f64 * pitch + groove / 2.0, j as f64 * pitch + groove / 2.0);
            squares.push(vec![[x, y], [x + island, y], [x + island, y + island], [x, y + island]]);
        }
    }
    let islands = intersect(&feet, &squares);
    let contact = slab(&islands, 0.0, 0.0, lip, 0.0).ok_or(SupportError::UnrepresentableGeometry)?;
    let body = slab(&shapes, lip, 0.0, thickness, undercut).ok_or(SupportError::UnrepresentableGeometry)?;
    merge_meshes([contact, body].iter()).ok_or(SupportError::UnrepresentableGeometry)
}

/// Square contact islands and their pitch (mm) for a contact `share`: the
/// grooves are [`DIMPLE_GROOVE_MM`] wide unless the squares would be under
/// [`DIMPLE_MIN_ISLAND_MM`], then wider.
fn dimple_grid(share: f64) -> (f64, f64) {
    let root = share.sqrt();
    let island = (DIMPLE_GROOVE_MM * root / (1.0 - root)).max(DIMPLE_MIN_ISLAND_MM);
    (island, island / root)
}

/// A convex outline kept on the plate (`plate` is its half width and depth).
fn clipped(outline: Vec<[f64; 2]>, plate: Option<[f64; 2]>) -> Vec<[f64; 2]> {
    match plate {
        Some(half) => clip_to_rect(&outline, half),
        None => outline,
    }
}

/// One slab over the union of `outlines`, with cliff edges cut back up to
/// `undercut` mm (never shallower than `cliff::EDGE_SLOPE_DEG`).
fn cliff_raft(
    outlines: &[Vec<[f64; 2]>],
    thickness: f64,
    undercut: f64,
) -> Result<IndexedMesh, SupportError> {
    let shapes = crate::cliff::union(outlines);
    if shapes.is_empty() {
        return Err(SupportError::UnrepresentableGeometry);
    }
    crate::cliff::cliff_slab(&shapes, thickness, undercut)
        .ok_or(SupportError::UnrepresentableGeometry)
}

/// The raft for these columns: solid footprint slab, or the lattice when asked
/// for. With `plate` (half width, half depth) it never leaves the plate.
fn make_raft(
    points: &[SupportPoint],
    settings: &SupportSettings,
    plate: Option<[f64; 2]>,
    target: f64,
) -> Result<IndexedMesh, SupportError> {
    let margin = settings.base_diameter_mm / 2.0 + settings.raft_margin_mm;
    if settings.skate_raft {
        return skate_raft(points, settings, plate);
    }
    if settings.lattice_raft {
        lattice_raft(points, settings, plate, target)
    } else if settings.dimple_raft {
        dimple_raft(points, margin, settings.raft_thickness_mm, plate, target)
    } else {
        footprint_raft(points, margin, settings.raft_thickness_mm, plate)
    }
}

/// Sutherland-Hodgman clip of a convex polygon to the plate rectangle
/// `[-half, half]` (scene XY is plate-centred).
fn clip_to_rect(polygon: &[[f64; 2]], half: [f64; 2]) -> Vec<[f64; 2]> {
    let mut out = polygon.to_vec();
    for (axis, sign) in [(0, 1.0), (0, -1.0), (1, 1.0), (1, -1.0)] {
        let limit = half[axis];
        let inside = |p: &[f64; 2]| sign * p[axis] <= limit;
        let input = std::mem::take(&mut out);
        for i in 0..input.len() {
            let a = input[i];
            let b = input[(i + 1) % input.len()];
            if inside(&a) {
                out.push(a);
            }
            if inside(&a) != inside(&b) {
                let t = (sign * limit - a[axis]) / (b[axis] - a[axis]);
                out.push([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]);
            }
        }
    }
    out
}

/// Counter-clockwise convex hull (Andrew's monotone chain); duplicates and
/// collinear points are dropped. One or two points come back as-is.
pub(crate) fn convex_hull(mut points: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    points.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    points.dedup_by(|a, b| (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9);
    if points.len() < 3 {
        return points;
    }
    let cross = |o: [f64; 2], a: [f64; 2], b: [f64; 2]| {
        (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
    };
    let mut hull: Vec<[f64; 2]> = Vec::with_capacity(points.len() * 2);
    for pass in 0..2 {
        let start = hull.len();
        let iter: Box<dyn Iterator<Item = &[f64; 2]>> = if pass == 0 {
            Box::new(points.iter())
        } else {
            Box::new(points.iter().rev())
        };
        for &p in iter {
            while hull.len() >= start + 2
                && cross(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 1e-12
            {
                hull.pop();
            }
            hull.push(p);
        }
        hull.pop();
    }
    hull
}

/// Grow a convex CCW polygon by `radius` with round corners. The vertex count
/// depends only on the polygon, not the radius, so outlines of the same hull
/// at different radii stack into one closed ring mesh.
pub(crate) fn rounded_offset(hull: &[[f64; 2]], radius: f64) -> Vec<[f64; 2]> {
    const STEPS: usize = 32;
    let n = hull.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return (0..STEPS)
            .map(|k| {
                let a = k as f64 * std::f64::consts::TAU / STEPS as f64;
                [hull[0][0] + radius * a.cos(), hull[0][1] + radius * a.sin()]
            })
            .collect();
    }
    // Outward normal angle of the edge leaving vertex i (CCW: right of edge).
    let normal_angle = |i: usize| {
        let a = hull[i];
        let b = hull[(i + 1) % n];
        (b[1] - a[1]).atan2(b[0] - a[0]) - std::f64::consts::FRAC_PI_2
    };
    let mut out = Vec::new();
    for i in 0..n {
        let from = normal_angle((i + n - 1) % n);
        let mut to = normal_angle(i);
        while to < from {
            to += std::f64::consts::TAU;
        }
        // Each corner gets its share of a full turn (fixed for this hull).
        let steps = (((to - from) / std::f64::consts::TAU) * STEPS as f64)
            .ceil()
            .max(1.0) as usize;
        for k in 0..=steps {
            let a = from + (to - from) * k as f64 / steps as f64;
            out.push([hull[i][0] + radius * a.cos(), hull[i][1] + radius * a.sin()]);
        }
    }
    out
}

/// Fill cells until no two filled cells touch only at a corner: two such
/// cells share a vertical edge with four faces, a non-manifold mesh the
/// slicer refuses (a pad's round edge meeting a grid bar did this on most
/// lattice rafts). Of the two empty cells beside a corner touch, one inside
/// the raft outline is filled first.
pub(crate) fn close_corner_touches(
    mut filled: Vec<bool>,
    nx: usize,
    ny: usize,
    inside: impl Fn(usize, usize) -> bool,
) -> Vec<bool> {
    loop {
        let mut changed = false;
        for y in 0..ny.saturating_sub(1) {
            for x in 0..nx.saturating_sub(1) {
                let at = |x: usize, y: usize| y * nx + x;
                let (a, b) = (filled[at(x, y)], filled[at(x + 1, y)]);
                let (c, d) = (filled[at(x, y + 1)], filled[at(x + 1, y + 1)]);
                let fill = if a && d && !b && !c {
                    Some(if inside(x + 1, y) || !inside(x, y + 1) {
                        (x + 1, y)
                    } else {
                        (x, y + 1)
                    })
                } else if b && c && !a && !d {
                    Some(if inside(x, y) || !inside(x + 1, y + 1) {
                        (x, y)
                    } else {
                        (x + 1, y + 1)
                    })
                } else {
                    None
                };
                if let Some((x, y)) = fill {
                    filled[at(x, y)] = true;
                    changed = true;
                }
            }
        }
        if !changed {
            return filled;
        }
    }
}

/// Factor over the plate contact Auto orient counts as adequate for a model
/// (orient's ADHESION_* rates). Its adequacy already sits where more
/// adhesion stops helping; twice it asked more of a tall part's lattice than
/// the solid raft gives (281 against 179 mm2), so the lattice keeps to it.
pub(crate) const RAFT_ADHESION_SAFETY: f64 = 1.0;

/// Width of a lattice raft strut: the thinnest bar that survives removal in
/// one piece, about a column's thinnest diameter and a bit more.
const LATTICE_STRUT_MM: f64 = 1.2;

/// The plate contact a model needs from its raft (R105), mm2: Auto orient's
/// adequate adhesion (20 mm2 + 0.15 of its largest layer + 0.5 per mm of
/// height + 0.01 per mm3 of volume) times RAFT_ADHESION_SAFETY.
pub(crate) fn raft_target_area(tris: &[[Vertex; 3]]) -> f64 {
    let load = part_load(tris);
    RAFT_ADHESION_SAFETY * (20.0 + 0.15 * load.peak_layer_mm2 + 0.5 * load.height_mm + 0.01 * load.volume_mm3)
}

/// What a part asks of its supports and raft (R106).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PartLoad {
    /// Its largest layer, mm2: the most peel force one layer puts on it.
    pub peak_layer_mm2: f64,
    /// Its printing height, mm.
    pub height_mm: f64,
    /// Its volume, mm3.
    pub volume_mm3: f64,
}

/// The peak layer, height and volume of a part as it sits.
pub fn part_load(tris: &[[Vertex; 3]]) -> PartLoad {
    if tris.is_empty() {
        return PartLoad::default();
    }
    let p = |v: &Vertex| glam::DVec3::from_array(v.coords().map(f64::from));
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    let mut volume = 0.0;
    let mut centre = glam::DVec3::ZERO;
    for t in tris {
        let [a, b, c] = t.each_ref().map(p);
        lo = lo.min(a.z).min(b.z).min(c.z);
        hi = hi.max(a.z).max(b.z).max(c.z);
        volume += a.dot(b.cross(c)) / 6.0;
        centre += (a + b + c) / 3.0;
    }
    centre /= tris.len() as f64;
    // The largest layer: shoelace sums of the sections at 48 heights. Each
    // triangle visits only the heights its z span could cross (R327: all 48
    // over every triangle, for every orientation finalist's trial supports,
    // was 6 CPU-s of a 370,000-triangle model's orient); each height still
    // sums its triangles in order, so the areas are the same to the bit.
    let heights: [f64; 48] = std::array::from_fn(|k| lo + (hi - lo) * (k as f64 + 0.5) / 48.0);
    let mut areas = [0.0f64; 48];
    for t in tris {
        let v = t.each_ref().map(p);
        let (bottom, top) = (v[0].z.min(v[1].z).min(v[2].z), v[0].z.max(v[1].z).max(v[2].z));
        // A superset of the heights strictly inside the span (one each side
        // spare for rounding); the test below decides exactly as before.
        let first = heights.partition_point(|&z| z < bottom).saturating_sub(1);
        let last = (heights.partition_point(|&z| z <= top) + 1).min(48);
        let normal = (v[1] - v[0]).cross(v[2] - v[0]);
        for (k, &z) in heights.iter().enumerate().take(last).skip(first) {
            let mut hits = [glam::DVec3::ZERO; 2];
            let mut count = 0;
            for (a, b) in [(v[0], v[1]), (v[1], v[2]), (v[2], v[0])] {
                if (a.z - z) * (b.z - z) < 0.0 && count < 2 {
                    hits[count] = a + (b - a) * ((z - a.z) / (b.z - a.z));
                    count += 1;
                }
            }
            if count == 2 {
                let [a, b] = hits.map(|h| h - centre);
                let sign = if (b - a).dot(glam::DVec3::Z.cross(normal)) >= 0.0 { 1.0 } else { -1.0 };
                areas[k] += sign * (a.x * b.y - b.x * a.y) * 0.5;
            }
        }
    }
    let peak = areas.iter().fold(0.0f64, |peak, area| peak.max(area.abs()));
    PartLoad {
        peak_layer_mm2: peak,
        height_mm: hi - lo,
        volume_mm3: volume.abs(),
    }
}

/// When the solid rafts of everything on a plate would cover this share of
/// it, Auto prepare picks the lattice raft (R106): rafts print together in
/// the first layers, so their areas add into one peel; the lattice holds each
/// part with far less (a flat 36 x 24 mm part: 732 against 200 mm2).
pub const LATTICE_PLATE_SHARE: f64 = 0.05;

/// Contact spacing Auto prepare uses at every part size (R343). It is set by
/// how far a fresh layer can reach past its nearest contact without sagging
/// (ledges about 2 mm, Formlabs and AmeraLabs tests), which does not change
/// with the part's size: on this hexagonal grid no point is more than about
/// 2.8 mm from a contact. Before R343 heavier parts got 3 mm, so a large part
/// got twice the contacts its peel needs (Body26 at full size: 1816).
pub const AUTO_SPACING_MM: f64 = 4.0;

/// Peel stress on a fresh layer, MPa: measured 12 to 19 kPa on FEP, nFEP and
/// ACF films (AmeraLabs load cell), more with fast lifts.
const PEEL_MPA: f64 = 0.02;

/// What a support tip holds per mm2 of contact when it is peeled, MPa: about
/// a quarter of a green part's tensile strength (25 to 38 MPa), the resin
/// being only partly cured at that moment.
const TIP_HOLD_MPA: f64 = 8.0;

/// Margin of the tips' hold over the peel they carry.
const TIP_SAFETY: f64 = 2.0;

/// The tip diameter, mm, that holds `area_mm2` of peel with the margin.
pub fn tip_for_peel_area(area_mm2: f64) -> f64 {
    (4.0 * TIP_SAFETY * PEEL_MPA * area_mm2 / (std::f64::consts::PI * TIP_HOLD_MPA)).sqrt().clamp(0.3, 0.8)
}

/// The plan area, mm2, of a part's faces that face down past `angle_deg` from
/// vertical: what its overhang contacts will be spread over.
fn overhang_plan_area(tris: &[[Vertex; 3]], angle_deg: f64) -> f64 {
    let threshold = angle_deg.to_radians().cos();
    let p = |v: &Vertex| glam::DVec3::from_array(v.coords().map(f64::from));
    tris.iter()
        .map(|t| {
            let [a, b, c] = t.each_ref().map(p);
            let n = (b - a).cross(c - a);
            let len = n.length();
            if len < 1e-12 || -n.z / len < threshold { 0.0 } else { -n.z / 2.0 }
        })
        .sum()
}

/// The support settings Auto prepare tunes for a plate (R106).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SupportChoice {
    /// Every support setting, tuned to the parts.
    pub settings: SupportSettings,
    /// How demanding the plate's most demanding part is, 0 (a small light
    /// part) to 1 (a 2000 mm2 layer, 150 mm tall or 150 mL).
    pub load: f64,
    /// Lattice raft (least peel) rather than solid.
    pub lattice: bool,
    /// Share of the plate the parts' solid rafts would cover.
    pub raft_share: f64,
    /// Parts weighed.
    pub parts: usize,
    /// Of those, the parts lifted onto a raft, which hang on their supports
    /// (the others print on the plate and keep the user's settings).
    pub lifted: usize,
}

/// Whether a part prints straight on the plate as it sits: Auto orient's
/// rule (plate contact at least 2 mm2 + 0.5 mm2 per mm of height and a tenth
/// of its footprint). Its supports then hold only overhangs; the plate holds
/// its weight and peel.
fn prints_on_plate(tris: &[[Vertex; 3]], height: f64) -> bool {
    let p = |v: &Vertex| glam::DVec3::from_array(v.coords().map(f64::from));
    let (mut lo, mut min, mut max) = (f64::INFINITY, glam::DVec2::splat(f64::INFINITY), glam::DVec2::splat(f64::NEG_INFINITY));
    for t in tris {
        for v in t {
            let q = p(v);
            lo = lo.min(q.z);
            min = min.min(q.truncate());
            max = max.max(q.truncate());
        }
    }
    let bed: f64 = tris
        .iter()
        .map(|t| t.each_ref().map(p))
        .filter(|t| t.iter().all(|q| q.z - lo < 0.05))
        .map(|t| (t[1] - t[0]).cross(t[2] - t[0]).z.abs() / 2.0)
        .sum();
    let footprint = (max - min).x * (max - min).y;
    bed >= 2.0 + 0.5 * height && bed >= 0.1 * footprint
}

/// Tunes every support setting to the `parts` on a plate of `plate_mm2`
/// (R106), starting from `base` (the user's settings, whose own choices -
/// overhang angle from the resin, symmetric supports, trees, branch angle,
/// base size - are kept). Settings apply to the whole plate, so they follow
/// its most demanding part: its largest layer (the peel force on it), height
/// (leverage) and volume (weight) give a load from 0 to 1, and each
/// load-bearing setting moves from the Light preset's value to the Heavy
/// preset's with it - tips, tip length, contact depth (never under two 50 um
/// layers, R84), shafts and column limits, contact spacing (closer when
/// heavier), lift and raft thickness. The raft is the lattice once all the
/// solid rafts together would cover LATTICE_PLATE_SHARE of the plate (each
/// estimated from the part's outline plus the raft margin, as the solid raft
/// follows its feet), so more parts lean to the lattice. Only parts lifted
/// onto a raft count: a part printing on the plate has the plate carry its
/// weight and peel, and its supports hold only overhangs (R107: a Benchy got
/// 9 heavy contacts for its whole 1000 mm2 hull, against 4 before). With no
/// lifted part the user's settings are returned unchanged.
pub fn choose_supports(
    parts: &[IndexedMesh],
    plate_mm2: f64,
    base: &SupportSettings,
) -> SupportChoice {
    choose_supports_for_mode(parts, plate_mm2, base, crate::orient::PrepareMode::Functional)
}

/// The branch angle Auto prepare builds trees with, degrees from vertical:
/// within the 45 degree limit every member keeps (R91).
const AUTO_BRANCH_ANGLE_DEG: f64 = 40.0;

/// Smallest tip a looks mode goes down to, mm: the light end of resin
/// slicers' miniature presets (0.2 to 0.3 mm), with margin for a layer of
/// partly cured resin.
const LIGHT_TIP_MM: f64 = 0.25;

/// Share of the peel-sized tip a looks mode keeps at full weight
/// (Artistic): a mark's area goes with the tip's square, so 0.65 leaves
/// marks of about 40% the area.
const LIGHT_TIP_SHARE: f64 = 0.65;

/// Closest contact spacing a looks mode uses, mm.
const LIGHT_SPACING_MM: f64 = 2.5;

/// [`choose_supports`] for a prepare mode. Functional is `choose_supports`
/// itself. The looks modes keep everything the part's weight and peel need
/// and change how it is held: smaller tips (down to LIGHT_TIP_SHARE of the
/// peel-sized tip at Artistic, never under LIGHT_TIP_MM) at spacing closer
/// in the same ratio. A tip holds by its area (diameter squared) and
/// carries the peel of its share of the grid (spacing squared), so the
/// hold per square millimetre of overhang is unchanged: as strong, with
/// smaller marks that sand flat, the way display models are supported.
/// They also move grid contacts off sharp edges (`edge_clearance_mm`, a
/// quarter of the spacing at Artistic).
pub fn choose_supports_for_mode(
    parts: &[IndexedMesh],
    plate_mm2: f64,
    base: &SupportSettings,
    mode: crate::orient::PrepareMode,
) -> SupportChoice {
    let mut load: f64 = 0.0;
    let mut raft = 0.0;
    let mut lifted = 0;
    // R343: the peel area each contact carries, the most of any part.
    let cell = AUTO_SPACING_MM * AUTO_SPACING_MM * 3f64.sqrt() / 2.0;
    let mut share: f64 = 0.0;
    for mesh in parts {
        let Ok(tris) = triangles(mesh) else { continue };
        let part = part_load(&tris);
        if prints_on_plate(&tris, part.height_mm) {
            continue;
        }
        lifted += 1;
        // Its contacts share its largest layer's peel: about one per grid
        // cell of its overhangs, and never less than a cell each.
        let contacts = (overhang_plan_area(&tris, base.overhang_angle_deg) / cell).max(1.0);
        share = share.max((part.peak_layer_mm2 / contacts).max(cell));
        load = load.max(
            (part.peak_layer_mm2 / 2000.0)
                .max(part.height_mm / 150.0)
                .max(part.volume_mm3 / 150_000.0),
        );
        let outline: Vec<[f64; 2]> = mesh
            .vertices
            .iter()
            .map(|v| [f64::from(v[0]), f64::from(v[1])])
            .collect();
        let rim = rounded_offset(
            &convex_hull(outline),
            base.base_diameter_mm / 2.0 + base.raft_margin_mm,
        );
        raft += polygon_area(&rim);
    }
    let load = load.clamp(0.0, 1.0);
    let tip = tip_for_peel_area(share);
    let share = if plate_mm2 > 0.0 { raft / plate_mm2 } else { 0.0 };
    // Auto prepare plans its supports with the support planner for its mode
    // (docs/SUPPORT_REBUILD_PLAN.md); the tips' size is the planner's.
    // Auto prepare owns the structure's shape too (R346): trees, their
    // branch angle and the feet, whatever the sidebar holds. Left to the
    // user's settings, a small part kept feet and branches sized for any part.
    let owned = |settings: SupportSettings, load: f64| SupportSettings {
        tree_supports: true,
        branch_angle_deg: AUTO_BRANCH_ANGLE_DEG,
        base_diameter_mm: 3.0 + load,
        base_height_mm: 0.6,
        planned: Some(mode),
        ..settings
    };
    if lifted == 0 {
        return SupportChoice {
            settings: owned(*base, 0.0),
            load: 0.0,
            lattice: base.lattice_raft,
            raft_share: 0.0,
            parts: parts.len(),
            lifted: 0,
        };
    }
    let lerp = |light: f64, heavy: f64| light + (heavy - light) * load;
    let mut settings = *base;
    // R343: tips are sized to the peel each one carries (the part's largest
    // layer shared over its contacts), not to the part's size: a large part
    // has more contacts sharing a larger layer. The tip's length and depth
    // follow its width.
    let quality = mode.quality();
    let light = (tip * LIGHT_TIP_SHARE).max(LIGHT_TIP_MM).min(tip);
    let looks_tip = tip + (light - tip) * quality;
    let spacing = (AUTO_SPACING_MM * looks_tip / tip).max(LIGHT_SPACING_MM);
    let tip = looks_tip;
    let by_tip = (tip - 0.3) / 0.5;
    settings.tip_contact_diameter_mm = tip;
    settings.tip_length_mm = 1.5 + by_tip;
    // Never under two 50 um layers deep (R84), however light the tip.
    settings.contact_depth_mm = (0.1 + 0.1 * by_tip).max(0.1);
    // Shafts carry the leverage of tall, heavy parts: they do grow with size.
    settings.shaft_diameter_mm = lerp(0.8, 2.0);
    settings.min_column_diameter_mm = settings.shaft_diameter_mm;
    settings.max_column_diameter_mm = (settings.shaft_diameter_mm * 1.6).min(settings.base_diameter_mm);
    settings.spacing_mm = spacing;
    settings.edge_clearance_mm = quality * spacing / 4.0;
    settings.lift_mm = lerp(4.0, 6.0);
    settings.raft_thickness_mm = lerp(1.0, 1.2);
    settings.raft = true;
    settings.lattice_raft = share >= LATTICE_PLATE_SHARE;
    settings.skate_raft = false;
    // A solid raft is the dimple raft (R282): it holds what the model needs
    // and comes off easier; it stays solid by itself when the model needs
    // nearly all of it.
    settings.dimple_raft = !settings.lattice_raft;
    let settings = owned(settings, load);
    SupportChoice {
        settings,
        load,
        lattice: settings.lattice_raft,
        raft_share: share,
        parts: parts.len(),
        lifted,
    }
}

/// [`choose_supports`] for parts named by their scene nodes (R343): the
/// plate's choice, and each lifted part's own tuned settings (its tips and
/// shafts from its own size and peel; the raft and lift are the plate's).
pub fn choose_supports_for_parts(
    parts: &[(sc_scene::NodeId, IndexedMesh)],
    plate_mm2: f64,
    base: &SupportSettings,
) -> (SupportChoice, PartSettings) {
    choose_supports_for_parts_mode(parts, plate_mm2, base, crate::orient::PrepareMode::Functional)
}

/// [`choose_supports_for_parts`] for a prepare mode (see
/// [`choose_supports_for_mode`]).
pub fn choose_supports_for_parts_mode(
    parts: &[(sc_scene::NodeId, IndexedMesh)],
    plate_mm2: f64,
    base: &SupportSettings,
    mode: crate::orient::PrepareMode,
) -> (SupportChoice, PartSettings) {
    let meshes: Vec<IndexedMesh> = parts.iter().map(|(_, m)| m.clone()).collect();
    let plate = choose_supports_for_mode(&meshes, plate_mm2, base, mode);
    let mut own = PartSettings::new();
    if plate.lifted == 0 {
        return (plate, own);
    }
    for (id, mesh) in parts {
        let alone = choose_supports_for_mode(std::slice::from_ref(mesh), plate_mm2, base, mode);
        if alone.lifted == 1 {
            own.insert(*id, part_settings(&plate.settings, &[(*id, alone.settings)].into(), *id));
        }
    }
    (plate, own)
}

fn polygon_area(polygon: &[[f64; 2]]) -> f64 {
    (0..polygon.len())
        .map(|i| {
            let (a, b) = (polygon[i], polygon[(i + 1) % polygon.len()]);
            a[0] * b[1] - b[0] * a[1]
        })
        .sum::<f64>()
        .abs()
        / 2.0
}

/// The lattice raft, computed for the least area (R105). Every raft layer has
/// the same outline, so its peel force each layer goes with its area: the
/// least area that still does a raft's jobs peels least. Those jobs, and what
/// each costs:
/// - hold the part to the plate: plate contact of at least `target`
///   (raft_target_area);
/// - carry every column: a round pad covering each foot's base;
/// - come off the plate in one stiff piece: struts tie the feet together
///   along the Gabriel graph (no crossings, contains the shortest tree, mostly
///   triangles so it does not flex), straight (the shortest path is the
///   least area) and LATTICE_STRUT_MM wide.
/// When struts and pads are short of the target, the pads grow evenly until
/// it is met. Every piece keeps the solid raft's bevelled edge.
fn lattice_raft(
    points: &[SupportPoint],
    settings: &SupportSettings,
    plate: Option<[f64; 2]>,
    target: f64,
) -> Result<IndexedMesh, SupportError> {
    let mut feet: Vec<[f64; 2]> = Vec::new();
    for p in points {
        let f = [f64::from(p.position[0]), f64::from(p.position[1])];
        if !feet.iter().any(|g| (g[0] - f[0]).hypot(g[1] - f[1]) < 1e-3) {
            feet.push(f);
        }
    }
    let foot = settings.base_diameter_mm / 2.0;
    let thickness = settings.raft_thickness_mm;
    let half = LATTICE_STRUT_MM / 2.0;
    let struts = raft_struts(&feet);
    let pad = lattice_pad_radius(&feet, &struts, foot, half, target);
    // Pads and struts are joined into one outline (R282): left as separate
    // overlapping solids, their inner walls met the plate level with the
    // bottom faces and showed as thin lines from below. The cliff is cut
    // back at most half a strut's half width, so a strut keeps a foot.
    let mut outlines: Vec<Vec<[f64; 2]>> = struts
        .iter()
        .map(|&(a, b)| clipped(stadium(feet[a], feet[b], half), plate))
        .collect();
    outlines.extend(feet.iter().map(|&f| clipped(crate::cliff::circle(f, pad, 40), plate)));
    outlines.retain(|o| o.len() >= 3);
    cliff_raft(&outlines, thickness, half / 2.0)
}

/// The outline of one lattice strut: a bar `half` mm either side of a-b with
/// round ends (a true stadium; resampling a thin bar by angle around its
/// centre made a spiky diamond).
pub(crate) fn stadium(a: [f64; 2], b: [f64; 2], half: f64) -> Vec<[f64; 2]> {
    const END: usize = 8;
    let len = (b[0] - a[0]).hypot(b[1] - a[1]);
    let d = if len < 1e-9 { [1.0, 0.0] } else { [(b[0] - a[0]) / len, (b[1] - a[1]) / len] };
    let n = [-d[1], d[0]];
    let mut out = Vec::with_capacity(2 * (END + 1));
    for (centre, from) in [(b, -0.5), (a, 0.5)] {
        for k in 0..=END {
            let t = (from + k as f64 / END as f64) * std::f64::consts::PI;
            out.push([
                centre[0] + half * (t.cos() * d[0] + t.sin() * n[0]),
                centre[1] + half * (t.cos() * d[1] + t.sin() * n[1]),
            ]);
        }
    }
    out
}

/// The pad radius that brings a lattice raft's plate contact up to `target`:
/// at least a foot's base and half a millimetre, more (the same for all) when
/// struts and minimal pads fall short. Overlaps are not counted, so the
/// estimate stays on the safe side only where pads and struts are apart.
pub(crate) fn lattice_pad_radius(
    feet: &[[f64; 2]],
    struts: &[(usize, usize)],
    foot: f64,
    half: f64,
    target: f64,
) -> f64 {
    let least = foot + 0.5;
    if feet.is_empty() {
        return least;
    }
    let strut_area: f64 = struts
        .iter()
        .map(|&(a, b)| {
            let length = (feet[a][0] - feet[b][0]).hypot(feet[a][1] - feet[b][1]);
            // Only the part outside the two minimal pads adds contact.
            (length - 2.0 * least).max(0.0) * 2.0 * half
        })
        .sum();
    let per_pad = ((target - strut_area) / feet.len() as f64).max(0.0);
    (per_pad / std::f64::consts::PI).sqrt().max(least)
}

/// The struts of a lattice raft between `feet`: the Gabriel graph (two feet
/// are joined when no other foot lies inside the circle across them), which
/// is planar, holds the minimum spanning tree and is mostly triangles; the
/// tree's edges are kept as well, so the raft is always one piece.
pub(crate) fn raft_struts(feet: &[[f64; 2]]) -> Vec<(usize, usize)> {
    let n = feet.len();
    if n < 2 {
        return Vec::new();
    }
    let d = |a: usize, b: usize| (feet[a][0] - feet[b][0]).hypot(feet[a][1] - feet[b][1]);
    let mut edges = std::collections::BTreeSet::new();
    // Minimum spanning tree (Prim).
    let mut joined = vec![false; n];
    let mut best: Vec<(f64, usize)> = (0..n).map(|j| (d(0, j), 0)).collect();
    joined[0] = true;
    for _ in 1..n {
        let Some(next) = (0..n)
            .filter(|&j| !joined[j])
            .min_by(|&a, &b| best[a].0.total_cmp(&best[b].0))
        else {
            break;
        };
        joined[next] = true;
        let from = best[next].1;
        edges.insert((from.min(next), from.max(next)));
        for j in 0..n {
            if !joined[j] && d(next, j) < best[j].0 {
                best[j] = (d(next, j), next);
            }
        }
    }
    for a in 0..n {
        for b in a + 1..n {
            let mid = [(feet[a][0] + feet[b][0]) / 2.0, (feet[a][1] + feet[b][1]) / 2.0];
            let radius = d(a, b) / 2.0;
            if (0..n).all(|c| {
                c == a || c == b || (feet[c][0] - mid[0]).hypot(feet[c][1] - mid[1]) > radius + 1e-6
            }) {
                edges.insert((a, b));
            }
        }
    }
    edges.into_iter().collect()
}

/// Like [`closed_rings`], but the bottom and top caps fan from an added
/// centre vertex: densely sampled outlines have collinear runs, and a fan from
/// a boundary vertex would make zero-area triangles along them.
fn closed_rings_centre_capped(vertices: Vec<Vertex>, sides: u32) -> Result<IndexedMesh, SupportError> {
    closed_rings_capped_at(vertices, sides, None, None)
}

/// Like [`closed_rings_centre_capped`], with the first and last caps' centres
/// where given (else each ring's centroid): a tip's buried end follows a
/// curved surface, and its cap's centre is the contact depth under the
/// contact itself, not the rim's centroid (R348: on a dome the rim sits
/// deeper than the contact, and a cap across it sank 0.05 mm past the
/// contact depth).
fn closed_rings_capped_at(
    mut vertices: Vec<Vertex>,
    sides: u32,
    first: Option<Vertex>,
    last: Option<Vertex>,
) -> Result<IndexedMesh, SupportError> {
    if vertices.iter().chain(first.iter()).chain(last.iter()).any(|v| v.iter().any(|c| !c.is_finite())) {
        return Err(SupportError::UnrepresentableGeometry);
    }
    let rings = vertices.len() as u32 / sides;
    let centre_of = |ring: u32, vertices: &[Vertex]| {
        let ring = &vertices[(ring * sides) as usize..((ring + 1) * sides) as usize];
        let n = ring.len() as f32;
        let sum = ring.iter().fold([0.0f32; 3], |acc, v| {
            let c = v.coords();
            [acc[0] + c[0], acc[1] + c[1], acc[2] + c[2]]
        });
        Vertex::new([sum[0] / n, sum[1] / n, sum[2] / n])
    };
    let bottom_centre = first.unwrap_or_else(|| centre_of(0, &vertices));
    let top_centre = last.unwrap_or_else(|| centre_of(rings - 1, &vertices));
    let bottom = vertices.len() as u32;
    vertices.push(bottom_centre);
    vertices.push(top_centre);
    let top = bottom + 1;
    let mut indices = Vec::new();
    for ring in 0..rings - 1 {
        for i in 0..sides {
            let a = ring * sides + i;
            let b = ring * sides + (i + 1) % sides;
            indices.extend([[a, b, b + sides], [a, b + sides, a + sides]]);
        }
    }
    let last = (rings - 1) * sides;
    for i in 0..sides {
        let j = (i + 1) % sides;
        indices.extend([[bottom, j, i], [top, last + i, last + j]]);
    }
    let faces = indices
        .into_iter()
        .filter_map(|ids| {
            compute_normal_from_triangle_vertices(&ids.map(|i| vertices[i as usize]))
                .ok()
                .map(|normal| IndexedTriangle::from_raw_indices(normal, ids))
        })
        .collect::<Vec<_>>();
    Ok(IndexedMesh::new(None, vertices, faces))
}

pub(crate) fn closed_rings(vertices: Vec<Vertex>, sides: u32) -> Result<IndexedMesh, SupportError> {
    if vertices.iter().any(|v| v.iter().any(|c| !c.is_finite())) {
        return Err(SupportError::UnrepresentableGeometry);
    }
    let rings = vertices.len() as u32 / sides;
    let mut indices = Vec::new();
    for ring in 0..rings - 1 {
        for i in 0..sides {
            let a = ring * sides + i;
            let b = ring * sides + (i + 1) % sides;
            indices.extend([[a, b, b + sides], [a, b + sides, a + sides]]);
        }
    }
    let top = (rings - 1) * sides;
    for i in 1..sides - 1 {
        indices.extend([[0, i + 1, i], [top, top + i, top + i + 1]]);
    }
    let faces = indices
        .into_iter()
        .map(|ids| {
            let normal = compute_normal_from_triangle_vertices(&ids.map(|i| vertices[i as usize]))
                .map_err(|_| SupportError::UnrepresentableGeometry)?;
            Ok(IndexedTriangle::from_raw_indices(normal, ids))
        })
        .collect::<Result<_, SupportError>>()?;
    Ok(IndexedMesh::new(None, vertices, faces))
}

/// The nearest point (within 1 mm in plan) over a model's surface to
/// `position`, nudged just inside that face, at the same height; a contact
/// there has an owner. `None` when no model is that close.
pub(crate) fn snap_onto_model(scene: &sc_scene::Scene, position: [f32; 3]) -> Option<[f32; 3]> {
    const REACH_MM: f64 = 1.0;
    let [x, y, z] = position.map(f64::from);
    let closest_on_segment = |a: [f64; 2], b: [f64; 2]| {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let t =
            (((x - a[0]) * dx + (y - a[1]) * dy) / (dx * dx + dy * dy).max(1e-30)).clamp(0.0, 1.0);
        [a[0] + t * dx, a[1] + t * dy]
    };
    let mut best: Option<(f64, [f64; 2])> = None;
    for id in scene
        .reachable_leaves(
            sc_scene::CsgPolicy::Descend,
            sc_scene::ReferencePolicy::Skip,
        )
        .ok()?
    {
        if scene
            .node(id)
            .and_then(|n| n.meta.as_ref())
            .and_then(|m| m.comment.as_deref())
            .is_some_and(|s| s.starts_with("sc-generated-support"))
        {
            continue;
        }
        let Ok(mesh) = sc_scene::bake::bake_leaf_to_world(scene, id) else {
            continue;
        };
        for face in &mesh.faces {
            let [a, b, c] = face
                .vertices
                .map(|v| mesh.vertices[usize::from(v)].coords().map(f64::from));
            let det = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            if det.abs() < 1e-12 {
                continue;
            }
            let near = [(a, b), (b, c), (c, a)]
                .map(|(p, q)| closest_on_segment([p[0], p[1]], [q[0], q[1]]))
                .into_iter()
                .min_by(|p, q| {
                    let d = |r: &[f64; 2]| (r[0] - x).powi(2) + (r[1] - y).powi(2);
                    d(p).total_cmp(&d(q))
                })?;
            let plan = ((near[0] - x).powi(2) + (near[1] - y).powi(2)).sqrt();
            if plan > REACH_MM {
                continue;
            }
            // Nudge the edge point a little toward the face's centre.
            let centre = [(a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0];
            let inside = [
                near[0] + (centre[0] - near[0]) * 0.02,
                near[1] + (centre[1] - near[1]) * 0.02,
            ];
            let u = ((inside[0] - a[0]) * (c[1] - a[1]) - (inside[1] - a[1]) * (c[0] - a[0])) / det;
            let v = ((b[0] - a[0]) * (inside[1] - a[1]) - (b[1] - a[1]) * (inside[0] - a[0])) / det;
            let height = a[2] + u * (b[2] - a[2]) + v * (c[2] - a[2]);
            let score = plan * plan + (height - z).powi(2);
            if best.is_none_or(|(s, _)| score < s) {
                best = Some((score, inside));
            }
        }
    }
    best.map(|(_, [px, py])| [px as f32, py as f32, position[2]])
}

/// Associate contacts with their source model by the nearest surface at the
/// contact's XY position. Bakes each model once; preserves stable scene IDs.
pub fn support_owners(
    scene: &sc_scene::Scene,
    points: &[SupportPoint],
) -> Vec<Option<sc_scene::NodeId>> {
    let mut owners = vec![None; points.len()];
    let mut distances = vec![f64::INFINITY; points.len()];
    for id in scene
        .reachable_leaves(
            sc_scene::CsgPolicy::Descend,
            sc_scene::ReferencePolicy::Skip,
        )
        .unwrap_or_default()
    {
        if scene
            .node(id)
            .and_then(|n| n.meta.as_ref())
            .and_then(|m| m.comment.as_deref())
            .is_some_and(|s| s.starts_with("sc-generated-support"))
        {
            continue;
        }
        let Ok(mesh) = sc_scene::bake::bake_leaf_to_world(scene, id) else {
            continue;
        };
        // Only the points over this model's footprint: every point used to
        // be tested against every face of every model, over a billion tests
        // per call on a filled plate (Sleptic: auto supports very slow there).
        let (mut lo, mut hi) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
        for v in &mesh.vertices {
            for axis in 0..2 {
                lo[axis] = lo[axis].min(v[axis]);
                hi[axis] = hi[axis].max(v[axis]);
            }
        }
        let over: Vec<usize> = (0..points.len())
            .filter(|&i| {
                (0..2).all(|axis| {
                    let c = points[i].position[axis];
                    c >= lo[axis] - 1e-3 && c <= hi[axis] + 1e-3
                })
            })
            .collect();
        if over.is_empty() {
            continue;
        }
        // The points over the footprint in plan cells: a face is tested
        // against the points within OWNER_REACH_MM of its plan bounds only.
        // A point farther off is outside the face by far more than the test's
        // slack and its rounding allow (for a face whose plan area is not
        // tiny: those are tested against every point, as all faces were), and
        // each point still meets the faces it passes in their order (the
        // maintainer: Auto prepare twice as fast, the same result; every point
        // against every face was a second per call on a drone frame).
        let size = OWNER_CELL_MM.max((0..2).map(|axis| f64::from(hi[axis]) - f64::from(lo[axis])).fold(0.0, f64::max) / 1024.0);
        let cell = |v: f64, axis: usize| ((v - f64::from(lo[axis])) / size).floor().max(0.0) as usize;
        let (nx, ny) = (cell(f64::from(hi[0]), 0) + 1, cell(f64::from(hi[1]), 1) + 1);
        let mut cells: Vec<Vec<usize>> = vec![Vec::new(); nx * ny];
        for &i in &over {
            let [x, y] = [0, 1].map(|axis| f64::from(points[i].position[axis]));
            cells[cell(y, 1).min(ny - 1) * nx + cell(x, 0).min(nx - 1)].push(i);
        }
        let mut near: Vec<usize> = Vec::new();
        for face in &mesh.faces {
            let [a, b, c] = face
                .vertices
                .map(|v| mesh.vertices[usize::from(v)].coords().map(f64::from));
            let det = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            if det.abs() < 1e-15 {
                continue;
            }
            let candidates: &[usize] = if det.abs() < OWNER_GRID_MIN_DET {
                &over
            } else {
                near.clear();
                let (x0, x1) = (a[0].min(b[0]).min(c[0]) - OWNER_REACH_MM, a[0].max(b[0]).max(c[0]) + OWNER_REACH_MM);
                let (y0, y1) = (a[1].min(b[1]).min(c[1]) - OWNER_REACH_MM, a[1].max(b[1]).max(c[1]) + OWNER_REACH_MM);
                if x1 < f64::from(lo[0]) - 1e-3 || y1 < f64::from(lo[1]) - 1e-3 || x0 > f64::from(hi[0]) + 1e-3 || y0 > f64::from(hi[1]) + 1e-3 {
                    continue;
                }
                for cy in cell(y0, 1).min(ny - 1)..=cell(y1, 1).min(ny - 1) {
                    for cx in cell(x0, 0).min(nx - 1)..=cell(x1, 0).min(nx - 1) {
                        near.extend_from_slice(&cells[cy * nx + cx]);
                    }
                }
                &near
            };
            for &i in candidates {
                let point = &points[i];
                let [x, y, z] = point.position.map(f64::from);
                let u = ((x - a[0]) * (c[1] - a[1]) - (y - a[1]) * (c[0] - a[0])) / det;
                let v = ((b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0])) / det;
                if u < -1e-5 || v < -1e-5 || u + v > 1.00001 {
                    continue;
                }
                let distance = (a[2] + u * (b[2] - a[2]) + v * (c[2] - a[2]) - z).abs();
                if distance < distances[i] {
                    distances[i] = distance;
                    owners[i] = Some(id);
                }
            }
        }
    }
    owners
}

/// [`support_owners`] tests a face (whose plan area is at least
/// [`OWNER_GRID_MIN_DET`] / 2 mm2) against the points within this many mm of
/// its plan bounds: one farther off has a barycentric coordinate past the
/// test's slack (1e-5) by about this over the face's extent, far more than
/// the rounding of the coordinates at plate sizes.
const OWNER_REACH_MM: f64 = 1.0;
/// Twice the plan area (mm2) under which a face is still tested against every
/// point over its model ([`support_owners`]): for a sliver the barycentric
/// coordinates' rounding grows past any reach.
const OWNER_GRID_MIN_DET: f64 = 1e-6;
/// The plan cells (mm) [`support_owners`] files the points in (wider on a
/// model over 2 m, at most 1024 a side).
const OWNER_CELL_MM: f64 = 2.0;

/// Clearance (mm) a column keeps from the parts. Light bleeds past a lit
/// pixel and edges round to whole pixels, so a column passing a wall closer
/// than a few pixels cures into it: a Benchy's wheel column fused to the
/// cabin wall 27 layers below its contact (Sleptic, R83).
const COLUMN_GAP_MM: f64 = 0.25;

/// Height over diameter a leaning column down to the plate may have.
const LEAN_MAX_SLENDERNESS: f64 = 20.0;
/// The thickest a leaning column gets (mm), whatever the pillar limit.
const LEAN_MAX_DIAMETER_MM: f64 = 3.0;

/// A leaning column: from the contact it runs straight down and away to a
/// knee, then plumb to the plate (`lower` None) or onto the part.
struct Lean {
    knee: [f64; 3],
    top: [f64; 3],
    lower: Option<f64>,
    diameter: f64,
    tip_length: f64,
}

/// Where a leaning column may land.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Onto {
    /// The plate (or raft) only (R325).
    Plate,
    /// The part below only: an island's last way to be held (R347), after
    /// the rafts are laid, so a column landing on the plate would have none.
    Part,
}

/// The shortest leaning path from `contact` that stays clear of the parts,
/// within the branch angle (at most 40 degrees from vertical), landing
/// `onto` the plate or the part. (No side approach past the branch angle: a
/// rod leaning 50 to 80 degrees, R85, was itself an overhang, R91.) Each of
/// `diameters` is tried in turn.
#[allow(clippy::too_many_arguments)]
fn lean_route(
    solid: &crate::hollow::Tree,
    heights: &HeightTree,
    tris: &[[Vertex; 3]],
    contact: [f64; 3],
    normal: glam::DVec3,
    diameters: &[f64],
    settings: &SupportSettings,
    floor: f64,
    plate: Option<[f64; 2]>,
    onto: Onto,
    keep_gap: bool,
) -> Option<Lean> {
    use glam::DVec3;
    let p = DVec3::from_array(contact);
    let tip_length = settings.tip_length_mm;
    let limit = settings.branch_angle_deg.min(40.0).min(MAX_LEAN_DEG);
    // A leaning rod bends where a pillar only carries: it may be thicker
    // than the thickest pillar (R86, when pillars were capped at 2 mm).
    let (min_d, max_d) = (
        settings.min_column_diameter_mm,
        settings.max_column_diameter_mm.max(LEAN_MAX_DIAMETER_MM),
    );
    // A column down to the plate is at least 1/LEAN_MAX_SLENDERNESS of its
    // length thick (lean and drop), or it sways and snaps under the peel: a
    // 0.8 mm column 47 mm long reached past a part to the plate (R83).
    let needed = |path: f64| (path / LEAN_MAX_SLENDERNESS).clamp(min_d, max_d);
    // One direction: the first knee from which the column drops clear, if
    // the lean gets there clear. Returns (cost, lean).
    let n = normal.normalize_or(DVec3::NEG_Z);
    let walk = |theta: f64, phi: f64, diameter: f64| -> Option<(f64, Lean)> {
        let radius = diameter / 2.0;
        let (s, c) = theta.to_radians().sin_cos();
        let dir = DVec3::new(s * phi.cos(), s * phi.sin(), -c);
        // Its tip leaves the surface along the lean (R348).
        if dir.dot(n) < MIN_TIP_FACING {
            return None;
        }
        let top = p + dir * tip_length;
        let clear_from = tip_length.max((radius + COLUMN_GAP_MM) / c + 0.05);
        // The checks are balls along the axis. Near the contact a ball wider
        // than the depth below the surface being held would hit that surface
        // itself, so there each ball grows with the depth below the contact;
        // nothing on the way is left unchecked (a steep side approach runs
        // millimetres before the full width fits).
        let mut d = tip_length * 0.5;
        let r = settings.tip_contact_diameter_mm / 2.0;
        while d < clear_from {
            // Past the cone's first 70%, the gap (R349).
            let ball = if keep_gap && d >= tip_length * CONE_SHARE {
                r + (radius - r).max(0.0) * (d / tip_length).min(1.0) + CROWD_GAP_MM
            } else {
                (0.9 * d * c).min(radius + COLUMN_GAP_MM)
            };
            if solid.near(p + dir * d, ball) {
                return None;
            }
            d += 0.1;
        }
        let mut length = clear_from + 0.5;
        while length <= 25.0 {
            let knee = p + dir * length;
            // A foot past the plate's edge would be cut off by the screen.
            let off_plate = plate.is_some_and(|half| {
                knee.x.abs() + radius + 0.1 > half[0] || knee.y.abs() + radius + 0.1 > half[1]
            });
            if off_plate {
                return None;
            }
            if knee.z < floor + settings.base_height_mm + 0.5
                || !bar_clear(
                    solid,
                    (p + dir * clear_from).to_array(),
                    knee.to_array(),
                    radius + COLUMN_GAP_MM,
                )
            {
                return None;
            }
            let mut lower: Option<f64> = None;
            heights.visit(tris, knee.x, knee.y, &mut |_, h| {
                if h > floor + 1e-5 && h < knee.z {
                    lower = Some(lower.map_or(h, |m: f64| m.max(h)));
                }
            });
            let bottom = lower.map_or(floor + settings.base_height_mm, |h| h + tip_length);
            let too_thin = lower.is_none() && diameter + 1e-9 < needed(length + knee.z - floor);
            if lower.is_some() == (onto == Onto::Part)
                && !too_thin
                && knee.z > bottom + 0.1
                && bar_clear(
                    solid,
                    [knee.x, knee.y, bottom],
                    knee.to_array(),
                    radius + COLUMN_GAP_MM,
                )
            {
                let cost = length
                    + (knee.z - lower.unwrap_or(floor))
                    + if lower.is_some() { 1000.0 } else { 0.0 };
                let lean = Lean {
                    knee: knee.to_array(),
                    top: top.to_array(),
                    lower,
                    diameter,
                    tip_length,
                };
                return Some((cost, lean));
            }
            length += 0.5;
        }
        None
    };
    let best_of = |thetas: &[f64], diameter: f64| -> Option<(f64, Lean)> {
        let mut best: Option<(f64, Lean)> = None;
        for &theta in thetas {
            for k in 0..16 {
                let phi = f64::from(k) * std::f64::consts::TAU / 16.0;
                if let Some((cost, lean)) = walk(theta, phi, diameter)
                    && best.as_ref().is_none_or(|(b, _)| cost < *b)
                {
                    best = Some((cost, lean));
                }
            }
        }
        best
    };
    // Thicker first (a plate column as thick as its height wants), then the
    // diameters asked for; thinner ones may still stand on the part.
    let mut sizes = vec![needed(p.z - floor).max(diameters[0])];
    for &d in diameters {
        if !sizes.contains(&d) {
            sizes.push(d);
        }
    }
    let within_branch_angle: Vec<f64> = [10.0f64, 20.0, 30.0, 40.0]
        .into_iter()
        .filter(|t| *t <= limit + 1e-9)
        .collect();
    sizes.iter().find_map(|&diameter| best_of(&within_branch_angle, diameter).map(|(_, lean)| lean))
}

/// The closed mesh of a leaning column (five rings: foot, foot top, knee,
/// tip start, contact).
fn lean_column(
    lean: &Lean,
    contact: [f64; 3],
    normal: glam::DVec3,
    solid: &crate::hollow::Tree,
    settings: &SupportSettings,
    floor: f64,
) -> Result<(IndexedMesh, Vec<IndexedMesh>), SupportError> {
    use glam::DVec3;
    let radius = lean.diameter / 2.0;
    let [kx, ky, kz] = lean.knee;
    let end = tip_end_radius(settings, lean.tip_length, radius);
    // The wider base, where it clears (TIP_TAPER): an extra piece the
    // caller adds last.
    let built = built_tip_end(
        settings,
        end,
        f64::INFINITY,
        DVec3::from_array(contact),
        DVec3::from_array(lean.top),
        Member::Bar { to: DVec3::from_array(lean.knee), radius },
        solid,
    );
    let extra = tip_extras(DVec3::from_array(contact), DVec3::from_array(lean.top), settings, end, built)?;
    // Each tip meets the part at its own width (R346).
    let mut tips = vec![contact_tip(DVec3::from_array(contact), normal, DVec3::from_array(lean.top), end, settings, Some(solid))?];
    let foot = match lean.lower {
        Some(h) => {
            tips.push(contact_tip(
                DVec3::new(kx, ky, h),
                DVec3::Z,
                DVec3::new(kx, ky, h + lean.tip_length),
                radius,
                settings,
                Some(solid),
            )?);
            vec![(h + lean.tip_length - 0.01, radius), (h + lean.tip_length, radius)]
        }
        None => {
            let height = settings.base_height_mm.min((kz - floor) / 3.0);
            let mut base = settings.base_diameter_mm / 2.0;
            while base > radius + 1e-9
                && !bar_clear(
                    solid,
                    [kx, ky, floor + 0.01],
                    [kx, ky, floor + height],
                    base + COLUMN_GAP_MM,
                )
            {
                base = (base * 0.8).max(radius);
            }
            foot_rings(floor, base, floor + height, radius)
        }
    };
    // The foot's last ring is always the shaft's width.
    let last = foot.len() - 1;
    let mut rings: Vec<(f64, f64, f64, f64)> = foot
        .iter()
        .enumerate()
        .map(|(k, &(z, r))| (kx, ky, z, if k == last { radius } else { r }))
        .collect();
    // The rings are level circles, so they carry the column only up to its
    // knee; the leaning stretch is a round bar from there to the tip, with
    // a ball where it meets the tip's cone. Level rings up a leaning stretch
    // made it oval and cut its top level, and the cone, square to its own
    // axis, met that cut at an angle: a wedge-shaped gap (R348).
    rings.push((kx, ky, kz, radius));
    let lean_bar = standard::tube(DVec3::from_array(lean.knee), radius, DVec3::from_array(lean.top), end)?;
    let top_ball = ball(lean.top, end)?;
    let vertices = rings
        .iter()
        .flat_map(|&(cx, cy, cz, r)| {
            (0..ROUND_SIDES).map(move |i| {
                let a = f64::from(i) * std::f64::consts::TAU / f64::from(ROUND_SIDES);
                Vertex::new([
                    (cx + r * a.cos()) as f32,
                    (cy + r * a.sin()) as f32,
                    cz as f32,
                ])
            })
        })
        .collect();
    // A ball at the bend (R84): the knee is where a leaning column breaks.
    let mut parts = vec![closed_rings(vertices, ROUND_SIDES)?, ball(lean.knee, radius * 1.15)?, lean_bar, top_ball];
    parts.extend(tips);
    Ok((merge_meshes(parts.iter()).ok_or(SupportError::UnrepresentableGeometry)?, extra))
}

/// A closed ball (stacked rings with centre caps) at `centre`.
fn ball(centre: [f64; 3], radius: f64) -> Result<IndexedMesh, SupportError> {
    let sides = sides_for(radius);
    let rings = (sides / 3).max(3);
    let vertices = (0..rings)
        .flat_map(|k| {
            let lat = -std::f64::consts::FRAC_PI_2
                + std::f64::consts::PI * f64::from(k + 1) / f64::from(rings + 1);
            let (z, r) = (centre[2] + radius * lat.sin(), radius * lat.cos());
            (0..sides).map(move |i| {
                let a = f64::from(i) * std::f64::consts::TAU / f64::from(sides);
                Vertex::new([
                    (centre[0] + r * a.cos()) as f32,
                    (centre[1] + r * a.sin()) as f32,
                    z as f32,
                ])
            })
        })
        .collect();
    closed_rings_centre_capped(vertices, sides)
}

/// Where the columns stand on the raft (each plate-standing column's foot
/// centre): a raft is laid under the feet, and a leaning column's foot is
/// away from its contact (R84; rafts followed the contacts before).
pub(crate) fn raft_feet(columns: &[IndexedMesh], floor: f64) -> Vec<SupportPoint> {
    columns
        .iter()
        .flat_map(|column| {
            let low = column
                .vertices
                .iter()
                .map(|v| v[2])
                .fold(f32::INFINITY, f32::min);
            if !low.is_finite() || f64::from(low) > floor + 1e-3 {
                return Vec::new();
            }
            // A column may stand on more than one foot (a lone tall pillar
            // and its companion, R87): each cluster of foot vertices is a
            // foot of its own.
            // A foot is the foot vertices joined by the mesh's own edges, so
            // feet are told apart however wide or close they are. Grouping by
            // distance merged a companion's foot with its pillar's, or split
            // a wide foot into single vertices (R89).
            let on_floor: Vec<bool> = column.vertices.iter().map(|v| v[2] <= low + 1e-4).collect();
            let mut parent: Vec<usize> = (0..column.vertices.len()).collect();
            fn root(parent: &mut [usize], mut i: usize) -> usize {
                while parent[i] != i {
                    parent[i] = parent[parent[i]];
                    i = parent[i];
                }
                i
            }
            for face in &column.faces {
                let ids = face.vertices.map(usize::from);
                for (a, b) in [(ids[0], ids[1]), (ids[1], ids[2]), (ids[2], ids[0])] {
                    if on_floor[a] && on_floor[b] {
                        let (ra, rb) = (root(&mut parent, a), root(&mut parent, b));
                        parent[ra] = rb;
                    }
                }
            }
            let mut by_root: std::collections::BTreeMap<usize, Vec<[f32; 3]>> =
                std::collections::BTreeMap::new();
            for (i, v) in column.vertices.iter().enumerate() {
                if on_floor[i] {
                    let r = root(&mut parent, i);
                    by_root.entry(r).or_default().push(v.coords());
                }
            }
            let feet: Vec<Vec<[f32; 3]>> = by_root.into_values().collect();
            feet.into_iter()
                .map(|ring| {
                    let n = ring.len() as f32;
                    SupportPoint {
                        position: [
                            ring.iter().map(|v| v[0]).sum::<f32>() / n,
                            ring.iter().map(|v| v[1]).sum::<f32>() / n,
                            low,
                        ],
                        normal: [0.0, 0.0, -1.0],
                    }
                })
                .collect()
        })
        .collect()
}

/// A skate raft (R84): a square pad under each column's foot,
/// pads closer than about three pad widths joined by strips, holes the
/// strips enclose filled. Less resin than a full raft where columns are few.
fn skate_raft(
    feet: &[SupportPoint],
    settings: &SupportSettings,
    plate: Option<[f64; 2]>,
) -> Result<IndexedMesh, SupportError> {
    let pitch = 0.5;
    let half = settings.base_diameter_mm / 2.0 + 0.5;
    let link = half * 3.2;
    let xy: Vec<[f64; 2]> = feet
        .iter()
        .map(|p| [f64::from(p.position[0]), f64::from(p.position[1])])
        .collect();
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    for p in &xy {
        for axis in 0..2 {
            lo[axis] = lo[axis].min(p[axis] - half - pitch);
            hi[axis] = hi[axis].max(p[axis] + half + pitch);
        }
    }
    if let Some(edge) = plate {
        for axis in 0..2 {
            lo[axis] = lo[axis].max(-edge[axis]);
            hi[axis] = hi[axis].min(edge[axis]);
        }
    }
    if !(lo[0] < hi[0] && lo[1] < hi[1]) {
        return Err(SupportError::UnrepresentableGeometry);
    }
    let nx = ((hi[0] - lo[0]) / pitch).ceil() as usize;
    let ny = ((hi[1] - lo[1]) / pitch).ceil() as usize;
    if nx.saturating_mul(ny) > 4_000_000 {
        return Err(SupportError::SamplingLimit);
    }
    let mut filled = vec![false; nx * ny];
    let mut stamp = |c: [f64; 2], h: f64| {
        let cell = |v: f64, axis: usize| ((v - lo[axis]) / pitch).floor();
        let (x0, x1) = (
            cell(c[0] - h, 0).max(0.0),
            cell(c[0] + h, 0).min(nx as f64 - 1.0),
        );
        let (y0, y1) = (
            cell(c[1] - h, 1).max(0.0),
            cell(c[1] + h, 1).min(ny as f64 - 1.0),
        );
        if x0 > x1 || y0 > y1 {
            return;
        }
        for y in y0 as usize..=y1 as usize {
            for x in x0 as usize..=x1 as usize {
                filled[y * nx + x] = true;
            }
        }
    };
    for p in &xy {
        stamp(*p, half);
    }
    for (i, a) in xy.iter().enumerate() {
        for b in &xy[i + 1..] {
            let d = (b[0] - a[0]).hypot(b[1] - a[1]);
            if d < 0.2 || d > link {
                continue;
            }
            let steps = (d / (pitch * 0.5)).ceil().max(1.0) as usize;
            for s in 0..=steps {
                let t = s as f64 / steps as f64;
                stamp(
                    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t],
                    half * 0.5,
                );
            }
        }
    }
    // Holes the strips enclose are filled: a ring of strips around an
    // empty pocket would trap resin under the raft.
    let mut outside = vec![false; nx * ny];
    let mut stack: Vec<usize> = (0..nx * ny)
        .filter(|&k| {
            let (x, y) = (k % nx, k / nx);
            (x == 0 || y == 0 || x + 1 == nx || y + 1 == ny) && !filled[k]
        })
        .collect();
    while let Some(k) = stack.pop() {
        if outside[k] || filled[k] {
            continue;
        }
        outside[k] = true;
        let (x, y) = (k % nx, k / nx);
        if x > 0 {
            stack.push(k - 1);
        }
        if x + 1 < nx {
            stack.push(k + 1);
        }
        if y > 0 {
            stack.push(k - nx);
        }
        if y + 1 < ny {
            stack.push(k + nx);
        }
    }
    for k in 0..nx * ny {
        filled[k] = filled[k] || !outside[k];
    }
    let filled = close_corner_touches(filled, nx, ny, |_, _| true);
    // The cells are joined into outlines and given the cliff edge (R282).
    let cells: Vec<Vec<[f64; 2]>> = (0..nx * ny)
        .filter(|&k| filled[k])
        .map(|k| {
            let (x0, y0) = (lo[0] + (k % nx) as f64 * pitch, lo[1] + (k / nx) as f64 * pitch);
            let (x1, y1) = ((x0 + pitch).min(hi[0]), (y0 + pitch).min(hi[1]));
            vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
        })
        .collect();
    cliff_raft(&cells, settings.raft_thickness_mm, half / 2.0)
}

/// Whether a round bar of `radius` from `a` to `b` stays clear of the model:
/// points along it are checked at under half a radius apart.
fn bar_clear(solid: &crate::hollow::Tree, a: [f64; 3], b: [f64; 3], radius: f64) -> bool {
    let (a, b) = (glam::DVec3::from_array(a), glam::DVec3::from_array(b));
    let length = (b - a).length();
    if !length.is_finite() || length <= 1e-9 {
        return true;
    }
    let steps = (length / (radius * 0.45).max(0.05)).ceil().max(1.0) as usize;
    clear_run(solid, 0, steps, &|i| a + (b - a) * (i as f64 / steps as f64), &|_| radius)
}

/// Whether none of the samples `lo..=hi` (at `at(i)`, needing `reach(i)`
/// clear round it) is near the parts: exactly
/// `(lo..=hi).all(|i| !solid.near(at(i), reach(i)))`, but a run nowhere near
/// a part is settled by one query for a sphere round all of it (the
/// maintainer: Auto prepare twice as fast, the same result; such queries
/// were most of auto orient's time).
pub(crate) fn clear_run(
    solid: &crate::hollow::Tree,
    lo: usize,
    hi: usize,
    at: &dyn Fn(usize) -> glam::DVec3,
    reach: &dyn Fn(usize) -> f64,
) -> bool {
    first_near(solid, lo, hi, at, reach).is_none()
}

/// The first of the samples `lo..=hi` near the parts ([`clear_run`]):
/// exactly `(lo..=hi).find(|&i| solid.near(at(i), reach(i)))`.
pub(crate) fn first_near(
    solid: &crate::hollow::Tree,
    lo: usize,
    hi: usize,
    at: &dyn Fn(usize) -> glam::DVec3,
    reach: &dyn Fn(usize) -> f64,
) -> Option<usize> {
    if hi < lo {
        return None;
    }
    if hi - lo < 4 {
        return (lo..=hi).find(|&i| solid.near(at(i), reach(i)));
    }
    let centre = (at(lo) + at(hi)) * 0.5;
    let bound = (lo..=hi).map(|i| (at(i) - centre).length() + reach(i)).fold(0.0, f64::max)
        + crate::hollow::NEAR_MARGIN_MM;
    if !solid.near(centre, bound) {
        return None;
    }
    let mid = lo + (hi - lo) / 2;
    first_near(solid, lo, mid, at, reach).or_else(|| first_near(solid, mid + 1, hi, at, reach))
}

fn recompute_mesh(
    vertices: Vec<Vertex>,
    indices: Vec<[u32; 3]>,
) -> Result<IndexedMesh, SupportError> {
    let faces = indices
        .into_iter()
        .map(|ids| {
            let normal = compute_normal_from_triangle_vertices(&ids.map(|i| vertices[i as usize]))
                .map_err(|_| SupportError::UnrepresentableGeometry)?;
            Ok(IndexedTriangle::from_raw_indices(normal, ids))
        })
        .collect::<Result<_, SupportError>>()?;
    Ok(IndexedMesh::new(None, vertices, faces))
}

/// A brush dab stored in the model's local coordinates. Avoid always wins
/// over keep where brushes overlap. Comments survive clipboard metadata copies.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaintedRegion {
    /// Brush centre in model coordinates.
    pub centre: [f32; 3],
    /// Brush radius in millimetres.
    pub radius: f32,
    /// True forces contacts; false excludes contacts.
    pub keep: bool,
}

/// Parse only finite, bounded support brush records, preserving other metadata.
pub fn painted_regions(comment: &str) -> Vec<PaintedRegion> {
    comment
        .lines()
        .filter_map(|line| {
            let data = line.strip_prefix("sc-support-paint ")?;
            let values = data
                .split_whitespace()
                .map(str::parse::<f32>)
                .collect::<Result<Vec<_>, _>>()
                .ok()?;
            if values.len() != 5
                || values.iter().any(|v| !v.is_finite())
                || values[3] <= 0.0
                || values[3] > 100.0
            {
                return None;
            }
            Some(PaintedRegion {
                centre: [values[0], values[1], values[2]],
                radius: values[3],
                keep: values[4] > 0.0,
            })
        })
        .take(10000)
        .collect()
}

fn apply_painted_regions(
    scene: &sc_scene::Scene,
    settings: &SupportSettings,
    points: &mut Vec<SupportPoint>,
) -> Result<(), SupportError> {
    let mut regions = Vec::new();
    scene
        .for_each_expanded_leaf::<sc_scene::SceneError, _>(
            sc_scene::CsgPolicy::Descend,
            |id, transform, _| {
                if let Some(comment) = scene
                    .node(id)
                    .and_then(|n| n.meta.as_ref())
                    .and_then(|m| m.comment.as_deref())
                {
                    let painted = painted_regions(comment);
                    if painted.is_empty() {
                        return Ok(());
                    }
                    // Brush records do not force an automatic lift/raft on a
                    // model already certified for direct printing. Explicit
                    // manual contact placement remains a separate action.
                    let model = sc_scene::bake_leaf_to_world(scene, id)?;
                    if crate::orient::prints_without_supports(&model, settings.overhang_angle_deg) {
                        return Ok(());
                    }
                    for mut region in painted {
                        let centre = transform.apply_to_vertex(Vertex::new(region.centre));
                        let edge = transform.apply_to_vertex(Vertex::new([
                            region.centre[0] + region.radius,
                            region.centre[1],
                            region.centre[2],
                        ]));
                        region.radius = centre
                            .coords()
                            .iter()
                            .zip(edge.coords())
                            .map(|(a, b)| (a - b).powi(2))
                            .sum::<f32>()
                            .sqrt();
                        region.centre = centre.coords();
                        regions.push((id, region));
                    }
                }
                Ok(())
            },
        )
        .map_err(SupportError::Scene)?;
    if regions.is_empty() {
        return Ok(());
    }
    for (id, r) in regions.iter().filter(|(_, r)| r.keep) {
        let model = sc_scene::bake_leaf_to_world(scene, *id).map_err(SupportError::Scene)?;
        let tris = triangles(&model)?;
        // Project dense brush samples onto the nearby downward surface.
        for ix in -2..=2 {
            for iy in -2..=2 {
                let x = f64::from(r.centre[0] + ix as f32 * r.radius / 2.0);
                let y = f64::from(r.centre[1] + iy as f32 * r.radius / 2.0);
                let candidate = tris
                    .iter()
                    .filter_map(|t| {
                        let normal = compute_normal_from_triangle_vertices(t).ok()?;
                        if normal[2] >= 0.0 {
                            return None;
                        }
                        let z = height_at(t, x, y)?;
                        let p = SupportPoint {
                            position: [x as f32, y as f32, z as f32],
                            normal: normal.coords(),
                        };
                        within_region(r, p.position).then_some(p)
                    })
                    .min_by(|a, b| {
                        (a.position[2] - r.centre[2])
                            .abs()
                            .total_cmp(&(b.position[2] - r.centre[2]).abs())
                    });
                if let Some(p) = candidate {
                    add_spaced(points, p, f64::from(r.radius) / 2.0);
                }
            }
        }
    }
    let owners = support_owners(scene, points);
    let mut index = 0;
    points.retain(|p| {
        let owner = owners[index];
        index += 1;
        !regions
            .iter()
            .any(|(id, r)| owner == Some(*id) && !r.keep && within_region(r, p.position))
    });
    Ok(())
}

fn within_region(r: &PaintedRegion, p: [f32; 3]) -> bool {
    p.iter()
        .zip(r.centre)
        .map(|(a, b)| (a - b).powi(2))
        .sum::<f32>()
        <= r.radius * r.radius + 1e-5
}

// Connected downward-facing triangle patches define the islands whose projected
// area is shared by their accepted contacts. Welding coordinates also handles
// STL inputs that repeat vertices for every triangle.
/// A fast hasher (multiply and rotate, as rustc's) for maps that are only
/// looked up, never iterated, so that the order it gives is never seen.
#[derive(Default)]
struct LookupHasher(u64);

impl std::hash::Hasher for LookupHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(8) {
            let mut word = [0u8; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            self.0 = (self.0.rotate_left(5) ^ u64::from_le_bytes(word)).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
        }
    }
    fn write_usize(&mut self, v: usize) {
        self.write(&(v as u64).to_le_bytes());
    }
}

fn load_vertex_key(v: Vertex) -> [u32; 3] {
    // Signed zeros describe the same vertex; every other bit stays distinct.
    v.coords().map(|x| if x == 0.0 { 0 } else { x.to_bits() })
}

fn contact_island_loads(
    tris: &[[Vertex; 3]],
    heights: &HeightTree,
    contacts: &[SupportPoint],
    connect_all: bool,
) -> Vec<(usize, f64)> {
    use std::collections::BTreeMap;
    let mut parent: Vec<_> = (0..tris.len()).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    // This table is only queried, never iterated: hashing preserves the first
    // face for each exact vertex without paying for ordered insertion. Its
    // hasher is a fast one for the same reason (the order it would give is
    // never seen; SipHash was most of this step on a large mesh).
    let mut vertices: std::collections::HashMap<[u32; 3], usize, std::hash::BuildHasherDefault<LookupHasher>> =
        Default::default();
    let mut areas = vec![0.0; tris.len()];
    for (i, t) in tris.iter().enumerate() {
        let [a, b, c] = t.map(|v| v.coords().map(f64::from));
        let signed = ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])) / 2.0;
        if signed >= -1e-10 && !connect_all {
            continue;
        }
        areas[i] = (-signed).max(0.0);
        for v in t {
            let key = load_vertex_key(*v);
            if let Some(&old) = vertices.get(&key) {
                let a = root(&mut parent, i);
                let b = root(&mut parent, old);
                parent[a] = b;
            } else {
                vertices.insert(key, i);
            }
        }
    }
    let mut totals = BTreeMap::<usize, f64>::new();
    for (i, area) in areas.iter().enumerate() {
        if *area > 0.0 {
            let id = root(&mut parent, i);
            *totals.entry(id).or_default() += area;
        }
    }
    let ids: Vec<_> = contacts
        .iter()
        .enumerate()
        .map(|(fallback, p)| {
            // Nearest downward face on the contact's vertical line; ties go
            // to the lower triangle index, as the linear scan picked.
            let mut best: Option<(usize, f64)> = None;
            heights.visit(
                tris,
                f64::from(p.position[0]),
                f64::from(p.position[1]),
                &mut |i, h| {
                    if areas[i] > 0.0 {
                        let d = (h - f64::from(p.position[2])).abs();
                        if best.is_none_or(|(bi, bd)| d < bd || (d == bd && i < bi)) {
                            best = Some((i, d));
                        }
                    }
                },
            );
            best.map_or(tris.len() + fallback, |(i, _)| root(&mut parent, i))
        })
        .collect();
    let mut counts = BTreeMap::<usize, usize>::new();
    for &id in &ids {
        *counts.entry(id).or_default() += 1;
    }
    ids.into_iter()
        .map(|id| {
            (
                id,
                totals.get(&id).copied().unwrap_or(0.0) / counts[&id] as f64,
            )
        })
        .collect()
}

/// Straight-drop obstruction and lateral removal access for orientation scoring.
/// Four horizontal rays at 0.25 mm below each contact model an 8 mm tool
/// approach. All four blocked means a recessed contact. This is a point-tool
/// estimate; it does not promise swept shaft or plier clearance.
#[cfg(test)]
pub(crate) fn orientation_access(
    mesh: &IndexedMesh,
    points: &[SupportPoint],
) -> (usize, usize, Vec<bool>) {
    let result = orientation_access_indexed(
        &crate::hollow::Tree::from_mesh(mesh),
        points,
        glam::DQuat::IDENTITY,
        glam::DVec3::ZERO,
        1e-4,
    );
    (result.0, result.1, result.2)
}
/// Transform queries back into the original mesh, avoiding per-pose indexes.
pub(crate) fn orientation_access_indexed(
    tree: &crate::hollow::Tree,
    points: &[SupportPoint],
    rotation: glam::DQuat,
    shift: glam::DVec3,
    surface_tolerance: f64,
) -> (usize, usize, Vec<bool>, usize) {
    use glam::DVec3;
    let inverse = rotation.inverse();
    let mut blocked = Vec::with_capacity(points.len());
    let mut recessed = 0;
    let mut plate_recessed = 0;
    for point in points {
        let p = DVec3::from_array(point.position.map(f64::from));
        let origin = inverse * (p - shift);
        blocked.push(tree.ray_any(origin, inverse * -DVec3::Z, surface_tolerance, p.z - 1e-5));
        let approach = inverse * (p - shift - DVec3::Z * 0.25);
        if [DVec3::X, -DVec3::X, DVec3::Y, -DVec3::Y]
            .into_iter()
            .all(|direction| tree.ray_any(approach, inverse * direction, 0.05, 8.0))
        {
            recessed += 1;
            if !blocked.last().copied().unwrap_or(false) {
                plate_recessed += 1;
            }
        }
    }
    (
        blocked.iter().filter(|b| **b).count(),
        recessed,
        blocked,
        plate_recessed,
    )
}

/// Classify generated contacts against the lifted model, excluding support
/// geometry. `surface_tolerance` is the generator's layer-height allowance for
/// raster contacts, so a contact rounded above its own face is not a shadow.
/// Returns blocked straight drops and recessed removal locations, respectively.
pub fn analyze_contact_access(
    mesh: &IndexedMesh,
    points: &[SupportPoint],
    surface_tolerance: f64,
) -> Result<(usize, usize), SupportError> {
    if !surface_tolerance.is_finite() || surface_tolerance < 0.0 {
        return Err(SupportError::InvalidContact);
    }
    triangles(mesh)?;
    let result = orientation_access_indexed(
        &crate::hollow::Tree::from_mesh(mesh),
        points,
        glam::DQuat::IDENTITY,
        glam::DVec3::ZERO,
        surface_tolerance,
    );
    Ok((result.0, result.1))
}

/// One shaft segment in the support generator's ten-sided ring geometry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BranchPath {
    pub(crate) length_mm: f64,
    pub(crate) rise_mm: f64,
    pub(crate) inclination_deg: f64,
}
/// The branches of the generated trees.
pub(crate) fn branch_paths(structure: &SupportStructure) -> Vec<BranchPath> {
    structure.paths.clone()
}
/// Projected contact area of the generated mesh's lowest horizontal caps.
pub(crate) fn base_contact_area(mesh: &IndexedMesh) -> f64 {
    let floor = mesh
        .vertices
        .iter()
        .map(|v| f64::from(v[2]))
        .fold(f64::INFINITY, f64::min);
    let bottom: Vec<[glam::DVec3; 3]> = mesh
        .faces
        .iter()
        .filter_map(|f| {
            let t = f.vertices.map(|i| {
                glam::DVec3::from_array(mesh.vertices[usize::from(i)].coords().map(f64::from))
            });
            t.iter().all(|p| (p.z - floor).abs() < 1e-5).then_some(t)
        })
        .collect();
    // One welded slab: its bottom faces do not overlap, sum them exactly.
    // A raft of overlapping pieces (the spider web, R105) would count each
    // overlap twice: measure the covered area on a fine grid instead.
    if mesh_pieces(mesh) <= 1 {
        return bottom
            .iter()
            .map(|t| (t[1] - t[0]).cross(t[2] - t[0]).z.abs() * 0.5)
            .sum();
    }
    const CELL: f64 = 0.05;
    let (mut lo, mut hi) = (glam::DVec2::splat(f64::INFINITY), glam::DVec2::splat(f64::NEG_INFINITY));
    for t in &bottom {
        for p in t {
            lo = lo.min(p.truncate());
            hi = hi.max(p.truncate());
        }
    }
    if bottom.is_empty() {
        return 0.0;
    }
    let nx = ((hi.x - lo.x) / CELL).ceil() as usize + 1;
    let ny = ((hi.y - lo.y) / CELL).ceil() as usize + 1;
    let mut covered = vec![false; nx * ny];
    for t in &bottom {
        let (a, b, c) = (t[0].truncate(), t[1].truncate(), t[2].truncate());
        let (tl, th) = (a.min(b).min(c), a.max(b).max(c));
        let ix0 = ((tl.x - lo.x) / CELL).floor().max(0.0) as usize;
        let iy0 = ((tl.y - lo.y) / CELL).floor().max(0.0) as usize;
        let ix1 = (((th.x - lo.x) / CELL).ceil() as usize).min(nx - 1);
        let iy1 = (((th.y - lo.y) / CELL).ceil() as usize).min(ny - 1);
        let side = |u: glam::DVec2, v: glam::DVec2, p: glam::DVec2| (v - u).perp_dot(p - u);
        for iy in iy0..=iy1 {
            for ix in ix0..=ix1 {
                let p = lo + glam::DVec2::new((ix as f64 + 0.5) * CELL, (iy as f64 + 0.5) * CELL);
                let (s1, s2, s3) = (side(a, b, p), side(b, c, p), side(c, a, p));
                if (s1 >= 0.0 && s2 >= 0.0 && s3 >= 0.0) || (s1 <= 0.0 && s2 <= 0.0 && s3 <= 0.0) {
                    covered[iy * nx + ix] = true;
                }
            }
        }
    }
    covered.iter().filter(|c| **c).count() as f64 * CELL * CELL
}

/// The number of separate pieces in a mesh (vertices joined by faces).
fn mesh_pieces(mesh: &IndexedMesh) -> usize {
    let mut parent: Vec<usize> = (0..mesh.vertices.len()).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for f in &mesh.faces {
        let [a, b, c] = f.vertices.map(usize::from);
        for (x, y) in [(a, b), (b, c)] {
            let (rx, ry) = (root(&mut parent, x), root(&mut parent, y));
            parent[rx] = ry;
        }
    }
    let used: std::collections::BTreeSet<usize> = mesh
        .faces
        .iter()
        .flat_map(|f| f.vertices.map(usize::from))
        .collect();
    let roots: std::collections::BTreeSet<usize> = used.into_iter().map(|v| root(&mut parent, v)).collect();
    roots.len()
}

#[cfg(test)]
mod over_support_tests {
    use super::*;

    /// A downward-facing height field `h(i, j)` on a unit grid (`n` x `n`
    /// vertices), the underside of something: faces wind clockwise from
    /// above so their normals point down.
    fn underside(n: usize, h: impl Fn(usize, usize) -> f32) -> IndexedMesh {
        let mut vertices = Vec::new();
        for j in 0..n {
            for i in 0..n {
                vertices.push(Vertex::new([i as f32, j as f32, h(i, j)]));
            }
        }
        let at = |i: usize, j: usize| (j * n + i) as u32;
        let mut faces = Vec::new();
        for j in 0..n - 1 {
            for i in 0..n - 1 {
                for tri in [
                    [at(i, j), at(i + 1, j + 1), at(i + 1, j)],
                    [at(i, j), at(i, j + 1), at(i + 1, j + 1)],
                ] {
                    faces.push(IndexedTriangle::from_raw_indices(
                        sc_mesh_core::Normal::new([0.0, 0.0, -1.0]),
                        tri,
                    ));
                }
            }
        }
        IndexedMesh::new(None, vertices, faces)
    }

    /// Sleptic: auto supports "overcompensate on super small overhangs". A
    /// 0.02 mm tessellation dip is no island; a 0.5 mm one and the lowest
    /// point are.
    #[test]
    fn shallow_dips_do_not_count_as_islands() {
        let mesh = underside(11, |i, j| match (i, j) {
            (2, 2) => 9.0,
            (7, 2) => 9.5,
            (7, 7) => 9.98,
            _ => 10.0,
        });
        let p = minimum_persistence(&mesh);
        let at = |i: usize, j: usize| p[j * 11 + i];
        assert!(
            at(2, 2).is_infinite(),
            "the lowest point is always an island"
        );
        assert!((at(7, 2) - 0.5).abs() < 1e-4, "{}", at(7, 2));
        assert!(at(7, 7) < MIN_ISLAND_HEIGHT_MM, "{}", at(7, 7));
        // Every other vertex starts no patch of its own.
        assert_eq!(p.iter().filter(|v| **v > 0.0).count(), 3);
    }

    /// Sleptic: six identical arranged parts got different supports. The
    /// overhang grid moves with the part, so a copy at any offset samples
    /// the same contacts, shifted by that offset.
    #[test]
    fn a_moved_copy_gets_the_same_contacts() {
        let settings = SupportSettings::default();
        let base = underside(13, |i, j| 8.0 + 0.002 * ((i * 7 + j * 3) % 5) as f32);
        let contacts = |dx: f32, dy: f32| {
            let mut mesh = base.clone();
            for v in &mut mesh.vertices {
                *v = Vertex::new([v[0] + dx, v[1] + dy, v[2]]);
            }
            let mut points: Vec<[f32; 3]> = sample_contacts_inner(&mesh, &settings, None, None)
                .unwrap()
                .iter()
                .map(|p| [p.position[0] - dx, p.position[1] - dy, p.position[2]])
                .collect();
            points.sort_by(|a, b| {
                a.iter()
                    .zip(b)
                    .fold(std::cmp::Ordering::Equal, |o, (x, y)| {
                        o.then(x.total_cmp(y))
                    })
            });
            points
        };
        let here = contacts(0.0, 0.0);
        assert!(here.len() > 4, "{}", here.len());
        for (dx, dy) in [(1.37, 0.0), (23.9, -41.3), (-6.05, 2.75)] {
            let there = contacts(dx, dy);
            assert_eq!(here.len(), there.len(), "offset {dx}, {dy}");
            for (a, b) in here.iter().zip(&there) {
                assert!((0..3).all(|k| (a[k] - b[k]).abs() < 1e-3), "{a:?} vs {b:?}");
            }
        }
    }

    /// A 0.5 mm wide strip prints without supports; a 5 mm wide one does
    /// not count as narrow.
    #[test]
    fn narrow_overhang_strips_are_left_unsupported() {
        let strip = |width: f32, x0: f32| -> (Vec<Vertex>, [[u32; 3]; 2]) {
            (
                vec![
                    Vertex::new([x0, 0.0, 5.0]),
                    Vertex::new([x0 + width, 0.0, 5.0]),
                    Vertex::new([x0 + width, 10.0, 5.0]),
                    Vertex::new([x0, 10.0, 5.0]),
                ],
                [[0, 2, 1], [0, 3, 2]],
            )
        };
        let mut vertices = Vec::new();
        let mut faces = Vec::new();
        for (width, x0) in [(0.5, 0.0), (5.0, 3.0)] {
            let (v, f) = strip(width, x0);
            let base = vertices.len() as u32;
            vertices.extend(v);
            for t in f {
                faces.push(IndexedTriangle::from_raw_indices(
                    sc_mesh_core::Normal::new([0.0, 0.0, -1.0]),
                    t.map(|i| i + base),
                ));
            }
        }
        let mesh = IndexedMesh::new(None, vertices, faces);
        let narrow = narrow_overhang_faces(&mesh, 45f64.to_radians().cos());
        assert_eq!(narrow, vec![true, true, false, false]);
    }
    #[test]
    fn load_vertex_keys_keep_exact_welding_and_first_face() {
        let mut hashed = std::collections::HashMap::new();
        let mut ordered = std::collections::BTreeMap::new();
        let samples = [
            [0.0, 1.0, 2.0],
            [-0.0, 1.0, 2.0],
            [f32::from_bits(1), 1.0, 2.0],
            [0.0, 1.0, 2.0],
            [0.0, f32::from_bits(1.0f32.to_bits() + 1), 2.0],
        ];
        let mut first = Vec::new();
        for (face, coords) in samples.into_iter().enumerate() {
            let key = load_vertex_key(Vertex::new(coords));
            let old_key = coords.map(|x| if x == 0.0 { 0 } else { x.to_bits() });
            assert_eq!(key, old_key);
            let a = *hashed.entry(key).or_insert(face);
            let b = *ordered.entry(old_key).or_insert(face);
            assert_eq!(a, b);
            first.push(a);
        }
        assert_eq!(first, vec![0, 0, 2, 0, 4]);
    }
}
