// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0

//! Streaming diagnostics over the exact corrected export rasters. Empty space is
//! 6-connected in the stack (4-connected in XY); only adjacent span planes are held.
use crate::islands::Spans;
use crate::{Island, LayerAnalysis};
use sc_sl1cer::{contour::ContourStack, profile::SliceProfile, raster::rle::LayerRaster};

#[cfg(test)]
thread_local! {
    /// Working rows the thin-wall check made.
    pub(crate) static THIN_BUFFERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Spans looked at to place new pockets' contacts.
    pub(crate) static CONTACT_SPANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Reserved semantic colours: errors block a reliable print; warnings need review.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}
/// Stable grouping order shared by the frontends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RiskKind {
    UnsupportedIsland,
    SuctionCup,
    TrappedCavity,
    ThinWall,
    LargePeelArea,
    OutOfBounds,
    Overlap,
}
impl RiskKind {
    pub fn title(self) -> &'static str {
        match self {
            Self::UnsupportedIsland => "Unsupported islands",
            Self::SuctionCup => "Suction cups",
            Self::TrappedCavity => "Trapped resin cavities",
            Self::ThinWall => "Thin walls / features",
            Self::LargePeelArea => "Large peel area",
            Self::OutOfBounds => "Outside build volume",
            Self::Overlap => "Overlapping models",
        }
    }
    pub fn explanation(self) -> &'static str {
        match self {
            Self::UnsupportedIsland => "This region has no contact with the layer below.",
            Self::SuctionCup => {
                "An enclosed void starts above a sealed floor and can pull a vacuum during peeling."
            }
            Self::TrappedCavity => {
                "This void has no connection to the outside anywhere in the layer stack."
            }
            Self::ThinWall => {
                "Material disappears under minimum-feature erosion and reconstruction."
            }
            Self::LargePeelArea => {
                "Lit area exceeds the peel limit or changes abruptly from the previous layer."
            }
            Self::OutOfBounds => "Model geometry extends beyond the printer's build envelope.",
            Self::Overlap => "Separate model volumes intersect.",
        }
    }
    pub fn fix(self) -> &'static str {
        match self {
            Self::UnsupportedIsland => "Add supports.",
            Self::SuctionCup | Self::TrappedCavity => "Add drain / vent holes.",
            Self::ThinWall => "Thicken the feature or lower the minimum after calibration.",
            Self::LargePeelArea => "Tilt the model or reduce the cross-section.",
            Self::OutOfBounds => "Move or scale the model inside the build volume.",
            Self::Overlap => "Arrange the models apart.",
        }
    }
}
/// A localized diagnostic; indices are zero-based, positions are world XY mm.
#[derive(Clone, Debug, PartialEq)]
pub struct PrintRisk {
    pub kind: RiskKind,
    pub severity: Severity,
    pub first_layer: usize,
    pub last_layer: usize,
    pub position_mm: (f64, f64),
    /// Half-open image-pixel rectangle, image Y points down.
    pub bounds_px: [u32; 4],
    /// Worst measured layer for navigation (e.g. maximum peel spike).
    pub worst_layer: usize,
    pub measured: f64,
}
impl PrintRisk {
    pub(crate) fn island(i: &Island, p: &SliceProfile) -> Self {
        let x = i.contact_px.0.floor() as u32;
        let y = p.pixel_map().pixel_resolution().y() - 1 - i.contact_px.1.floor() as u32;
        let mut r = Self::new(
            RiskKind::UnsupportedIsland,
            i.layer,
            [x, y, x + 1, y + 1],
            p,
        );
        r.measured = i.area_mm2;
        r
    }
    pub fn new(kind: RiskKind, layer: usize, bounds: [u32; 4], p: &SliceProfile) -> Self {
        let map = p.pixel_map();
        let centre = map.pixel_to_mm((
            (f64::from(bounds[0]) + f64::from(bounds[2])) / 2.0,
            f64::from(map.pixel_resolution().y())
                - (f64::from(bounds[1]) + f64::from(bounds[3])) / 2.0,
        ));
        Self {
            kind,
            severity: if matches!(
                kind,
                RiskKind::UnsupportedIsland | RiskKind::OutOfBounds | RiskKind::Overlap
            ) {
                Severity::Error
            } else {
                Severity::Warning
            },
            first_layer: layer,
            last_layer: layer,
            worst_layer: layer,
            position_mm: (centre.x, centre.y),
            bounds_px: bounds,
            measured: 0.0,
        }
    }
    /// Plain-text report row, shared by command-line and diagnostic tooling.
    pub fn summary(&self) -> String {
        format!(
            "{:?}: {} | layers {}-{} | ({:.2}, {:.2}) mm | {} Fix: {}",
            self.severity,
            self.kind.title(),
            self.first_layer + 1,
            self.last_layer + 1,
            self.position_mm.0,
            self.position_mm.1,
            self.kind.explanation(),
            self.kind.fix()
        )
    }
}
/// Physical thresholds; defaults deliberately leave ordinary small cubes clean.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RiskSettings {
    pub minimum_feature_mm: f64,
    pub peel_area_mm2: f64,
    pub peel_change_mm2: f64,
    /// Enclosed voids smaller than this (mm^3) are not reported as suction
    /// cups or trapped cavities. Sub-millimetre pockets where a support tip
    /// meets the hull, or where tree branches cross, hold no meaningful resin
    /// and cannot pull a vacuum; reporting them buried the real warnings
    /// (a supported Benchy listed 44 "suction cups", tree supports 200).
    pub minimum_void_mm3: f64,
}
impl Default for RiskSettings {
    fn default() -> Self {
        Self {
            minimum_feature_mm: 0.3,
            peel_area_mm2: 2000.0,
            peel_change_mm2: 500.0,
            minimum_void_mm3: 1.0,
        }
    }
}
/// Volume, islands and risks from a single rasterization pass.
pub fn analyze_layers_with_settings(
    stack: &ContourStack,
    profile: &SliceProfile,
    settings: RiskSettings,
) -> LayerAnalysis {
    crate::islands::analyze_with(stack, profile, Some(settings), false)
}

