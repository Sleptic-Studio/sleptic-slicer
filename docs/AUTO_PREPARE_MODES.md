# Auto prepare modes: Functional, Hybrid, Artistic

Auto prepare (orient, then supports) can optimise for two different goals, and
resin users mean different things by a "good" result:

- **Functional**: the fastest print, supports only as strict as the part needs
  to print. Jigs, brackets, enclosures, parts that are measured or fitted, not
  looked at. Orientation weighs print time 1.2 times and support work 0.8
  times Balanced (R365; it was 2.5 and 0.6, which laid a Benchy on its back
  on 55 supports and a raft to save a sixth of the print time: a part with a
  flat base stands on it unless Artistic; the largest layer, which the
  adhesion risk weighs, is also measured exactly now, `orient::largest_section`); supports hold every island, leave short ledges and small
  patches to print on their own and keep a 1.5 margin on the pull.
- **Artistic**: the best surface and detail, fully supported. Miniatures,
  busts, display pieces. The traditional resin-slicer approach: angle the part
  so layer lines and support marks are least visible, and hold it with as
  many light tips as it takes, where they show least; print time hardly
  counts (0.2).
- **Hybrid**: a mix. Most everyday prints.

The mode is `sc_print_profiles::orient::PrepareMode` (`quality()` 0, 0.5, 1),
applied to orientation (`orient::mode_weights`, the looks term) and to the
supports (the support planner, `docs/SUPPORT_REBUILD_PLAN.md`, section 6). In
the app it is chosen on the Auto prepare button itself: a split button whose
right-hand part names the mode in use and opens the three, each with a line on
what it is for (`prepare-mode`, saved with the sidebar in `sidebar.json`). A
window narrower than 1700 px has no room for that part: the mode is then
chosen in More ("Auto prepare mode: Functional"), and the button's tooltip names
it. Auto orient on its own stays Functional. The prepare benchmark takes
`SLEPTIC_BENCH_MODE`.

## What makes a part look good (research)

### Layer lines depend on slope, layer height and pixel size

- Stair stepping depends on layer thickness and on the surface's angle to the
  platform; measured SLA roughness falls as the surface angle rises toward
  vertical (Reeves and Cobb; Reeves 1998, University of Texas SFF symposium;
  Delfs 2015).
