// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! Hollowing benchmark (R282): what the app does when the user hollows a
//! model and asks for drain holes automatically, timed per step, on real
//! models. `SLEPTIC_HOLLOW_FILES` lists STL paths separated by `;`; each is
//! scaled so its largest side is `SLEPTIC_HOLLOW_SIZE` mm (default 60) and
//! dropped on the plate. Wall `SLEPTIC_HOLLOW_WALL` mm (default 2).
//!
//! `cargo test -p sc-slicer-cli --release --test tests_r282_hollow -- --ignored --nocapture`
use sc_mesh_core::IndexedMesh;
use sc_mesh_core::primitives::Vertex;
use sc_print_glue::hollow::{DrainHole, drain_holes, drill_hollowed, hollow, hollow_source};
use std::time::Instant;

fn load(path: &str, size: f64) -> IndexedMesh {
    let mut file = std::io::BufReader::new(std::fs::File::open(path).unwrap());
    let (scene, _) = sc_mesh_formats::stl::read_stl(&mut file).unwrap();
    let mut mesh = scene.merge_meshes().unwrap().unwrap();
    let (lo, hi) = mesh.vertices.iter().fold(([f32::MAX; 3], [f32::MIN; 3]), |(lo, hi), v| {
        let c = v.coords();
        (std::array::from_fn(|i| lo[i].min(c[i])), std::array::from_fn(|i| hi[i].max(c[i])))
    });
    let longest = (0..3).map(|i| hi[i] - lo[i]).fold(0.0f32, f32::max);
    let k = size as f32 / longest;
    for v in &mut mesh.vertices {
        let c = v.coords();
        *v = Vertex::new([(c[0] - lo[0]) * k, (c[1] - lo[1]) * k, (c[2] - lo[2]) * k]);
    }
    mesh
}

/// Share of the result's faces lying flat on a grid plane: near 1 when the
/// model came back as voxel cubes.
fn cube_share(mesh: &IndexedMesh) -> f64 {
    let axis = mesh
        .faces
        .iter()
        .filter(|f| f.normal.coords().iter().any(|c| c.abs() > 0.9999))
        .count();
    axis as f64 / mesh.faces.len().max(1) as f64
}

#[test]
#[ignore = "needs local models: SLEPTIC_HOLLOW_FILES"]
fn hollow_benchmark() {
    let files = std::env::var("SLEPTIC_HOLLOW_FILES").expect("SLEPTIC_HOLLOW_FILES");
    let size = std::env::var("SLEPTIC_HOLLOW_SIZE").ok().and_then(|s| s.parse().ok()).unwrap_or(60.0);
    let wall = std::env::var("SLEPTIC_HOLLOW_WALL").ok().and_then(|s| s.parse().ok()).unwrap_or(2.0);
    println!("model | faces | hollow s | saved mL | holes | drained s | out faces | cube share before/after");
    for path in files.split(';').filter(|p| !p.is_empty()) {
        let name = std::path::Path::new(path).file_name().unwrap().to_string_lossy().to_string();
        let mesh = load(path, size);
        let source = hollow_source(&mesh).into_owned();
        match source.validated_faces() {
            Err(e) => println!("{name}: faces invalid after repair: {} errors", e.len()),
            Ok(v) => {
                let errs = v.validate_edge_manifold().err().unwrap_or_default();
                let boundary = errs.iter().filter(|e| format!("{e:?}").starts_with("Boundary")).count();
                println!("{name}: after repair {} edge errors, {boundary} open", errs.len());
            }
        }
        let started = Instant::now();
        let hollowed = match hollow(&source, wall) {
            Ok(h) => h,
            Err(e) => {
                println!("{name} | {} | failed: {e}", mesh.faces.len());
                continue;
            }
        };
        let hollow_s = started.elapsed().as_secs_f64();
        println!("{name}: hollowed in {hollow_s:.2} s, {} cavity points", hollowed.suggested_holes.len());
        // As the app does (R282): holes through each floor's wall, cut into
        // the hollow already made.
        let holes: Vec<DrainHole> = drain_holes(&source, &hollowed, 3.0);
        let started = Instant::now();
        let drained: Result<_, sc_print_glue::hollow::HollowError> = Ok(drill_hollowed(hollowed.clone(), &holes));
        let drained_s = started.elapsed().as_secs_f64();
        match drained {
            Ok(d) => println!(
                "{name} | {} | {hollow_s:.2} | {:.2} | {} ({} skipped) | {drained_s:.2} | {} | {:.2}/{:.2}",
                source.faces.len(),
                hollowed.saved_mm3 / 1000.0,
                holes.len(),
                d.skipped_holes.len(),
                d.mesh.faces.len(),
                cube_share(&source),
                cube_share(&d.mesh),
            ),
            Err(e) => println!("{name} | {} | {hollow_s:.2} | holes failed: {e}", source.faces.len()),
        }
    }
}
