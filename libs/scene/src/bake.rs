// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! Geometry placement without changing stored meshes or metadata.
use crate::*;
use rayon::prelude::*;
use sc_mesh_core::{IndexedMesh, IndexedTriangle, transform::Transform3D};
pub fn bake_mesh_to_world(mesh: &IndexedMesh, t: &Transform3D) -> Result<IndexedMesh, SceneError> {
    let mut out = IndexedMesh::new(None, Vec::new(), Vec::new());
    bake_mesh_into(mesh, t, &mut out)?;
    Ok(out)
}

/// [`bake_mesh_to_world`] into `out`, whose storage is reused: a slicer
/// baking thousands of parts one after another took fresh megabytes from
/// the system for each and gave them back, and that churn kept its threads
/// from scaling. `out` is the baked mesh exactly (no metadata), or on an
/// error unspecified.
pub fn bake_mesh_into(mesh: &IndexedMesh, t: &Transform3D, out: &mut IndexedMesh) -> Result<(), SceneError> {
    out.meta = None;
    out.vertices.clear();
    out.faces.clear();
    if t.is_identity() {
        out.vertices.extend_from_slice(&mesh.vertices);
        out.faces.extend_from_slice(&mesh.faces);
        return Ok(());
    }
    let mirrored = t.determinant() < 0.;
    if mesh.vertices.len() >= 16_384 {
        mesh.vertices
            .par_iter()
            .map(|v| t.apply_to_vertex(*v))
            .collect_into_vec(&mut out.vertices);
    } else {
        out.vertices.extend(mesh.vertices.iter().map(|v| t.apply_to_vertex(*v)));
    }
    out.faces.extend_from_slice(&mesh.faces);
    let faces = &mut out.faces;
    let place = |chunk: &mut [IndexedTriangle]| -> Result<(), SceneError> {
        for face in chunk {
            if face.normal.coords() != [0.; 3] {
                face.normal = t.apply_to_normal(face.normal)?;
            }
            if mirrored {
                face.vertices.swap(1, 2);
            }
        }
        Ok(())
    };
    if faces.len() >= 16_384 {
        // Indexed chunk results retain face-order error selection without allocating
        // one Result per triangle on million-face meshes.
        let results: Vec<_> = faces.par_chunks_mut(4096).map(place).collect();
        for result in results {
            result?;
        }
    } else {
        place(faces.as_mut_slice())?;
    }
    Ok(())
}
pub fn bake_leaf_to_world(scene: &Scene, id: NodeId) -> Result<IndexedMesh, SceneError> {
    bake_mesh_to_world(scene.mesh_at_leaf(id)?, &scene.world_transform_of(id)?)
}

/// [`bake_leaf_to_world`] into `out`, reusing its storage ([`bake_mesh_into`]).
pub fn bake_leaf_into(scene: &Scene, id: NodeId, out: &mut IndexedMesh) -> Result<(), SceneError> {
    bake_mesh_into(scene.mesh_at_leaf(id)?, &scene.world_transform_of(id)?, out)
}
impl Scene {
    pub fn merge_meshes(&self) -> Result<Option<IndexedMesh>, SceneError> {
        // Every leaf baked at once, then laid end to end in leaf order into
        // lists sized for all of them: one after another, into lists that
        // doubled as they went, a filled plate's 51 Benchies (11 million
        // triangles) were a second and a half of Auto prepare.
        let mut leaves: Vec<(NodeId, Transform3D)> = Vec::new();
        self.for_each_expanded_leaf(CsgPolicy::Refuse, |id, t, _| {
            leaves.push((id, *t));
            Ok::<_, SceneError>(())
        })?;
        let baked: Vec<Result<IndexedMesh, SceneError>> = leaves
            .par_iter()
            .map(|(id, t)| bake_mesh_to_world(self.mesh_at_leaf(*id)?, t))
            .collect();
        let baked: Vec<IndexedMesh> = baked.into_iter().collect::<Result<_, _>>()?;
        let mut vertices = Vec::with_capacity(baked.iter().map(|m| m.vertices.len()).sum());
        let mut faces = Vec::with_capacity(baked.iter().map(|m| m.faces.len()).sum());
        for baked in baked {
            let offset = vertices.len() as u32;
            vertices.extend(baked.vertices);
            faces.extend(baked.faces.into_iter().map(|mut f| {
                f.vertices = f.vertices.map(|v| v.offset(offset));
                f
            }));
        }
        Ok((!faces.is_empty()).then(|| IndexedMesh::new(None, vertices, faces)))
    }
}
