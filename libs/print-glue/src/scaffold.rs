// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! Scaffolding (R359 to R361): stacking a prepared plate in trays, to print
//! more copies of a part in one run. See `docs/SCAFFOLDING_PLAN.md`.
//!
//! Tier 1 is an ordinary prepared plate: the parts, their supports and
//! rafts. Every tier above is a **tray**: a copy of the tier's parts and
//! supports standing on a **platform** (one thin open lattice for the whole
//! tier, a pad under each support foot joined by struts, in place of the
//! rafts), held up by **legs**:
//!
//! - legs stand in the aisles between the parts of the tier below, one tier
//!   tall: the second tier's on the plate, the others on the tray below
//!   through a thin neck, so a tray snaps off the one below it and lifts
//!   away whole;
//! - each leg holds its share of the platform with **spokes** that all
//!   branch from one point on it, none leaning past 45 degrees (R91);
//! - the platform ties the legs together, so there are no braces.
//!
//! The removal the maintainer asked for: take the stack off the plate, snap
//! the top tray's legs at their necks, lift it off, take its parts off its
//! platform as off a build plate, and so on down.
//!
//! Earlier designs, each replaced at the maintainer's word: a deck of its
//! own with new supports per tier (three new systems); posts from the plate
//! to the top with a rod to every 4 mm of each raised raft (a forest you had
//! to demolish to reach the lower parts, and more resin than the parts).
use sc_mesh_core::{IndexedMesh, Vertex};

/// The comment line holding a part's tier above the first.
pub const TIER_TAG: &str = "sleptic:tier";

/// The comment of a scaffold leaf (platforms, legs and spokes), rebuilt
/// from the tiers, never edited by hand.
pub const SCAFFOLD_TAG: &str = "sc-generated-scaffold";

/// The scaffold's sizes. Defaults suit any printer: nothing here depends on
/// one machine (the maintainer: it must work on every printer); the
/// printer's height limits how many tiers fit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScaffoldSettings {
    /// A leg's diameter, mm (3.0, R364; was 2.5: about twice as stiff, so
    /// the tiers sway less).
    pub leg_diameter_mm: f64,
    /// A leg's foot on the plate (the second tier's legs), mm across.
    pub foot_diameter_mm: f64,
    /// How tall the foot flares into the leg, mm.
    pub foot_height_mm: f64,
    /// A leg's neck on the tray below, mm across: where a tray snaps off,
    /// the narrowest place between two trays (a 1.0 mm neck was tried and
    /// dropped: a break point should not weaken the stack while it prints).
    pub neck_diameter_mm: f64,
    /// The spacing of the points held under a platform's struts, mm (a
    /// support grid's spacing under an overhang).
    pub point_spacing_mm: f64,
    /// How far sideways from a leg a spoke should reach at least, mm.
    pub reach_mm: f64,
    /// How much farther than the aisles force the spokes may reach, mm:
    /// a little more height per tier for far fewer legs (with none, a point
    /// deep under a part needs a leg right beside it).
    pub reach_slack_mm: f64,
    /// The most a spoke may reach, mm.
    pub max_reach_mm: f64,
    /// The spokes' diameter, mm.
    pub spoke_diameter_mm: f64,
    /// The platform's struts, mm wide.
    pub strut_width_mm: f64,
    /// The smallest pad under a support foot, mm radius.
    pub pad_radius_mm: f64,
    /// The pad a leg of the tray above stands on, mm radius.
    pub leg_pad_radius_mm: f64,
    /// The platform's least thickness, mm (2.0, R364; it matched the raft,
    /// 1 mm): a tray's stiffness goes with its thickness cubed, eight times
    /// for twice as thick, while its area (the peel) stays the same; wider
    /// struts lit more than the plate's largest layer. It is as thick as the
    /// raft it replaces when that is thicker, and grows downward, so the
    /// parts stand where they stood on their rafts.
    pub platform_thickness_mm: f64,
    /// Where a part stands right on the plate (no supports), its copies
    /// stand on breakaway tips this tall instead, so they snap off their
    /// tray rather than being printed onto it, mm.
    pub tip_height_mm: f64,
    /// The tips' spacing under such a part, mm: one tip in the middle of each
    /// cell of at most this size on its flat bottom (4.0, was 2.5: fewer
    /// contacts on the part, R364; the spacing the platforms are held at).
    pub tip_spacing_mm: f64,
    /// A tip's diameter where it meets the part, mm.
    pub tip_contact_diameter_mm: f64,
    /// A tip's diameter at its foot on the platform, mm.
    pub tip_foot_diameter_mm: f64,
    /// Room kept between the scaffold and the tiers' parts and supports, mm:
    /// sideways round each leg, and under each spoke.
    pub clearance_mm: f64,
}

impl Default for ScaffoldSettings {
    fn default() -> Self {
        ScaffoldSettings {
            leg_diameter_mm: 3.0,
            foot_diameter_mm: 4.5,
            foot_height_mm: 1.0,
            neck_diameter_mm: 1.4,
            point_spacing_mm: 4.0,
            reach_mm: 8.0,
            reach_slack_mm: 4.0,
            max_reach_mm: 30.0,
            spoke_diameter_mm: 1.2,
            strut_width_mm: 1.2,
            pad_radius_mm: 1.5,
            leg_pad_radius_mm: 2.2,
            platform_thickness_mm: 2.0,
            tip_height_mm: 2.0,
            tip_spacing_mm: 4.0,
            tip_contact_diameter_mm: 0.6,
            tip_foot_diameter_mm: 1.4,
            clearance_mm: 1.5,
        }
    }
}

impl ScaffoldSettings {
    /// The narrowest aisle a leg fits down between the parts, mm: its foot
    /// plus the clearance either side. Legs are searched for on a 0.5 mm
    /// grid, so a layout leaves aisles at least half a millimetre wider.
    pub fn aisle_mm(&self) -> f64 {
        self.foot_diameter_mm.max(self.leg_diameter_mm) + 2.0 * self.clearance_mm
    }
}

/// Why a plate could not be stacked.
#[derive(Clone, Debug, PartialEq)]
pub enum ScaffoldError {
    /// No aisle between the parts is wide enough for a leg.
    NoRoomForPosts,
    /// Some point of a platform is further from every possible leg than the
    /// greatest reach; `needed_mm` is the reach it would take.
    OutOfReach {
        /// The reach that would hold every point, mm.
        needed_mm: f64,
    },
    /// Nothing to stack, or settings that make no sense.
    InvalidInput,
    /// A part could not be made into a mesh.
    Geometry,
}