- Hobby and vendor guides agree on the shape: 0-20 degrees from the plate the
  layer lines are most visible (long contour rings on near-flat slopes), 30-45
  degrees they nearly vanish, steeper they return as a finer pattern
  (Dreaming3D orientation guide; Elegoo's CHITUBOX orientation guide).
- On MSLA the XY pixel adds its own texture (voxel lines on walls), reduced by
  anti-aliasing; light under an LCD mask is blurred by about a pixel, so the
  nominal pixel is a limit, not the whole story (Formlabs, "How pixel size
  impacts accuracy, feature size, surface finish").
- A surface exactly level with the layers has no steps at all.

**In Sleptic** (`orient::stepping`): each face counts how far a voxel stands
off it, `h cos a + 0.5 p sin a` (h layer height, p pixel pitch, a the face's
angle from the plate), times its area, normalised to a 50 um layer. Level
faces count nothing. Down-facing faces count 1.5 times (they print on the peel
side and carry the marks), and detailed areas (the curvature proxy) up to
twice (steps across detail blur the detail itself). Thinner layers and finer
pixels lower it, so the printer and resin actually used decide what a slope
costs.

### Support marks belong where nobody looks

- Supports go on the side facing the plate; orient so they land on surfaces
  that are easy to sand or not aesthetically important, and keep fine detail
  away from the platform (Formlabs, Model orientation).
- Miniatures: lean back 10-15 degrees (busts 20-30) so supports sit on the back
  of the head, shoulders and under arms, never the face (Dreaming3D; Elegoo).
- Cut supports close to the surface so they leave no divot or nub (Formlabs,
  Advanced support removal); a mark on an edge rounds the edge off.

**In Sleptic**: the pose score adds the minutes it takes to hide each mark
(`looks_minutes`: 15 s on a plain patch, 2 minutes on detail, where it often
cannot be fully recovered), counted only as far as people see the surface the
marks land on when the part stands as loaded (each sampled triangle's share of
29 viewing directions, weighted toward eye level and blocked by the part
itself; the support planner prices its marks the same way), and grid contacts
are moved off sharp edges and
ledge rims (`edge_clearance_mm`, `SharpEdges` in `supports.rs`) onto the plain
surface beside them. Island-bottom contacts never move: a part that falls off
its supports looks worse than any mark.

### Light tips: smaller marks with the same hold

- Display models are supported with light tips (0.2 to 0.3 mm) and more of
  them; functional parts with fewer, heavier ones (CHITUBOX light/medium/heavy
  presets; the miniature presets in Lychee).
- A tip holds by its area (diameter squared) and carries the peel of its share
  of the grid (spacing squared). Scaling both by the same factor keeps the hold
  per square millimetre of overhang, so the part is as safe, with marks a
  fraction of the size.

**In Sleptic**: the support planner tries each tip its mode allows (Artistic
0.25 to 0.45 mm, Functional 0.35 to 0.8 mm), adds contacts until every tip
holds its share of each layer's pull, and keeps the tip whose plan costs the
mode least: light tips and more contacts in Artistic, heavier tips and fewer in
Functional. In Hybrid and Artistic that tip is only for contacts nobody sees
(R347): an overhang's contact whose mark shows (its surface is seen from the
viewing directions, or it is on detail) takes the mode's lightest tip, and the
contacts added to carry the load keep the heavier one, on hidden spots first.
Contact depth stays at least two 50 um layers (R84). (The Classic
engine's version of this, `choose_supports_for_mode` scaling its tip and grid
spacing together, applies only with the planner off: `SLEPTIC_BENCH_ENGINE=classic`.)

A tip meets the part at exactly its own diameter (R346): its last stretch is a
nub of the tip's width along the surface normal, from the contact depth inside
the part to clear of it, and the cone widens only past that. A cone sunk into
the part along its own axis crossed the surface 19% wider than the tip on a flat
underside, and in an oval where it met a slant: a larger mark and a stronger
hold than planned, which can tear the part before the support breaks.

### Small parts and over-support in Artistic

Artistic is meant to over-support rather than under-support: these are the
models people want held everywhere. Its "prints on its own" limits are small,
0.3 mm from a wall, strips under 0.3 mm wide, patches under 0.1 mm2 (Hybrid
1.5 mm, 1 mm, 3 mm2; Functional 2 mm, 1 mm, 9 mm2). They are lengths, not
shares of the part, so at 1 mm they covered nearly every overhang of a small
model: at a quarter size butterfly wings went from 133-227 contacts to none,
a Benchy from 90 to 1 (R346).

Auto prepare also sets the structure's shape itself whatever the sidebar
holds: trees on, a 40 degree branch angle, feet 3 to 4 mm across and 0.6 mm
tall with the load (R346). Trees grow in pairs: two branches join only when
neither carries more than twice the other's tips, so tips pair off into Ys and
Ys into trunks, as Lychee and Chitubox grow them; a lone tip could join a
junction of many and fanned out of one point like a broom.

### What stays the same in every mode

Islands, adhesion, reachable contacts, columns that stand on the plate, the 45
degree member limit, reprint risk in orientation: a print that fails looks
worse than any layer line. Functional is allowed a smaller margin on the pull
(1.5 against 2) and lets short ledges print on their own; Artistic makes print
time and support work count far less (0.2 and 0.5 of their weight), so a longer
print with more, smaller, better-placed contacts wins.

## Sources

- Formlabs, Model orientation: https://formlabs.com/support/software/model-orientation/
- Formlabs, How pixel size impacts accuracy, feature size, surface finish:
  https://formlabs.com/blog/sla-3d-printing-pixel-size/
- Formlabs, Advanced support removal techniques:
  https://formlabs.com/support/Advanced-Support-Removal-Techniques/
- Reeves, P. E., Cobb, R. C., surface roughness of SL parts (1998):
  https://utw10945.utweb.utexas.edu/Manuscripts/1998/1998-20-Reeves.pdf
- Delfs et al. (2015), surface roughness and build angle:
  https://utw10945.utweb.utexas.edu/sites/default/files/2015/2015-107-Delfs.pdf
- Elegoo wiki, Model orientation and support generation in CHITUBOX:
  https://wiki.elegoo.com/mars/model-orientation-and-support-generation-in-chitubox
- Dreaming3D, The complete guide to resin print orientation:
  https://dreaming3d.net/blogs/news/the-complete-guide-to-resin-print-orientation-master-the-45-degree-rule-and-when-to-break-it
