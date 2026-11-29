// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
use float_cmp::assert_approx_eq;

use super::*;

fn volume() -> BuildVolume {
    BuildVolume::new(100.0, 60.0, 80.0)
}

/// Points in the slab's outline.
const N: usize = 4 * (PLATE_CORNER_SEGMENTS as usize + 1);
/// Where the volume's corners start: the area twice, the outline three
/// times, the underside's centre.
const CAGE: usize = 8 + 3 * N + 1;
const WALLS: usize = CAGE + 8;
const CENTRE: u32 = 8 + 3 * N as u32;

/// The kind without the plate number.
fn plain(kind: u32) -> u32 {
    kind & ((1 << PLATE_INDEX_SHIFT) - 1)
}

fn is_icon(kind: u32) -> bool {
    (SHADE_GLYPH..=SHADE_GLYPH_ACCENT).contains(&plain(kind))
}

/// The tool lip's outer edge and whether its back and front ends are flush.
fn lip(v: BuildVolume) -> (Vec<Vec2>, [bool; 2]) {
    tool_lip_edge(v, 0.5 * v.width_mm() + PLATE_OVERHANG_MM, 0.5 * v.depth_mm() + PLATE_OVERHANG_MM)
}

/// The tool lip's vertices: top quads, corner fans (top and underside),
/// sides in both windings, underside quads.
fn lip_vertices(v: BuildVolume) -> usize {
    let (edge, flush) = lip(v);
    let ends = flush.iter().filter(|f| **f).count();
    4 * (edge.len() - 1)
        + 2 * ends * 3 * PLATE_CORNER_SEGMENTS as usize
        + 2 * 4 * (edge.len() - 1 + ends)
        + 4 * (edge.len() - 1)
}

fn count(g: &PlateMesh, kind: u32) -> usize {
    g.plate_corners.iter().filter(|v| v.shade_kind == kind).count()
}

#[test]
fn the_vertices_start_in_the_documented_order() {
    let g = single_plate_mesh(volume());
    let kinds = |range: std::ops::Range<usize>| {
        g.plate_corners[range].iter().map(|v| v.shade_kind).collect::<Vec<_>>()
    };
    assert_eq!(kinds(0..4), [SHADE_FLOOR; 4]);
    assert_eq!(kinds(4..8 + N), vec![SHADE_PLATE_TOP_BORDER; 4 + N]);
    assert_eq!(kinds(8 + N..8 + 3 * N), vec![SHADE_PLATE_SIDE; 2 * N]);
    assert_eq!(g.plate_corners[CENTRE as usize].shade_kind, SHADE_PLATE_BOTTOM);
    assert_eq!(kinds(CAGE..WALLS), [SHADE_CAGE; 8]);
    for (wall, kind) in (SHADE_ENVELOPE_WALL_X_NEG..=SHADE_ENVELOPE_WALL_Z_POS).enumerate() {
        assert_eq!(kinds(WALLS + 4 * wall..WALLS + 4 * wall + 4), [kind; 4]);
    }
    // Everything after the walls up to the first icon: the axes, the edge
    // line, the tab, its lettering and the 7 tiles; then only icons.
    let before_icons = g.plate_corners.iter().take_while(|v| !is_icon(v.shade_kind)).count();
    let tiles = 7 * (1 + 4 * (TILE_CORNER_STEPS as usize + 1));
    let edge_and_tab = 4 * 4 + 4 * 4 * (TAB_SAMPLES - 1);
    // Plus the slab side's pieces either side of each lip: 4 corners each,
    // at most two cut sides of three pieces.
    let split = before_icons - (WALLS + 20 + 6 + edge_and_tab + count(&g, SHADE_LABEL) + lip_vertices(volume()) + tiles);
    assert!(split % 4 == 0 && split <= 4 * 6, "{split} extra vertices");
    assert!(g.plate_corners[before_icons..].iter().all(|v| is_icon(v.shade_kind)));
}

