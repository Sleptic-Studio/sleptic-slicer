// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
use super::*;
fn segment(a: (f64, f64), b: (f64, f64)) -> Passage {
    Passage {
        ends: [
            End {
                point: Point2D::new(a.0, a.1),
                key: Key(0, 0, 0),
                order: 0,
            },
            End {
                point: Point2D::new(b.0, b.1),
                key: Key(0, 0, 0),
                order: 0,
            },
        ],
    }
}
#[test]
fn tolerant_gap_limit_and_fragment_accounting() {
    for (gap, closed) in [(0.005, true), (0.01, true), (0.02, false)] {
        let s = vec![
            segment((0., 0.), (1., 0.)),
            segment((1., 0.), (1., 1.)),
            segment((1., 1.), (0., 1.)),
            segment((0., 1.), (0., gap)),
        ];
        let (r, d) = tolerant_rings(s).unwrap();
        assert_eq!(r.len(), usize::from(closed));
        assert_eq!(d, usize::from(!closed));
    }
}
#[test]
fn fixed_grid_rounds_away_and_checks_limit() {
    assert_eq!(fixed(Point2D::new(0.000005, -0.000005)).unwrap(), (1, -1));
    assert!(fixed(Point2D::new((1u64 << 61) as f64 / 100000., 0.)).is_err());
}
#[test]
fn direction_is_not_reversed_to_close_a_fragment() {
    let (r, d) = tolerant_rings(vec![
        segment((0., 0.), (1., 0.)),
        segment((1., 1.), (1., 0.)),
        segment((1., 1.), (0., 0.)),
    ])
    .unwrap();
    assert!(r.is_empty());
    assert!(d > 0);
}

/// A layer no face reaches is sliced to exactly an empty layer at its height,
/// strict or tolerant: the slicer makes such layers directly, without
/// slicing them (`api::run`).
#[test]
fn a_layer_no_face_reaches_slices_to_an_empty_layer() {
    let mesh = sc_mesh_fixtures::unit_cube_mesh();
    let topology = None;
    for tolerant in [false, true] {
        for z in [-3.0, 0.5, 7.25] {
            let (layer, dropped) = section(&mesh, &[], z, topology, tolerant).unwrap();
            assert_eq!(layer, ContourLayer::new(z, Vec::new()), "tolerant {tolerant} at {z}");
            assert_eq!(dropped, 0);
        }
    }
}

// Each thread keeps its overlay from one union to the next; a union after
// others (larger, smaller, with holes, overlapping) is the one a fresh
// overlay gives.
#[test]
fn a_kept_overlay_unions_as_a_fresh_one_does() {
    let square = |x: f64, y: f64, w: f64, reverse: bool| {
        let mut r = ClosedRing::new(vec![
            Point2D::new(x, y),
            Point2D::new(x + w, y),
            Point2D::new(x + w, y + w),
            Point2D::new(x, y + w),
        ]);
        if reverse {
            r.reverse()
        }
        r
    };
    let cases: Vec<Vec<ClosedRing>> = vec![
        (0..40).map(|i| square(i as f64 * 0.3, (i % 7) as f64 * 0.2, 0.5, false)).collect(),
        vec![square(0.0, 0.0, 4.0, false), square(1.0, 1.0, 2.0, true)],
        vec![square(0.0, 0.0, 1.0, false), square(0.5, 0.5, 1.0, false)],
        vec![square(-3.0, -3.0, 0.25, false), square(5.0, 5.0, 0.125, false)],
        (0..10).map(|i| square(0.0, 0.0, 10.0 - i as f64, i % 2 == 1)).collect(),
    ];
    let fresh = |rings: &[ClosedRing]| {
        let paths: Vec<Vec<IntPoint<i64>>> = rings
            .iter()
            .map(|r| r.vertices().iter().map(|&p| fixed(p).map(|(x, y)| IntPoint::new(x, y)).unwrap()).collect())
            .collect();
        Overlay::<i64>::from_subj(&paths).overlay(OverlayRule::Subject, FillRule::NonZero)
    };
    std::thread::spawn(move || {
        for _ in 0..2 {
            for rings in &cases {
                let kept = union(rings.clone()).unwrap();
                let reference: Vec<Polygon> = fresh(rings)
                    .into_iter()
                    .filter_map(|s| {
                        let mut it = s.into_iter().map(|r| {
                            ClosedRing::new(
                                r.into_iter()
                                    .map(|p| Point2D::new(p.x as f64 / 100000., p.y as f64 / 100000.))
                                    .collect(),
                            )
                        });
                        let outer = it.next()?;
                        Some(Polygon::new_unchecked(outer, it.collect()))
                    })
                    .collect();
                assert_eq!(kept, reference);
            }
        }
        assert_eq!(OVERLAYS_MADE.with(|n| n.get()), 1, "an overlay was made per union");
    })
    .join()
    .unwrap();
}

