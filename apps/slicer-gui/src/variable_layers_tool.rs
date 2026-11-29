// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! The Variable layer height tool (R287, R355 as Orca's): a model's own
//! layer height curve, which Adaptive fills from its faces, Smooth blurs
//! and the graph beside the view paints, while the models show their
//! layers' heights. The curve is a line in the model's node comment
//! (`sc_print_glue::layer_profile`), so it is saved with the project and
//! each change is one undoable edit; slicing reads it.
use sc_print_glue::adaptive_layers::{is_marked, marked_meta};
use sc_print_glue::layer_profile::{LayerProfile, with_profile};
use sc_scene::{NodeId, Scene, SceneMetadata};
use sc_scene_edit::{LeafRecord, SceneEdit};

/// Whether the tool is on for `id`.
pub(crate) fn is_on(scene: &Scene, id: NodeId) -> bool {
    is_marked(scene, id)
}

/// The edit that turns the tool on or off for `id`; `None` when it already
/// is, or `id` is not a model. The leaf is put back with its new comment,
/// keeping its id, mesh, place and position among its siblings.
pub(crate) fn set(scene: &Scene, id: NodeId, on: bool) -> Option<SceneEdit> {
    if is_marked(scene, id) == on {
        return None;
    }
    let meta = scene.node(id)?.meta.clone();
    // Off (Reset) also drops a drawn curve (R355).
    let after = if on { marked_meta(meta.as_ref(), true) } else { with_profile(meta.as_ref(), None) };
    set_meta(scene, id, after)
}

/// The edit that saves `profile` as `id`'s curve (turning the tool on for
/// it), or takes the curve and the tool off for `None`; `None` when
/// nothing would change.
pub(crate) fn set_profile(scene: &Scene, id: NodeId, profile: Option<&LayerProfile>) -> Option<SceneEdit> {
    let meta = scene.node(id)?.meta.clone();
    let after = with_profile(meta.as_ref(), profile);
    (after != meta).then(|| set_meta(scene, id, after)).flatten()
}

/// The leaf put back with `meta`, keeping its id, mesh, place and position
/// among its siblings.
fn set_meta(scene: &Scene, id: NodeId, meta: Option<SceneMetadata>) -> Option<SceneEdit> {
    let node = scene.node(id)?;
    let sc_scene::node::NodeKind::Leaf(payload) = &node.kind else {
        return None;
    };
    let attachment = scene.attachment_of(id)?;
    let record = |meta| LeafRecord {
        node_id: id,
        attachment,
        payload: payload.clone(),
        local_transform: node.local_transform,
        meta,
    };
    Some(SceneEdit::Compound(vec![
        SceneEdit::RemoveLeaf(record(node.meta.clone())),
        SceneEdit::AddLeaf(record(meta)),
    ]))
}

/// Most rows the graph draws: a tall model's curve is boiled down to this
/// many, each its thinnest sample, so a thin band never vanishes.
const GRAPH_ROWS: usize = 400;

/// The graph's rows, bottom up (R355): each row's layer height as a share
/// of the print's own `height_mm`. Drawn as bars, they fill the graph's box
/// exactly (a path keeps its aspect ratio and was squeezed into a square).
pub(crate) fn graph_rows(profile: &LayerProfile, height_mm: f64) -> Vec<f32> {
    let n = profile.heights_mm.len();
    let rows = n.clamp(1, GRAPH_ROWS);
    (0..rows)
        .map(|r| {
            let (from, to) = (r * n / rows, ((r + 1) * n / rows).max(r * n / rows + 1).min(n));
            let h = profile.heights_mm[from..to].iter().copied().fold(f64::INFINITY, f64::min);
            (h / height_mm).clamp(0.0, 1.0) as f32
        })
        .collect()
}