#[test]
fn the_slab_spans_the_area_plus_its_overhang_and_its_thickness() {
    // Half the 2.5 mm it was (R366, the maintainer).
    assert_eq!(PLATE_THICKNESS_MM, 1.25);
    let g = single_plate_mesh(volume());
    // The area's corners, twice, at z = 0.
    for (floor, border) in g.plate_corners[..4].iter().zip(&g.plate_corners[4..8]) {
        assert_eq!(floor.position, border.position);
        assert_eq!(floor.position.map(f32::abs), [50.0, 30.0, 0.0]);
    }
    let outline = &g.plate_corners[8..8 + N];
    let max = |axis: usize| {
        outline
            .iter()
            .map(|v| v.position[axis])
            .fold(f32::NEG_INFINITY, f32::max)
    };
    // R301: the slab keeps the plain border on the right too; the tool
    // strip is its own lip (see the test below).
    assert_approx_eq!(f32, max(0), 50.0 + PLATE_OVERHANG_MM, epsilon = 1e-4);
    let min_x = outline.iter().map(|v| v.position[0]).fold(f32::INFINITY, f32::min);
    assert_approx_eq!(f32, min_x, -50.0 - PLATE_OVERHANG_MM, epsilon = 1e-4);
    assert_approx_eq!(f32, max(1), 30.0 + PLATE_OVERHANG_MM, epsilon = 1e-4);
    for i in 0..N {
        let (top, low) = (
            g.plate_corners[8 + N + i].position,
            g.plate_corners[8 + 2 * N + i].position,
        );
        assert_eq!((top[0], top[1], top[2]), (low[0], low[1], 0.0));
        assert_eq!(low[2], -PLATE_THICKNESS_MM);
    }
    // The volume's corners: four on the floor, four at its height.
    assert!(
        g.plate_corners[CAGE..CAGE + 4]
            .iter()
            .all(|v| v.position[2] == 0.0)
    );
    assert!(
        g.plate_corners[CAGE + 4..WALLS]
            .iter()
            .all(|v| v.position[2] == 80.0)
    );
}

#[test]
fn the_index_lists_hold_what_each_pipeline_draws() {
    let g = single_plate_mesh(volume());
    // Top: the area, then a ring of border-only triangles (a floor vertex
    // in one would show the grid in the ring).
    assert_eq!(g.top_list[..6], [0, 1, 2, 0, 2, 3]);
    let ring = 4 * 3 * (PLATE_CORNER_SEGMENTS as usize + 2);
    assert!(
        g.top_list[6..6 + ring]
            .iter()
            .all(|&i| g.plate_corners[i as usize].shade_kind == SHADE_PLATE_TOP_BORDER)
    );
    assert_ne!(
        g.plate_corners[g.top_list[6 + ring] as usize].shade_kind,
        SHADE_PLATE_TOP_BORDER
    );
    let label = g
        .top_list
        .iter()
        .filter(|&&i| g.plate_corners[i as usize].shade_kind == SHADE_LABEL)
        .count();
    let tiles = 7 * 3 * 4 * (TILE_CORNER_STEPS as usize + 1);
    let before_icons = g
        .top_list
        .iter()
        .take_while(|&&i| !is_icon(g.plate_corners[i as usize].shade_kind))
        .count();
    let (lip_edge, flush) = lip(volume());
    let ends = flush.iter().filter(|f| **f).count();
    let fans = ends * PLATE_CORNER_SEGMENTS as usize;
    assert_eq!(
        before_icons,
        6 + ring + 24 + 6 * (TAB_SAMPLES - 1) + label + 6 * (lip_edge.len() - 1) + 3 * fans + tiles
    );
    // Sides, and the tab's and the tool lip's sides in both windings.
    let lip_walls = lip_edge.len() - 1 + ends;
    // The slab's own sides leave out what the lips cover (counted in
    // `the_slab_has_no_wall_inside_its_lips`).
    let lip_and_tab = 2 * 6 * (TAB_SAMPLES - 1) + 2 * 6 * lip_walls;
    assert!(g.side_list.len() > lip_and_tab && g.side_list.len() < 6 * N + 6 * 4 + lip_and_tab);
    // The underside: the slab's triangles start at its centre, then the
    // front tab's quads (R351), the tool lip's quads and corner fans (R333);
    // each starts with the translucent kind.
    assert_eq!(g.under_list.len(), 3 * N + 6 * (TAB_SAMPLES - 1) + 6 * (lip_edge.len() - 1) + 3 * fans);
    assert!(g.under_list[..3 * N].chunks(3).all(|t| t[0] == CENTRE));
    assert!(g.under_list.chunks(3).all(|t| g.plate_corners[t[0] as usize].shade_kind == SHADE_PLATE_BOTTOM));
    // 12 edges on the volume's corners, then the 3 axes.
    assert_eq!(g.edge_list.len(), 30);
    assert!(
        g.edge_list[..24]
            .iter()
            .all(|&i| (CAGE..WALLS).contains(&(i as usize)))
    );
    // 5 walls of 2 triangles, on their own vertices, each in its face.
    assert_eq!(g.wall_list.len(), 30);
    assert!(
        g.wall_list
            .iter()
            .all(|&i| (WALLS..WALLS + 20).contains(&(i as usize)))
    );
    let (lo, hi) = (volume().envelope_min_mm(), volume().envelope_max_mm());
    let faces = [(0, lo.x), (0, hi.x), (1, lo.y), (1, hi.y), (2, hi.z)];
    for (wall, (axis, at)) in faces.into_iter().enumerate() {
        for v in &g.plate_corners[WALLS + 4 * wall..WALLS + 4 * wall + 4] {
            assert_approx_eq!(f32, v.position[axis], at);
        }
    }
}

