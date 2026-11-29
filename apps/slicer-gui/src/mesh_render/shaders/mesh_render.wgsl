// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0

// Models and supports. Field for field this is `Uniforms` in frame.rs; the
// plate and cap pipelines read the same buffer.
struct Scene {
    clip_from_world: mat4x4<f32>,
    // xyz: towards the light. w: Preview's cut height (huge when not cut).
    light: vec4<f32>,
    // The build volume in mm. volume_lo.w: one layer's thickness.
    volume_lo: vec4<f32>,
    volume_hi: vec4<f32>,
    // x: wall warning bits (plate.wgsl). yzw: the selected support colour,
    // 0..255.
    walls: vec4<u32>,
    // xy: cap shift, z: 1 in the light theme, w: cure shade.
    extra: vec4<f32>,
    plate_walls: array<vec4<u32>, 2>,
    // rgb: the resin's colour, which models are drawn in (R121), sRGB;
    // a: 1 opaque, 0 a translucent resin.
    resin: vec4<f32>,
    // The camera's back (towards the eye) and up directions (R309).
    view_back: vec4<f32>,
    view_up: vec4<f32>,
    // The variable layer height tool (R355): x the plate's top in mm (0:
    // closed), y the print's layer height, z the thinnest, w the graph
    // pointer's height (< 0 none).
    layer_shading: vec4<f32>,
    // 512 samples over the plate's height, two to a row: layer height and
    // the layers below.
    layer_samples: array<vec4<f32>, 256>,
};

// One part, bound with a dynamic offset before its draw.
struct Part {
    world_from_model: mat4x4<f32>,
    // x: selected. y: some vertex is outside the build volume.
    // z: 0 model, 1 support, 2 the selected support.
    // w: bit 0 seam, bits 1..15 plate column, bits 16.. plate row.
    state: vec4<u32>,
    // Support paint: xyz centre (model space), w radius; w > 0 asks for
    // supports, w < 0 forbids them, w = 0 ends the list.
    brushes: array<vec4<f32>, 256>,
};

@group(0) @binding(0) var<uniform> scene: Scene;
@group(1) @binding(0) var<uniform> part: Part;

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) world: vec3<f32>,
    // Flat: one value for the whole part, never blended between parts.
    @location(1) @interpolate(flat) state: vec4<u32>,
    // Centroid: an MSAA edge sample outside the triangle must not
    // extrapolate a part resting on the plate to below it, which painted red
    // specks along its bottom edge (R58).
    @location(2) @interpolate(perspective, centroid) on_plate: vec3<f32>,
    @location(3) model: vec3<f32>,
    @location(4) normal: vec3<f32>,
    // How far the surface lies in a hollow, 0..1 (R316).
    @location(5) cavity: f32,
};

// sc_scene::PLATE_GAP_MM: the space between plates laid out in a grid.
const PLATE_GAP_MM: f32 = 40.0;

@vertex
fn vertex_stage(@location(0) corner: vec3<f32>, @location(1) normal: vec3<f32>, @location(2) cavity: f32) -> Varyings {
    let m = part.world_from_model;
    let world = m * vec4<f32>(corner, 1.0);
    var v: Varyings;
    v.position = scene.clip_from_world * world;
    v.world = world.xyz;
    v.model = corner;
    // The cofactor matrix keeps normals square to the surface under uneven
    // scaling; a mirror flips their sign, which the lighting ignores.
    let a = m[0].xyz;
    let b = m[1].xyz;
    let c = m[2].xyz;
    v.normal = mat3x3<f32>(cross(b, c), cross(c, a), cross(a, b)) * normal;
    v.state = part.state;
    v.cavity = cavity;
    // Position relative to the part's own plate, whose grid cell is packed
    // in state.w (rows go towards -Y).
    let cell = vec2<f32>(f32((part.state.w >> 1u) & 0x7fffu), -f32(part.state.w >> 16u));
    let pitch = scene.volume_hi.xy - scene.volume_lo.xy + vec2<f32>(PLATE_GAP_MM);
    v.on_plate = world.xyz - vec3<f32>(cell * pitch, 0.0);
    return v;
}

// Out of the build volume: a pink wash over the whole part, and solid red
// where the surface is actually outside.
const OUTSIDE_WASH: vec3<f32> = vec3<f32>(0.95, 0.55, 0.55);
const OUTSIDE_RED: vec3<f32> = vec3<f32>(1.00, 0.15, 0.15);
const WASH_AMOUNT: f32 = 0.55;
// BuildVolume's CONTAINS_TOLERANCE_MM, so rounding never reddens a part
// standing on the plate.
const TOLERANCE_MM: f32 = 0.001;

// The cured layer's violet, as in cap.wgsl.
const UV_BRIGHT: vec3<f32> = vec3<f32>(0.635, 0.349, 1.0);
const UV_DARK: vec3<f32> = vec3<f32>(0.294, 0.0, 0.510);

const SUPPORT_LIGHTEN: f32 = 0.06;

