// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
use crate::{contour::{ContourLayer, ContourStack}, error::*, profile::SliceProfile, section::section};
use rayon::prelude::*;
use sc_mesh_core::{IndexedMesh, indexed_mesh::MeshTopology};
use sc_scene::{NodeId, NodeKind, Scene, bake_leaf_into, bake_leaf_to_world};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, Ordering},
};
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);
impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed)
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}
/// Layers sliced so far out of all parts' layers. Each report's count is
/// one no other report gave, and the last reaches the total; a run of a
/// part's empty layers is reported once, at its top.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SliceProgress {
    pub completed: u32,
    pub total: u32,
}
impl SliceProgress {
    pub fn fraction(&self) -> f32 {
        if self.total == 0 {
            0.
        } else {
            self.completed as f32 / self.total as f32
        }
    }
}
#[derive(Debug)]
pub enum SliceOutcome<T> {
    Completed(T),
    Cancelled,
}
#[derive(Debug, Clone)]
pub struct LeafSlices {
    leaf: NodeId,
    leaf_name: Option<String>,
    stack: ContourStack,
    tolerant: bool,
    discarded_fragments: usize,
}
impl LeafSlices {
    pub fn leaf(&self) -> NodeId {
        self.leaf
    }
    pub fn leaf_name(&self) -> Option<&str> {
        self.leaf_name.as_deref()
    }
    pub fn stack(&self) -> &ContourStack {
        &self.stack
    }
    pub fn into_stack(self) -> ContourStack {
        self.stack
    }
    pub fn tolerant(&self) -> bool {
        self.tolerant
    }
    pub fn dropped_fragments(&self) -> usize {
        self.discarded_fragments
    }
    pub fn discarded_fragments(&self) -> usize {
        self.discarded_fragments
    }
}
pub fn sliceable_leaves(scene: &Scene) -> Result<Vec<NodeId>, SliceSceneError> {
    fn visit(s: &Scene, id: NodeId, out: &mut Vec<NodeId>) -> Result<(), SliceSceneError> {
        if let Some(n) = s.node(id) {
            match &n.kind {
                NodeKind::Leaf(_) => out.push(id),
                NodeKind::Group { children } => {
                    for &c in children {
                        visit(s, c, out)?
                    }
                }
                NodeKind::Csg { .. } => {
                    return Err(SliceSceneError::CsgNotYetSupported { node_id: id });
                }
                NodeKind::Reference { .. } => {
                    return Err(SliceSceneError::SubtreeReferenceNotYetSupported { node_id: id });
                }
            }
        }
        Ok(())
    }
    let mut out = vec![];
    for &id in scene.roots() {
        visit(scene, id, &mut out)?
    }
    if out.is_empty() {
        Err(SliceSceneError::EmptyScene)
    } else {
        Ok(out)
    }
}
/// The checks on a mesh's faces and, when it is edge manifold, its
/// topology: no topology means it is sliced tolerantly. Both depend on the
/// faces and the vertex count only, never on where the vertices are.
type FacesVerdict = Result<Option<Arc<MeshTopology>>, SliceError>;
/// A verdict shared by copies: refused or not, the topology if any.
type SharedVerdict = Result<Option<Arc<MeshTopology>>, ()>;
fn validate_vertices(mesh: &IndexedMesh) -> Result<(), SliceError> {
    mesh.validate_vertices()
        .map_err(|errors| SliceError::VerticesValidationFailed { errors })
}
fn validate_faces(mesh: &IndexedMesh, allow: bool) -> FacesVerdict {
    let faces = mesh
        .validated_faces()
        .map_err(|errors| SliceError::FacesValidationFailed { errors })?;
    match faces.validated_edge_manifold() {
        Ok(v) => Ok(Some(Arc::new(MeshTopology::from_edge_manifold(&v)))),
        Err(_) if allow => Ok(None),
        Err(errors) => Err(SliceError::ManifoldCheckFailed { errors }),
    }
}
#[cfg(test)]
thread_local! {
    /// Meshes whose faces were checked on this thread.
    pub(crate) static FACE_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
/// One part's working storage, kept for the next part: each part took
/// several fresh megabytes from the system (its baked copy, every face's
/// layers, every layer's faces) and gave them back, and with thousands of
/// parts on all cores that churn kept the threads from scaling.
#[derive(Default)]
struct Scratch {
    mesh: Option<IndexedMesh>,
    ranges: Vec<(usize, usize)>,
    counts: Vec<usize>,
    cursor: Vec<usize>,
    indices: Vec<usize>,
}
/// The scratches of one slicing call, taken and given back part by part.
#[derive(Default)]
struct Scratches(std::sync::Mutex<Vec<Scratch>>);
impl Scratches {
    fn take(&self) -> Scratch {
        self.0.lock().ok().and_then(|mut kept| kept.pop()).unwrap_or_else(|| {
            #[cfg(test)]
            SCRATCHES_MADE.with(|n| n.set(n.get() + 1));
            Scratch::default()
        })
    }
    fn give_back(&self, scratch: Scratch) {
        if let Ok(mut kept) = self.0.lock() {
            kept.push(scratch);
        }
    }
}
#[cfg(test)]
thread_local! {
    /// Scratches made on this thread.
    pub(crate) static SCRATCHES_MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
#[allow(clippy::too_many_arguments)]
fn run(
    mesh: &IndexedMesh,
    profile: &SliceProfile,
    topology: Option<&MeshTopology>,
    cancel: &CancelToken,
    completed: &AtomicU32,
    total: u32,
    progress: &(impl Fn(SliceProgress) + Sync),
    scratch: &mut Scratch,
) -> Result<Option<(ContourStack, usize)>, SliceError> {
    let tolerant = topology.is_none();
    if tolerant {
        for v in &mesh.vertices {
            for axis in 0..2 {
                let value = v[axis] as f64 * 100000.;
                if value.abs() >= (1u64 << 61) as f64 {
                    return Err(SliceError::TolerantCoordinateOutOfRange);
                }
            }
        }
    }
    let zs: Vec<_> = profile.schedule().iter_z().collect();
    let Scratch { ranges, counts, cursor, indices, .. } = scratch;
    counts.clear();
    counts.resize(zs.len() + 1, 0);
    ranges.clear();
    ranges.extend(mesh.faces.iter().map(|f| {
            let z = f.vertices.map(|i| mesh.vertices[usize::from(i)][2] as f64);
            let lo = z.into_iter().fold(f64::INFINITY, f64::min) - 1e-6;
            let hi = z.into_iter().fold(f64::NEG_INFINITY, f64::max) + 1e-6;
            let a = zs.partition_point(|&z| z < lo);
            let b = zs.partition_point(|&z| z <= hi);
            for c in &mut counts[a + 1..b + 1] {
                *c += 1
            }
            (a, b)
        }));
    for i in 1..counts.len() {
        counts[i] += counts[i - 1]
    }
    cursor.clear();
    cursor.extend_from_slice(&counts[..zs.len()]);
    indices.clear();
    indices.resize(*counts.last().unwrap(), 0);
    for (fi, &(a, b)) in ranges.iter().enumerate() {
        for c in &mut cursor[a..b] {
            indices[*c] = fi;
            *c += 1
        }
    }
    let (counts, indices) = (&*counts, &*indices);
    // Only the layers from the part's lowest face to its highest are sliced
    // one by one; the layers outside are empty, made directly and counted
    // in one go. A 306-part stack has 4,910 layers and 2,453 parts, mostly
    // short supports: 12 million layer jobs, nearly all empty, each counted
    // on one counter all cores shared, which kept the cores from scaling.
    let reached = |i: usize| counts[i] < counts[i + 1];
    let first = (0..zs.len()).find(|&i| reached(i)).unwrap_or(zs.len());
    let end = (first..zs.len()).rev().find(|&i| reached(i)).map_or(first, |i| i + 1);
    let outside = (zs.len() - (end - first)) as u32;
    if outside > 0 {
        let done = completed
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                Some(n.saturating_add(outside))
            })
            .unwrap()
            .saturating_add(outside)
            .min(total);
        progress(SliceProgress {
            completed: done,
            total,
        });
    }
    let empty = |z: f64| Ok(Some((ContourLayer::new(z, Vec::new()), 0)));
    let below = zs[..first].iter().map(|&z| empty(z));
    let above = zs[end..].iter().map(|&z| empty(z));
    let within: Vec<_> = zs[first..end]
        .par_iter()
        .enumerate()
        .map(|(k, &z)| {
            let i = first + k;
            if cancel.is_cancelled() {
                return Ok(None);
            }
            let faces = &indices[counts[i]..counts[i + 1]];
            // A layer no face reaches is empty, exactly what slicing it gives
            // (`section` of no faces, proven in its tests): made directly.
            // A support is a sliver of the print's height, and each was sliced
            // at every layer of it: 46 s of a 2,746-layer plate's 840 supports
            // (the maintainer: slicing large models sometimes never finished).
            let result = if faces.is_empty() {
                (ContourLayer::new(z, Vec::new()), 0)
            } else {
                section(mesh, faces, z, topology, tolerant)?
            };
            let done = completed
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                    Some(n.saturating_add(1))
                })
                .unwrap()
                .saturating_add(1)
                .min(total);
            progress(SliceProgress {
                completed: done,
                total,
            });
            Ok(Some(result))
        })
        .collect();
    let mut layers = Vec::with_capacity(zs.len());
    let mut discarded = 0;
    for result in below.chain(within).chain(above) {
        let Some((layer, count)) = result? else {
            return Ok(None);
        };
        layers.push(layer);
        discarded += count;
    }
    let stack = (ContourStack::new_unchecked(layers), discarded);
    Ok((!cancel.is_cancelled()).then_some(stack))
}
fn selected(scene: &Scene, id: NodeId) -> Result<(), SliceError> {
    match &scene
        .node(id)
        .ok_or(SliceError::NodeNotFound { node_id: id })?
        .kind
    {
        NodeKind::Leaf(_) => Ok(()),
        NodeKind::Group { .. } => Err(SliceError::NotALeaf { node_id: id }),
        NodeKind::Csg { .. } => Err(SliceError::CsgNotYetSupported { node_id: id }),
        NodeKind::Reference { .. } => {
            Err(SliceError::SubtreeReferenceNotYetSupported { node_id: id })
        }
    }
}
pub fn slice_leaf(
    scene: &Scene,
    leaf: NodeId,
    profile: &SliceProfile,
) -> Result<ContourStack, SliceError> {
    selected(scene, leaf)?;
    let mesh =
        bake_leaf_to_world(scene, leaf).map_err(|source| SliceError::BakeFailed { source })?;
    validate_vertices(&mesh)?;
    let topology = validate_faces(&mesh, false)?;
    Ok(run(
        &mesh,
        profile,
        topology.as_deref(),
        &CancelToken::new(),
        &AtomicU32::new(0),
        profile.schedule().total_layers(),
        &|_| {},
        &mut Scratch::default(),
    )?
    .unwrap()
    .0)
}
pub fn slice_scene(
    scene: &Scene,
    profile: &SliceProfile,
) -> Result<Vec<LeafSlices>, SliceSceneError> {
    match slice_scene_with_fallback(scene, profile, &CancelToken::new(), |_| {}, false)? {
        SliceOutcome::Completed(v) => Ok(v),
        SliceOutcome::Cancelled => unreachable!(),
    }
}
pub fn slice_scene_with_fallback(
    scene: &Scene,
    profile: &SliceProfile,
    cancel: &CancelToken,
    progress: impl Fn(SliceProgress) + Sync,
    allow: bool,
) -> Result<SliceOutcome<Vec<LeafSlices>>, SliceSceneError> {
    let ids = sliceable_leaves(scene)?;
    slice_leaves_with_fallback(scene, &ids, profile, cancel, progress, allow)
}