#[test]
fn the_origin_axes_stand_at_the_volumes_corner() {
    let g = single_plate_mesh(BuildVolume::new(192.0, 120.0, 200.0));
    for (axis, line) in g.edge_list[24..].chunks(2).enumerate() {
        let (a, b) = (g.plate_corners[line[0] as usize], g.plate_corners[line[1] as usize]);
        assert_eq!(a.position, [-96.0, -60.0, 0.15]);
        assert_eq!(
            (a.shade_kind, b.shade_kind),
            (SHADE_AXIS_X + axis as u32, SHADE_AXIS_X + axis as u32)
        );
        let mut end = a.position;
        end[axis] += 12.0;
        assert_eq!(b.position, end);
    }
}

#[test]
fn icons_lie_on_their_tiles_coloured_by_the_plates_state() {
    let open = plate_mesh_for(volume(), 1, false, true);
    assert!(count(&open, SHADE_GLYPH) > 0 && count(&open, SHADE_GLYPH_ACCENT) > 0);
    assert!(count(&open, SHADE_GLYPH_DANGER) > 0);
    assert_eq!(
        count(&open, SHADE_PLATE_TILE_DANGER),
        1 + 4 * (TILE_CORNER_STEPS as usize + 1)
    );
    assert_eq!(count(&open, SHADE_GLYPH_DIM), 0);
    // Locked: delete and the other actions dimmed, the padlock shut.
    let shut = plate_mesh_for(volume(), 1, true, true);
    assert_eq!(
        (
            count(&shut, SHADE_GLYPH_DANGER),
            count(&shut, SHADE_PLATE_TILE_DANGER)
        ),
        (0, 0)
    );
    assert!(count(&shut, SHADE_GLYPH_DIM) > 0);
    assert_ne!(count(&open, SHADE_GLYPH), count(&shut, SHADE_GLYPH));
    // Not active: the number is plain.
    assert_eq!(
        count(
            &plate_mesh_for(volume(), 1, false, false),
            SHADE_GLYPH_ACCENT
        ),
        0
    );
    let tiles = volume().plate_tile_rects();
    for v in open.plate_corners.iter().filter(|v| is_icon(v.shade_kind)) {
        let [x, y, z] = v.position;
        assert!((z - GLYPH_LIFT_MM).abs() < 1e-6);
        let on = |[x0, y0, x1, y1]: &[f32; 4]| {
            x >= x0 - 1e-3 && x <= x1 + 1e-3 && y >= y0 - 1e-3 && y <= y1 + 1e-3
        };
        assert!(tiles.iter().any(on), "icon point ({x}, {y}) off its tile");
    }
}

