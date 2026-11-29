// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! Expanded geometry bounds and common root displacement.
use crate::*;
use sc_mesh_core::{
    Aabb, IndexedMesh,
    transform::{AffineTransform3D, Transform3D},
};
impl Scene {
    fn bounds(&self, tight: bool) -> Result<Option<Aabb>, SceneError> {
        // Every part's own box, then their union: a box is the least and
        // greatest of each coordinate, the same in any order, so the parts
        // are measured at once, and a mesh many parts share (Fill copies, a
        // stack's 306 Benchys) has its own box worked out once. Measured one
        // after another, each turned part's every vertex took a 306-part
        // plate's window a noticeable pause per call.
        use rayon::prelude::*;
        let mut reached: Vec<(NodeId, Transform3D)> = Vec::new();
        self.for_each_expanded_leaf(CsgPolicy::Descend, |id, t, _| {
            reached.push((id, *t));
            Ok::<_, SceneError>(())
        })?;
        let placed: Vec<(Transform3D, &IndexedMesh)> = reached
            .into_iter()
            .map(|(id, t)| Ok((t, self.mesh_at_leaf(id)?)))
            .collect::<Result<_, SceneError>>()?;
        let mut locals: std::collections::HashMap<usize, Option<Aabb>> = std::collections::HashMap::new();
        for (_, m) in &placed {
            locals.entry(*m as *const IndexedMesh as usize).or_insert_with(|| m.local_aabb());
        }
        let boxes: Vec<Aabb> = placed
            .par_iter()
            .map(|(t, m)| {
                let mut bounds = Aabb::empty();
                if let Some(local) = locals[&(*m as *const IndexedMesh as usize)] {
                    match t {
                        Transform3D::Identity => bounds.union(&local),
                        Transform3D::Affine(a) => {
                            if tight
                                && a.linear()
                                    .iter()
                                    .any(|row| row.iter().filter(|&&v| v != 0.).count() > 1)
                            {
                                for v in &m.vertices {
                                    bounds.extend(t.apply_to_vertex(*v));
                                }
                            } else {
                                bounds.union(&local.transformed_arvo(a));
                            }
                        }
                    }
                }
                bounds
            })
            .collect();
        let mut bounds = Aabb::empty();
        for b in &boxes {
            if !b.is_empty() {
                bounds.union(b);
            }
        }
        Ok((!bounds.is_empty()).then_some(bounds))
    }
    pub fn aabb(&self) -> Result<Option<Aabb>, SceneError> {
        self.bounds(false)
    }
    pub fn tight_aabb(&self) -> Result<Option<Aabb>, SceneError> {
        self.bounds(true)
    }
    pub fn translation_to_drop_at(
        &self,
        xy: [f32; 2],
        z: f32,
    ) -> Result<Option<[f64; 3]>, SceneError> {
        Ok(self.tight_aabb()?.map(|a| {
            let [x, y] = xy;
            let m = a.min();
            let big = a.max();
            [
                (x - 0.5 * (m[0] + big[0])) as f64,
                (y - 0.5 * (m[1] + big[1])) as f64,
                (z - m[2]) as f64,
            ]
        }))
    }
    pub fn drop_at(&mut self, xy: [f32; 2], z: f32) -> Result<bool, SceneError> {
        match self.translation_to_drop_at(xy, z)? {
            Some(displacement) if displacement != [0.; 3] => {
                let t = Transform3D::Affine(AffineTransform3D::from_translation(displacement));
                for id in self.roots.clone() {
                    let n = self.node_mut(id)?;
                    n.local_transform = t.compose(&n.local_transform);
                }
                Ok(true)
            }
            _ => Ok(false),
        }
    }
}
