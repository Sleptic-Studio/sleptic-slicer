// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
use super::*;
use sc_mesh_core::Vertex;
use sc_mesh_core::transform::{AffineTransform3D, Transform3D};
use sc_scene::{LeafPayload, Scene, SceneMetadata};
use sc_scene_edit::SceneEdit;

/// A box from `lo` to `hi`, faces turned outward.
fn cuboid(lo: [f64; 3], hi: [f64; 3]) -> sc_mesh_core::IndexedMesh {
    let v = |i: usize| {
        Vertex::new([
            (if i & 1 == 0 { lo[0] } else { hi[0] }) as f32,
            (if i & 2 == 0 { lo[1] } else { hi[1] }) as f32,
            (if i & 4 == 0 { lo[2] } else { hi[2] }) as f32,
        ])
    };
    let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    let soup: Vec<sc_mesh_core::Triangle> = quads
        .iter()
        .flat_map(|q| [[v(q[0]), v(q[1]), v(q[2])], [v(q[0]), v(q[2]), v(q[3])]])
        .map(|t| sc_mesh_core::Triangle::new(sc_mesh_core::Normal::new([0.0, 0.0, 1.0]), t))
        .collect();
    sc_mesh_core::indexed_mesh_from_soup(None, soup, usize::MAX).unwrap()
}

/// A prepared plate of 2 x 2 parts, as Auto prepare leaves one: each part
/// (a 12 mm box) on four pillars (supports owned by it) on a 1 mm raft.
fn prepared_plate() -> Scene {
    let mut scene = Scene::new();
    let mut add = |mesh: sc_mesh_core::IndexedMesh, meta: Option<SceneMetadata>| {
        let id = scene.add_leaf(meta, Default::default(), LeafPayload::Mesh(Arc::new(mesh))).unwrap();
        scene.add_root(id).unwrap();
        id
    };
    let pitch = 12.0 + ScaffoldSettings::default().aisle_mm() + 0.5;
    for i in 0..2 {
        for j in 0..2 {
            let (x, y) = (-pitch + i as f64 * pitch + 4.0, -pitch + j as f64 * pitch + 4.0);
            let part = add(cuboid([x, y, 5.0], [x + 12.0, y + 12.0, 15.0]), Some(SceneMetadata { name: Some("Part".into()), comment: None }));
            let owned = |kind: &str| Some(SceneMetadata { name: None, comment: Some(format!("{kind}\nowner = {}\n", part.get())) });
            add(cuboid([x - 1.5, y - 1.5, 0.0], [x + 13.5, y + 13.5, 1.0]), owned("sc-generated-support-raft"));
            for (px, py) in [(x + 1.0, y + 1.0), (x + 10.0, y + 1.0), (x + 1.0, y + 10.0), (x + 10.0, y + 10.0)] {
                add(cuboid([px, py, 1.0], [px + 1.0, py + 1.0, 5.0]), owned("sc-generated-support"));
            }
        }
    }
    scene
}

fn plate_scene(document: &SceneDocument) -> Scene {
    document.read_scene(|s| s.graph().plate_scene(document.active_plate()).unwrap()).unwrap()
}

#[test]
fn the_raft_top_is_where_the_supports_stand() {
    assert_eq!(raft_top(&prepared_plate()), 1.0);
    assert_eq!(raft_top(&Scene::new()), 0.0);
}