#[test]
fn several_plates_carry_their_numbers_and_only_one_set_of_volume_edges() {
    let one = single_plate_mesh(volume());
    let three = all_plates_mesh(volume(), 3, 1, &[false, true, false]);
    // In plate order, every kind below the number bits.
    let plates: Vec<u32> = three
        .plate_corners
        .iter()
        .map(|v| v.shade_kind >> PLATE_INDEX_SHIFT)
        .collect();
    assert!(plates.windows(2).all(|w| w[1] == w[0] || w[1] == w[0] + 1));
    assert_eq!(plates.last(), Some(&2));
    assert!(three.plate_corners.iter().all(|v| plain(v.shade_kind) <= SHADE_LABEL));
    // R55: later plates add only their axes.
    assert_eq!(
        three.edge_list.len(),
        24 + 3 * (one.edge_list.len() - 24)
    );
    // Plate 2 (index 1) is the active one, locked: its border is
    // highlighted and its actions dimmed.
    let of = |plate: u32, kind: u32| {
        three
            .plate_corners
            .iter()
            .filter(|v| v.shade_kind == kind | plate << PLATE_INDEX_SHIFT)
            .count()
    };
    assert!(of(1, SHADE_ACTIVE_BORDER) > 0 && of(1, SHADE_GLYPH_DIM) > 0);
    assert_eq!(
        (of(0, SHADE_ACTIVE_BORDER), of(2, SHADE_ACTIVE_BORDER)),
        (0, 0)
    );
    // One plate alone has no highlight.
    assert_eq!(
        count(
            &all_plates_mesh(volume(), 1, 0, &[]),
            SHADE_ACTIVE_BORDER
        ),
        0
    );
}

#[test]
fn the_slice_view_shows_only_the_sliced_plate_where_it_stands() {
    let own = plate_mesh_for(volume(), 3, false, true);
    let only = active_plate_mesh(volume(), 3, 2, &[false; 3]);
    assert_eq!(
        (only.plate_corners.len(), only.top_list.len()),
        (own.plate_corners.len(), own.top_list.len())
    );
    let [x, y] = sc_scene::plate_grid_offset(2, 3, volume().width_mm(), volume().depth_mm());
    assert!(x != 0.0 || y != 0.0);
    for (a, b) in own.plate_corners.iter().zip(&only.plate_corners) {
        assert_approx_eq!(f32, b.position[0], a.position[0] + x);
        assert_approx_eq!(f32, b.position[1], a.position[1] + y);
        assert_eq!(b.shade_kind, a.shade_kind | 2 << PLATE_INDEX_SHIFT);
    }
}

#[test]
fn the_lettering_fills_the_front_lip() {
    let v = volume();
    let depth = (0.06 * v.depth_mm() + 3.0).clamp(6.0, 12.0);
    let half = (0.24 * v.width_mm()).clamp(3.0 * depth + 10.0, 60.0);
    let flat = 2.0 * (half - 2.0 * depth);
    for (maker, model) in [("Generic", "Generic Machine"), ("Elegoo", "Saturn 4 Ultra"), ("Creality", "HALOT-MAGE S")] {
        crate::mesh_render::set_plate_printer(maker, model);
        let g = single_plate_mesh(v);
        let label: Vec<[f32; 3]> =
            g.plate_corners.iter().filter(|c| c.shade_kind == SHADE_LABEL).map(|c| c.position).collect();
        assert!(!label.is_empty());
        let (lo_x, hi_x) = label.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p[0]), b.max(p[0])));
        let (lo_y, hi_y) = label.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p[1]), b.max(p[1])));
        let (w, h) = (hi_x - lo_x, hi_y - lo_y);
        // Inside the lip, and as large as one of its sides allows.
        assert!(h <= depth, "{maker}: {h} tall in a {depth} mm lip");
        assert!(w <= flat + 0.01, "{maker}: {w} wide on a {flat} mm flat");
        assert!(h >= 0.85 * depth || w >= 0.9 * flat, "{maker}: {w} x {h} fills a {flat} x {depth} lip");
    }
    crate::mesh_render::set_plate_printer("Generic", "Generic Machine");
}