impl std::fmt::Display for ScaffoldError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScaffoldError::NoRoomForPosts => write!(f, "no aisle between the parts is wide enough for a tray's leg"),
            ScaffoldError::OutOfReach { needed_mm } => {
                write!(f, "the parts are too wide for the aisles: a spoke would need to reach {needed_mm:.1} mm")
            }
            ScaffoldError::InvalidInput => write!(f, "there is nothing to stack"),
            ScaffoldError::Geometry => write!(f, "a scaffold part could not be built"),
        }
    }
}

impl std::error::Error for ScaffoldError {}

/// How a tier stacks: its trays' platform, legs and spokes, and how far
/// apart the tiers stand. Every tray is the same, a step higher.
#[derive(Clone, Debug)]
pub struct StackLayout {
    /// The platform's pads (centre, radius): under each support foot, then
    /// under each leg of the tray above.
    pub pads: Vec<([f64; 2], f64)>,
    /// The platform's struts, joining pads.
    pub struts: Vec<(usize, usize)>,
    /// Where each leg stands.
    pub legs: Vec<[f64; 2]>,
    /// How far each leg's spokes reach, mm: they branch that far below the
    /// platform.
    pub leg_reach: Vec<f64>,
    /// Each point under the platform, the leg holding it and its reach.
    pub points: Vec<([f64; 2], usize, f64)>,
    /// The tier's lowest point, mm.
    pub base_mm: f64,
    /// The tier's highest point, mm.
    pub top_mm: f64,
    /// A tray's platform, from its bottom to its top, mm above the tray's
    /// base: where the rafts were, or `lift_mm` below the parts' bottoms
    /// for parts that stood right on the plate.
    pub platform_mm: [f64; 2],
    /// Where the tier's supports and parts stand, mm above its base (the
    /// rafts' top, or the plate).
    pub stand_mm: f64,
    /// How far the platform sits under where the tier stands, mm: 0, or the
    /// tips' height when some part stood right on the plate.
    pub lift_mm: f64,
    /// Outlines of pads under parts that stood right on the plate.
    pub part_pads: Vec<Vec<[f64; 2]>>,
    /// Breakaway tips under those parts.
    pub tips: Vec<[f64; 2]>,
    /// Support feet raised on stilts by the lift (centre, radius).
    pub stilts: Vec<([f64; 2], f64)>,
    /// How much higher each tier stands than the one below, mm.
    pub step_mm: f64,
}

/// Lays out the trays for stacking one prepared plate (world triangles:
/// `supports` with the rafts, and the `parts`) on a plate `plate_mm` wide
/// and deep, centred on the origin. `floor_mm` is how high the rafts reach
/// (their top, where the supports stand; the plate's height for no raft):
/// the platform takes the rafts' place, and below it nothing blocks a leg.
/// A part standing right on that floor (no supports under it) gets
/// breakaway tips in its copies, the platform a tip's height lower and the
/// supports' feet raised on stilts to meet it.
pub fn layout_stack(
    supports: &[[Vertex; 3]],
    parts: &[[Vertex; 3]],
    floor_mm: f64,
    plate_mm: [f64; 2],
    s: &ScaffoldSettings,
) -> Result<StackLayout, ScaffoldError> {
    let tier: Vec<[Vertex; 3]> = supports.iter().chain(parts).copied().collect();
    let tier = &tier[..];
    let sane = !tier.is_empty()
        && floor_mm.is_finite()
        && plate_mm.iter().all(|v| v.is_finite() && *v > 0.0)
        && s.point_spacing_mm >= 1.0
        && s.spoke_diameter_mm > 0.0
        && s.reach_mm > 0.0
        && s.max_reach_mm >= s.reach_mm;
    if !sane {
        return Err(ScaffoldError::InvalidInput);
    }
    let (base, top) = tier.iter().flat_map(|t| t.iter()).fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
        let z = f64::from(v[2]);
        (lo.min(z), hi.max(z))
    });
    if !(base.is_finite() && top.is_finite()) {
        return Err(ScaffoldError::InvalidInput);
    }
    // The platform stands where the rafts were, or under the supports'
    // feet when there are none.
    let floor = floor_mm.max(base);
    let stand = floor - base;
    let platform_top = if stand > 0.1 { stand } else { 0.0 };
    let mut platform_mm = [(platform_top - s.platform_thickness_mm).min(0.0), platform_top];
    let feet: Vec<([f64; 2], f64)> = patches_of(supports, floor).iter().map(|p| circle_of(p)).collect();
    // Parts standing right on the floor: copies on tips, the platform a
    // tip's height lower (printed onto a pad they could not be got off).
    let part_patches = flat_patches(parts, floor);
    let lift = if part_patches.is_empty() { 0.0 } else { s.tip_height_mm };
    platform_mm = [platform_mm[0] - lift, platform_mm[1] - lift];
    let part_pads: Vec<Vec<[f64; 2]>> = part_patches
        .iter()
        .map(|p| crate::supports::rounded_offset(&crate::supports::convex_hull(p.clone()), 0.5))
        .collect();
    let tips = tip_points(parts, floor, s);
    let stilts = if lift > 0.0 { feet.clone() } else { Vec::new() };
    if feet.is_empty() && part_patches.is_empty() {
        return Err(ScaffoldError::InvalidInput);
    }
    // Pads for the struts to join: each support foot, and each part pad's
    // middle (its outline is drawn whole).
    let mut feet = feet;
    feet.extend(part_patches.iter().map(|p| (centroid(p), s.pad_radius_mm)));
    let obstacles = Obstacles::new(tier, floor);
    // Legs for the platform under the feet, then the platform again with a
    // pad under every leg (the tray above stands its legs there).
    let first = platform(&feet, s);
    let mut first_points = platform_points(&first.0, &first.1, s);
    first_points.extend(part_pads.iter().flat_map(|o| outline_points(o, s.point_spacing_mm)));
    let legs = choose_legs(&obstacles, &first_points, plate_mm, s)?;
    let mut pads = feet.clone();
    pads.extend(legs.iter().map(|&c| (c, s.leg_pad_radius_mm)));
    let (pads, struts) = platform(&pads, s);
    let dist = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
    let points: Vec<([f64; 2], usize, f64)> = platform_points(&pads, &struts, s)
        .into_iter()
        .chain(part_pads.iter().flat_map(|o| outline_points(o, s.point_spacing_mm)))
        .map(|p| {
            let (k, r) = legs
                .iter()
                .enumerate()
                .map(|(k, c)| (k, dist(*c, p)))
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap_or((0, f64::INFINITY));
            (p, k, r)
        })
        .collect();
    let farthest = points.iter().map(|p| p.2).fold(0.0, f64::max);
    if farthest > s.max_reach_mm + 1e-9 {
        return Err(ScaffoldError::OutOfReach { needed_mm: farthest });
    }
    let mut leg_reach = vec![s.leg_diameter_mm / 2.0; legs.len()];
    for &(_, k, r) in &points {
        leg_reach[k] = leg_reach[k].max(r);
    }
    // A spoke's underside hangs its radius times the square root of 2 below
    // its axis; the clearance over the tier below is kept from that.
    let sag = s.spoke_diameter_mm / 2.0 * std::f64::consts::SQRT_2;
    let reach = leg_reach.iter().copied().fold(0.0, f64::max);
    let step = (top - base) - platform_mm[0] + s.clearance_mm + sag + reach;
    Ok(StackLayout {
        pads,
        struts,
        legs,
        leg_reach,
        points,
        base_mm: base,
        top_mm: top,
        platform_mm,
        stand_mm: stand,
        lift_mm: lift,
        part_pads,
        tips,
        stilts,
        step_mm: step,
    })
}

