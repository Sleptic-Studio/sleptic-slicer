// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0

//! The cheapest set of contacts that leaves no overhang point farther from a
//! contact than it may be (docs/SUPPORT_REBUILD_PLAN.md, 5.5): a weighted set
//! cover, solved greedily (the best newly covered points per unit of cost
//! first, a ln n approximation of the optimum), then pruned of contacts
//! whose points the others cover anyway. Costs carry the mode: in Artistic a
//! contact on a visible detail costs many times one on a hidden underside,
//! so the cover goes round the detail when it can.

/// One cover problem. Positions are world mm.
pub(crate) struct Cover<'a> {
    /// Points that must be held.
    pub(crate) demand: &'a [[f64; 3]],
    /// How far from a contact each demand point may be, mm.
    pub(crate) reach: &'a [f64],
    /// Places a contact may go.
    pub(crate) candidates: &'a [[f64; 3]],
    /// What a contact at each candidate costs; not finite: never used.
    pub(crate) cost: &'a [f64],
    /// Candidates already chosen (never pruned).
    pub(crate) chosen: &'a [usize],
}

/// The chosen candidates (ascending, including `chosen`) and the demand
/// points no usable candidate reaches.
pub(crate) fn cover(problem: &Cover<'_>) -> (Vec<usize>, Vec<usize>) {
    let Cover { demand, reach, candidates, cost, chosen } = *problem;
    let max_reach = reach.iter().copied().fold(0.0, f64::max).max(1e-3);
    // Candidates bucketed by plan cells as wide as the longest reach.
    let key = |p: &[f64; 3]| ((p[0] / max_reach).floor() as i64, (p[1] / max_reach).floor() as i64);
    let is_chosen = {
        let mut flags = vec![false; candidates.len()];
        for &c in chosen {
            flags[c] = true;
        }
        flags
    };
    let mut cells: std::collections::HashMap<(i64, i64), Vec<usize>> = Default::default();
    for (i, p) in candidates.iter().enumerate() {
        if cost[i].is_finite() || is_chosen[i] {
            cells.entry(key(p)).or_default().push(i);
        }
    }
    // Which demand points each candidate reaches.
    let mut reaches: Vec<Vec<u32>> = vec![Vec::new(); candidates.len()];
    let mut count = vec![0u32; demand.len()];
    let mut waived = Vec::new();
    for (d, p) in demand.iter().enumerate() {
        let (cx, cy) = key(p);
        let r2 = reach[d] * reach[d];
        let mut any = false;
        for i in cx - 1..=cx + 1 {
            for j in cy - 1..=cy + 1 {
                for &c in cells.get(&(i, j)).map(Vec::as_slice).unwrap_or(&[]) {
                    let q = candidates[c];
                    let d2 = (q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2) + (q[2] - p[2]).powi(2);
                    if d2 <= r2 {
                        reaches[c].push(d as u32);
                        any = true;
                        if is_chosen[c] {
                            count[d] += 1;
                        }
                    }
                }
            }
        }
        if !any {
            waived.push(d);
        }
    }
    let mut picked = is_chosen.clone();
    // Lazy greedy: a candidate's gain only falls as others are picked, so a
    // popped entry whose gain is unchanged is the best one.
    #[derive(PartialEq)]
    struct Entry(f64, usize);
    impl Eq for Entry {}
    impl PartialOrd for Entry {
        fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
            Some(self.cmp(other))
        }
    }
    impl Ord for Entry {
        // Higher gain per cost first; ties to the lower index (stable).
        fn cmp(&self, other: &Self) -> std::cmp::Ordering {
            self.0.total_cmp(&other.0).then(other.1.cmp(&self.1))
        }
    }
    let gain = |c: usize, count: &[u32]| reaches[c].iter().filter(|&&d| count[d as usize] == 0).count();
    let mut heap = std::collections::BinaryHeap::new();
    for c in 0..candidates.len() {
        if !picked[c] && cost[c].is_finite() {
            let g = gain(c, &count);
            if g > 0 {
                heap.push(Entry(g as f64 / cost[c].max(1e-9), c));
            }
        }
    }
    while let Some(Entry(score, c)) = heap.pop() {
        let g = gain(c, &count);
        if g == 0 {
            continue;
        }
        let fresh = g as f64 / cost[c].max(1e-9);
        if fresh < score - 1e-12 {
            heap.push(Entry(fresh, c));
            continue;
        }
        picked[c] = true;
        for &d in &reaches[c] {
            count[d as usize] += 1;
        }
    }
    // Prune: the dearest first, a contact whose every point another still
    // holds goes.
    let mut order: Vec<usize> = (0..candidates.len()).filter(|&c| picked[c] && !is_chosen[c]).collect();
    order.sort_by(|&a, &b| cost[b].total_cmp(&cost[a]).then(b.cmp(&a)));
    for c in order {
        if reaches[c].iter().all(|&d| count[d as usize] >= 2) {
            picked[c] = false;
            for &d in &reaches[c] {
                count[d as usize] -= 1;
            }
        }
    }
    ((0..candidates.len()).filter(|&c| picked[c]).collect(), waived)
}