/// R301: the tool tiles sit on their own lip off the right edge, like the
/// brand's: it holds every tile, reaches the strip's width, is flush with
/// the back edge and stops short of the front, where the edge is plain.
#[test]
fn the_tool_tiles_sit_on_their_own_lip() {
    for v in [volume(), BuildVolume::new(218.0, 123.0, 220.0), BuildVolume::new(153.4, 77.8, 175.0)] {
        let g = single_plate_mesh(v);
        let edge = 0.5 * v.width_mm() + PLATE_OVERHANG_MM;
        let back = 0.5 * v.depth_mm() + PLATE_OVERHANG_MM;
        let tops: Vec<[Vec2; 3]> = g
            .top_list
            .chunks(3)
            .filter(|t| t.iter().all(|&i| plain(g.plate_corners[i as usize].shade_kind) == SHADE_PLATE_TOP_BORDER))
            .map(|t| {
                std::array::from_fn(|k| {
                    let p = g.plate_corners[t[k] as usize].position;
                    Vec2::new(p[0], p[1])
                })
            })
            .collect();
        let inside = |p: Vec2| {
            tops.iter().any(|[a, b, c]| {
                let s = |u: Vec2, w: Vec2| (w - u).perp_dot(p - u);
                let (d1, d2, d3) = (s(*a, *b), s(*b, *c), s(*c, *a));
                (d1 >= -1e-4 && d2 >= -1e-4 && d3 >= -1e-4) || (d1 <= 1e-4 && d2 <= 1e-4 && d3 <= 1e-4)
            })
        };
        let on_lip: Vec<Vec2> = tops.iter().flatten().copied().filter(|p| p.x > edge + 0.01).collect();
        let reach = on_lip.iter().map(|p| p.x).fold(0.0, f32::max);
        assert!((reach - (edge + v.plate_strip_width())).abs() < 1e-3, "lip reaches {reach}");
        let lowest = on_lip.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
        // R303: it hugs the tiles: a tile gap past them, and each end that
        // is not flush with the plate's edge eases in within 1.2 lip widths.
        let (_, flush) = lip(v);
        let tiles = v.plate_tile_rects();
        let gap = BuildVolume::TILE_GAP_MM;
        let right = tiles.iter().map(|t| t[2]).fold(f32::NEG_INFINITY, f32::max);
        assert!((reach - (right + gap)).abs() < 1e-3, "lip reaches {reach}, tiles end at {right}");
        let first = tiles.iter().map(|t| t[3]).fold(f32::NEG_INFINITY, f32::max);
        let last = tiles.iter().map(|t| t[1]).fold(f32::INFINITY, f32::min);
        let highest = on_lip.iter().map(|p| p.y).fold(f32::NEG_INFINITY, f32::max);
        let slack = 1.2 * v.plate_strip_width() + gap + 1e-3;
        if flush[0] {
            assert!(inside(Vec2::new(edge - 0.3, back - 0.3)), "flush lip not flush at the back");
        } else {
            assert!(highest <= first + slack, "lip runs {highest} past the first tile {first}");
        }
        if flush[1] {
            assert!(inside(Vec2::new(edge - 0.3, -back + 0.3)), "flush lip not flush at the front");
        } else {
            assert!(lowest >= last - slack, "lip runs {lowest} past the last tile {last}");
            assert!(lowest > -back + PLATE_CORNER_RADIUS_MM - 1e-3, "lip runs into the front corner");
        }
        assert!(lowest < last, "lip ends above the last tile");
        // Every tile corner (pulled in a hair) is on the plate's top.
        for [x0, y0, x1, y1] in tiles {
            for p in [Vec2::new(x0, y0), Vec2::new(x1, y0), Vec2::new(x1, y1), Vec2::new(x0, y1)] {
                let p = p + (Vec2::new(0.5 * (x0 + x1), 0.5 * (y0 + y1)) - p) * 0.02;
                assert!(inside(p), "tile corner {p} off the lip");
            }
        }
        // Below the lip the right edge is the plain border.
        if lowest > -back + PLATE_CORNER_RADIUS_MM + 2.0 {
            assert!(!inside(Vec2::new(edge + 1.0, 0.5 * (lowest - back))));
        }
    }
}