impl StackLayout {
    /// How far up tier `tier` (1 the plate's own) stands, mm.
    pub fn offset_mm(&self, tier: u32) -> f64 {
        f64::from(tier.saturating_sub(1)) * self.step_mm
    }

    /// How many tiers fit under a printer `height_mm` tall (at least 1: the
    /// plate's own tier is there, fit or not, as without scaffolding).
    pub fn tiers_that_fit(&self, height_mm: f64) -> u32 {
        if self.top_mm >= height_mm || self.step_mm <= 0.0 {
            return 1;
        }
        (((height_mm - self.top_mm) / self.step_mm).floor() as u32).saturating_add(1).min(64)
    }

    /// Tray `tier`'s own scaffold (tiers 2 and up): its platform, and the
    /// legs and spokes under it. Nothing for tier 1.
    pub fn tray(&self, tier: u32, s: &ScaffoldSettings) -> Result<Vec<IndexedMesh>, ScaffoldError> {
        self.tray_on(tier, s, &self.platform_plan(s))
    }

    /// [`Self::tray`] with the platform's outline already worked out
    /// ([`Self::platform_plan`]): it is the same for every tray, only its
    /// height differs.
    fn tray_on(&self, tier: u32, s: &ScaffoldSettings, platform: &crate::cliff::SlabPlan) -> Result<Vec<IndexedMesh>, ScaffoldError> {
        if tier < 2 {
            return Ok(Vec::new());
        }
        let base = self.base_mm + self.offset_mm(tier);
        let (bottom, top) = (base + self.platform_mm[0], base + self.platform_mm[1]);
        let mut meshes = vec![crate::cliff::slab_from(platform, bottom, 0.0, top).ok_or(ScaffoldError::Geometry)?];
        // Up from the lowered platform: stilts under the supports' feet,
        // breakaway tips under the parts.
        let stand = base + self.stand_mm;
        if self.lift_mm > 0.0 {
            for &(c, r) in &self.stilts {
                meshes.push(rings_mesh(c, &[(top - 0.05, r), (stand + 0.05, r)])?);
            }
            let (contact, foot) = (s.tip_contact_diameter_mm / 2.0, s.tip_foot_diameter_mm / 2.0);
            for &c in &self.tips {
                // Narrowing as it rises (never an overhang), then the contact
                // a hair into the part.
                meshes.push(rings_mesh(c, &[(top - 0.05, foot), (stand - 0.1, contact), (stand + 0.05, contact)])?);
            }
        }
        // The second tier's legs stand on the plate; the others on the tray
        // below, at the top of its platform.
        let on_plate = tier == 2;
        let foot = if on_plate { self.base_mm } else { self.base_mm + self.offset_mm(tier - 1) + self.platform_mm[1] };
        for &c in &self.legs {
            meshes.push(leg(c, foot, bottom + 0.05, on_plate, s)?);
        }
        let spoke = s.spoke_diameter_mm / 2.0;
        for &(p, k, r) in &self.points {
            if r <= s.leg_diameter_mm / 2.0 {
                continue; // on the leg itself
            }
            let c = self.legs[k];
            meshes.push(
                crate::supports::rod([c[0], c[1], bottom - self.leg_reach[k]], [p[0], p[1], bottom + 0.05], spoke)
                    .map_err(|_| ScaffoldError::Geometry)?,
            );
        }
        Ok(meshes)
    }

    /// Every tray's scaffold for `tiers` tiers.
    pub fn meshes(&self, tiers: u32, s: &ScaffoldSettings) -> Result<Vec<IndexedMesh>, ScaffoldError> {
        let platform = self.platform_plan(s);
        let mut out = Vec::new();
        for tier in 2..=tiers {
            out.extend(self.tray_on(tier, s, &platform)?);
        }
        Ok(out)
    }

    /// The platform's outline (pads, part pads and struts as one), ready to
    /// be made a slab at any height.
    fn platform_plan(&self, s: &ScaffoldSettings) -> crate::cliff::SlabPlan {
        let mut rings: Vec<crate::cliff::Ring> =
            self.pads.iter().map(|&(c, r)| crate::cliff::circle(c, r, 24)).collect();
        rings.extend(self.part_pads.iter().cloned());
        rings.extend(self.struts.iter().map(|&(a, b)| crate::supports::stadium(self.pads[a].0, self.pads[b].0, s.strut_width_mm / 2.0)));
        let shapes = crate::cliff::union(&rings);
        crate::cliff::slab_plan(&shapes, 0.0)
    }
}

/// A plate stacked: its scaffold and which leaves are copied where.
#[derive(Clone, Debug)]
pub struct StackPlan {
    /// The layout the scaffold was made from.
    pub layout: StackLayout,
    /// How many tiers, the plate's own included.
    pub tiers: u32,
    /// Each copy: the tier-1 leaf it copies, its tier and how far up it
    /// goes, mm. Rafts are not copied: each tray's platform takes their place.
    pub copies: Vec<(sc_scene::NodeId, u32, f64)>,
    /// Each tray (tier 2 up): its platform, legs and spokes as one mesh,
    /// world space.
    pub trays: Vec<(u32, IndexedMesh)>,
    /// How many of the leaves copied are parts (not supports): one tier's
    /// parts.
    pub parts_per_tier: usize,
}

