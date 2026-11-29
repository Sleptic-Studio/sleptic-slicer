// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! The printer's build volume in millimetres. The plate lies at Z = 0,
//! centred on the origin (X from -W/2 to W/2, Y from -D/2 to D/2), and the
//! volume rises to Z = H.
use glam::Vec3;
use sc_mesh_core::Aabb;

/// Slack for rounding when checking a part fits: one micron, far below a
/// 50 µm pixel, so a part set exactly on the plate or a wall is never
/// flagged because its transform rounded a hair outside.
pub(crate) const CONTAINS_TOLERANCE_MM: f32 = 0.001;

/// Width (X), depth (Y) and height (Z), kept as one vector so the corner
/// maths below works on all three axes at once.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BuildVolume {
    size: Vec3,
}

impl BuildVolume {
    /// All sides must be positive (checked in debug builds).
    pub const fn new(width_mm: f32, depth_mm: f32, height_mm: f32) -> Self {
        debug_assert!(width_mm > 0.0 && depth_mm > 0.0 && height_mm > 0.0);
        BuildVolume { size: Vec3::new(width_mm, depth_mm, height_mm) }
    }

    pub fn width_mm(&self) -> f32 {
        self.size.x
    }

    pub fn depth_mm(&self) -> f32 {
        self.size.y
    }

    pub fn height_mm(&self) -> f32 {
        self.size.z
    }

    /// The plate's border round the build area, mm (the plate mesh's).
    pub const PLATE_OVERHANG_MM: f32 = 5.0;
    /// Space between the tool tiles and round them on their lip, mm
    /// (R303: tight, the maintainer wanted everything compact).
    pub const TILE_GAP_MM: f32 = 0.8;
    /// How far right of the build area's edge the tiles start, mm: just
    /// clear of the edge line.
    const TILE_INSET_MM: f32 = 1.5;
    /// The widest the tool strip may be: the plates' gap less a margin, so
    /// neighbouring plates never touch.
    const STRIP_MAX_MM: f32 = sc_scene::PLATE_GAP_MM - 2.0 * Self::PLATE_OVERHANG_MM - 2.0;

    /// The tool tiles beside the build area (R293, R303): one column when
    /// the plate is deep enough for seven, else two. Returns (columns, tile
    /// size, how far the lip reaches past the plate's border), mm.
    fn tool_strip(&self) -> (usize, f32, f32) {
        let gap = Self::TILE_GAP_MM;
        // From the build area's back edge down to the plate's front edge.
        let usable = self.size.y + Self::PLATE_OVERHANG_MM - gap;
        // Orca's 16 mm per 200 mm of depth, at least 12 mm.
        let wanted = (16.0 * self.size.y / 200.0).max(12.0);
        let fit = |columns: usize| {
            let rows = 7usize.div_ceil(columns) as f32;
            let by_depth = (usable - (rows - 1.0) * gap) / rows;
            let by_width = (Self::STRIP_MAX_MM - Self::TILE_INSET_MM - columns as f32 * gap) / columns as f32;
            wanted.min(by_depth).min(by_width)
        };
        let columns = if fit(1) >= 0.85 * wanted || fit(1) >= fit(2) { 1 } else { 2 };
        let size = fit(columns).max(4.0);
        let right = Self::TILE_INSET_MM + columns as f32 * size + columns as f32 * gap;
        (columns, size, (right - Self::PLATE_OVERHANG_MM).max(gap))
    }

    /// How far the tool lip reaches past the plate's right border, mm.
    pub fn plate_strip_width(&self) -> f32 {
        self.tool_strip().2
    }

    /// The tool tiles, Orca style: seven squares tight against the build
    /// area's right edge, the first level with its back edge, from the back
    /// towards the front (a second column when the plate is shallow).
    /// Slot 0 shows the plate number, slots 1..=5 the plate actions and
    /// slot 6 changes the plate's resin (R337). Returns `[min_x, min_y, max_x, max_y]` in
    /// plate-local mm.
    pub fn plate_tile_rects(&self) -> [[f32; 4]; 7] {
        let (columns, size, _) = self.tool_strip();
        let gap = Self::TILE_GAP_MM;
        let rows = 7usize.div_ceil(columns);
        let left = 0.5 * self.size.x + Self::TILE_INSET_MM;
        let top = 0.5 * self.size.y;
        std::array::from_fn(|i| {
            let (column, row) = (i / rows, i % rows);
            let x0 = left + column as f32 * (size + gap);
            let max_y = top - row as f32 * (size + gap);
            [x0, max_y - size, x0 + size, max_y]
        })
    }

    /// The corner of the volume nearest the origin's front left, on the
    /// plate: (-W/2, -D/2, 0).
    pub fn envelope_min_mm(&self) -> Vec3 {
        self.size * Vec3::new(-0.5, -0.5, 0.0)
    }

