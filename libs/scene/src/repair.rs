// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! Shared targets are assessed before copy-on-write; unique targets repair in place.
use crate::{LeafPayload, NodeKind, Scene, mesh_health::sound, mesh_targets::MeshTarget};
use sc_mesh_core::IndexedMesh;
use sc_mesh_core::indexed_mesh::{MeshFix, RepairAssessment, RepairPasses, RepairRefusal, assess_repair};
use std::sync::Arc;
#[derive(Clone, Debug, PartialEq)]
pub struct SceneRepairOutcome {
    pub target: MeshTarget,
    pub fixes: Vec<MeshFix>,
    pub refusal: Option<RepairRefusal>,
    pub edge_manifold_after: bool,
}
impl Scene {
    pub fn repair_meshes(&mut self, passes: RepairPasses) -> Vec<SceneRepairOutcome> {
        let pending = self.mesh_targets();
        let mut outcomes = Vec::with_capacity(pending.len());
        // Targets that share one mesh (Fill plate copies, and the part they
        // copy, which a project keeps as a mesh resource) are repaired once
        // and keep sharing the result. Copy-on-write per leaf gave every
        // copy its own repaired mesh: support generation no longer knew them
        // for copies and planned each one again (a filled plate of Benchies:
        // nine plans, a different set of supports on each copy), and the same
        // mesh was repaired once per copy. Repair is deterministic, so each
        // leaf gets exactly the bytes and report it got repaired on its own.
        let mut repaired: Vec<(Arc<IndexedMesh>, Arc<IndexedMesh>, SceneRepairOutcome)> = Vec::new();
        for target in pending {
            if let Some(arc) = self.target_arc_mut(target)
                && let Some((_, after, outcome)) = repaired.iter().find(|(before, _, _)| Arc::ptr_eq(before, arc))
            {
                *arc = Arc::clone(after);
                outcomes.push(SceneRepairOutcome { target, ..outcome.clone() });
                continue;
            }
            // A unique allocation needs no assessment to avoid a copy. Repair's
            // own policy preserves clean/refused bytes and supplies the same report.
            if let Some(mesh) = self.target_arc_mut(target).and_then(Arc::get_mut) {
                let report = mesh.repair(passes);
                outcomes.push(SceneRepairOutcome {
                    target,
                    fixes: report.fixes,
                    refusal: report.refusal,
                    edge_manifold_after: report.edge_manifold_after,
                });
                continue;
            }
            let before = self.target_arc_mut(target).map(|arc| Arc::clone(arc));
            let Some(mesh) = self.target_mesh(target) else {
                continue;
            };
            let mut outcome = SceneRepairOutcome {
                target,
                fixes: vec![],
                refusal: None,
                edge_manifold_after: false,
            };
            match assess_repair(mesh, passes) {
                RepairAssessment::Clean => outcome.edge_manifold_after = sound(mesh),
                RepairAssessment::Refused(r) => {
                    outcome.edge_manifold_after = sound(mesh);
                    outcome.refusal = Some(r);
                }
                RepairAssessment::Work => {
                    if let Some(m) = self.target_mesh_mut(target) {
                        let r = m.repair(passes);
                        outcome.fixes = r.fixes;
                        outcome.refusal = r.refusal;
                        outcome.edge_manifold_after = r.edge_manifold_after;
                    }
                }
            }
            if let Some(before) = before
                && let Some(after) = self.target_arc_mut(target)
            {
                repaired.push((before, Arc::clone(after), outcome.clone()));
            }
            outcomes.push(outcome);
        }
        outcomes
    }

    /// The shared mesh a target holds: a resource's, or a leaf's own.
    fn target_arc_mut(&mut self, target: MeshTarget) -> Option<&mut Arc<IndexedMesh>> {
        match target {
            MeshTarget::Resource(id) => self.meshes.get_mut(id.index()).and_then(Option::as_mut),
            MeshTarget::InlineLeaf(id) => match &mut self.nodes.get_mut(id.index())?.as_mut()?.kind {
                NodeKind::Leaf(LeafPayload::Mesh(arc)) => Some(arc),
                _ => None,
            },
        }
    }
}