/// Stacks the plate in `scene` (its parts, supports and rafts, all tier 1)
/// in a printer of `volume_mm` (width, depth, height; the plate centred on
/// the origin): `tiers` tiers, or as many as fit for `None`. Leaves already
/// on a higher tier and scaffold leaves are left out, so planning again
/// replaces a stack.
pub fn plan_stack(
    scene: &sc_scene::Scene,
    floor_mm: f64,
    volume_mm: [f64; 3],
    tiers: Option<u32>,
    s: &ScaffoldSettings,
) -> Result<StackPlan, ScaffoldError> {
    let leaves = scene
        .reachable_leaves(sc_scene::CsgPolicy::Descend, sc_scene::ReferencePolicy::Skip)
        .map_err(|_| ScaffoldError::InvalidInput)?;
    let scaffold_leaf = |id| {
        scene
            .node(id)
            .and_then(|n| n.meta.as_ref())
            .and_then(|m| m.comment.as_deref())
            .is_some_and(|c| c.starts_with(SCAFFOLD_TAG))
    };
    let support_leaf = |id| {
        scene
            .node(id)
            .and_then(|n| n.meta.as_ref())
            .and_then(|m| m.comment.as_deref())
            .is_some_and(|c| c.starts_with("sc-generated-support"))
    };
    // Each tier-1 leaf baked on its own, all at once, then put together in
    // leaf order: one after another, a filled plate's 51 Benchies were most
    // of working out a stack.
    use rayon::prelude::*;
    let tier_one: Vec<sc_scene::NodeId> =
        leaves.into_iter().filter(|&id| tier_of(scene, id) == 1 && !scaffold_leaf(id)).collect();
    #[allow(clippy::type_complexity)]
    let baked: Vec<Result<(bool, bool, Vec<[Vertex; 3]>), ScaffoldError>> = tier_one
        .par_iter()
        .map(|&id| {
            let part = !support_leaf(id);
            let mesh = sc_scene::bake_leaf_to_world(scene, id).map_err(|_| ScaffoldError::Geometry)?;
            // A raft (nothing above its top) stays in tier 1 alone.
            let highest = mesh.vertices.iter().map(|v| f64::from(v[2])).fold(f64::NEG_INFINITY, f64::max);
            let faces = mesh.faces.iter().map(|f| f.vertices.map(|i| mesh.vertices[usize::from(i)])).collect();
            Ok((part, highest > floor_mm + 1e-3, faces))
        })
        .collect();
    let mut triangles = Vec::new();
    let mut part_triangles = Vec::new();
    let mut copied = Vec::new();
    let mut parts_per_tier = 0;
    for (&id, leaf) in tier_one.iter().zip(baked) {
        let (part, raised, faces) = leaf?;
        parts_per_tier += usize::from(part);
        if raised {
            copied.push(id);
        }
        if part {
            part_triangles.extend(faces);
        } else {
            triangles.extend(faces);
        }
    }
    let layout = layout_stack(&triangles, &part_triangles, floor_mm, [volume_mm[0], volume_mm[1]], s)?;
    let fit = layout.tiers_that_fit(volume_mm[2]);
    let tiers = tiers.map_or(fit, |t| t.clamp(1, fit));
    let copies = (2..=tiers)
        .flat_map(|tier| copied.iter().map(move |&id| (id, tier)))
        .map(|(id, tier)| (id, tier, layout.offset_mm(tier)))
        .collect();
    let platform = layout.platform_plan(s);
    // The trays at once, read back in tier order (the first failure stands).
    let trays: Vec<Result<(u32, IndexedMesh), ScaffoldError>> = (2..=tiers)
        .into_par_iter()
        .map(|tier| {
            let meshes = layout.tray_on(tier, s, &platform)?;
            crate::supports::merge_meshes(meshes.iter()).map(|m| (tier, m)).ok_or(ScaffoldError::Geometry)
        })
        .collect();
    let trays = trays.into_iter().collect::<Result<_, _>>()?;
    Ok(StackPlan { layout, tiers, copies, trays, parts_per_tier })
}

/// The tier `id` is on: 1 unless its comment says otherwise.
pub fn tier_of(scene: &sc_scene::Scene, id: sc_scene::NodeId) -> u32 {
    scene
        .node(id)
        .and_then(|n| n.meta.as_ref())
        .and_then(|m| m.comment.as_deref())
        .and_then(|c| {
            c.lines()
                .find_map(|l| l.trim().strip_prefix(TIER_TAG)?.trim().parse::<u32>().ok().filter(|&t| t >= 1))
        })
        .unwrap_or(1)
}

/// `meta` with its tier set; tier 1 (the plate's) takes the line out. The
/// rest of the comment is kept.
pub fn with_tier(meta: Option<&sc_scene::SceneMetadata>, tier: u32) -> Option<sc_scene::SceneMetadata> {
    let mut meta = meta.cloned().unwrap_or_default();
    let line = (tier > 1).then(|| format!("{TIER_TAG} {tier}"));
    let mut lines: Vec<&str> =
        meta.comment.as_deref().unwrap_or("").lines().filter(|l| !l.trim().starts_with(TIER_TAG)).collect();
    if let Some(line) = &line {
        lines.push(line);
    }
    meta.comment = (!lines.is_empty()).then(|| lines.join("\n"));
    (meta != sc_scene::SceneMetadata::default()).then_some(meta)
}