// Lighting (R309: the resin's colour came out dark and muddy). Colours are
// sRGB, as written in the resin table; light is added in linear light and
// the sum written back as sRGB (the target is a plain 8-bit texture). The
// lights ride with the camera, as PrusaSlicer's: a key from the upper left
// with a satin highlight, a fill from the front right, and a sky-to-floor
// ambient. A face square to the view shows the resin's own colour.
// R315: a print in a photo has bright tops and deep shadows; little
// ambient and a strong key give that range (the first values were flat).
const KEY_DIR: vec3<f32> = vec3<f32>(-0.4575, 0.4575, 0.7625);
const FILL_DIR: vec3<f32> = vec3<f32>(0.6985, 0.1397, 0.6985);
const KEY: f32 = 0.95;
const FILL: f32 = 0.18;
const SKY: f32 = 0.16;
const FLOOR_LIGHT: f32 = 0.05;
const SHEEN: f32 = 0.10;
// R316: light that reaches a hollow. Recesses of a real print are dark:
// the ambient and fill reach a deep crease at this share, the key at the
// mean of that and 1.
const HOLLOW_LIGHT: f32 = 0.25;
const SHEEN_POWER: f32 = 48.0;
// Clear resin (R315: it was drawn as an opaque near-white): seen through,
// more so face on, nearly solid at grazing edges, with a glossy highlight.
const GLASS_FACE: f32 = 0.30;
const GLASS_EDGE: f32 = 0.85;
const GLASS_SHINE: f32 = 0.45;
const GLASS_SHINE_POWER: f32 = 90.0;

fn to_linear(c: vec3<f32>) -> vec3<f32> {
    let low = c / 12.92;
    let high = pow((c + vec3<f32>(0.055)) / 1.055, vec3<f32>(2.4));
    return select(high, low, c <= vec3<f32>(0.04045));
}

fn to_srgb(c: vec3<f32>) -> vec3<f32> {
    let x = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));
    let low = x * 12.92;
    let high = 1.055 * pow(x, vec3<f32>(1.0 / 2.4)) - vec3<f32>(0.055);
    return select(high, low, x <= vec3<f32>(0.0031308));
}

// `colour` (sRGB) lit at a surface of normal `n` (world space, facing the
// viewer), returned as sRGB with its coverage: 1 opaque, less for clear
// resin, which the plate and supports show through.
fn lit(colour: vec3<f32>, n: vec3<f32>, clear: bool, cavity: f32) -> vec4<f32> {
    let back = normalize(scene.view_back.xyz);
    let up = normalize(scene.view_up.xyz);
    let right = cross(up, back);
    let key = normalize(KEY_DIR.x * right + KEY_DIR.y * up + KEY_DIR.z * back);
    let fill = normalize(FILL_DIR.x * right + FILL_DIR.y * up + FILL_DIR.z * back);
    let ambient = mix(FLOOR_LIGHT, SKY, 0.5 + 0.5 * n.z);
    let open = mix(1.0, HOLLOW_LIGHT, clamp(cavity, 0.0, 1.0));
    let diffuse = (ambient + FILL * max(dot(n, fill), 0.0)) * open
        + KEY * max(dot(n, key), 0.0) * (0.5 + 0.5 * open);
    let half_way = normalize(key + back);
    let sheen = SHEEN * pow(max(dot(n, half_way), 0.0), SHEEN_POWER);
    if (clear) {
        // Tinted glass: the resin's colour lit softly (light passes
        // through, so less contrast), a sharp glossy highlight, and more
        // cover towards the silhouette, as a clear print's edges read.
        let edge = pow(1.0 - max(dot(n, back), 0.0), 2.5);
        let shine = GLASS_SHINE * pow(max(dot(n, half_way), 0.0), GLASS_SHINE_POWER);
        let body = to_linear(colour) * (0.55 + 0.45 * diffuse);
        let cover = clamp(mix(GLASS_FACE, GLASS_EDGE, edge) + shine, 0.0, 1.0);
        return vec4<f32>(to_srgb(body + vec3<f32>(shine / max(cover, 0.05))), cover);
    }
    return vec4<f32>(to_srgb(to_linear(colour) * diffuse + vec3<f32>(sheen)), 1.0);
}
const SEAM_GREY: vec3<f32> = vec3<f32>(0.22, 0.24, 0.28);
// The variable layer height tool's scale, the same whatever the resin (a
// blue resin hid a blue tint): the app's tan at the print's own height to
// its blue at the thinnest; the pointer's line white.
const FULL_TAN: vec3<f32> = vec3<f32>(0.86, 0.75, 0.58);
const THIN_BLUE: vec3<f32> = vec3<f32>(0.20, 0.50, 0.95);
const POINTER_LINE: vec3<f32> = vec3<f32>(1.0, 1.0, 1.0);

fn layer_sample(k: u32) -> vec2<f32> {
    let row = scene.layer_samples[k / 2u];
    return select(row.zw, row.xy, k % 2u == 0u);
}