/// Stacking adds every tier-1 leaf but the rafts once per tier above, a
/// step higher each, tagged with its tier; a copied support is owned by its
/// own tier's copy of the part; each tray is one scaffold leaf. One undo
/// takes it all back; stacking again replaces the stack; Unstack clears it.
#[test]
fn stacking_adds_the_copies_and_trays_as_one_edit() {
    let document = SceneDocument::new();
    document.take_mesh_scene(prepared_plate(), "plate.stl".into());
    let before = plate_scene(&document).reachable_leaves(sc_scene::CsgPolicy::Descend, sc_scene::ReferencePolicy::Skip).unwrap().len();
    assert_eq!(document.stacked_tiers(), 1);
    let s = ScaffoldSettings::default();
    let plan = plan_stack(&plate_scene(&document), raft_top(&plate_scene(&document)), [120.0, 120.0, 80.0], Some(3), &s).unwrap();
    assert_eq!(plan.tiers, 3);
    document.apply_stack(&plan).unwrap();
    assert_eq!(document.stacked_tiers(), 3);
    let scene = plate_scene(&document);
    let leaves = scene.reachable_leaves(sc_scene::CsgPolicy::Descend, sc_scene::ReferencePolicy::Skip).unwrap();
    // 4 parts and 16 pillars copied twice, and two trays.
    assert_eq!(leaves.len(), before + 2 * 20 + 2);
    let comment = |id| scene.node(id).and_then(|n| n.meta.as_ref()).and_then(|m| m.comment.clone()).unwrap_or_default();
    let low = |id| {
        sc_scene::bake_leaf_to_world(&scene, id).unwrap().vertices.iter().map(|v| f64::from(v[2])).fold(f64::INFINITY, f64::min)
    };
    for &id in &leaves {
        let tier = sc_print_glue::scaffold::tier_of(&scene, id);
        let c = comment(id);
        if tier == 1 || c.starts_with(sc_print_glue::scaffold::SCAFFOLD_TAG) {
            continue;
        }
        assert!(!c.starts_with("sc-generated-support-raft"), "rafts are not copied");
        // A copied pillar stands on its tray at the raft's height.
        if c.starts_with("sc-generated-support") {
            assert!((low(id) - (1.0 + plan.layout.offset_mm(tier))).abs() < 1e-3, "{c}");
            let owner: u32 = c.lines().find_map(|l| l.strip_prefix("owner = ")?.parse().ok()).unwrap();
            let owner = leaves.iter().find(|o| o.get() == owner).copied().expect("owner is a leaf");
            assert_eq!(sc_print_glue::scaffold::tier_of(&scene, owner), tier, "owned by its own tier's part");
        }
    }
    assert_eq!(leaves.iter().filter(|&&id| comment(id).starts_with(sc_print_glue::scaffold::SCAFFOLD_TAG)).count(), 2);
    // One undo takes the whole stack back.
    assert!(document.step_back().unwrap());
    assert_eq!(document.stacked_tiers(), 1);
    assert!(document.step_forward().unwrap());
    // Stacking again (two tiers now) replaces it, never piles on.
    let plan = plan_stack(&plate_scene(&document), 1.0, [120.0, 120.0, 80.0], Some(2), &s).unwrap();
    document.apply_stack(&plan).unwrap();
    assert_eq!(document.stacked_tiers(), 2);
    let after = plate_scene(&document).reachable_leaves(sc_scene::CsgPolicy::Descend, sc_scene::ReferencePolicy::Skip).unwrap().len();
    assert_eq!(after, before + 20 + 1);
    assert!(document.unstack().unwrap());
    assert_eq!(document.stacked_tiers(), 1);
    let cleared = plate_scene(&document).reachable_leaves(sc_scene::CsgPolicy::Descend, sc_scene::ReferencePolicy::Skip).unwrap().len();
    assert_eq!(cleared, before);
    assert!(!document.unstack().unwrap(), "nothing left to unstack");
}

/// The tool in the window: opening it works out how many tiers fit (on a
/// thread), Stack stacks the plate to the tiers chosen, Unstack takes it
/// away, and Auto prepare, Arrange and Fill plate wait while it is stacked.
#[test]
fn the_tool_stacks_and_unstacks_the_plate() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1600., 1000.));
    let document = SceneDocument::new();
    let ctrl = Rc::new(crate::viewport::ViewController::new(
        &ui,
        document.clone(),
        Rc::new(crate::pending_load::WaitingFile::new()),
        crate::mesh_render::DeviceLoss::default(),
    ));
    ctrl.listen_to_document();
    document.take_mesh_scene(prepared_plate(), "plate.stl".into());
    let _tool = StackTool::install(&ui, document.clone(), || BuildVolume::new(120.0, 120.0, 80.0));
    let settle = |ui: &MainWindow| {
        for _ in 0..400 {
            std::thread::sleep(Duration::from_millis(20));
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(120));
            if !ui.get_stack_busy() {
                return;
            }
        }
        panic!("the stack was never worked out");
    };
    ui.set_stack_tool_active(true);
    ui.invoke_stack_tool_opened();
    settle(&ui);
    assert_eq!(ui.get_stack_error(), "");
    let fit = ui.get_stack_fit();
    assert!(fit >= 2, "{fit} tiers fit");
    assert_eq!(ui.get_stack_tiers(), fit, "as many as fit to start with");
    assert_eq!(ui.get_stack_parts_per_tier(), 4);
    assert!(ui.get_stack_summary().contains("tiers fit"), "{}", ui.get_stack_summary());
    assert!(!ui.get_stack_stacked());
    ui.invoke_stack_apply(2);
    settle(&ui);
    assert_eq!(document.stacked_tiers(), 2);
    assert!(ui.get_stack_stacked());
    assert!(ui.get_plate_action_message().contains("8 parts"), "{}", ui.get_plate_action_message());
    // A stacked plate is not arranged, filled or prepared again.
    let revision = document.revision();
    ctrl.layout_action(true);
    ctrl.fill_plate_action();
    ctrl.auto_prepare_action();
    assert_eq!(document.revision(), revision);
    assert!(ui.get_plate_action_message().contains("unstack it first"), "{}", ui.get_plate_action_message());
    ui.invoke_stack_unstack();
    assert_eq!(document.stacked_tiers(), 1);
    assert!(!ui.get_stack_stacked());
}