/// Where `tier` stands on its rafts (or the plate): every patch of it
/// touching `floor` (a support's foot, a part set flat), as its points.
fn patches_of(tier: &[[Vertex; 3]], floor: f64) -> Vec<Vec<[f64; 2]>> {
    // Each triangle's corners on the floor, numbered in order, so corners
    // of one triangle (a square pillar's side) join whatever their spacing.
    let mut touching: Vec<[f64; 2]> = Vec::new();
    let mut same_face: Vec<(usize, usize)> = Vec::new();
    for t in tier.iter().filter(|t| t.iter().any(|v| f64::from(v[2]) > floor + 1e-3)) {
        let first = touching.len();
        touching.extend(
            t.iter()
                .filter(|v| (f64::from(v[2]) - floor).abs() <= 0.05)
                .map(|v| [f64::from(v[0]), f64::from(v[1])]),
        );
        same_face.extend((first + 1..touching.len()).map(|k| (first, k)));
    }
    // Patches: those, and points within 0.6 mm of each other, joined
    // (union-find over a hashed grid).
    const JOIN: f64 = 0.6;
    let key = |p: [f64; 2]| ((p[0] / JOIN).floor() as i64, (p[1] / JOIN).floor() as i64);
    let mut cells: std::collections::HashMap<(i64, i64), Vec<usize>> = std::collections::HashMap::new();
    for (k, p) in touching.iter().enumerate() {
        cells.entry(key(*p)).or_default().push(k);
    }
    let mut parent: Vec<usize> = (0..touching.len()).collect();
    fn find(parent: &mut [usize], mut k: usize) -> usize {
        while parent[k] != k {
            parent[k] = parent[parent[k]];
            k = parent[k];
        }
        k
    }
    for &(k, o) in &same_face {
        let (a, b) = (find(&mut parent, k), find(&mut parent, o));
        parent[a] = b;
    }
    for (k, p) in touching.iter().enumerate() {
        let (i, j) = key(*p);
        for di in -1..=1 {
            for dj in -1..=1 {
                for &o in cells.get(&(i + di, j + dj)).into_iter().flatten() {
                    if (touching[o][0] - p[0]).hypot(touching[o][1] - p[1]) <= JOIN {
                        let (a, b) = (find(&mut parent, k), find(&mut parent, o));
                        parent[a] = b;
                    }
                }
            }
        }
    }
    let mut patches: std::collections::BTreeMap<usize, Vec<[f64; 2]>> = std::collections::BTreeMap::new();
    for k in 0..touching.len() {
        let root = find(&mut parent, k);
        patches.entry(root).or_default().push(touching[k]);
    }
    patches.into_values().collect()
}

/// The faces of `parts` lying flat on `floor`, grouped where they share a
/// corner: each part's bottom, as its points. (Grouping corners by distance
/// split a box's bottom into its four corners.) A part touching the floor
/// with no flat face there falls back to its touching corners.
fn flat_patches(parts: &[[Vertex; 3]], floor: f64) -> Vec<Vec<[f64; 2]>> {
    let groups = flat_faces(parts, floor);
    if groups.is_empty() {
        return patches_of(parts, floor);
    }
    groups.into_iter().map(|g| g.into_iter().flatten().collect()).collect()
}

/// The faces of `parts` lying flat on `floor`, in plan, grouped where they
/// share a corner: each part's bottom.
fn flat_faces(parts: &[[Vertex; 3]], floor: f64) -> Vec<Vec<[[f64; 2]; 3]>> {
    let flat: Vec<[[f64; 2]; 3]> = parts
        .iter()
        .filter(|t| t.iter().all(|v| (f64::from(v[2]) - floor).abs() <= 0.01))
        .map(|t| t.map(|v| [f64::from(v[0]), f64::from(v[1])]))
        .filter(|t| ((t[1][0] - t[0][0]) * (t[2][1] - t[0][1]) - (t[1][1] - t[0][1]) * (t[2][0] - t[0][0])).abs() > 1e-9)
        .collect();
    let key = |p: [f64; 2]| ((p[0] * 1e4).round() as i64, (p[1] * 1e4).round() as i64);
    let mut parent: Vec<usize> = (0..flat.len()).collect();
    fn find(parent: &mut [usize], mut k: usize) -> usize {
        while parent[k] != k {
            parent[k] = parent[parent[k]];
            k = parent[k];
        }
        k
    }
    let mut owner: std::collections::HashMap<(i64, i64), usize> = std::collections::HashMap::new();
    for (k, t) in flat.iter().enumerate() {
        for p in t {
            match owner.get(&key(*p)) {
                Some(&o) => {
                    let (a, b) = (find(&mut parent, k), find(&mut parent, o));
                    parent[a] = b;
                }
                None => {
                    owner.insert(key(*p), k);
                }
            }
        }
    }
    let mut groups: std::collections::BTreeMap<usize, Vec<[[f64; 2]; 3]>> = std::collections::BTreeMap::new();
    for (k, t) in flat.iter().enumerate() {
        let root = find(&mut parent, k);
        groups.entry(root).or_default().push(*t);
    }
    groups.into_values().collect()
}

fn centroid(points: &[[f64; 2]]) -> [f64; 2] {
    let n = points.len().max(1) as f64;
    [points.iter().map(|p| p[0]).sum::<f64>() / n, points.iter().map(|p| p[1]).sum::<f64>() / n]
}

/// A patch as a round pad a little wider than it (centre, radius).
fn circle_of(points: &[[f64; 2]]) -> ([f64; 2], f64) {
    let c = centroid(points);
    let r = points.iter().map(|p| (p[0] - c[0]).hypot(p[1] - c[1])).fold(0.0, f64::max);
    (c, r + 0.4)
}