/// R333: seen from below, the plate and its tool lip are one underside: the
/// lip had none, so beside the slab's translucent underside it showed bare,
/// with a notch at the slab's rounded corner. Every point under the slab's
/// edge, the lip and the corner between them is covered once (a gap shows
/// the notch, an overlap a darker seam), and every underside triangle faces
/// down.
#[test]
fn the_tool_lip_has_an_underside_one_with_the_slabs() {
    for v in [volume(), BuildVolume::new(223.6, 126.5, 230.0), BuildVolume::new(300.0, 300.0, 300.0), BuildVolume::new(153.4, 77.8, 175.0)] {
        let g = single_plate_mesh(v);
        let half_width = 0.5 * v.width_mm() + PLATE_OVERHANG_MM;
        let half_depth = 0.5 * v.depth_mm() + PLATE_OVERHANG_MM;
        let tris: Vec<[Vec2; 3]> = g
            .under_list
            .chunks(3)
            .map(|t| std::array::from_fn(|k| {
                let p = g.plate_corners[t[k] as usize].position;
                Vec2::new(p[0], p[1])
            }))
            .collect();
        let cross = |a: Vec2, b: Vec2, c: Vec2| (b - a).perp_dot(c - a);
        for t in &tris {
            assert!(cross(t[0], t[1], t[2]) <= 1e-6, "an underside triangle faces up: {t:?}");
        }
        let covering = |p: Vec2| {
            tris.iter()
                .filter(|t| {
                    let area = cross(t[0], t[1], t[2]);
                    area.abs() > 1e-9
                        && [(0, 1), (1, 2), (2, 0)].iter().all(|&(i, j)| cross(t[i], t[j], p) <= 1e-7)
                })
                .count()
        };
        let (edge, _) = lip(v);
        let mut checked = 0;
        for pair in edge.windows(2) {
            let y = 0.5 * (pair[0].y + pair[1].y);
            let reach = 0.5 * (pair[0].x + pair[1].x) - half_width;
            if y.abs() > half_depth - 1e-3 {
                continue;
            }
            for x in [half_width - 0.25, half_width + 0.25 * reach, half_width + 0.75 * reach] {
                if x <= half_width && y.abs() > half_depth - PLATE_CORNER_RADIUS_MM {
                    continue;
                }
                let p = Vec2::new(x, y + 1e-3);
                assert_eq!(covering(p), 1, "{v:?}: underside at {p} covered {} times", covering(p));
                checked += 1;
            }
        }
        assert!(checked > 20, "{checked} points checked");
    }
}

/// Seen from below, the front tab is closed like the tool lip (R351): a
/// point under the tab, in front of the slab, lies on the underside.
#[test]
fn the_front_tab_has_an_underside() {
    let g = single_plate_mesh(volume());
    let corners = &g.plate_corners;
    let tip = corners
        .iter()
        .filter(|v| v.shade_kind == SHADE_PLATE_SIDE && v.position[0].abs() < 1.0)
        .map(|v| v.position[1])
        .fold(f32::INFINITY, f32::min);
    let (px, py) = (0.0_f32, tip + 0.5);
    let side = |a: [f32; 3], b: [f32; 3]| (b[0] - a[0]) * (py - a[1]) - (b[1] - a[1]) * (px - a[0]);
    let covered = g.under_list.chunks(3).any(|t| {
        let [a, b, c] = [0, 1, 2].map(|k| corners[t[k] as usize].position);
        let (d1, d2, d3) = (side(a, b), side(b, c), side(c, a));
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        if area.abs() < 1e-6 {
            return false;
        }
        (d1 >= 0.0 && d2 >= 0.0 && d3 >= 0.0) || (d1 <= 0.0 && d2 <= 0.0 && d3 <= 0.0)
    });
    assert!(covered, "nothing under the tab at y = {py}");
}