type Span = (u32, u32, u32);
#[derive(Clone)]
struct Void {
    parent: usize,
    outside: bool,
    cups: Vec<usize>,
    contact: (f64, f64),
    first: usize,
    last: usize,
    bounds: [u32; 4],
    /// Enclosed volume so far, in pixel-layers (empty pixels summed over layers).
    pixels: u64,
}
/// What the risk scan needs from one layer on its own (no other layer): its
/// empty spans, each span's group within the layer (the root of the spans it
/// touches), the thin-feature spans and the lit bounds. Made for a batch of
/// layers at once ([`crate::islands`]); one layer at a time this was most of
/// a large plate's analysis (19 s of a 2,746-layer one, the maintainer:
/// slicing large models sometimes never finished).
pub(crate) struct RiskLayer {
    empty: Vec<Span>,
    roots: Vec<usize>,
    thin: Vec<Span>,
    bounds: [u32; 4],
    w: u32,
    h: u32,
}

impl RiskLayer {
    /// `lit` is the layer's spans (`Spans::from_raster(r)`), which the
    /// island scan has already made.
    pub(crate) fn of(r: &LayerRaster, lit: &Spans, profile: &SliceProfile, settings: &RiskSettings) -> Self {
        let w = r.width();
        let h = r.height();
        // Complement spans cover empty rows too, so narrow side drains connect
        // to the same exterior component instead of being mistaken for cavities.
        // At most one more empty span a row than lit ones: sized once (grown
        // a doubling at a time, a layer's spans queued threads on the heap).
        let mut empty = Vec::with_capacity(lit.spans.len() + h as usize);
        // The occupied rows in order, walked alongside (each row was
        // searched for).
        let mut occupied = lit.rows.iter().peekable();
        for y in 0..h {
            let row: &[(u32, u32, u32)] = match occupied.peek() {
                Some(&&(r, start, end)) if r == y => {
                    occupied.next();
                    &lit.spans[start..end]
                }
                _ => &[],
            };
            let mut x = 0;
            for &(_, a, b) in row {
                if a > x {
                    empty.push((y, x, a));
                }
                x = x.max(b);
            }
            if x < w {
                empty.push((y, x, w));
            }
        }
        let mut parents = PARENTS.with(|p| p.take());
        parents.clear();
        parents.extend(0..empty.len());
        // The root, every node on the way pointed straight at it (as the
        // recursive version did): roots depend on the unions only.
        fn find(p: &mut [usize], i: usize) -> usize {
            let mut root = i;
            while p[root] != root {
                root = p[root];
            }
            let mut at = i;
            while p[at] != root {
                let up = p[at];
                p[at] = root;
                at = up;
            }
            root
        }
        let mut prev_start = 0;
        let mut start = 0;
        while start < empty.len() {
            let y = empty[start].0;
            let mut end = start + 1;
            while end < empty.len() && empty[end].0 == y {
                end += 1;
            }
            if start > 0 && empty[prev_start].0 + 1 == y {
                let (mut a, mut b) = (prev_start, start);
                while a < start && b < end {
                    let x = empty[a];
                    let z = empty[b];
                    if x.1 < z.2 && z.1 < x.2 {
                        let ra = find(&mut parents, a);
                        let rb = find(&mut parents, b);
                        parents[rb] = ra;
                    }
                    if x.2 < z.2 {
                        a += 1;
                    } else {
                        b += 1;
                    }
                }
            }
            prev_start = start;
            start = end;
        }
        // Each span's root: the same whenever it is looked up (finding
        // only shortens the paths, never changes a root).
        let roots: Vec<usize> = (0..empty.len()).map(|i| find(&mut parents, i)).collect();
        PARENTS.with(|p| p.set(parents));
        let bounds = lit
            .spans
            .iter()
            .fold([u32::MAX, u32::MAX, 0, 0], |b, &(y, a, z)| {
                bounds_union(b, [a, h - y - 1, z, h - y])
            });
        let v = profile.build_volume();
        let rx = ((settings.minimum_feature_mm * f64::from(w) / v.x_mm() / 2.0).floor() as u32).min(w);
        let ry = ((settings.minimum_feature_mm * f64::from(h) / v.y_mm() / 2.0).floor() as u32).min(h);
        let thin = if rx > 0 || ry > 0 { thin_spans(lit, rx, ry) } else { Vec::new() };
        Self { empty, roots, thin, bounds, w, h }
    }
}