/// Parts packed with Fill plate's default 3 mm gap leave no aisle for a
/// leg: the tool says which Arrange gap to set instead of a bare error.
#[test]
fn packed_parts_get_advice_on_the_gap() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    let document = SceneDocument::new();
    let mut scene = Scene::new();
    for i in 0..3 {
        for j in 0..3 {
            let (x, y) = (-23.0 + i as f64 * 15.0, -23.0 + j as f64 * 15.0);
            let id = scene.add_leaf(None, Default::default(), LeafPayload::Mesh(Arc::new(cuboid([x, y, 0.0], [x + 12.0, y + 12.0, 10.0])))).unwrap();
            scene.add_root(id).unwrap();
        }
    }
    document.take_mesh_scene(scene, "packed.stl".into());
    let _tool = StackTool::install(&ui, document.clone(), || BuildVolume::new(46.0, 46.0, 80.0));
    ui.invoke_stack_tool_opened();
    for _ in 0..400 {
        std::thread::sleep(Duration::from_millis(20));
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(120));
        if !ui.get_stack_busy() {
            break;
        }
    }
    assert!(ui.get_stack_error().contains("Arrange gap to at least 8.0 mm"), "{}", ui.get_stack_error());
}

/// Sleptic scan: on a stacked plate Auto orient, Hollow, and moving or
/// deleting a tier-1 part or a tray went through, and the copies and trays
/// above no longer matched tier 1. Any edit that changes the stacked
/// plate's leaves is refused until it is unstacked; stacking, unstacking
/// and their undo still work, as do edits on other plates.
#[test]
fn a_stacked_plate_refuses_edits_to_its_parts() {
    let document = SceneDocument::new();
    document.take_mesh_scene(prepared_plate(), "plate.stl".into());
    let s = ScaffoldSettings::default();
    let plan = plan_stack(&plate_scene(&document), 1.0, [120.0, 120.0, 80.0], Some(2), &s).unwrap();
    document.apply_stack(&plan).unwrap();
    let scene = plate_scene(&document);
    let leaves = scene.reachable_leaves(sc_scene::CsgPolicy::Descend, sc_scene::ReferencePolicy::Skip).unwrap();
    let comment = |id: sc_scene::NodeId| scene.node(id).and_then(|n| n.meta.as_ref()).and_then(|m| m.comment.clone()).unwrap_or_default();
    let part = *leaves.iter().find(|&&id| sc_print_glue::scaffold::tier_of(&scene, id) == 1 && comment(id).is_empty()).unwrap();
    let tray = *leaves.iter().find(|&&id| comment(id).starts_with(sc_print_glue::scaffold::SCAFFOLD_TAG)).unwrap();
    let turn = |id: sc_scene::NodeId| SceneEdit::SetLocalTransform {
        node_id: id,
        before: scene.node(id).unwrap().local_transform,
        after: Transform3D::Affine(AffineTransform3D::from_translation([5.0, 0.0, 0.0])),
    };
    let remove = |id: sc_scene::NodeId| {
        let node = scene.node(id).unwrap();
        let sc_scene::node::NodeKind::Leaf(payload) = &node.kind else { panic!() };
        SceneEdit::RemoveLeaf(sc_scene_edit::LeafRecord {
            node_id: id,
            attachment: scene.attachment_of(id).unwrap(),
            payload: payload.clone(),
            local_transform: node.local_transform,
            meta: node.meta.clone(),
        })
    };
    let mesh = scene.leaf_mesh_arc(part).unwrap().clone();
    let hollowed = SceneEdit::ReplaceLeafMesh { node_id: part, before: mesh.clone(), after: mesh };
    for edit in [turn(part), turn(tray), remove(part), remove(tray), hollowed] {
        assert!(
            matches!(document.commit_edit(edit), Err(crate::scene_document::EditRefused::Stacked)),
            "a stacked plate's part changed"
        );
    }
    assert_eq!(document.stacked_tiers(), 2);
    // Undo and redo of the stack, and Unstack, still go through; then the
    // part can be moved again.
    assert!(document.step_back().unwrap());
    assert!(document.step_forward().unwrap());
    assert!(document.unstack().unwrap());
    assert!(document.commit_edit(turn(part)).is_ok());
}

/// Auto prepare makes its supports without opening the Supports panel.
#[test]
fn auto_prepare_leaves_the_supports_panel_closed() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    let document = SceneDocument::new();
    let ctrl = Rc::new(crate::viewport::ViewController::new(
        &ui,
        document.clone(),
        Rc::new(crate::pending_load::WaitingFile::new()),
        crate::mesh_render::DeviceLoss::default(),
    ));
    ctrl.listen_to_document();
    document.take_mesh_scene(prepared_plate(), "plate.stl".into());
    let asked = Rc::new(std::cell::Cell::new(0));
    let count = asked.clone();
    ui.on_auto_supports_requested(move || count.set(count.get() + 1));
    ctrl.switch_section(crate::WorkspaceSection::Transform);
    // Its parts are supported already, so nothing is oriented and Auto
    // prepare goes straight on to the supports.
    ctrl.auto_prepare_action();
    assert_eq!(asked.get(), 1, "supports were asked for: {}", ui.get_plate_action_message());
    assert!(!ui.get_supports_tool_active(), "the Supports panel stayed closed");
}