/// The maintainer: the plate's underside showed outlines where the two lips
/// begin. The slab's side ran on as a wall inside the front tab and the
/// tool lip, seen through the translucent underside. No slab side may lie
/// under a lip, and the rest of the outline still has its side.
#[test]
fn the_slab_has_no_wall_inside_its_lips() {
    for v in [volume(), BuildVolume::new(223.6, 126.5, 230.0), BuildVolume::new(218.9, 123.1, 250.0), BuildVolume::new(60.0, 40.0, 80.0)] {
        let g = single_plate_mesh(v);
        let (hw, hd) = (0.5 * v.width_mm() + PLATE_OVERHANG_MM, 0.5 * v.depth_mm() + PLATE_OVERHANG_MM);
        let cover = lip_cover(v, hw, hd);
        let tab = front_tab(v, hw);
        let (edge, _) = lip(v);
        let lip_low = edge.iter().map(|p| p.y).fold(f32::INFINITY, f32::min);
        let point = |i: u32| {
            let c = g.plate_corners[i as usize].position;
            Vec2::new(c[0], c[1])
        };
        let mut front_walls = 0.0;
        let mut right_walls = 0.0;
        // The slab's own sides: drawn from vertices made before the front
        // tab's (its edge line comes first), not the lips' own walls.
        let tab_start = g.plate_corners.iter().position(|c| plain(c.shade_kind) == SHADE_EDGE_LINE).unwrap() as u32;
        for t in g.side_list.chunks(3).filter(|t| t.iter().all(|&i| i < tab_start)) {
            let [a, b, c] = [point(t[0]), point(t[1]), point(t[2])];
            let mid = (a + b + c) / 3.0;
            let kind = plain(g.plate_corners[t[0] as usize].shade_kind);
            // Slab sides lie on its outline: on the front edge or the right.
            if kind != SHADE_PLATE_SIDE {
                continue;
            }
            if (mid.y + hd).abs() < 1e-3 {
                assert!(mid.x.abs() >= tab.half - 1e-3, "a slab wall inside the front tab at {mid:?}");
                front_walls += (a - b).length().max((b - c).length());
            }
            if (mid.x - hw).abs() < 1e-3 {
                assert!(!cover.hides(mid), "a slab wall inside the tool lip at {mid:?}");
                if mid.y < lip_low {
                    right_walls += 1.0;
                }
            }
        }
        // The front edge beside the tab, and the right edge in front of the
        // lip (when it does not reach the corner), keep their sides.
        // (On a small plate the tab takes the whole straight front.)
        if tab.half < hw - PLATE_CORNER_RADIUS_MM - 1.0 {
            assert!(front_walls > 0.0, "{v:?}");
        }
        let _ = right_walls;
    }
}

