// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! Times Stack tiers' plan on a saved prepared plate and prints a digest of
//! everything it makes, so a speedup can be checked to give the same plan.
//! `SLEPTIC_STACK_PLATE` = the project, `SLEPTIC_STACK_TIERS` (default 6).

use std::hash::{Hash, Hasher};

/// The rafts' top, as the Stack tool measures it.
fn raft_top(scene: &sc_scene::Scene) -> f64 {
    scene
        .reachable_leaves(sc_scene::CsgPolicy::Descend, sc_scene::ReferencePolicy::Skip)
        .unwrap()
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

#[test]
#[ignore = "times a local plate"]
fn time_the_stack_plan() {
    let Ok(path) = std::env::var("SLEPTIC_STACK_PLATE") else {
        return;
    };
    let tiers: u32 = std::env::var("SLEPTIC_STACK_TIERS").ok().and_then(|t| t.parse().ok()).unwrap_or(6);
    let opened = sc_project_formats::load_scene(std::path::Path::new(&path), None, |_| {}).unwrap();
    let plate = opened.scene.plates().order[0].id;
    let scene = opened.scene.plate_scene(plate).unwrap();
    let floor = raft_top(&scene);
    let started = std::time::Instant::now();
    let plan = sc_print_glue::scaffold::plan_stack(
        &scene,
        floor,
        [218.88, 123.12, 250.0],
        Some(tiers),
        &sc_print_glue::scaffold::ScaffoldSettings::default(),
    )
    .unwrap();
    let took = started.elapsed().as_secs_f64();
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    plan.tiers.hash(&mut hash);
    plan.parts_per_tier.hash(&mut hash);
    for (id, tier, dz) in &plan.copies {
        (id.get(), tier, dz.to_bits()).hash(&mut hash);
    }
    for (tier, mesh) in &plan.trays {
        tier.hash(&mut hash);
        for v in &mesh.vertices {
            v.coords().map(f32::to_bits).hash(&mut hash);
        }
        for f in &mesh.faces {
            f.vertices.map(|i| i.get()).hash(&mut hash);
        }
    }
    let l = &plan.layout;
    l.step_mm.to_bits().hash(&mut hash);
    for c in &l.legs {
        c.map(f64::to_bits).hash(&mut hash);
    }
    println!(
        "STACK {} tiers, {} copies, {} trays ({} triangles): {took:.2} s DIGEST {:016x}",
        plan.tiers,
        plan.copies.len(),
        plan.trays.len(),
        plan.trays.iter().map(|(_, m)| m.faces.len()).sum::<usize>(),
        hash.finish()
    );
}

/// Times writing a saved plate back as a project (what a save or a crash
/// snapshot writes), for the memory it takes: `SLEPTIC_WRITE_PLATE`.
#[test]
#[ignore = "times a local plate"]
fn time_writing_the_project() {
    let Ok(path) = std::env::var("SLEPTIC_WRITE_PLATE") else {
        return;
    };
    let opened = sc_project_formats::load_scene(std::path::Path::new(&path), None, |_| {}).unwrap();
    let target = std::env::temp_dir().join("sleptic-write-speed.3mf");
    let started = std::time::Instant::now();
    sc_project_formats::write_project(
        &opened.scene,
        &opened.payload.clone().unwrap_or_default(),
        sc_project_formats::EmbedProfiles::No,
        None,
        None,
        sc_project_formats::ProjectFileType::ThreeMf,
        &mut std::fs::File::create(&target).unwrap(),
    )
    .unwrap();
    println!(
        "WRITE {:.2} s, {} bytes",
        started.elapsed().as_secs_f64(),
        std::fs::metadata(&target).map_or(0, |m| m.len())
    );
}
