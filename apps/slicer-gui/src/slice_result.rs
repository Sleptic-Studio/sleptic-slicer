// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! The slice the document holds, and whether pressing Slice again would
//! change it: nothing held (slice), the same inputs (nothing to do), or
//! different ones (re-slicing replaces it, after confirming).
use sc_print_primitives::{AaLevel, MaterialId, PositiveFiniteMm, PrinterId};
use sc_sl1cer::contour::ContourStack;
use sc_sl1cer::profile::{LayerSchedule, SliceProfile};

use crate::scene_document::Revision;

/// What a slice was made from. No first-layer height means the resin's
/// layer height; `geometry` marks the scene as it was.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SliceParams {
    pub printer: PrinterId,
    pub resin: MaterialId,
    pub first_layer_height: Option<PositiveFiniteMm>,
    pub aa_level: AaLevel,
    pub geometry: Revision,
}

impl SliceParams {
    /// Everything a slice is made from except the geometry, which the
    /// document's edit history judges.
    fn choice(&self) -> (&PrinterId, &MaterialId, Option<PositiveFiniteMm>, AaLevel) {
        (&self.printer, &self.resin, self.first_layer_height, self.aa_level)
    }
}

/// A slice the document holds.
#[derive(Clone, Debug)]
pub(crate) struct SliceResult {
    /// The plate's joined contours in world coordinates (saving, the layer
    /// view).
    /// Shared by every holder (the plate's result, the held slice, saving
    /// and export): a 306-part stack's contours took 7 GB, and each copy
    /// another 7.
    pub merged: std::sync::Arc<ContourStack>,
    /// Its layers; saving compares them with what slicing now would give.
    pub schedule: LayerSchedule,
    /// The inputs' fingerprint, saved so reopening can tell whether the
    /// slices still fit.
    pub token: String,
    pub params: SliceParams,
    /// The profile it was really made with. Export uses this one, since the
    /// profiles on disk may have changed since.
    pub profile: SliceProfile,
}

impl Drop for SliceResult {
    /// The last holder of the contours frees them on a thread of their own:
    /// a 306-part stack's 2.3 million polygons took seconds to free, and the
    /// window froze for them whenever a new slice (or project) replaced one.
    fn drop(&mut self) {
        let empty = std::sync::Arc::new(ContourStack::new_unchecked(Vec::new()));
        let merged = std::mem::replace(&mut self.merged, empty);
        if std::sync::Arc::strong_count(&merged) == 1 && !merged.is_empty() {
            release_off_thread(merged);
        }
    }
}

/// Drops `value` on a new thread (on this one if none can be started).
pub(crate) fn release_off_thread<T: Send + 'static>(value: T) {
    let handle = std::thread::Builder::new()
        .name("release".into())
        .spawn(move || drop(value));
    #[cfg(test)]
    if let Ok(handle) = handle {
        RELEASES.with(|released| released.borrow_mut().push(handle));
    }
    #[cfg(not(test))]
    let _ = handle;
}

#[cfg(test)]
thread_local! {
    /// The threads [`release_off_thread`] started on this (test) thread.
    pub(crate) static RELEASES: std::cell::RefCell<Vec<std::thread::JoinHandle<()>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// What pressing Slice should do about the slice held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SliceAgain {
    FirstSlice,
    Unchanged,
    Changed,
}

impl SliceAgain {
    /// `geometry_changed` comes from the document's edit history (asked
    /// only when a slice is held); the other inputs are compared here.
    pub(crate) fn compare(held: Option<&SliceParams>, now: &SliceParams, geometry_changed: bool) -> SliceAgain {
        match held {
            None => SliceAgain::FirstSlice,
            Some(before) if before.choice() == now.choice() && !geometry_changed => SliceAgain::Unchanged,
            Some(_) => SliceAgain::Changed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held() -> SliceParams {
        SliceParams {
            printer: PrinterId::new("elegoo-saturn-4-ultra").unwrap(),
            resin: MaterialId::new("standard-405").unwrap(),
            first_layer_height: Some(PositiveFiniteMm::new(0.05).unwrap()),
            aa_level: AaLevel::Off,
            geometry: Revision::with_head(Some(7)),
        }
    }

    #[test]
    fn nothing_held_slices_and_identical_inputs_do_nothing() {
        assert_eq!(SliceAgain::compare(None, &held(), true), SliceAgain::FirstSlice);
        assert_eq!(SliceAgain::compare(Some(&held()), &held(), false), SliceAgain::Unchanged);
        assert_eq!(SliceAgain::compare(Some(&held()), &held(), true), SliceAgain::Changed);
    }

    #[test]
    fn any_changed_input_means_a_new_slice() {
        let changes = [
            SliceParams { printer: PrinterId::new("anycubic-photon-mono-x").unwrap(), ..held() },
            SliceParams { resin: MaterialId::new("abs-like-405").unwrap(), ..held() },
            SliceParams { first_layer_height: None, ..held() },
            SliceParams { first_layer_height: Some(PositiveFiniteMm::new(0.1).unwrap()), ..held() },
            SliceParams { aa_level: AaLevel::X4, ..held() },
        ];
        for current in changes {
            assert_eq!(SliceAgain::compare(Some(&held()), &current, false), SliceAgain::Changed, "{current:?}");
        }
        // The geometry marker itself is the document's business, not this one's.
        let edited = SliceParams { geometry: Revision::with_head(Some(9)), ..held() };
        assert_eq!(SliceAgain::compare(Some(&held()), &edited, false), SliceAgain::Unchanged);
    }
}