pub(crate) struct RiskScanner {
    profile: SliceProfile,
    settings: RiskSettings,
    layer: usize,
    previous_area: f64,
    previous_bounds: [u32; 4],
    nodes: Vec<Void>,
    below: Vec<(Span, usize)>,
    report: Vec<PrintRisk>,
    /// Working lists kept from one layer to the next (each layer's were
    /// fresh from the heap, which the other cores were using too).
    spare: ScanLists,
}

#[derive(Default)]
struct ScanLists {
    ids: Vec<usize>,
    current: Vec<(Span, usize)>,
    touched: Vec<bool>,
    members: Vec<(usize, usize)>,
    changed: Vec<usize>,
}
fn root(nodes: &mut [Void], mut i: usize) -> usize {
    while nodes[i].parent != i {
        nodes[i].parent = nodes[nodes[i].parent].parent;
        i = nodes[i].parent;
    }
    i
}
fn bounds_union(a: [u32; 4], b: [u32; 4]) -> [u32; 4] {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}
fn join(nodes: &mut [Void], a: usize, b: usize) {
    let a = root(nodes, a);
    let b = root(nodes, b);
    if a == b {
        return;
    }
    let (a, b) = (a.min(b), a.max(b));
    let other = nodes[b].clone();
    nodes[b].parent = a;
    let n = &mut nodes[a];
    n.outside |= other.outside;
    if n.outside {
        // A vented component cannot become sealed again in the already printed
        // volume. Cup measurements have been frozen in the report.
        n.cups.clear();
    } else {
        n.cups.extend(other.cups);
    }
    if other.first < n.first {
        n.contact = other.contact;
    }
    n.first = n.first.min(other.first);
    n.last = n.last.max(other.last);
    n.bounds = bounds_union(n.bounds, other.bounds);
    n.pixels += other.pixels;
}
impl RiskScanner {
    pub(crate) fn new(p: &SliceProfile, settings: RiskSettings) -> Self {
        Self {
            profile: p.clone(),
            settings,
            layer: 0,
            previous_area: 0.0,
            previous_bounds: [0; 4],
            nodes: Vec::new(),
            below: Vec::new(),
            spare: ScanLists::default(),
            report: Vec::new(),
        }
    }
    /// One layer at a time (the scan itself makes each layer's own part in
    /// parallel and calls [`RiskScanner::push_prepared`]).
    #[cfg(test)]
    pub(crate) fn push(&mut self, r: &LayerRaster, area: f64) {
        let layer = RiskLayer::of(r, &Spans::from_raster(r), &self.profile, &self.settings);
        self.push_prepared(layer, area);
    }