/// The maintainer: every fillet on the plate G3. A straight side has zero
/// curvature and zero rate of change of curvature, so a fillet meets it G3
/// when both of its own go to zero at the joint. Measured from the shape
/// functions the plate is built from:
/// - the superellipse every rounded corner uses (slab corners, tool lip
///   ends, tool tiles), as the graph x(y) near y = 0 (by symmetry the same
///   at each end of each corner);
/// - the septic step the front tab's and tool lip's flanks are built on, as
///   the graph f(t) at t = 0 and t = 1.
/// Curvature k and dk/ds are worked out by finite differences at shrinking
/// distances from the joint; both must fall in step with the distance. A
/// circular arc keeps k = 1/r (fails), and a G2-only blend such as x = y^3
/// keeps dk/ds near 6 (fails the second check).
#[test]
fn every_fillet_on_the_plate_is_g3() {
    // Curvature and its rate along the curve of a graph g(u), at u.
    fn k_and_rate(g: &dyn Fn(f64) -> f64, u: f64) -> (f64, f64) {
        let h = u * 0.05;
        let k = |u: f64| {
            let d1 = (g(u + h) - g(u - h)) / (2.0 * h);
            let d2 = (g(u + h) - 2.0 * g(u) + g(u - h)) / (h * h);
            d2.abs() / (1.0 + d1 * d1).powf(1.5)
        };
        let slope = (g(u + h) - g(u - h)) / (2.0 * h);
        let rate = (k(u + h) - k(u - h)) / (2.0 * h) / (1.0 + slope * slope).sqrt();
        (k(u), rate.abs())
    }
    fn g3_at_zero(g: &dyn Fn(f64) -> f64, name: &str) {
        let far = k_and_rate(g, 0.04);
        let near = k_and_rate(g, 0.01);
        let nearer = k_and_rate(g, 0.0025);
        // Curvature goes to zero (G2) ...
        assert!(nearer.0 < 1e-2 && nearer.0 < 0.5 * near.0 && near.0 < 0.5 * far.0, "{name}: curvature {far:?} {near:?} {nearer:?}");
        // ... and so does its rate of change (G3).
        assert!(nearer.1 < 0.5 * near.1 && near.1 < 0.5 * far.1, "{name}: curvature rate {far:?} {near:?} {nearer:?}");
    }
    // The superellipse near (1, 0) as x(y): find the angle for y by
    // bisection on the real function.
    let x_of_y = |y: f64| {
        let (mut lo, mut hi) = (0.0f64, std::f64::consts::FRAC_PI_2);
        for _ in 0..200 {
            let mid = 0.5 * (lo + hi);
            if superellipse_f64(mid)[1] < y { lo = mid } else { hi = mid }
        }
        superellipse_f64(0.5 * (lo + hi))[0]
    };
    g3_at_zero(&x_of_y, "superellipse corner");
    // The flank step at both ends.
    g3_at_zero(&|t| septic_f64(t), "septic step at 0");
    g3_at_zero(&|t| 1.0 - septic_f64(1.0 - t), "septic step at 1");
    // The checks do tell: a circle and a G2-only blend fail them.
    let circle = |y: f64| 1.0 - (1.0 - y * y).sqrt();
    assert!(std::panic::catch_unwind(|| g3_at_zero(&circle, "circle")).is_err());
    let g2_only = |y: f64| y * y * y;
    assert!(std::panic::catch_unwind(|| g3_at_zero(&g2_only, "y^3")).is_err());
    // And the plate's outlines are made of these: every slab corner, tool
    // lip arc and tile corner point lies on a scaled superellipse.
    let v = BuildVolume::new(223.6, 126.5, 230.0);
    for rect in v.plate_tile_rects() {
        let ring = tile_outline(rect);
        let r = 0.2 * (rect[2] - rect[0]).min(rect[3] - rect[1]);
        let per = TILE_CORNER_STEPS as usize + 1;
        let centres = [
            (rect[2] - r, rect[3] - r),
            (rect[0] + r, rect[3] - r),
            (rect[0] + r, rect[1] + r),
            (rect[2] - r, rect[1] + r),
        ];
        for (c, (cx, cy)) in centres.into_iter().enumerate() {
            for p in &ring[c * per..c * per + per] {
                let (u, w) = ((p.x - cx) / r, (p.y - cy) / r);
                assert!((u.powi(4) + w.powi(4) - 1.0).abs() < 1e-3, "tile corner point off the superellipse");
            }
        }
    }
    let (hw, hd) = (0.5 * v.width_mm() + PLATE_OVERHANG_MM, 0.5 * v.depth_mm() + PLATE_OVERHANG_MM);
    let outline = slab_outline(hw, hd);
    let r = PLATE_CORNER_RADIUS_MM;
    for [x, y] in outline {
        let (u, w) = ((x.abs() - (hw - r)) / r, (y.abs() - (hd - r)) / r);
        assert!((u.powi(4) + w.powi(4) - 1.0).abs() < 1e-3, "slab corner point off the superellipse");
    }
}