// Stitching sorts each end's key, order and index packed into two
// integers: the same pairs as sorting the tuples (vertex and edge keys,
// several ends to a key, ends left over), and the tuples when a value does
// not fit.
#[test]
fn packed_ends_meet_as_the_tuples_do() {
    fn reference(segments: &[Passage]) -> (Vec<usize>, usize) {
        let mut records = Vec::new();
        for (i, s) in segments.iter().enumerate() {
            for k in 0..2 {
                records.push((s.ends[k].key, s.ends[k].order, i * 2 + k))
            }
        }
        records.sort_unstable();
        let mut links = vec![usize::MAX; records.len()];
        let mut bad = 0;
        for group in records.chunk_by(|a, b| a.0 == b.0) {
            if group.len() % 2 != 0 {
                bad += group.len();
            } else {
                for pair in group.as_chunks::<2>().0 {
                    links[pair[0].2] = pair[1].2;
                    links[pair[1].2] = pair[0].2;
                }
            }
        }
        (links, bad)
    }
    let end = |key: Key, order: usize| End { point: Point2D::new(0., 0.), key, order };
    let mut seed = 7u64;
    let mut next = |n: u64| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) % n
    };
    for wide in [false, true] {
        let mut segments = Vec::new();
        for _ in 0..400 {
            let mut pick = || {
                let key = if next(3) == 0 {
                    Key(usize::MAX, next(40) as usize, next(3) as usize)
                } else {
                    Key(next(30) as usize, next(30) as usize + 30, 0)
                };
                end(key, next(5) as usize)
            };
            segments.push(Passage { ends: [pick(), pick()] });
        }
        if wide {
            segments[17].ends[1].order = u32::MAX as usize + 9;
        }
        PACKED_STITCHES.with(|n| n.set(0));
        assert_eq!(links(&segments), reference(&segments), "wide {wide}");
        assert_eq!(PACKED_STITCHES.with(|n| n.get()), usize::from(!wide));
    }
}

#[test]
fn grouped_stitching_matches_packed_sort_and_avoids_manifold_sorts() {
    let mut seed = 19u64;
    let mut next = |n: u64| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 32) % n
    };
    let mut scratch = SectionScratch::default();
    for round in 0..500 {
        let mut ends = Vec::new();
        for key in 0..(next(80) + 1) {
            let count = if round == 0 { 2 } else { next(6) + 1 };
            for _ in 0..count {
                ends.push(End { point: Point2D::new(0., 0.), key: Key(key as usize, (key * 7) as usize, 0), order: next(8) as usize });
            }
        }
        if ends.len() % 2 != 0 { ends.pop(); }
        for i in (1..ends.len()).rev() {
            let j = next((i + 1) as u64) as usize;
            ends.swap(i, j);
        }
        let segments: Vec<_> = ends.chunks_exact(2).map(|e| Passage { ends: [e[0], e[1]] }).collect();
        SORTED_STITCH_RECORDS.with(|n| n.set(0));
        let bad = links_into(&segments, &mut scratch);
        assert_eq!((scratch.links.clone(), bad), packed_sort_reference(&segments), "round {round}");
        if round == 0 {
            assert_eq!(SORTED_STITCH_RECORDS.with(|n| n.get()), 0);
        }
    }
}