/// Points every `spacing` mm inside a convex outline, and its middle.
fn outline_points(outline: &[[f64; 2]], spacing: f64) -> Vec<[f64; 2]> {
    let inside = |p: [f64; 2]| {
        let n = outline.len();
        let sign = |i: usize| {
            let (a, b) = (outline[i], outline[(i + 1) % n]);
            (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
        };
        let first = sign(0);
        (0..n).all(|i| sign(i) * first >= -1e-9)
    };
    let lo = outline.iter().fold([f64::INFINITY; 2], |a, p| [a[0].min(p[0]), a[1].min(p[1])]);
    let hi = outline.iter().fold([f64::NEG_INFINITY; 2], |a, p| [a[0].max(p[0]), a[1].max(p[1])]);
    let mut points = vec![centroid(outline)];
    for i in (lo[0] / spacing).ceil() as i64..=(hi[0] / spacing).floor() as i64 {
        for j in (lo[1] / spacing).ceil() as i64..=(hi[1] / spacing).floor() as i64 {
            let p = [i as f64 * spacing, j as f64 * spacing];
            if inside(p) {
                points.push(p);
            }
        }
    }
    points
}

/// Where the breakaway tips go under `parts` standing on `floor`: each
/// part's flat bottom is split into cells of at most `tip_spacing_mm`, and
/// a tip goes in the middle of each cell that lies on the bottom, at least
/// the contact's radius and 0.2 mm in from its edge. The cells are laid
/// out from the bottom's own extent, so every copy of a part gets the same
/// tips; a bottom with none of them gets one, at its largest face's middle.
fn tip_points(parts: &[[Vertex; 3]], floor: f64, s: &ScaffoldSettings) -> Vec<[f64; 2]> {
    let spacing = s.tip_spacing_mm;
    let inset = s.tip_contact_diameter_mm / 2.0 + 0.2;
    let key = |p: [f64; 2]| ((p[0] * 1e4).round() as i64, (p[1] * 1e4).round() as i64);
    let mut tips = Vec::new();
    for bottom in flat_faces(parts, floor) {
        // The bottom's outline: the edges of one face only.
        let mut edges: std::collections::HashMap<((i64, i64), (i64, i64)), ([f64; 2], [f64; 2], u32)> =
            std::collections::HashMap::new();
        for t in &bottom {
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                let (ka, kb) = (key(a), key(b));
                edges.entry(if ka < kb { (ka, kb) } else { (kb, ka) }).or_insert((a, b, 0)).2 += 1;
            }
        }
        let outline: Vec<[[f64; 2]; 3]> = edges.values().filter(|e| e.2 == 1).map(|e| [e.0, e.1, e.1]).collect();
        let lo = bottom.iter().flatten().fold([f64::INFINITY; 2], |a, p| [a[0].min(p[0]), a[1].min(p[1])]);
        let hi = bottom.iter().flatten().fold([f64::NEG_INFINITY; 2], |a, p| [a[0].max(p[0]), a[1].max(p[1])]);
        let cells = |axis: usize| ((hi[axis] - lo[axis]) / spacing).ceil().max(1.0) as usize;
        let (nx, ny) = (cells(0), cells(1));
        let before = tips.len();
        for i in 0..nx {
            for j in 0..ny {
                let p = [
                    lo[0] + (i as f64 + 0.5) * (hi[0] - lo[0]) / nx as f64,
                    lo[1] + (j as f64 + 0.5) * (hi[1] - lo[1]) / ny as f64,
                ];
                let on = bottom.iter().any(|t| distance_to_triangle(p, t) < 1e-9);
                if on && outline.iter().all(|e| distance_to_triangle(p, e) >= inset) {
                    tips.push(p);
                }
            }
        }
        if tips.len() == before {
            let area = |t: &[[f64; 2]; 3]| ((t[1][0] - t[0][0]) * (t[2][1] - t[0][1]) - (t[1][1] - t[0][1]) * (t[2][0] - t[0][0])).abs();
            if let Some(t) = bottom.iter().max_by(|a, b| area(a).total_cmp(&area(b))) {
                tips.push([(t[0][0] + t[1][0] + t[2][0]) / 3.0, (t[0][1] + t[1][1] + t[2][1]) / 3.0]);
            }
        }
    }
    tips
}

/// A round piece through `rings` (height, radius), bottom up.
fn rings_mesh(at: [f64; 2], rings: &[(f64, f64)]) -> Result<IndexedMesh, ScaffoldError> {
    let sides = crate::supports::sides_for(rings.iter().map(|r| r.1).fold(0.0, f64::max));
    let vertices = rings
        .iter()
        .flat_map(|&(z, r)| {
            (0..sides).map(move |k| {
                let a = f64::from(k) * std::f64::consts::TAU / f64::from(sides);
                Vertex::new([(at[0] + r * a.cos()) as f32, (at[1] + r * a.sin()) as f32, z as f32])
            })
        })
        .collect();
    crate::supports::closed_rings(vertices, sides).map_err(|_| ScaffoldError::Geometry)
}