    /// [`RiskScanner::push`] for a layer whose own part is already made
    /// ([`RiskLayer::of`], on any thread): what links it to the layers below.
    pub(crate) fn push_prepared(&mut self, layer: RiskLayer, area: f64) {
        let RiskLayer { empty, roots, thin, bounds, w, h } = layer;
        let current_base = self.nodes.len();
        let mut ids = std::mem::take(&mut self.spare.ids);
        ids.clear();
        ids.resize(empty.len(), usize::MAX);
        let mut current = std::mem::take(&mut self.spare.current);
        current.clear();
        current.reserve(empty.len());
        for (i, &s) in empty.iter().enumerate() {
            let rt = roots[i];
            if ids[rt] == usize::MAX {
                let id = self.nodes.len();
                self.nodes.push(Void {
                    parent: id,
                    outside: false,
                    cups: Vec::new(),
                    contact: (0.0, 0.0),
                    first: usize::MAX,
                    last: 0,
                    bounds: [u32::MAX, u32::MAX, 0, 0],
                    pixels: 0,
                });
                ids[rt] = id;
            }
            let id = ids[rt];
            let n = &mut self.nodes[id];
            n.outside |= self.layer == 0 || s.0 == 0 || s.0 + 1 == h || s.1 == 0 || s.2 == w;
            current.push((s, id));
        }
        let mut touched = std::mem::take(&mut self.spare.touched);
        touched.clear();
        touched.resize(self.nodes.len() - current_base, false);
        let (mut a, mut b) = (0, 0);
        while a < current.len() && b < self.below.len() {
            let (s, id) = current[a];
            let (t, j) = self.below[b];
            if s.0 == t.0 && s.1 < t.2 && t.1 < s.2 {
                touched[id - current_base] = true;
                join(&mut self.nodes, id, j);
            }
            if (s.0, s.2) < (t.0, t.2) {
                a += 1;
            } else {
                b += 1;
            }
        }
        // Track enclosure geometry only, excluding the giant exterior rectangle.
        let mut changed = std::mem::take(&mut self.spare.changed);
        changed.clear();
        // Each enclosed span's component (by its root) and its place in the
        // layer: a component's spans in layer order, for its contact below.
        let mut members = std::mem::take(&mut self.spare.members);
        members.clear();
        for (index, &(s, id)) in current.iter().enumerate() {
            let rt = root(&mut self.nodes, id);
            if !self.nodes[rt].outside {
                members.push((rt, index));
                let n = &mut self.nodes[rt];
                if n.first == usize::MAX {
                    n.contact = (
                        (f64::from(s.1) + f64::from(s.2)) / 2.0,
                        f64::from(h - s.0) - 0.5,
                    );
                }
                if !touched[id - current_base] && self.layer > 0 && n.cups.is_empty() {
                    let index = self.report.len();
                    self.report.push(PrintRisk::new(
                        RiskKind::SuctionCup,
                        self.layer,
                        [s.1, h - s.0 - 1, s.2, h - s.0],
                        &self.profile,
                    ));
                    n.cups.push(index);
                }
                n.first = n.first.min(self.layer);
                n.last = self.layer;
                n.bounds = bounds_union(n.bounds, [s.1, h - s.0 - 1, s.2, h - s.0]);
                n.pixels += u64::from(s.2 - s.1);
                changed.push(rt);
            }
        }
        changed.sort_unstable();
        changed.dedup();
        // A component that starts on this layer takes the point of its own
        // spans nearest its box's centre, the first such span winning a tie.
        // Its spans are found from `members`: looking through every span of
        // the layer for each new component was most of a 306-part plate's
        // risk scan (tens of thousands of spans, hundreds of new pockets).
        members.sort_unstable();
        for group in members.chunk_by(|a, b| a.0 == b.0) {
            let rt = group[0].0;
            if self.nodes[rt].first == self.layer {
                let bounds = self.nodes[rt].bounds;
                let cx = (f64::from(bounds[0]) + f64::from(bounds[2])) / 2.0;
                let cy = (f64::from(bounds[1]) + f64::from(bounds[3])) / 2.0;
                let mut distance = f64::INFINITY;
                for &(_, index) in group {
                    #[cfg(test)]
                    CONTACT_SPANS.with(|n| n.set(n.get() + 1));
                    let s = current[index].0;
                    let x = (cx - 0.5).round().clamp(f64::from(s.1), f64::from(s.2 - 1)) + 0.5;
                    let y = f64::from(h - s.0) - 0.5;
                    let d = (x - cx).powi(2) + (y - cy).powi(2);
                    if d < distance {
                        distance = d;
                        self.nodes[rt].contact = (x, y);
                    }
                }
            }
        }
        for rt in changed {
            let n = &self.nodes[rt];
            for &id in &n.cups {
                // Freeze cup volume when its component vents to the exterior.
                // Later exterior mergers must not promote sub-mm pockets.
                self.report[id].measured = n.pixels as f64;
                self.report[id].last_layer = n.last;
                self.report[id].bounds_px = n.bounds;
                set_contact(&mut self.report[id], n.contact, &self.profile);
            }
        }
        let below = std::mem::replace(&mut self.below, current);
        self.spare = ScanLists { ids, current: below, touched, members, changed: Vec::new() };
        if area > self.settings.peel_area_mm2
            || (self.layer > 0 && (area - self.previous_area).abs() > self.settings.peel_change_mm2)
        {
            self.add(
                RiskKind::LargePeelArea,
                if area > 0.0 {
                    bounds
                } else {
                    self.previous_bounds
                },
                area.max((area - self.previous_area).abs()),
            );
        }
        self.previous_area = area;
        if area > 0.0 {
            self.previous_bounds = bounds;
        }
        if !thin.is_empty() {
            let bounds = thin
                .iter()
                .fold([u32::MAX, u32::MAX, 0, 0], |b, &(y, a, z)| {
                    bounds_union(b, [a, h - y - 1, z, h - y])
                });
            self.add(RiskKind::ThinWall, bounds, self.settings.minimum_feature_mm);
        }
        self.layer += 1;
    }
    fn add(&mut self, kind: RiskKind, bounds: [u32; 4], measured: f64) {
        if let Some(r) = self
            .report
            .iter_mut()
            .rev()
            .find(|r| r.kind == kind && r.last_layer + 1 == self.layer)
        {
            r.last_layer = self.layer;
            r.bounds_px = bounds_union(r.bounds_px, bounds);
            if measured > r.measured {
                r.measured = measured;
                r.worst_layer = self.layer;
            }
        } else {
            let mut r = PrintRisk::new(kind, self.layer, bounds, &self.profile);
            r.measured = measured;
            self.report.push(r);
        }
    }
    pub(crate) fn finish(mut self) -> Vec<PrintRisk> {
        // Minimum reportable void, converted to pixel-layers.
        let volume = self.profile.build_volume();
        let pixels = self.profile.pixel_resolution();
        let voxel_mm3 =
            volume.x_mm() / f64::from(pixels.x()) * (volume.y_mm() / f64::from(pixels.y())) * {
                // Average slab height (the schedule may use a thicker first layer).
                let schedule = self.profile.layer_schedule();
                schedule.iter_slab_tops().last().unwrap_or(0.0)
                    / f64::from(schedule.total_layers().max(1))
            };
        let min_pixels = (self.settings.minimum_void_mm3 / voxel_mm3).ceil().max(0.0) as u64;
        let tiny: Vec<_> = self
            .report
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                (r.kind == RiskKind::SuctionCup && r.measured < min_pixels as f64).then_some(i)
            })
            .collect();
        for &(_, id) in &self.below {
            let rt = root(&mut self.nodes, id);
            self.nodes[rt].outside = true;
        }
        for i in 0..self.nodes.len() {
            if root(&mut self.nodes, i) != i {
                continue;
            }
            let n = &self.nodes[i];
            if n.first == usize::MAX {
                continue;
            }
            if n.pixels < min_pixels {
                continue;
            }
            if !n.outside {
                let mut r =
                    PrintRisk::new(RiskKind::TrappedCavity, n.first, n.bounds, &self.profile);
                r.last_layer = n.last;
                set_contact(&mut r, n.contact, &self.profile);
                self.report.push(r);
            }
        }
        // Drop the suction cups raised (eagerly, layer by layer) for voids
        // that turned out too small to matter.
        let mut index = 0;
        self.report.retain(|_| {
            let keep = tiny.binary_search(&index).is_err();
            index += 1;
            keep
        });
        for report in &mut self.report {
            if report.kind == RiskKind::SuctionCup {
                report.measured *= voxel_mm3;
            }
        }
        self.report
    }
}
/// Rectangular physical erosion followed by reconstruction. The difference
/// identifies vanishing fins and necks, rather than every ordinary wall edge.
/// The thin-wall check's working storage, kept by each thread from one
/// layer to the next (each layer's took megabytes from the heap and gave
/// them back, threads queueing for it).
#[derive(Default)]
struct ThinScratch {
    eroded_spans: Vec<(u32, u32)>,
    eroded_from: Vec<usize>,
    by_row: Vec<(usize, usize)>,
    spans: Vec<(u32, u32)>,
    next: Vec<(u32, u32)>,
    cover: Vec<(u32, u32)>,
    merged: Vec<(u32, u32)>,
}
thread_local! {
    static THIN: std::cell::Cell<Option<Box<ThinScratch>>> = const { std::cell::Cell::new(None) };
    /// The risk layer's union-find parents, kept the same way.
    static PARENTS: std::cell::Cell<Vec<usize>> = const { std::cell::Cell::new(Vec::new()) };
}
fn thin_spans(lit: &Spans, rx: u32, ry: u32) -> Vec<Span> {
    let mut scratch = THIN.with(|t| t.take()).unwrap_or_else(|| {
        #[cfg(test)]
        THIN_BUFFERS.with(|n| n.set(n.get() + 2));
        Box::default()
    });
    let thin = thin_spans_with(lit, rx, ry, &mut scratch);
    THIN.with(|t| t.set(Some(scratch)));
    thin
}
fn thin_spans_with(lit: &Spans, rx: u32, ry: u32, scratch: &mut ThinScratch) -> Vec<Span> {
    // Each row's eroded spans, end to end, and where each row's begin (rows
    // with none begin where the next one does). Two working rows are reused:
    // a new list per neighbouring row of every row was 150 million
    // allocations on a 306-part plate, the threads queueing for the heap.
    let ThinScratch { eroded_spans, eroded_from, by_row, spans, next, cover, merged } = scratch;
    let rows = lit.rows.last().map_or(0, |r| r.0 as usize + 1);
    eroded_spans.clear();
    eroded_from.clear();
    eroded_from.resize(rows + 1, 0);
    // Each row's spans by its number (none for an empty row), looked up
    // directly: a search of the occupied rows for every neighbour of every
    // row was a large part of the check.
    by_row.clear();
    by_row.resize(rows, (0, 0));
    for &(y, start, end) in &lit.rows {
        by_row[y as usize] = (start, end);
    }
    let by_row = &*by_row;
    let row_spans = |row: u32| by_row.get(row as usize).map_or(&[][..], |&(a, b)| &lit.spans[a..b]);
    let mut filled = 0;
    for &(y, start, end) in &lit.rows {
        for row in filled..=y as usize {
            eroded_from[row] = eroded_spans.len();
        }
        filled = y as usize + 1;
        spans.clear();
        spans.extend(
            lit.spans[start..end]
                .iter()
                .filter_map(|&(_, a, b)| (b - a > 2 * rx).then_some((a + rx, b.saturating_sub(rx)))),
        );
        if y < ry {
            continue;
        }
        for row in y - ry..=y + ry {
            if row == y {
                continue;
            }
            let other = row_spans(row);
            next.clear();
            let (mut a, mut b) = (0, 0);
            while a < spans.len() && b < other.len() {
                let x = spans[a];
                let z = other[b];
                let lo = x.0.max(z.1.saturating_add(rx));
                let hi = x.1.min(z.2.saturating_sub(rx));
                if lo < hi {
                    next.push((lo, hi));
                }
                if x.1 < z.2.saturating_sub(rx) {
                    a += 1;
                } else {
                    b += 1;
                }
            }
            std::mem::swap(spans, next);
            if spans.is_empty() {
                break;
            }
        }
        eroded_spans.extend_from_slice(spans);
    }
    for row in filled..=rows {
        eroded_from[row] = eroded_spans.len();
    }
    let (eroded_spans, eroded_from) = (&*eroded_spans, &*eroded_from);
    let eroded = |row: usize| &eroded_spans[eroded_from[row]..eroded_from[row + 1]];
    let mut thin = Vec::new();
    for &(y, start, end) in &lit.rows {
        cover.clear();
        merged.clear();
        for row in y.saturating_sub(ry)..=(y + ry).min(rows.saturating_sub(1) as u32) {
            for &(x, z) in eroded(row as usize) {
                cover.push((x.saturating_sub(rx), z.saturating_add(rx)));
            }
        }
        cover.sort_unstable();
        for &(lo, hi) in cover.iter() {
            if let Some(last) = merged.last_mut()
                && lo <= last.1
            {
                last.1 = last.1.max(hi);
            } else {
                merged.push((lo, hi));
            }
        }
        // Reconstruct once per occupied row, then subtract from all lit spans.
        // The old implementation rebuilt and sorted the same cover per span.
        let mut cursor = 0;
        for &(_, a, b) in &lit.spans[start..end] {
            let mut x = a;
            while cursor < merged.len() && merged[cursor].1 <= x {
                cursor += 1;
            }
            let mut i = cursor;
            while i < merged.len() && merged[i].0 < b {
                let (lo, hi) = merged[i];
                if lo > x {
                    thin.push((y, x, lo.min(b)));
                }
                x = x.max(hi).min(b);
                if x == b {
                    break;
                }
                i += 1;
            }
            if x < b {
                thin.push((y, x, b));
            }
        }
    }
    thin
}