// A model while the variable layer height tool is open: tan at the print's
// own layer height, bluer where its layers are thinner, every other layer a
// shade darker (faded out once the layers are finer than the screen can
// show), and a white line at the graph pointer's height. The resin's colour
// is not used: the scale reads the same on every resin.
fn layer_shaded(z: f32) -> vec3<f32> {
    let s = scene.layer_shading;
    let at = clamp(z / max(s.x, 1e-3), 0.0, 1.0) * 511.0;
    let k = min(u32(floor(at)), 510u);
    let t = at - f32(k);
    let sample = mix(layer_sample(k), layer_sample(k + 1u), t);
    let thin = clamp((s.y - sample.x) / max(s.y - s.z, 1e-6), 0.0, 1.0);
    var shaded = mix(FULL_TAN, THIN_BLUE, thin);
    // Derivatives before any branch: they need uniform control flow.
    let across = fwidth(sample.y);
    let pixel = fwidth(z);
    let stripe = f32((u32(floor(sample.y)) & 1u) == 1u);
    shaded = shaded * (1.0 - 0.10 * stripe * clamp(1.5 - 2.0 * across, 0.0, 1.0));
    if (s.w >= 0.0 && abs(z - s.w) < max(1.5 * pixel, 0.02)) {
        shaded = POINTER_LINE;
    }
    return shaded;
}
const PAINT_KEEP: vec3<f32> = vec3<f32>(0.33, 0.72, 0.42);

// The colour before lighting, warnings and Preview.
fn surface_colour(v: Varyings) -> vec3<f32> {
    let support = v.state.z;
    var own = scene.resin.rgb;
    if (support == 2u) {
        own = vec3<f32>(scene.walls.yzw) / 255.0;
    } else if (support != 0u) {
        // Supports print in the same resin (R293): its colour, a touch
        // lighter so they read apart from the part.
        own = mix(scene.resin.rgb, vec3<f32>(1.0), SUPPORT_LIGHTEN);
    }
    // R311: a selected part keeps its resin's colour; the outline alone
    // shows the selection (the maintainer wanted no tint).
    var colour = own;
    if ((v.state.w & 1u) != 0u) {
        colour = SEAM_GREY;
    }
    var asked = false;
    var forbidden = false;
    for (var k = 0u; k < 256u; k++) {
        let brush = part.brushes[k];
        if (brush.w == 0.0) {
            break;
        }
        if (distance(v.model, brush.xyz) <= abs(brush.w)) {
            asked = asked || brush.w > 0.0;
            forbidden = forbidden || brush.w < 0.0;
        }
    }
    if (asked) {
        colour = PAINT_KEEP;
    }
    if (forbidden) {
        colour = mix(own, vec3<f32>(0.0), 0.55);
    }
    return colour;
}

@fragment
fn fragment_stage(v: Varyings) -> @location(0) vec4<f32> {
    // Preview cuts everything above the chosen layer.
    let cut = scene.light.w;
    if (v.world.z > cut) {
        discard;
    }
    // Smooth vertex normals (R90); the screen-space facet normal is only a
    // fallback for a degenerate one.
    var n = normalize(cross(dpdx(v.world), dpdy(v.world)));
    if (dot(v.normal, v.normal) > 1e-12) {
        n = normalize(v.normal);
    }
    // Two-sided: a face turned away is lit as its other side, so winding
    // never matters.
    if (dot(n, scene.view_back.xyz) < 0.0) {
        n = -n;
    }
    let clear = scene.resin.a < 0.5 && v.state.z != 2u;

    let p = v.on_plate;
    let outside = any(p < scene.volume_lo.xyz - vec3<f32>(TOLERANCE_MM))
        || any(p > scene.volume_hi.xyz + vec3<f32>(TOLERANCE_MM));
    // Worked out for every pixel (its derivatives need uniform control
    // flow) and used on models while the tool is open.
    let plain = surface_colour(v);
    let layered = layer_shaded(v.world.z);
    let base = select(plain, layered, scene.layer_shading.x > 0.0 && v.state.z == 0u);
    var colour = mix(base, OUTSIDE_WASH, f32(v.state.y) * WASH_AMOUNT);
    if (outside) {
        colour = OUTSIDE_RED;
    }

    // Preview: the slab one layer thick under the cut is the layer curing,
    // lit violet on its walls as well as its face; just below it the walls
    // pick up a faint violet bleed, like the cap's glow.
    let layer = scene.volume_lo.w;
    if (cut < 1.0e30 && layer > 0.0 && !outside) {
        let uv = mix(UV_BRIGHT, UV_DARK, clamp(scene.extra.w, 0.0, 1.0));
        let below = cut - v.world.z;
        // A micron of margin: a flat face lying on the layer's bottom
        // flickered in and out on interpolation noise.
        if (below < layer - 0.001) {
            return vec4<f32>(uv, 1.0);
        }
        let steepness = 1.0 - abs(n.z);
        let bleed = 0.35 * steepness * exp(-max(below - layer, 0.0) / max(layer, 0.02));
        let shaded = lit(colour, n, clear && !outside, v.cavity);
        return vec4<f32>(mix(shaded.rgb, uv, bleed), max(shaded.a, bleed));
    }
    // Out of the build volume stays solid red, clear resin or not.
    return lit(colour, n, clear && !outside, v.cavity);
}
