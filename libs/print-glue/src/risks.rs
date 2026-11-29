// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! Placement checks for frontend slice results, before the plate is merged.
use sc_scene::{Scene, error::SceneError};
use sc_sl1cer::{LeafSlices, profile::SliceProfile};
/// Inspect model bounds and vector slice interiors, ignoring intentional
/// supports and scaffolding.
pub fn scene_placement_risks(
    scene: &Scene,
    leaves: &[LeafSlices],
    profile: &SliceProfile,
) -> Result<Vec<sc_print_job::PrintRisk>, SceneError> {
    // Each part's placed box, all parts at once: the box of its baked
    // vertices, placed one by one as baking places them (baking each whole
    // part, faces and all, one after another, took seconds on a 306-part
    // plate).
    use rayon::prelude::*;
    let boxes: Vec<Option<([f64; 3], [f64; 3])>> = leaves
        .par_iter()
        .map(|leaf| {
            if is_intended_contact(scene, leaf) {
                return Ok(None);
            }
            let mesh = scene.mesh_at_leaf(leaf.leaf())?;
            let transform = scene.world_transform_of(leaf.leaf())?;
            let mut lo = [f64::INFINITY; 3];
            let mut hi = [f64::NEG_INFINITY; 3];
            let identity = transform.is_identity();
            for &v in &mesh.vertices {
                let xyz = if identity { v.coords() } else { transform.apply_to_vertex(v).coords() };
                for a in 0..3 {
                    lo[a] = lo[a].min(f64::from(xyz[a]));
                    hi[a] = hi[a].max(f64::from(xyz[a]));
                }
            }
            #[cfg(test)]
            PLACED_BOXES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok((!mesh.vertices.is_empty()).then_some((lo, hi)))
        })
        .collect::<Result<_, SceneError>>()?;
    let models: Vec<_> = leaves
        .iter()
        .zip(boxes)
        .filter_map(|(leaf, bounds)| {
            bounds.map(|(min_mm, max_mm)| sc_print_job::risks::PlacedModel {
                min_mm,
                max_mm,
                stack: leaf.stack(),
            })
        })
        .collect();
    Ok(sc_print_job::risks::placement_risks(&models, profile))
}

#[cfg(test)]
pub(crate) static PLACED_BOXES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A support or the scaffold: its tips go a hair into the parts on purpose.
fn is_intended_contact(scene: &Scene, leaf: &LeafSlices) -> bool {
    scene
            .node(leaf.leaf())
            .and_then(|n| n.meta.as_ref())
            .and_then(|m| m.comment.as_deref())
            .is_some_and(|s| {
                // The scaffold's breakaway tips go a hair into the parts on
                // its tray, as support tips do: an intended contact, which
                // was one false "overlapping models" error per part on every
                // raised tier (stacked Benchy, 2026-11-28).
                s.starts_with("sc-generated-support") || s.starts_with(crate::scaffold::SCAFFOLD_TAG)
            })
}