/// A platform over `pads`: each pad at least `pad_radius_mm`, joined to its
/// nearest neighbours by struts (a spanning tree for one piece, plus each
/// pad's two nearest for stiffness).
fn platform(pads: &[([f64; 2], f64)], s: &ScaffoldSettings) -> (Vec<([f64; 2], f64)>, Vec<(usize, usize)>) {
    let pads: Vec<([f64; 2], f64)> = pads.iter().map(|&(c, r)| (c, r.max(s.pad_radius_mm))).collect();
    let n = pads.len();
    let d = |a: usize, b: usize| (pads[a].0[0] - pads[b].0[0]).hypot(pads[a].0[1] - pads[b].0[1]);
    let mut edges = std::collections::BTreeSet::new();
    if n >= 2 {
        let mut joined = vec![false; n];
        let mut best: Vec<(f64, usize)> = (0..n).map(|j| (d(0, j), 0)).collect();
        joined[0] = true;
        for _ in 1..n {
            let Some(next) = (0..n).filter(|&j| !joined[j]).min_by(|&a, &b| best[a].0.total_cmp(&best[b].0)) else {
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
            let mut near: Vec<usize> = (0..n).filter(|&b| b != a).collect();
            near.sort_by(|&x, &y| d(a, x).total_cmp(&d(a, y)));
            for &b in near.iter().take(2) {
                edges.insert((a.min(b), a.max(b)));
            }
        }
    }
    (pads, edges.into_iter().collect())
}

/// The points a platform is held at: every pad's middle (and a grid inside
/// a wide one), and along every strut no further apart than the spacing.
fn platform_points(pads: &[([f64; 2], f64)], struts: &[(usize, usize)], s: &ScaffoldSettings) -> Vec<[f64; 2]> {
    let spacing = s.point_spacing_mm;
    let mut points = Vec::new();
    for &(c, r) in pads {
        points.push(c);
        if r > spacing {
            let n = (r / spacing).floor() as i64;
            for i in -n..=n {
                for j in -n..=n {
                    let p = [c[0] + i as f64 * spacing, c[1] + j as f64 * spacing];
                    if (i, j) != (0, 0) && (p[0] - c[0]).hypot(p[1] - c[1]) <= r - 0.5 {
                        points.push(p);
                    }
                }
            }
        }
    }
    for &(a, b) in struts {
        let ((pa, ra), (pb, rb)) = (pads[a], pads[b]);
        let len = (pb[0] - pa[0]).hypot(pb[1] - pa[1]);
        let free = len - ra - rb;
        if free <= spacing * 0.5 {
            continue; // the pads hold it
        }
        let parts = (free / spacing).ceil() as usize;
        for k in 1..parts {
            let t = (ra + free * k as f64 / parts as f64) / len;
            points.push([pa[0] + (pb[0] - pa[0]) * t, pa[1] + (pb[1] - pa[1]) * t]);
        }
        if parts == 1 {
            let t = (ra + free / 2.0) / len;
            points.push([pa[0] + (pb[0] - pa[0]) * t, pa[1] + (pb[1] - pa[1]) * t]);
        }
    }
    points
}

/// The tier in plan: its triangles reaching above `floor_mm` (a raft on
/// the plate does not block a leg, which may stand on it), found by a
/// bucket grid.
struct Obstacles {
    tris: Vec<[[f64; 2]; 3]>,
    /// Each triangle's plan bounds (low x, low y, high x, high y).
    bounds: Vec<[f64; 4]>,
    buckets: std::collections::HashMap<(i64, i64), Vec<usize>>,
}

const BUCKET_MM: f64 = 4.0;

impl Obstacles {
    fn new(triangles: &[[Vertex; 3]], floor_mm: f64) -> Obstacles {
        let mut tris = Vec::new();
        let mut bounds = Vec::new();
        let mut buckets: std::collections::HashMap<(i64, i64), Vec<usize>> = std::collections::HashMap::new();
        for t in triangles {
            let c = t.map(|v| v.coords().map(f64::from));
            if c.iter().map(|p| p[2]).fold(f64::NEG_INFINITY, f64::max) <= floor_mm + 1e-3 {
                continue;
            }
            let flat = c.map(|p| [p[0], p[1]]);
            let (lo, hi) = flat.iter().fold(([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]), |(lo, hi), p| {
                ([lo[0].min(p[0]), lo[1].min(p[1])], [hi[0].max(p[0]), hi[1].max(p[1])])
            });
            let index = tris.len();
            tris.push(flat);
            bounds.push([lo[0], lo[1], hi[0], hi[1]]);
            for i in (lo[0] / BUCKET_MM).floor() as i64..=(hi[0] / BUCKET_MM).floor() as i64 {
                for j in (lo[1] / BUCKET_MM).floor() as i64..=(hi[1] / BUCKET_MM).floor() as i64 {
                    buckets.entry((i, j)).or_default().push(index);
                }
            }
        }
        Obstacles { tris, bounds, buckets }
    }

    /// Whether nothing of the tier comes within `radius` of `p` in plan.
    fn clear(&self, p: [f64; 2], radius: f64) -> bool {
        let (lo, hi) = ([p[0] - radius, p[1] - radius], [p[0] + radius, p[1] + radius]);
        for i in (lo[0] / BUCKET_MM).floor() as i64..=(hi[0] / BUCKET_MM).floor() as i64 {
            for j in (lo[1] / BUCKET_MM).floor() as i64..=(hi[1] / BUCKET_MM).floor() as i64 {
                for &t in self.buckets.get(&(i, j)).into_iter().flatten() {
                    // No closer than its bounds: a triangle whose bounds are
                    // `radius` away or more cannot be within it (306 Benchies
                    // stacked: 7.4 s of exact distances, most to far-off
                    // triangles of a dense part).
                    let b = self.bounds[t];
                    let (dx, dy) = ((b[0] - p[0]).max(p[0] - b[2]).max(0.0), (b[1] - p[1]).max(p[1] - b[3]).max(0.0));
                    if dx * dx + dy * dy >= radius * radius {
                        continue;
                    }
                    #[cfg(test)]
                    EXACT_DISTANCES.with(|n| n.set(n.get() + 1));
                    if distance_to_triangle(p, &self.tris[t]) < radius {
                        return false;
                    }
                }
            }
        }
        true
    }
}

#[cfg(test)]
thread_local! {
    /// Exact triangle distances `Obstacles::clear` has measured (tests).
    static EXACT_DISTANCES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Plan distance from `p` to a triangle (0 inside it).
fn distance_to_triangle(p: [f64; 2], t: &[[f64; 2]; 3]) -> f64 {
    let cross = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
    // An upright wall is a sliver in plan (no area): only its edges count,
    // or every point in line with it would read as inside.
    let (d0, d1, d2) = (cross(t[0], t[1], p), cross(t[1], t[2], p), cross(t[2], t[0], p));
    let area = cross(t[0], t[1], t[2]).abs();
    if area > 1e-9 && ((d0 >= 0.0 && d1 >= 0.0 && d2 >= 0.0) || (d0 <= 0.0 && d1 <= 0.0 && d2 <= 0.0)) {
        return 0.0;
    }
    let segment = |a: [f64; 2], b: [f64; 2]| {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len2 = dx * dx + dy * dy;
        let k = if len2 > 0.0 { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
        (p[0] - a[0] - k * dx).hypot(p[1] - a[1] - k * dy)
    };
    segment(t[0], t[1]).min(segment(t[1], t[2])).min(segment(t[2], t[0]))
}

/// How finely the plate is searched for clear leg spots, mm.
const LEG_SEARCH_MM: f64 = 0.5;

/// The legs: first, one at a time, the clear spot bringing the most points
/// within reach; then, for points still out of reach, the farthest first,
/// the clear spot nearest it when that brings it closer. The reach is the
/// one the aisles force anyway (the point farthest from any clear spot)
/// plus `reach_slack_mm`, and at least `reach_mm`: without the slack a
/// point deep under a part needs a leg right beside it, and the legs stood
/// every few mm along the aisles. No two legs stand closer than a foot and
/// the clearance.
fn choose_legs(
    obstacles: &Obstacles,
    points: &[[f64; 2]],
    plate_mm: [f64; 2],
    s: &ScaffoldSettings,
) -> Result<Vec<[f64; 2]>, ScaffoldError> {
    let foot = s.foot_diameter_mm.max(s.leg_diameter_mm) / 2.0;
    let room = foot + s.clearance_mm;
    let lo = points.iter().fold([f64::INFINITY; 2], |a, p| [a[0].min(p[0]), a[1].min(p[1])]);
    let hi = points.iter().fold([f64::NEG_INFINITY; 2], |a, p| [a[0].max(p[0]), a[1].max(p[1])]);
    let step = LEG_SEARCH_MM;
    // A leg may stand as far out as a spoke may reach (and a little more,
    // to tell a point out of reach from one with no room near it).
    let margin = s.max_reach_mm + room;
    let cells = |a: f64, b: f64| ((a - margin) / step).floor() as i64..=((b + margin) / step).ceil() as i64;
    if points.is_empty() || (hi[0] - lo[0] + 2.0 * margin) * (hi[1] - lo[1] + 2.0 * margin) > 1.0e6 {
        return Err(ScaffoldError::InvalidInput);
    }
    let candidates: Vec<[f64; 2]> = cells(lo[1], hi[1])
        .flat_map(|j| cells(lo[0], hi[0]).map(move |i| [i as f64 * step, j as f64 * step]))
        // A leg's foot stays on the plate.
        .filter(|&p| p[0].abs() + foot <= plate_mm[0] / 2.0 && p[1].abs() + foot <= plate_mm[1] / 2.0)
        .collect();
    // Each spot on its own, on every core, in the same order.
    let spots: Vec<[f64; 2]> = {
        use rayon::prelude::*;
        candidates.into_par_iter().filter(|&p| obstacles.clear(p, room)).collect()
    };
    if spots.is_empty() {
        return Err(ScaffoldError::NoRoomForPosts);
    }
    let dist = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
    const CELL: f64 = 2.0;
    let key = |p: [f64; 2]| ((p[0] / CELL).floor() as i64, (p[1] / CELL).floor() as i64);
    let mut spot_cells: std::collections::HashMap<(i64, i64), Vec<usize>> = std::collections::HashMap::new();
    for (k, c) in spots.iter().enumerate() {
        spot_cells.entry(key(*c)).or_default().push(k);
    }
    let nearest_spot = |p: [f64; 2], within: f64| {
        let (lo, hi) = (key([p[0] - within, p[1] - within]), key([p[0] + within, p[1] + within]));
        let mut best = f64::INFINITY;
        for i in lo.0..=hi.0 {
            for j in lo.1..=hi.1 {
                for &k in spot_cells.get(&(i, j)).into_iter().flatten() {
                    best = best.min(dist(spots[k], p));
                }
            }
        }
        best
    };
    let forced = points.iter().map(|&p| nearest_spot(p, s.max_reach_mm)).filter(|d| d.is_finite()).fold(0.0, f64::max);
    let reach = s.reach_mm.max(forced + s.reach_slack_mm).min(s.max_reach_mm.max(forced));
    let spacing = s.foot_diameter_mm + s.clearance_mm;
    let mut legs: Vec<[f64; 2]> = Vec::new();
    let roomy = |c: [f64; 2], legs: &[[f64; 2]]| legs.iter().all(|o| dist(*o, c) >= spacing);
    let bucket = |p: [f64; 2]| ((p[0] / reach).floor() as i64, (p[1] / reach).floor() as i64);
    let mut by_bucket: std::collections::HashMap<(i64, i64), Vec<usize>> = std::collections::HashMap::new();
    for (k, p) in points.iter().enumerate() {
        by_bucket.entry(bucket(*p)).or_default().push(k);
    }
    let mut covered = vec![false; points.len()];
    let gain = |c: [f64; 2], covered: &[bool]| {
        let (i, j) = bucket(c);
        let mut count = 0usize;
        for di in -1..=1 {
            for dj in -1..=1 {
                for &k in by_bucket.get(&(i + di, j + dj)).into_iter().flatten() {
                    if !covered[k] && dist(c, points[k]) <= reach {
                        count += 1;
                    }
                }
            }
        }
        count
    };
    // Lazy greedy: gains only fall as points are covered, so a spot is
    // taken once its fresh gain still beats every stale one.
    let mut heap: std::collections::BinaryHeap<(usize, std::cmp::Reverse<usize>)> =
        spots.iter().enumerate().map(|(k, &c)| (gain(c, &covered), std::cmp::Reverse(k))).filter(|g| g.0 > 0).collect();
    while let Some((stale, std::cmp::Reverse(k))) = heap.pop() {
        if !roomy(spots[k], &legs) {
            continue;
        }
        let fresh = gain(spots[k], &covered);
        if fresh == 0 {
            continue;
        }
        if fresh < stale {
            heap.push((fresh, std::cmp::Reverse(k)));
            continue;
        }
        legs.push(spots[k]);
        for (p, done) in points.iter().zip(covered.iter_mut()) {
            if dist(spots[k], *p) <= reach {
                *done = true;
            }
        }
    }
    // Then the points still out of reach, the farthest first: a leg at the
    // roomy spot nearest it, if that brings it closer, looking only as far
    // out as would help; a point nothing helps is set aside.
    let mut near: Vec<f64> = points.iter().map(|p| legs.iter().map(|c| dist(*c, *p)).fold(f64::INFINITY, f64::min)).collect();
    let mut settled = vec![false; points.len()];
    loop {
        let Some(u) = (0..points.len())
            .filter(|&k| !settled[k] && near[k] > reach)
            .max_by(|&a, &b| near[a].total_cmp(&near[b]).then(b.cmp(&a)))
        else {
            return Ok(legs);
        };
        let limit = near[u].min(2.0 * s.max_reach_mm);
        let (lo, hi) = (key([points[u][0] - limit, points[u][1] - limit]), key([points[u][0] + limit, points[u][1] + limit]));
        let mut best: Option<(f64, [f64; 2])> = None;
        for i in lo.0..=hi.0 {
            for j in lo.1..=hi.1 {
                for &k in spot_cells.get(&(i, j)).into_iter().flatten() {
                    let d = dist(spots[k], points[u]);
                    if d < near[u] - 1e-6 && best.is_none_or(|b| d < b.0) && roomy(spots[k], &legs) {
                        best = Some((d, spots[k]));
                    }
                }
            }
        }
        match best {
            Some((_, c)) => {
                legs.push(c);
                for (k, p) in points.iter().enumerate() {
                    near[k] = near[k].min(dist(c, *p));
                }
            }
            None => settled[u] = true,
        }
    }
}

/// A leg from `bottom` to `top`: on the plate a flared foot; on the tray
/// below a neck, the narrow point a tray snaps off at, widening into the
/// leg no faster than 45 degrees.
fn leg(at: [f64; 2], bottom: f64, top: f64, on_plate: bool, s: &ScaffoldSettings) -> Result<IndexedMesh, ScaffoldError> {
    let shaft = s.leg_diameter_mm / 2.0;
    let (low, rise) = if on_plate {
        (s.foot_diameter_mm / 2.0, s.foot_height_mm)
    } else {
        let neck = s.neck_diameter_mm / 2.0;
        (neck, (shaft - neck).abs() + 0.2)
    };
    let sides = crate::supports::sides_for(low.max(shaft));
    let rise = rise.min((top - bottom) / 2.0);
    let rings = [(bottom, low), (bottom + rise, shaft), (top, shaft)];
    let vertices = rings
        .iter()
        .flat_map(|&(z, r)| {
            (0..sides).map(move |k| {
                let a = f64::from(k) * std::f64::consts::TAU / f64::from(sides);
                Vertex::new([(at[0] + r * a.cos()) as f32, (at[1] + r * a.sin()) as f32, z as f32])
            })
        })
        .collect();
    crate::supports::closed_rings(vertices, sides).map_err(|_| ScaffoldError::Geometry)
}

#[cfg(test)]
#[path = "tests_scaffold.rs"]
mod tests;