    /// The opposite corner, at the top: (W/2, D/2, H).
    pub fn envelope_max_mm(&self) -> Vec3 {
        self.size * Vec3::new(0.5, 0.5, 1.0)
    }

    /// Whether a part's bounding box fits, within the rounding slack; the
    /// volume being a box, the part fits exactly when its box does. An
    /// empty box always fits.
    pub fn holds_box(&self, aabb: Aabb) -> bool {
        let slack = Vec3::splat(CONTAINS_TOLERANCE_MM);
        aabb.is_empty() || {
            let (low, high) = (Vec3::from(aabb.min().coords()), Vec3::from(aabb.max().coords()));
            (self.envelope_min_mm() - slack).cmple(low).all() && high.cmple(self.envelope_max_mm() + slack).all()
        }
    }

    /// The part of a move `delta` a part with box `aabb_pre` may make,
    /// axis by axis: inside, up to the walls; already through a wall, no
    /// further out, but back in up to the far wall; wider than the volume,
    /// not at all on that axis.
    pub fn allowed_move(&self, aabb_pre: Aabb, delta: Vec3) -> Vec3 {
        let (min, max) = (aabb_pre.min().coords(), aabb_pre.max().coords());
        let (low, high) = (self.envelope_min_mm(), self.envelope_max_mm());
        Vec3::from(std::array::from_fn(|i| {
            // Room towards each wall; none on a side already through it.
            let back = if min[i] < low[i] { 0.0 } else { low[i] - min[i] };
            let forward = if max[i] > high[i] { 0.0 } else { high[i] - max[i] };
            delta[i].clamp(back, forward)
        }))
    }

    /// Centre and radius (at least a micron) of the sphere around the
    /// volume and, if given, the scene's box, for framing the camera. An
    /// inverted (empty) scene box leaves the volume alone.
    pub fn framing_sphere(&self, scene_aabb: Option<(Vec3, Vec3)>) -> (Vec3, f32) {
        let (mut min, mut max) = (self.envelope_min_mm(), self.envelope_max_mm());
        if let Some((scene_min, scene_max)) = scene_aabb {
            (min, max) = (scene_min.min(min), scene_max.max(max));
        }
        ((min + max) * 0.5, ((max - min).length() * 0.5).max(1e-3))
    }
}

/// The volume before a printer is chosen: a 192 x 120 mm plate, 200 mm high.
pub const FALLBACK_VOLUME: BuildVolume = BuildVolume::new(192.0, 120.0, 200.0);

#[cfg(test)]
#[path = "tests_build_volume.rs"]
mod tests;

#[cfg(test)]
mod plate_tile_tests {
    use super::BuildVolume;

    #[test]
    fn tiles_sit_in_the_plates_tool_strip_without_overlapping() {
        for volume in [
            BuildVolume::new(143.43, 89.6, 175.0),
            BuildVolume::new(153.4, 77.8, 175.0),
            BuildVolume::new(192.0, 120.0, 200.0),
            BuildVolume::new(300.0, 300.0, 300.0),
        ] {
            let tiles = volume.plate_tile_rects();
            // R303: tight beside the build area (within 2 mm of its right
            // edge, the first level with its back edge), inside the lip.
            let area_edge = 0.5 * volume.width_mm();
            let plate_edge = area_edge + BuildVolume::PLATE_OVERHANG_MM;
            let strip_end = plate_edge + volume.plate_strip_width();
            let half_plate = 0.5 * volume.depth_mm() + BuildVolume::PLATE_OVERHANG_MM;
            assert!(strip_end + BuildVolume::PLATE_OVERHANG_MM < 0.5 * volume.width_mm() + sc_scene::PLATE_GAP_MM);
            let first = tiles.iter().map(|t| t[0]).fold(f32::INFINITY, f32::min);
            assert!(first > area_edge + 0.5 && first < area_edge + 2.0, "{volume:?}: tiles start at {first}");
            assert!((tiles[0][3] - 0.5 * volume.depth_mm()).abs() < 1e-4, "first tile level with the back edge");
            for [x0, y0, x1, y1] in tiles {
                assert!(x1 < strip_end, "{volume:?}: {x0}..{x1}");
                assert!(y0 > -half_plate && y1 < half_plate, "{volume:?}: {y0}..{y1} off the plate");
                assert!((x1 - x0 - (y1 - y0)).abs() < 1e-4, "square tiles");
                assert!(x1 - x0 >= 10.0, "{volume:?}: tiles too small to click");
            }
            for (i, a) in tiles.iter().enumerate() {
                for b in &tiles[i + 1..] {
                    let apart = a[2] <= b[0] || b[2] <= a[0] || a[3] <= b[1] || b[3] <= a[1];
                    assert!(apart, "tiles overlap: {a:?} {b:?}");
                }
            }
        }
    }
}