/// How the 3D view shades the models while the tool is open: the plate's
/// layers sampled over its height for `mesh_render.wgsl` (512 samples, two
/// to a row: the layer height there and how many layers lie below).
pub(crate) fn shading_samples(tops_nm: &[i64], top_mm: f64) -> Vec<[f32; 4]> {
    let sample = |k: usize| -> [f32; 2] {
        let z = top_mm * k as f64 / 511.0;
        let z_nm = (z * 1e6) as i64;
        let i = tops_nm.partition_point(|&t| t <= z_nm).min(tops_nm.len().saturating_sub(1));
        let below = if i == 0 { 0 } else { tops_nm[i - 1] };
        let h = (tops_nm.get(i).copied().unwrap_or(below) - below).max(1) as f64;
        [(h / 1e6) as f32, (i as f64 + ((z_nm - below) as f64 / h).clamp(0.0, 1.0)) as f32]
    };
    (0..256)
        .map(|r| {
            let [a, b] = sample(2 * r);
            let [c, d] = sample(2 * r + 1);
            [a, b, c, d]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_graph_rows_keep_thin_bands() {
        let mut p = LayerProfile::flat(100.0, 0.05);
        // One thin sample in 2,000: boiled down to 400 rows it still shows.
        p.heights_mm[1000] = 0.01;
        let rows = graph_rows(&p, 0.05);
        assert_eq!(rows.len(), 400);
        assert_eq!(rows[0], 1.0);
        assert!((rows[200] - 0.2).abs() < 1e-6, "{}", rows[200]);
        assert_eq!(rows.iter().filter(|&&r| r < 1.0).count(), 1);
    }

    #[test]
    fn shading_reads_each_heights_layer() {
        // 0.05 mm layers to 1 mm, then 0.01 mm to 1.5 mm.
        let mut tops: Vec<i64> = (1..=20).map(|i| i * 50_000).collect();
        tops.extend((1..=50).map(|i| 1_000_000 + i * 10_000));
        let s = shading_samples(&tops, 1.5);
        assert_eq!(s.len(), 256);
        assert!((s[0][0] - 0.05).abs() < 1e-6 && s[0][1] == 0.0);
        assert!((s[255][2] - 0.01).abs() < 1e-6, "{:?}", s[255]);
        // The last sample sits on the 70th layer's top.
        assert!((s[255][3] - 70.0).abs() < 1e-3, "{:?}", s[255]);
    }

    #[test]
    fn a_curve_is_one_undoable_edit_and_reset_clears_it() {
        let mut scene = Scene::new();
        let mesh = std::sync::Arc::new(sc_mesh_fixtures::unit_cube_mesh());
        let a = scene.add_leaf(None, Default::default(), sc_scene::LeafPayload::Mesh(mesh)).unwrap();
        scene.add_root(a).unwrap();
        let p = LayerProfile::flat(1.0, 0.03);
        let edit = set_profile(&scene, a, Some(&p)).unwrap();
        edit.apply_to_scene(&mut scene).unwrap();
        assert!(is_on(&scene, a));
        assert_eq!(sc_print_glue::layer_profile::profile_of(&scene, a), Some(p.clone()));
        assert!(set_profile(&scene, a, Some(&p)).is_none(), "same curve: no edit");
        set(&scene, a, false).unwrap().apply_to_scene(&mut scene).unwrap();
        assert!(!is_on(&scene, a));
        assert_eq!(sc_print_glue::layer_profile::profile_of(&scene, a), None, "Reset drops the curve");
    }

    #[test]
    fn the_tool_switches_one_model_and_keeps_it_in_place() {
        let mut scene = Scene::new();
        let mesh = std::sync::Arc::new(sc_mesh_fixtures::unit_cube_mesh());
        let a = scene.add_leaf(None, Default::default(), sc_scene::LeafPayload::Mesh(mesh.clone())).unwrap();
        scene.add_root(a).unwrap();
        let b = scene.add_leaf(None, Default::default(), sc_scene::LeafPayload::Mesh(mesh)).unwrap();
        scene.add_root(b).unwrap();
        let on = set(&scene, a, true).unwrap();
        on.apply_to_scene(&mut scene).unwrap();
        assert!(is_on(&scene, a) && !is_on(&scene, b));
        assert_eq!(scene.roots().first(), Some(&a), "kept its place");
        assert!(set(&scene, a, true).is_none(), "already on");
        on.inverse().apply_to_scene(&mut scene).unwrap();
        assert!(!is_on(&scene, a), "undo turns it off again");
    }
}
