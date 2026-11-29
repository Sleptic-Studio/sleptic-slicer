// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0

//! What pulls on a part as each layer peels off the vat film, and what holds
//! it (docs/SUPPORT_REBUILD_PLAN.md, 5.3).
//!
//! The pull of a layer grows with its area (load-cell measurements: 12 to
//! 19 kPa on ACF, nFEP and FEP films), with how compact the layer is (the
//! same 314 mm2 measured 6.16 N as a disc and 4.9 N as a star: resin has to
//! flow in from the edge, linear in area over outline), and with holes
//! sealed off from the vat, which pull like a suction cup. Contacts share it
//! like the bolts of a plate: an even share, plus the moment of the pull
//! about them. Partly cured resin holds about 8 MPa where a tip meets the
//! part, and through the part's own thin sections.

/// The load model's constants.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Physics {
    /// Peel stress on a fresh layer of compact shape, MPa (R343: 20 kPa,
    /// the high end of the films measured).
    pub(crate) peel_mpa: f64,
    /// Extra pull per mm of area over outline, as a share: Pan et al. 2017,
    /// 4.9 to 6.16 N from 2.58 to 5 mm on 314 mm2, about 0.1 per mm.
    pub(crate) shape_per_mm: f64,
    /// Area over outline at which the peel stress is `peel_mpa`: a disc of
    /// about 10 mm.
    pub(crate) shape_reference_mm: f64,
    /// Extra pull on a hole sealed off from the vat, MPa: the trapped resin
    /// cannot flow back in, so the layer peels against a partial vacuum (up
    /// to the atmosphere's 0.1 MPa).
    pub(crate) cup_mpa: f64,
    /// What partly cured resin holds per mm2 at a tip or a thin section of
    /// the part, MPa (R343: a quarter of a green part's 25 to 38 MPa).
    pub(crate) hold_mpa: f64,
    /// Margin of every hold over the pull it carries.
    pub(crate) safety: f64,
    /// Sideways share of the pull (a tilting vat, resin flow), applied at
    /// the layer's height above the contacts.
    pub(crate) sideways: f64,
}

impl Default for Physics {
    fn default() -> Self {
        Self {
            peel_mpa: 0.02,
            shape_per_mm: 0.1,
            shape_reference_mm: 2.5,
            cup_mpa: 0.06,
            hold_mpa: 8.0,
            safety: 2.0,
            sideways: 0.05,
        }
    }
}

impl Physics {
    /// Pull (N) of one region of a layer as it peels: its area, outline
    /// length and sealed area (mm2, mm, mm2).
    pub(crate) fn peel(&self, area_mm2: f64, perimeter_mm: f64, sealed_mm2: f64) -> f64 {
        let shape = if perimeter_mm > 0.0 {
            (1.0 + self.shape_per_mm * (area_mm2 / perimeter_mm - self.shape_reference_mm)).clamp(0.8, 2.5)
        } else {
            1.0
        };
        self.peel_mpa * area_mm2 * shape + self.cup_mpa * sealed_mm2
    }

    /// What a tip of `diameter_mm` holds (N), before the safety margin.
    pub(crate) fn tip_hold(&self, diameter_mm: f64) -> f64 {
        self.hold_mpa * std::f64::consts::PI * diameter_mm * diameter_mm / 4.0
    }

    /// What a section of `area_mm2` through the part holds (N), before the
    /// safety margin.
    pub(crate) fn section_hold(&self, area_mm2: f64) -> f64 {
        self.hold_mpa * area_mm2
    }
}

/// A contact as the load model sees it: where it holds (plan XY, mm), its
/// height (mm) and what it holds (N).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Grip {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) z: f64,
    pub(crate) hold: f64,
}

/// The largest share of its hold any contact carries (load times the safety
/// margin over its hold; above 1 it lets go) for a pull of `force` N at plan
/// point `at` and height `z`.
///
/// The contacts act as springs as stiff as they are strong, under a rigid
/// part: each carries `w_i (F / W + F (I^-1 e) . r_i)`, `W` their total hold,
/// `r_i` each one's offset from their centre, `e` the pull's, `I` their second
/// moment. Each tip is a disc of `tip_radius`, which takes some of the moment
/// itself and is loaded hardest at its rim: `I` includes the discs'
/// `W r^2 / 4`, and each share adds the moment's pull at the rim. So a pull
/// beside one tip, or beside a row of them, loads them by `1 + 4 e / r`, as
/// a tip in bending does; tips may also push, so a pull off to one side
/// does not tip the part over as long as the near tips hold. The sideways
/// share adds its moment at the layer's height above the contacts, in
/// whichever direction is worst.
pub(crate) fn utilization(
    grips: &[Grip],
    force: f64,
    at: [f64; 2],
    z: f64,
    tip_radius: f64,
    physics: &Physics,
) -> f64 {
    if force <= 0.0 {
        return 0.0;
    }
    let total: f64 = grips.iter().map(|g| g.hold).sum();
    if grips.is_empty() || total <= 0.0 {
        return f64::INFINITY;
    }
    let cx = grips.iter().map(|g| g.hold * g.x).sum::<f64>() / total;
    let cy = grips.iter().map(|g| g.hold * g.y).sum::<f64>() / total;
    let cz = grips.iter().map(|g| g.hold * g.z).sum::<f64>() / total;
    let disc = tip_radius * tip_radius / 4.0;
    let (mut ixx, mut iyy, mut ixy) = (total * disc, total * disc, 0.0);
    for g in grips {
        let (dx, dy) = (g.x - cx, g.y - cy);
        ixx += g.hold * dx * dx;
        iyy += g.hold * dy * dy;
        ixy += g.hold * dx * dy;
    }
    let det = ixx * iyy - ixy * ixy;
    if det <= 0.0 {
        return f64::INFINITY;
    }
    // I^-1 for I = [[ixx, ixy], [ixy, iyy]], and its largest stretch (one
    // over I's smallest eigenvalue).
    let inverse = |vx: f64, vy: f64| ((iyy * vx - ixy * vy) / det, (ixx * vy - ixy * vx) / det);
    let smallest = (ixx + iyy) / 2.0 - (((ixx - iyy) / 2.0).powi(2) + ixy * ixy).sqrt();
    let stretch = 1.0 / smallest.max(1e-300);
    let (ex, ey) = (at[0] - cx, at[1] - cy);
    let (bx, by) = inverse(ex, ey);
    let rim = (bx * bx + by * by).sqrt() * tip_radius;
    let lever = (z - cz).max(0.0) * physics.sideways;
    grips
        .iter()
        .map(|g| {
            let (dx, dy) = (g.x - cx, g.y - cy);
            let (sx, sy) = inverse(dx, dy);
            let share = 1.0 / total
                + bx * dx
                + by * dy
                + rim
                + lever * ((sx * sx + sy * sy).sqrt() + stretch * tip_radius);
            physics.safety * force * share
        })
        .fold(0.0, f64::max)
}