fn square_ring(x: f64, y: f64, side: f64, turn: f64) -> ClosedRing {
    let (c, s) = (turn.cos(), turn.sin());
    ClosedRing::new(
        [(0.0, 0.0), (side, 0.0), (side, side), (0.0, side)]
            .iter()
            .map(|&(u, v)| Point2D::new(x + u * c - v * s, y + u * s + v * c))
            .collect(),
    )
}

/// Every polygon as its rings' vertex bits, sorted: the same shapes in any order.
fn shape_set(polygons: &[Polygon]) -> Vec<Vec<Vec<(u64, u64)>>> {
    let mut set: Vec<Vec<Vec<(u64, u64)>>> = polygons
        .iter()
        .map(|p| {
            std::iter::once(p.outer())
                .chain(p.holes())
                .map(|r| r.vertices().iter().map(|v| (v.x.to_bits(), v.y.to_bits())).collect())
                .collect()
        })
        .collect();
    set.sort();
    set
}

#[test]
fn touching_boxes_join_a_group_and_apart_ones_do_not() {
    let ring = |x0: i64, y0: i64, x1: i64, y1: i64| vec![IntPoint::new(x0, y0), IntPoint::new(x1, y0), IntPoint::new(x1, y1), IntPoint::new(x0, y1)];
    // 0 and 2 touch along an edge, 1 joins them through 2 (a chain), 3 is
    // apart in y only, 4 apart in x only.
    let paths = vec![
        ring(0, 0, 10, 10),
        ring(18, 0, 30, 10),
        ring(10, 0, 19, 5),
        ring(0, 11, 10, 20),
        ring(31, 0, 40, 10),
    ];
    assert_eq!(touching_groups(&paths), vec![vec![0, 1, 2], vec![3], vec![4]]);
}

#[test]
fn groups_unioned_apart_are_the_one_union_of_them_all() {
    // Scattered clusters of overlapping, turned squares (crossing edges,
    // holes where a ring of squares closes), like legs with their spokes.
    let mut rings = Vec::new();
    for cx in 0..6 {
        for cy in 0..5 {
            let (x, y) = (f64::from(cx) * 9.0, f64::from(cy) * 7.0);
            for k in 0..(3 + (cx + cy) % 4) {
                let a = f64::from(k) * 0.9 + f64::from(cx) * 0.13;
                rings.push(square_ring(x + 1.5 * a.cos(), y + 1.5 * a.sin(), 1.2 + 0.1 * f64::from(k), a));
            }
        }
    }
    // Four bars overlapping at the corners of a frame: its union has a hole.
    let bar = |x0: f64, y0: f64, x1: f64, y1: f64| {
        ClosedRing::new([(x0, y0), (x1, y0), (x1, y1), (x0, y1)].iter().map(|&(x, y)| Point2D::new(x, y)).collect())
    };
    rings.extend([bar(80.0, 0.0, 90.0, 1.0), bar(80.0, 9.0, 90.0, 10.0), bar(80.0, 0.0, 81.0, 10.0), bar(89.0, 0.0, 90.0, 10.0)]);
    let before = GROUPED_UNIONS.with(|n| n.get());
    let grouped = union(rings.clone()).unwrap();
    assert!(GROUPED_UNIONS.with(|n| n.get()) - before > 20, "the groups were unioned apart");
    let paths: Vec<Vec<IntPoint<i64>>> = rings
        .iter()
        .map(|r| r.vertices().iter().map(|&p| { let (x, y) = fixed(p).unwrap(); IntPoint::new(x, y) }).collect())
        .collect();
    assert!(touching_groups(&paths).len() > 20, "the test has many groups");
    let whole: Vec<Polygon> = Overlay::<i64>::from_subj(&paths)
        .overlay(OverlayRule::Subject, FillRule::NonZero)
        .into_iter()
        .filter_map(|s| {
            let mut it = s.into_iter().map(|r| {
                ClosedRing::new(r.into_iter().map(|p| Point2D::new(p.x as f64 / 100000., p.y as f64 / 100000.)).collect())
            });
            let outer = it.next()?;
            Some(Polygon::new_unchecked(outer, it.collect()))
        })
        .collect();
    assert!(whole.iter().any(|p| !p.holes().is_empty()), "the test has a hole");
    assert_eq!(shape_set(&grouped), shape_set(&whole), "the same shapes, vertex for vertex");
}