/// [`slice_scene_with_fallback`] for the leaves `ids` of `scene` only, in
/// that order: each leaf is sliced exactly as there (its own bake,
/// validation and tolerant retry), so a caller that keeps an unchanged
/// leaf's slices from an earlier call can slice only the leaves that
/// changed and put the stacks back together in the scene's leaf order.
pub fn slice_leaves_with_fallback(
    scene: &Scene,
    ids: &[NodeId],
    profile: &SliceProfile,
    cancel: &CancelToken,
    progress: impl Fn(SliceProgress) + Sync,
    allow: bool,
) -> Result<SliceOutcome<Vec<LeafSlices>>, SliceSceneError> {
    let total = (ids.len() as u32).saturating_mul(profile.schedule().total_layers());
    let completed = AtomicU32::new(0);
    /// One leaf's slicing, kept until every leaf is done so the outcome is
    /// read in leaf order exactly as when they were sliced one by one.
    enum Leaf {
        /// Cancelled before the leaf began, or a bake or validation error:
        /// either ends the whole slice, whatever came before.
        Stop(Result<SliceOutcome<Vec<LeafSlices>>, SliceSceneError>),
        Invalid(LeafValidationFailure),
        /// Its own slicing's result: counts only while no leaf is invalid.
        Sliced(Result<Option<LeafSlices>, SliceSceneError>),
    }
    // R327: leaves are sliced in parallel. Support completion slices a plate
    // of several hundred support columns after every pass; one at a time,
    // each small column paid a parallel pass over every layer of the print
    // by itself.
    // Leaves that bake one mesh the same way round (copies of a part, moved
    // or turned) have the same faces, so their faces are checked and their
    // topology built once: a 306-part stack built the same Benchy's 306
    // times. A mirrored copy's faces are wound the other way.
    let faces_key = |leaf: NodeId| -> Option<(usize, bool)> {
        let mesh = scene.mesh_at_leaf(leaf).ok()?;
        let mirrored = scene.world_transform_of(leaf).ok()?.determinant() < 0.;
        Some((mesh as *const IndexedMesh as usize, mirrored))
    };
    let mut users: std::collections::HashMap<(usize, bool), usize> = std::collections::HashMap::new();
    for &leaf in ids {
        if let Some(key) = faces_key(leaf) {
            *users.entry(key).or_default() += 1;
        }
    }
    let shared: std::collections::HashMap<(usize, bool), std::sync::OnceLock<SharedVerdict>> = users
        .into_iter()
        .filter(|&(_, n)| n > 1)
        .map(|(key, _)| (key, std::sync::OnceLock::new()))
        .collect();
    let scratches = Scratches::default();
    let slice_leaf = |leaf: NodeId| -> Leaf {
        if cancel.is_cancelled() {
            return Leaf::Stop(Ok(SliceOutcome::Cancelled));
        }
        let leaf_name = scene
            .node(leaf)
            .and_then(|n| n.meta.as_ref())
            .and_then(|m| m.name.clone())
            .or_else(|| {
                scene
                    .mesh_at_leaf(leaf)
                    .ok()
                    .and_then(|m| m.meta.as_ref())
                    .and_then(|m| m.name.clone())
            });
        let fail = |error| SliceSceneError::LeafSlicingFailed {
            leaf,
            leaf_name: leaf_name.clone(),
            error,
        };
        let mut scratch = scratches.take();
        let mut mesh = scratch.mesh.take().unwrap_or_else(|| IndexedMesh::new(None, Vec::new(), Vec::new()));
        if let Err(source) = bake_leaf_into(scene, leaf, &mut mesh) {
            return Leaf::Stop(Err(fail(SliceError::BakeFailed { source })));
        }
        let checked = validate_vertices(&mesh).and_then(|()| {
            let check = || {
                #[cfg(test)]
                FACE_CHECKS.with(|n| n.set(n.get() + 1));
                validate_faces(&mesh, allow)
            };
            match faces_key(leaf).and_then(|key| shared.get(&key)) {
                // A refused mesh is checked again for its own errors (rare).
                Some(once) => match once.get_or_init(|| check().map_err(|_| ())) {
                    Ok(topology) => Ok(topology.clone()),
                    Err(()) => check(),
                },
                None => check(),
            }
        });
        let topology = match checked {
            Ok(t) => t,
            Err(error) => {
                let geometry = match error {
                    SliceError::VerticesValidationFailed { errors } => {
                        InvalidLeafGeometry::Vertices(errors)
                    }
                    SliceError::FacesValidationFailed { errors } => {
                        InvalidLeafGeometry::Faces(errors)
                    }
                    SliceError::ManifoldCheckFailed { errors } => {
                        InvalidLeafGeometry::Manifold(errors)
                    }
                    _ => return Leaf::Stop(Err(fail(error))),
                };
                return Leaf::Invalid(LeafValidationFailure {
                    leaf,
                    leaf_name,
                    geometry,
                });
            }
        };
        let mut tolerant = topology.is_none();
        let attempt = run(
            &mesh,
            profile,
            topology.as_deref(),
            cancel,
            &completed,
            total,
            &progress,
            &mut scratch,
        );
        let result = match attempt {
            Err(SliceError::NonManifoldDuringStitching { .. }) if allow => {
                tolerant = true;
                run(&mesh, profile, None, cancel, &completed, total, &progress, &mut scratch)
            }
            r => r,
        };
        scratch.mesh = Some(mesh);
        scratches.give_back(scratch);
        Leaf::Sliced(result.map_err(fail).map(|r| {
            r.map(|(stack, discarded_fragments)| LeafSlices {
                leaf,
                leaf_name,
                stack,
                tolerant,
                discarded_fragments,
            })
        }))
    };
    let leaves: Vec<Leaf> = ids.par_iter().map(|&leaf| slice_leaf(leaf)).collect();
    let mut output = Vec::with_capacity(leaves.len());
    let mut failures = vec![];
    for leaf in leaves {
        match leaf {
            Leaf::Stop(outcome) => return outcome,
            Leaf::Invalid(failure) => failures.push(failure),
            Leaf::Sliced(_) if !failures.is_empty() => {}
            Leaf::Sliced(result) => match result? {
                Some(slices) => output.push(slices),
                None => return Ok(SliceOutcome::Cancelled),
            },
        }
    }
    if failures.is_empty() {
        Ok(SliceOutcome::Completed(output))
    } else {
        Err(SliceSceneError::LeavesValidationFailed(failures))
    }
}
