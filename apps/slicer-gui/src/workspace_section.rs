// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0

//! Each workspace section enables a fixed set of editing operations.

use crate::WorkspaceSection;

const LAYOUT: u8 = 1;
const HISTORY: u8 = 2;
const REPAIR: u8 = 4;
const CLIP: u8 = 8;

fn permitted(section: WorkspaceSection, operation: u8) -> bool {
    let permissions = match section {
        WorkspaceSection::Prepare => HISTORY | REPAIR,
        WorkspaceSection::Transform => LAYOUT | HISTORY,
        WorkspaceSection::Slice => CLIP,
    };
    permissions & operation != 0
}

pub(crate) fn layout_tools_allowed_in(section: WorkspaceSection) -> bool {
    permitted(section, LAYOUT)
}

pub(crate) fn undo_allowed_in(section: WorkspaceSection) -> bool {
    permitted(section, HISTORY)
}

pub(crate) fn repair_allowed_in(section: WorkspaceSection) -> bool {
    permitted(section, REPAIR)
}

pub(crate) fn cut_height_for(section: WorkspaceSection, layer_top_z: Option<f64>) -> Option<f32> {
    permitted(section, CLIP)
        .then_some(layer_top_z)
        .flatten()
        .map(|height| height as f32)
}

/// Which slice images a repaint must keep up to date with the shown layer:
/// the 3D cut face only while the 3D view is up, the 2D layer path and its
/// overlay only while the 2D layer view or the simulation is. Building both
/// on every layer step made scrolling a 306-part stack take ~0.4 s a layer
/// in 2D and ~0.2 s in 3D (each view paid for the other's hidden image).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ShownCut {
    pub(crate) face: bool,
    pub(crate) layer_image: bool,
}

pub(crate) fn shown_cut(section: WorkspaceSection, preview_3d: bool) -> ShownCut {
    if section != WorkspaceSection::Slice {
        return ShownCut { face: true, layer_image: false };
    }
    ShownCut { face: preview_3d, layer_image: !preview_3d }
}

#[cfg(test)]
#[path = "tests_workspace_section.rs"]
mod tests_workspace_section;