/// Unclipped model bounds paired with its slice stack. Supports should be
/// excluded by the caller: their intentional model contacts are not collisions.
#[derive(Debug)]
pub struct PlacedModel<'a> {
    pub min_mm: [f64; 3],
    pub max_mm: [f64; 3],
    pub stack: &'a ContourStack,
}
/// Placement diagnostics use original world bounds before raster clipping and
/// polygon interiors for overlap (AABB intersection alone is insufficient).
pub fn placement_risks(models: &[PlacedModel<'_>], p: &SliceProfile) -> Vec<PrintRisk> {
    let b = p.build_volume();
    let mut out = Vec::new();
    for (i, m) in models.iter().enumerate() {
        let range = |r: &mut PrintRisk| {
            let layers = m.stack.layers();
            r.first_layer = layers
                .iter()
                .position(|l| !l.polygons().is_empty())
                .unwrap_or(0);
            r.last_layer = layers
                .iter()
                .rposition(|l| !l.polygons().is_empty())
                .unwrap_or(r.first_layer);
            r.worst_layer = r.first_layer;
        };
        if m.min_mm[0] < -b.x_mm() / 2.0 - 1e-5
            || m.max_mm[0] > b.x_mm() / 2.0 + 1e-5
            || m.min_mm[1] < -b.y_mm() / 2.0 - 1e-5
            || m.max_mm[1] > b.y_mm() / 2.0 + 1e-5
            || m.min_mm[2] < -1e-5
            || m.max_mm[2] > b.z_mm() + 1e-5
        {
            let mut r = world_risk(RiskKind::OutOfBounds, 0, m.min_mm, m.max_mm, p);
            range(&mut r);
            out.push(r);
        }
        // Every earlier model this one may touch, checked on all cores; the
        // pairs report in the same order as one after the other.
        use rayon::prelude::*;
        let collisions: Vec<PrintRisk> = models[..i]
            .par_iter()
            .filter_map(|n| {
                if (0..3).any(|a| m.min_mm[a] >= n.max_mm[a] || n.min_mm[a] >= m.max_mm[a]) {
                    return None;
                }
                let (first, last) = layers_overlapping(m.stack, n.stack)?;
                let lo = std::array::from_fn(|a| m.min_mm[a].max(n.min_mm[a]));
                let hi = std::array::from_fn(|a| m.max_mm[a].min(n.max_mm[a]));
                let mut r = world_risk(RiskKind::Overlap, first, lo, hi, p);
                r.last_layer = last;
                Some(r)
            })
            .collect();
        out.extend(collisions);
    }
    out
}

/// The first and last layer where two models' polygons overlap.
///
/// Regression (stacked Benchy plate, 2026-11-28): slicing ran for over ten
/// minutes in this check alone, and the app never finished. A scaffold
/// tray's layer is one polygon with thousands of holes, and every polygon
/// near it was tested against every one of its edges, on every layer. Each
/// polygon's and ring's bounds now rule out what cannot meet first; the
/// answer is the same.
fn layers_overlapping(m: &ContourStack, n: &ContourStack) -> Option<(usize, usize)> {
    let mut collision = None;
    for (layer, (a, b)) in m.layers().iter().zip(n.layers()).enumerate() {
        if a.polygons().is_empty() || b.polygons().is_empty() {
            continue;
        }
        let bs: Vec<_> = b.polygons().iter().map(Shape::new).collect();
        if a.polygons().iter().map(Shape::new).any(|a| bs.iter().any(|b| shapes_overlap(&a, b))) {
            collision.get_or_insert((layer, layer)).1 = layer;
        }
    }
    collision
}
fn world_risk(
    kind: RiskKind,
    layer: usize,
    lo: [f64; 3],
    hi: [f64; 3],
    p: &SliceProfile,
) -> PrintRisk {
    let map = p.pixel_map();
    let res = map.pixel_resolution();
    let project = |x: f64, y: f64| {
        let (x, y) = map.mm_to_pixel(sc_sl1cer::geom2d::Point2D::new(x, y));
        [
            x.clamp(0.0, f64::from(res.x())) as u32,
            (f64::from(res.y()) - y).clamp(0.0, f64::from(res.y())) as u32,
        ]
    };
    let a = project(lo[0], lo[1]);
    let z = project(hi[0], hi[1]);
    let mut r = PrintRisk::new(
        kind,
        layer,
        [
            a[0].min(z[0]),
            a[1].min(z[1]),
            a[0].max(z[0]),
            a[1].max(z[1]),
        ],
        p,
    );
    r.position_mm = ((lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0);
    r
}
#[cfg(test)]
fn polygons_overlap(a: &sc_sl1cer::contour::Polygon, b: &sc_sl1cer::contour::Polygon) -> bool {
    shapes_overlap(&Shape::new(a), &Shape::new(b))
}

/// A polygon with the bounds of each of its rings, for [`shapes_overlap`].
struct Shape<'a> {
    poly: &'a sc_sl1cer::contour::Polygon,
    outer: [f64; 4],
    holes: Vec<[f64; 4]>,
}
impl<'a> Shape<'a> {
    fn new(poly: &'a sc_sl1cer::contour::Polygon) -> Self {
        Self {
            poly,
            outer: ring_bounds(poly.outer()),
            holes: poly.holes().iter().map(ring_bounds).collect(),
        }
    }
    /// Its rings with their bounds, the outer one first.
    fn rings(&self) -> impl Iterator<Item = (&'a sc_sl1cer::contour::ClosedRing, [f64; 4])> + '_ {
        std::iter::once((self.poly.outer(), self.outer))
            .chain(self.poly.holes().iter().zip(self.holes.iter().copied()))
    }
}
fn ring_bounds(r: &sc_sl1cer::contour::ClosedRing) -> [f64; 4] {
    r.vertices().iter().fold(
        [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY],
        |b, p| [b[0].min(p.x), b[1].min(p.y), b[2].max(p.x), b[3].max(p.y)],
    )
}
/// Whether two bounds come within `margin` of each other.
fn bounds_meet(a: [f64; 4], b: [f64; 4], margin: f64) -> bool {
    a[0] <= b[2] + margin && b[0] <= a[2] + margin && a[1] <= b[3] + margin && b[1] <= a[3] + margin
}
fn bounds_hold(b: [f64; 4], p: sc_sl1cer::geom2d::Point2D, margin: f64) -> bool {
    p.x >= b[0] - margin && p.x <= b[2] + margin && p.y >= b[1] - margin && p.y <= b[3] + margin
}

/// Whether two polygons' interiors overlap. A point outside a ring's bounds
/// is outside it, and edges whose bounds are apart never cross, so those
/// tests are skipped; what is left is tested as before (vertices and edge
/// midpoints in the other's material, crossing edges, coincident outlines).
fn shapes_overlap(a: &Shape<'_>, b: &Shape<'_>) -> bool {
    use sc_sl1cer::{contour::ClosedRing, geom2d::Point2D};
    // Wider than every tolerance below (1e-9 on edges, 1e-6 for the offset
    // sample), so nothing the tests could find lies outside it.
    const MARGIN: f64 = 1e-5;
    fn cross(a: Point2D, b: Point2D, c: Point2D) -> f64 {
        (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
    }
    fn edges(r: &ClosedRing) -> impl Iterator<Item = (Point2D, Point2D)> + '_ {
        let v = r.vertices();
        v.iter()
            .copied()
            .zip(v.iter().copied().cycle().skip(1))
            .take(v.len())
    }
    fn inside(r: &ClosedRing, p: Point2D) -> Option<bool> {
        let mut yes = false;
        for (a, b) in edges(r) {
            if cross(a, b, p).abs() < 1e-9
                && p.x >= a.x.min(b.x) - 1e-9
                && p.x <= a.x.max(b.x) + 1e-9
                && p.y >= a.y.min(b.y) - 1e-9
                && p.y <= a.y.max(b.y) + 1e-9
            {
                return None;
            }
            if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
                yes = !yes;
            }
        }
        Some(yes)
    }
    fn material(s: &Shape<'_>, p: Point2D) -> bool {
        bounds_hold(s.outer, p, MARGIN)
            && inside(s.poly.outer(), p) == Some(true)
            && s.poly
                .holes()
                .iter()
                .zip(&s.holes)
                .all(|(h, &hb)| !bounds_hold(hb, p, MARGIN) || inside(h, p) == Some(false))
    }
    if !bounds_meet(a.outer, b.outer, MARGIN) {
        return false;
    }
    for (x, y) in [(a, b), (b, a)] {
        for (u, v) in edges(x.poly.outer()) {
            if material(y, u) || material(y, Point2D::new((u.x + v.x) / 2.0, (u.y + v.y) / 2.0)) {
                return true;
            }
        }
    }
    for (ra, ba) in a.rings() {
        for (rb, bb) in b.rings() {
            if !bounds_meet(ba, bb, MARGIN) {
                continue;
            }
            for (u, v) in edges(ra) {
                let edge = [u.x.min(v.x), u.y.min(v.y), u.x.max(v.x), u.y.max(v.y)];
                if !bounds_meet(edge, bb, MARGIN) {
                    continue;
                }
                for (x, y) in edges(rb) {
                    if cross(u, v, x) * cross(u, v, y) < -1e-12
                        && cross(x, y, u) * cross(x, y, v) < -1e-12
                    {
                        return true;
                    }
                }
            }
        }
    }
    // Coincident boundaries: an interior sample just left of a CCW outer edge.
    for (u, v) in edges(a.poly.outer()) {
        let d = ((v.x - u.x).powi(2) + (v.y - u.y).powi(2)).sqrt();
        if d > 0.0 {
            let q = Point2D::new(
                (u.x + v.x) / 2.0 - (v.y - u.y) / d * 1e-6,
                (u.y + v.y) / 2.0 + (v.x - u.x) / d * 1e-6,
            );
            if material(a, q) && material(b, q) {
                return true;
            }
        }
    }
    false
}

fn set_contact(r: &mut PrintRisk, contact: (f64, f64), p: &SliceProfile) {
    let map = p.pixel_map();
    let centre = map.pixel_to_mm((contact.0, f64::from(map.pixel_resolution().y()) - contact.1));
    r.position_mm = (centre.x, centre.y);
}

/// Exact selected-layer thin-feature spans, in bottom-to-top raster rows.
/// This is for on-demand highlighting; stack analysis uses the same operation.
pub fn thin_feature_spans(
    raster: &LayerRaster,
    pixel_mm: (f64, f64),
    minimum_mm: f64,
) -> Vec<(u32, u32, u32)> {
    let rx = ((minimum_mm / pixel_mm.0 / 2.0).floor().max(0.0) as u32).min(raster.width());
    let ry = ((minimum_mm / pixel_mm.1 / 2.0).floor().max(0.0) as u32).min(raster.height());
    if rx == 0 && ry == 0 {
        return Vec::new();
    }
    thin_spans(&Spans::from_raster(raster), rx, ry)
}

#[cfg(test)]
#[path = "tests_risks.rs"]
mod tests;
