// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! Newer Anycubic ZIP jobs, implemented from the supplied 2026-11-21 AZF spec.
//!
//! Inputs are already in screen coordinates. Neither PW0 encoding nor the
//! Mono 4 Ultra's rotation metadata applies another image transform. Software
//! round trips do not establish physical orientation or firmware precedence.
//! The controller cannot express per-layer waits, retract settings or PWM;
//! requests for those are rejected instead of silently losing print controls.
use super::{EncodedLayer, LayerFacts, NativeJob, NativeLayer, NativeWriter, Rgb};
use crate::WriterError;
use std::io::Write;

#[derive(Clone, Copy, Debug)]
struct Machine {
    extension: &'static str,
    name: &'static str,
    picture: &'static str,
    resolution: [u32; 2],
    display: [f64; 2],
    height: f64,
    pitch: [f64; 2],
}

const MACHINES: [Machine; 6] = [
    Machine {
        extension: "pwsz",
        name: "Anycubic Photon Mono M7 Pro",
        picture: "Anycubic_Photon_Mono_M7Pro.png",
        resolution: [13312, 5120],
        display: [223.642, 126.48],
        height: 230.0,
        pitch: [16.8, 24.8],
    },
    Machine {
        extension: "pm7",
        name: "Anycubic Photon Mono M7",
        picture: "Anycubic_Photon_Mono_M7.png",
        resolution: [13312, 5120],
        display: [223.642, 126.48],
        height: 230.0,
        pitch: [16.8, 24.8],
    },
    Machine {
        extension: "pm7m",
        name: "Anycubic Photon Mono M7 Max",
        picture: "Anycubic_Photon_Mono_M7Max.png",
        resolution: [6480, 3600],
        display: [297.5, 164.0],
        height: 300.0,
        pitch: [46.0, 46.0],
    },
    Machine {
        extension: "pm4u",
        name: "Anycubic Photon Mono 4 Ultra",
        picture: "Anycubic_Photon_Mono_4_Ultra.png",
        resolution: [9024, 5120],
        display: [153.408, 87.04],
        height: 165.0,
        pitch: [17.0, 17.0],
    },
    Machine {
        extension: "pp1",
        name: "Anycubic Photon P1",
        picture: "Anycubic_Photon_P1.png",
        resolution: [13312, 5120],
        display: [223.642, 125.976],
        height: 230.0,
        pitch: [16.8, 24.8],
    },
    Machine {
        extension: "pp1m",
        name: "Anycubic Photon P1 Max",
        picture: "Anycubic_Photon_P1Max.png",
        resolution: [11520, 8640],
        display: [285.696, 214.272],
        height: 300.0,
        pitch: [24.8, 24.8],
    },
];

macro_rules! writers {
    ($( $name:ident, $index:literal, $extension:literal; )*) => {
        $(
            #[doc = concat!("Writes single-resin raster jobs with the .", $extension, " extension.")]
            #[derive(Debug, Default)]
            pub struct $name;
            impl NativeWriter for $name {
                fn encode_layer(&self, job: &NativeJob, index: usize, pixels: &[u8], _facts: LayerFacts) -> Result<Vec<u8>, WriterError> {
                    validate_resolution(job, MACHINES[$index])?;
                    if index >= job.layers.len() || pixels.len() != pixel_count(job) {
                        return Err(invalid("AZF layer index or pixel count mismatch"));
                    }
                    Ok(encode(pixels))
                }
                fn write_file(&self, job: &NativeJob, layers: &[EncodedLayer], out: &mut dyn Write) -> Result<(), WriterError> {
                    write(job, layers, out, MACHINES[$index])
                }
            }
        )*
        /// Select the exact extension/machine pair used by printer profiles.
        pub fn writer_for(format: &str, version: &str) -> Option<Box<dyn NativeWriter>> {
            match (format, version) {
                $(("azf", $extension) => Some(Box::new($name)),)*
                _ => None,
            }
        }
    }
}
writers! {
    Pwsz, 0, "pwsz";
    Pm7, 1, "pm7";
    Pm7m, 2, "pm7m";
    Pm4u, 3, "pm4u";
    Pp1, 4, "pp1";
    Pp1m, 5, "pp1m";
}

fn invalid(reason: impl ToString) -> WriterError {
    WriterError::OutputPathInvalid {
        reason: reason.to_string(),
    }
}

fn pixel_count(job: &NativeJob) -> usize {
    job.resolution[0] as usize * job.resolution[1] as usize
}

fn validate_resolution(job: &NativeJob, machine: Machine) -> Result<(), WriterError> {
    if job.resolution != machine.resolution || job.version != machine.extension {
        return Err(invalid(
            "AZF requires the selected machine's exact resolution and extension",
        ));
    }
    Ok(())
}

// Quantization precedes grouping: two distinct source greys can share a run.
// Runs deliberately cross scanlines; flushing rows breaks sample byte equality.
fn encode(pixels: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut at = 0;
    while at < pixels.len() {
        let q = pixels[at] >> 4;
        let mut end = at + 1;
        while end < pixels.len() && pixels[end] >> 4 == q {
            end += 1;
        }
        let limit = if q == 0 || q == 15 { 4095 } else { 15 };
        while at < end {
            let count = (end - at).min(limit);
            if limit == 4095 {
                bytes.push((q << 4) | (count >> 8) as u8);
                bytes.push(count as u8);
            } else {
                bytes.push((q << 4) | count as u8);
            }
            at += count;
        }
    }
    bytes
}

// Checking caller-supplied encoded layers prevents malformed streams becoming
// otherwise valid ZIPs. It needs no full-resolution decompression allocation.
fn validate_stream(bytes: &[u8], pixels: usize) -> Result<(), WriterError> {
    let (mut at, mut total) = (0, 0usize);
    while at < bytes.len() {
        let b = bytes[at];
        at += 1;
        let count = if b >> 4 == 0 || b >> 4 == 15 {
            let next = *bytes
                .get(at)
                .ok_or_else(|| invalid("truncated AZF PW0 token"))?;
            at += 1;
            ((b as usize & 15) << 8) | next as usize
        } else {
            b as usize & 15
        };
        total = total
            .checked_add(count)
            .ok_or_else(|| invalid("AZF run overflow"))?;
        if count == 0 || total > pixels {
            return Err(invalid("AZF zero run or excess pixels"));
        }
    }
    if total != pixels {
        return Err(invalid("AZF raster underfilled"));
    }
    Ok(())
}

// Resolve f32 application inputs to micrometres before accumulation, rather
// than repeatedly adding their binary rounding errors to the controller's Z.
fn decimal(value: f32) -> f64 {
    (value as f64 * 1_000_000.0).round() / 1_000_000.0
}
fn speed(value: f32) -> f64 {
    decimal(value) / 60.0
}
fn lift(layer: &NativeLayer) -> f64 {
    layer.lift.iter().map(|s| decimal(s.distance_mm)).sum()
}
fn processes(job: &NativeJob) -> (&NativeLayer, &NativeLayer) {
    let normal = job
        .normal_process
        .as_ref()
        .or_else(|| super::normal_layer(job))
        .unwrap();
    let bottom = job
        .bottom_process
        .as_ref()
        .or_else(|| job.layers.iter().find(|l| l.is_bottom))
        .unwrap_or(&job.layers[0]);
    (bottom, normal)
}

fn validate_process(layer: &NativeLayer) -> Result<(), WriterError> {
    let values = [
        layer.height_mm,
        layer.z_mm,
        layer.exposure_s,
        layer.light_off_s,
        layer.wait_before_lift_s,
        layer.wait_after_lift_s,
        layer.wait_after_retract_s,
    ];
    if values.iter().any(|v| !v.is_finite() || *v < 0.0)
        || layer.height_mm <= 0.0
        || decimal(layer.height_mm) == 0.0
    {
        return Err(invalid(
            "AZF layer heights must be positive and settings finite/nonnegative",
        ));
    }
    for stage in layer.lift.iter().chain(&layer.retract) {
        if !stage.distance_mm.is_finite()
            || stage.distance_mm < 0.0
            || !stage.speed_mm_min.is_finite()
            || stage.speed_mm_min < 0.0
            || (stage.distance_mm > 0.0 && decimal(stage.speed_mm_min) <= 0.0)
        {
            return Err(invalid(
                "AZF motion requires nonnegative distance and positive speed",
            ));
        }
    }
    // There is no independent retract-distance field. Native retract order is
    // fast then slow, opposite to the slow-then-fast lift stages in the schema.
    let two = layer.lift[1].distance_mm > 0.0;
    let down = if two {
        [layer.retract[1], layer.retract[0]]
    } else {
        layer.retract
    };
    if layer
        .lift
        .iter()
        .zip(down)
        .any(|(up, down)| decimal(up.distance_mm) != decimal(down.distance_mm))
    {
        return Err(invalid(
            "AZF cannot represent independent retract distances",
        ));
    }
    // The light-off delay is written as the wait before the lift (the
    // same pause: light off, plate still), R287 review.
    if layer.light_pwm != 255 {
        return Err(invalid("AZF has no light PWM field"));
    }
    Ok(())
}

fn validate(job: &NativeJob, layers: &[EncodedLayer], machine: Machine) -> Result<(), WriterError> {
    validate_resolution(job, machine)?;
    // Nine non-raster entries; 65535 is the reserved ZIP64 count sentinel.
    if job.layers.is_empty()
        || layers.len() != job.layers.len()
        || layers.len() + 9 >= u16::MAX as usize
    {
        return Err(invalid(
            "AZF needs matching nonempty layers within classic ZIP limits",
        ));
    }
    if job.bottom_layers as usize > layers.len()
        || job.transition_layers as usize > layers.len() - job.bottom_layers as usize
    {
        return Err(invalid(
            "AZF bottom/transition counts exceed the layer count",
        ));
    }
    let values = [
        job.display_mm[0],
        job.display_mm[1],
        job.machine_z_mm,
        job.print_time_s,
        job.volume_ml,
        job.weight_g,
        job.cost,
    ];
    if values.iter().any(|v| !v.is_finite() || *v < 0.0)
        || [
            job.density_g_per_ml,
            job.price_per_litre,
            job.price_per_kg,
            job.nominal_layer_height_mm,
        ]
        .into_iter()
        .flatten()
        .any(|v| !v.is_finite() || v < 0.0)
        || job.density_g_per_ml == Some(0.0)
        || job.nominal_layer_height_mm == Some(0.0)
    {
        return Err(invalid(
            "AZF dimensions/estimates must be finite and nonnegative",
        ));
    }
    let (bottom, normal) = processes(job);
    if job
        .software_version
        .as_ref()
        .is_some_and(|v| v.is_empty() || !v.bytes().all(|b| (b' '..=b'~').contains(&b)))
    {
        return Err(invalid(
            "AZF software version must be nonempty printable ASCII",
        ));
    }
    validate_process(bottom)?;
    validate_process(normal)?;
    if (bottom.lift[1].distance_mm > 0.0) != (normal.lift[1].distance_mm > 0.0) {
        return Err(invalid("AZF has one global two-stage motion flag"));
    }
    let mut z = 0.0;
    for (i, (layer, encoded)) in job.layers.iter().zip(layers).enumerate() {
        validate_process(layer)?;
        z += decimal(layer.height_mm);
        if (layer.z_mm as f64 - z).abs() > 0.0001 {
            return Err(invalid("AZF layer top Z must equal cumulative thickness"));
        }
        // The file has one bottom and one normal set of motion and waits;
        // a layer differing from its set (a transition layer blending the
        // two) prints with that set (R287 review: refusing it made every
        // resin with transition layers impossible to export).
        if layer.is_bottom != (i < job.bottom_layers as usize) {
            return Err(invalid("AZF bottom layers must come first"));
        }
        if encoded.bytes.len() >= u32::MAX as usize {
            return Err(invalid("AZF member exceeds classic ZIP limit"));
        }
        validate_stream(&encoded.bytes, pixel_count(job))?;
    }
    if z > if job.machine_z_mm > 0.0 {
        decimal(job.machine_z_mm)
    } else {
        machine.height
    } {
        return Err(invalid("AZF job exceeds machine height"));
    }
    let p = &job.preview;
    if (p.width as usize).checked_mul(p.height as usize) != Some(p.pixels.len())
        || (p.width == 0) != (p.height == 0)
    {
        return Err(invalid("AZF preview dimensions do not match its pixels"));
    }
    Ok(())
}

// A small ordered JSON builder avoids adding a serialization dependency. Only
// finite validated job numbers and specification literals enter raw values.
fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0}'..='\u{1f}' => out.push_str(&format!("\\u{:04x}", c as u32)),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}
fn object(fields: &[(&str, String)]) -> String {
    format!(
        "{{{}}}",
        fields
            .iter()
            .map(|(k, v)| format!("{}:{v}", quote(k)))
            .collect::<Vec<_>>()
            .join(",")
    )
}
fn array(values: &[String]) -> String {
    format!("[{}]", values.join(","))
}
macro_rules! obj { ($($key:literal => $value:expr),* $(,)?) => { object(&[$(($key, ($value).to_string())),*]) }; }

// The whitespace pass handles quoted escapes and UTF-8 without interpreting
// numbers, preserving every finite decimal literal in the supplied defaults.
fn pretty(compact: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut depth, mut quoted, mut escaped) = (0usize, false, false);
    let bytes = compact.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if quoted {
            out.push(b);
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                quoted = false;
            }
            continue;
        }
        match b {
            b'"' => {
                quoted = true;
                out.push(b);
            }
            b'{' | b'[' => {
                out.push(b);
                depth += 1;
                if bytes.get(i + 1).is_some_and(|b| *b != b'}' && *b != b']') {
                    out.push(b'\n');
                    out.extend(std::iter::repeat_n(b'\t', depth));
                }
            }
            b'}' | b']' => {
                depth -= 1;
                if i > 0 && bytes[i - 1] != b'{' && bytes[i - 1] != b'[' {
                    out.push(b'\n');
                    out.extend(std::iter::repeat_n(b'\t', depth));
                }
                out.push(b);
            }
            b',' => {
                out.extend_from_slice(b",\n");
                out.extend(std::iter::repeat_n(b'\t', depth));
            }
            b':' => out.extend_from_slice(b": "),
            b if b.is_ascii_whitespace() => {}
            _ => out.push(b),
        }
    }
    out
}

fn stage(height: f64, up: f64, down: f64) -> String {
    obj!("down_speed" => down, "height" => height, "up_speed" => up)
}
fn stages(layer: &NativeLayer) -> [String; 2] {
    let two = layer.lift[1].distance_mm > 0.0;
    let retract = if two {
        [layer.retract[1], layer.retract[0]]
    } else {
        [layer.retract[0]; 2]
    };
    std::array::from_fn(|i| {
        stage(
            decimal(layer.lift[i].distance_mm),
            speed(layer.lift[if two { i } else { 0 }].speed_mm_min),
            speed(retract[i].speed_mm_min),
        )
    })
}

fn settings(job: &NativeJob, machine: Machine) -> String {
    let [w, h] = machine.resolution;
    let display = display(job, machine);
    let mut mt = vec![
        ("version", quote("3")),
        (
            "child_screen",
            array(&[obj!("x" => 0, "y" => 0, "width" => w, "height" => h)]),
        ),
        ("key_suffix", quote(machine.extension)),
        ("key_image_format", quote("pwszImg")),
        ("max_file_version", "518".into()),
        ("max_samples", "16".into()),
        ("raster_segments_capacity", "100000".into()),
        (
            "raster_antialiasing",
            job.anti_aliasing.clamp(1, 16).to_string(),
        ),
        ("name", quote(machine.name)),
        ("prev_back_color", "[0.0078125,0.28125,0.390625]".into()),
        ("prev_model_color", "[0.8046875,0.8046875,0.8046875]".into()),
        (
            "prev_supports_color",
            "[0.07421875,0.92578125,0.9296875]".into(),
        ),
        ("prev_image_size", "[224,168]".into()),
        (
            "prev2_back_color",
            "[0.07842999696731567,0.1058799996972084,0.16077999770641327]".into(),
        ),
        ("prev2_image_size", "[336,252]".into()),
        (
            "cloudprev_back_color",
            "[0.0078125,0.28125,0.390625]".into(),
        ),
        ("cloudprev_imag_size", "[800,600]".into()),
        ("property", "119".into()),
        ("print_xsize", display[0].to_string()),
        ("print_ysize", display[1].to_string()),
        (
            "print_zsize",
            if job.machine_z_mm > 0.0 {
                decimal(job.machine_z_mm)
            } else {
                machine.height
            }
            .to_string(),
        ),
        ("res_x", w.to_string()),
        ("res_y", h.to_string()),
        ("xy_pixel", machine.pitch[0].to_string()),
        ("xy_pixel_y", machine.pitch[1].to_string()),
    ];
    if machine.extension == "pm4u" {
        mt.push(("rotate_z", "180".into()));
    }
    let (bottom, normal) = processes(job);
    let [b0, b1] = stages(bottom);
    let [n0, n1] = stages(normal);
    let resin_name = if job.resin_name.is_empty() {
        "sleptic_resin"
    } else {
        &job.resin_name
    };
    let name = if matches!(machine.extension, "pp1" | "pp1m") {
        format!("Anycubic@{resin_name}@NFEP@normal_print")
    } else {
        "sleptic_resin".into()
    };
    let mut property = vec![
        (
            "version",
            quote(if matches!(machine.extension, "pp1" | "pp1m") {
                "4"
            } else {
                "3"
            }),
        ),
        ("code", quote("10")),
        ("currency", quote(currency(job))),
        ("name", quote(&name)),
        ("price", price(job).to_string()),
        (
            "type",
            quote(if job.resin_type.is_empty() {
                "Resin"
            } else {
                &job.resin_type
            }),
        ),
        ("volume", "1000".into()),
        ("subfunc_code", "0".into()),
        ("target_temperature", "25".into()),
        ("density", density(job).to_string()),
    ];
    if matches!(machine.extension, "pp1" | "pp1m") {
        property.extend([
            ("brand_name", quote("Anycubic")),
            ("resin_name", quote(resin_name)),
            ("film_name", quote("NFEP")),
            ("setting_name", quote("normal_print")),
        ]);
    }
    let user = obj!(
        "version" => quote("2"), "property" => object(&property),
        "slicepara" => obj!(
            "anti_count" => 1, "blur_level" => 0, "gray_level" => 0,
            "bott_layers" => job.bottom_layers, "bott_time" => decimal(bottom.exposure_s),
            "exposure_time" => decimal(normal.exposure_s), "off_time" => decimal(normal.wait_after_retract_s),
            "use_indivi_layerpara" => 1, "use_random_erode" => 0,
            "zdown_speed" => speed(normal.retract[if normal.lift[1].distance_mm > 0.0 {1} else {0}].speed_mm_min),
            "zthick" => decimal(job.nominal_layer_height_mm.unwrap_or(job.layers[0].height_mm)),
            "zup_height" => lift(normal), "zup_speed" => speed(normal.lift[0].speed_mm_min),
            "bott_off_time" => decimal(bottom.wait_after_retract_s),
            "bott_wait_before_lift" => decimal(bottom.wait_before_lift_s + bottom.light_off_s),
            "wait_before_lift" => decimal(normal.wait_before_lift_s + normal.light_off_s),
            "bott_wait_after_lift" => decimal(bottom.wait_after_lift_s),
            "wait_after_lift" => decimal(normal.wait_after_lift_s)
        ),
        "slice_extpara" => obj!(
            "version" => quote("3"), "multi_state_used" => u8::from(normal.lift[1].distance_mm > 0.0),
            "transition_layercount" => job.transition_layers, "transition_type" => 0,
            "intelli_mode" => 0, "max_acceleration" => 2, "exposure_compensate" => 0,
            "separate_support_exposure_delayed" => 0,
            "multi_state_paras" => obj!("bott_0" => b0, "bott_1" => b1, "normal_0" => n0, "normal_1" => n1)
        ), "depth_penetration_curve" => depth(false)
    );
    obj!("version" => quote("3"), "machine_type" => object(&mt),
        "machine_extern" => obj!(
            "version" => quote("3"), "alias" => quote(machine.name), "picture" => quote(machine.picture),
            "cloud_property" => 0, "device_cn_code" => quote(""),
            "active_resins" => array(&[quote(&name)]), "user_resins" => array(&[user]),
            "factory_resins" => factories(), "firmware_calc_print_time" => 1,
            "firmware_calc_print_time_paras" => TIME_PARAMETERS,
            "firmware_calc_exp_time_paras" => EXPOSURE_PARAMETERS
        )
    )
}

fn currency(job: &NativeJob) -> &str {
    if job.currency.is_empty() {
        "USD"
    } else {
        &job.currency
    }
}
fn density(job: &NativeJob) -> f64 {
    job.density_g_per_ml.map(decimal).unwrap_or(1.2)
}
fn price(job: &NativeJob) -> f64 {
    job.price_per_kg
        .map(|p| decimal(p) * density(job))
        .or_else(|| job.price_per_litre.map(decimal))
        .unwrap_or(0.0)
}
fn display(job: &NativeJob, machine: Machine) -> [f64; 2] {
    std::array::from_fn(|i| {
        if job.display_mm[i] > 0.0 && job.display_mm[i] != machine.display[i] as f32 {
            decimal(job.display_mm[i])
        } else {
            machine.display[i]
        }
    })
}

fn controller(job: &NativeJob) -> String {
    let mut z = 0.0;
    let paras: Vec<_> = job
        .layers
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let value = obj!("exposure_time" => decimal(l.exposure_s), "layer_index" => i,
            "layer_minheight" => (z * 1_000_000.0_f64).round()/1_000_000.0,
            "layer_thickness" => decimal(l.height_mm), "zup_height" => lift(l),
            "zup_speed" => speed(l.lift[0].speed_mm_min));
            z += decimal(l.height_mm);
            value
        })
        .collect();
    obj!("count" => job.layers.len(), "paras" => array(&paras))
}

fn scene(job: &NativeJob) -> Vec<u8> {
    let mut bytes = vec![0; 400 + 64 * job.layers.len()];
    bytes[..16].copy_from_slice(b"ANYCUBIC-PWSZ\0\0\0");
    bytes[80..84].copy_from_slice(&3u32.to_le_bytes());
    bytes[84..88].copy_from_slice(&1u32.to_le_bytes());
    bytes[96..100].copy_from_slice(&1f32.to_le_bytes());
    let count = (job.layers.len() as u32).to_le_bytes();
    bytes[100..104].copy_from_slice(&count);
    bytes[388..392].copy_from_slice(b"<---");
    bytes[392..396].copy_from_slice(&count);
    let mut z = 0.0;
    for (i, l) in job.layers.iter().enumerate() {
        z += decimal(l.height_mm);
        let at = 396 + 64 * i;
        bytes[at..at + 4].copy_from_slice(&(z as f32).to_le_bytes());
        bytes[at + 24..at + 28].copy_from_slice(&1u32.to_le_bytes());
    }
    bytes[396 + 64 * job.layers.len()..].copy_from_slice(b"--->");
    bytes
}

fn estimates(job: &NativeJob, layers: &[EncodedLayer], machine: Machine) -> String {
    let display = display(job, machine);
    let pixel_area = display[0] * display[1] / pixel_count(job) as f64;
    let volume = if job.volume_ml > 0.0 {
        decimal(job.volume_ml)
    } else {
        layers
            .iter()
            .zip(&job.layers)
            .map(|(encoded, l)| {
                encoded.facts.gray_sum as f64 / 255.0 * pixel_area * decimal(l.height_mm) / 1000.0
            })
            .sum()
    };
    let time = if job.print_time_s > 0.0 {
        decimal(job.print_time_s)
    } else {
        job.layers
            .iter()
            .map(|l| {
                decimal(l.exposure_s)
                    + decimal(l.wait_before_lift_s + l.light_off_s)
                    + decimal(l.wait_after_lift_s)
                    + decimal(l.wait_after_retract_s)
                    + l.lift
                        .iter()
                        .chain(&l.retract)
                        .filter(|s| s.distance_mm > 0.0)
                        .map(|s| decimal(s.distance_mm) / speed(s.speed_mm_min))
                        .sum::<f64>()
            })
            .sum()
    };
    obj!("cost" => if job.cost > 0.0 { decimal(job.cost) } else { price(job)*volume/1000.0 },
        "currency" => quote(currency(job)), "print_time" => time, "volume" => volume,
        "weight" => if job.weight_g > 0.0 { decimal(job.weight_g) } else { volume*density(job) },
        "model_layers_count" => layers.len())
}

// Fit supplied render pixels with letterboxing. Its camera and physical aspect
// belong to the upstream renderer; stretching to the target would distort it.
fn preview(source: &Rgb, width: u32, height: u32) -> Result<Vec<u8>, WriterError> {
    let mut rgba = vec![0u8; width as usize * height as usize * 4];
    for p in rgba.as_chunks_mut::<4>().0 {
        p.copy_from_slice(&[2, 72, 100, 255]);
    }
    if source.width > 0 && source.height > 0 {
        let scale = (width as f64 / source.width as f64).min(height as f64 / source.height as f64);
        let w = ((source.width as f64 * scale).round() as u32).clamp(1, width);
        let h = ((source.height as f64 * scale).round() as u32).clamp(1, height);
        for y in 0..h {
            for x in 0..w {
                let sx = (x as u64 * source.width as u64 / w as u64) as usize;
                let sy = (y as u64 * source.height as u64 / h as u64) as usize;
                let at = (((y + (height - h) / 2) * width + x + (width - w) / 2) * 4) as usize;
                rgba[at..at + 3].copy_from_slice(&source.pixels[sy * source.width as usize + sx]);
            }
        }
    }
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png = encoder.write_header().map_err(invalid)?;
    png.write_image_data(&rgba).map_err(invalid)?;
    png.finish().map_err(invalid)?;
    Ok(bytes)
}

// The stream API supplies standard descriptors without buffering a multi-GB
// archive. Cap the entire output below 4 GiB as well as each member/count;
// this prevents the ZIP library from silently promoting offsets to ZIP64.
struct ClassicZip<'a> {
    out: &'a mut dyn Write,
    written: u64,
}
impl Write for ClassicZip<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.written + buf.len() as u64 >= u32::MAX as u64 {
            return Err(std::io::Error::other(
                "AZF archive exceeds classic ZIP limit",
            ));
        }
        let n = self.out.write(buf)?;
        self.written += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}
fn write(
    job: &NativeJob,
    layers: &[EncodedLayer],
    out: &mut dyn Write,
    machine: Machine,
) -> Result<(), WriterError> {
    validate(job, layers, machine)?;
    let settings = pretty(&settings(job, machine));
    let controller = pretty(&controller(job));
    let previews = [
        preview(&job.preview, 224, 168)?,
        preview(&job.preview, 336, 252)?,
    ];
    let mut zip = zip::ZipWriter::new_stream(ClassicZip { out, written: 0 });
    let options = zip::write::SimpleFileOptions::default()
        .last_modified_time(zip::DateTime::default())
        .compression_method(zip::CompressionMethod::Deflated)
        .compression_level(Some(6))
        .large_file(false)
        .unix_permissions(0o666);
    for (name, bytes) in [
        ("anycubic_photon_resins.pwsp", settings),
        ("layers_controller.conf", controller),
    ] {
        zip.start_file(name, options).map_err(invalid)?;
        zip.write_all(&bytes)?;
    }
    zip.add_directory(
        "layer_images/",
        options.compression_method(zip::CompressionMethod::Stored),
    )
    .map_err(invalid)?;
    let mut names: Vec<_> = (0..layers.len())
        .map(|i| (format!("layer_images/layer_{i}.pw0Img"), i))
        .collect();
    names.sort_unstable();
    for (name, i) in names {
        zip.start_file(name, options).map_err(invalid)?;
        zip.write_all(&layers[i].bytes)?;
    }
    zip.add_directory(
        "preview_images/",
        options.compression_method(zip::CompressionMethod::Stored),
    )
    .map_err(invalid)?;
    for (i, png) in previews.iter().enumerate() {
        zip.start_file(format!("preview_images/preview_{i}.png"), options)
            .map_err(invalid)?;
        zip.write_all(png)?;
    }
    let software = obj!("mark" => quote("Sleptic Slicer"), "opengl" => quote("3.3-CoreProfile"),
        "os" => quote(if cfg!(windows) { "win32" } else { std::env::consts::OS }),
        "version" => quote(job.software_version.as_deref().unwrap_or(env!("CARGO_PKG_VERSION"))));
    for (name, bytes) in [
        ("print_info.json", pretty(&estimates(job, layers, machine))),
        ("scene.slice", scene(job)),
        ("software_info.conf", pretty(&software)),
    ] {
        zip.start_file(name, options).map_err(invalid)?;
        zip.write_all(&bytes)?;
    }
    zip.finish().map_err(invalid)?;
    Ok(())
}

fn depth(fast: bool) -> String {
    obj!("zthick_min" => "0.009999999776482582", "zthick_max" => "0.20000000298023224",
        "light_intensity" => 9000, "safety_coefficient" => "1.600000023841858",
        "current_tempcurve_selector" => if fast {-1} else {0},
        "temperature_coefficients" => if fast {"[]"} else {TEMPERATURES})
}
const TEMPERATURES: &str = concat!(
    "[{\"temperature\":25,\"x_coefficient\":197.77999877929688,\"y_compensation\":1803.199951171875},",
    "{\"temperature\":10,\"x_coefficient\":184.27000427246094,\"y_compensation\":1675.800048828125},",
    "{\"temperature\":55,\"x_coefficient\":166.75999450683594,\"y_compensation\":1474.0999755859375},",
    "{\"temperature\":35,\"x_coefficient\":161.19000244140625,\"y_compensation\":1417.300048828125},",
    "{\"temperature\":45,\"x_coefficient\":167.30999755859375,\"y_compensation\":1480.9000244140625}]"
);

// These are specification data, retained calibration presets, not recommended
// settings or substitutes for the active resin's explicit process inputs.
fn factories() -> String {
    array(&(0..3).map(|i| {
        let fast = i != 0;
        let multi = if fast {
            obj!("bott_0" => stage(5.0,2.0,3.0), "bott_1" => stage(3.0,3.0,4.0),
                "normal_0" => stage(2.0,6.0,6.0), "normal_1" => stage(4.0,15.0,15.0))
        } else {
            obj!("bott_0" => stage(5.0,2.0,3.0), "bott_1" => stage(3.0,3.0,4.0),
                "normal_0" => stage(3.0,2.0,2.0), "normal_1" => stage(5.0,6.0,6.0))
        };
        obj!("version" => quote("2"),
            "property" => obj!("version" => quote("3"), "code" => quote(if i==1 {"22"} else {"10"}),
                "currency" => quote("$"), "name" => quote(["default_resin","high_speed_resin","default_resin_fast"][i]),
                "price" => 220, "type" => quote(if i==1 {"高速树脂"} else {"标准树脂"}),
                "volume" => 1000, "subfunc_code" => u8::from(fast), "density" => "1.2000000476837158", "target_temperature" => 25),
            "depth_penetration_curve" => depth(fast),
            "slice_extpara" => obj!("version" => quote("3"), "multi_state_used" => 0,
                "transition_layercount" => if fast {15} else {10}, "transition_type" => 0,
                "multi_state_paras" => multi, "exposure_compensate" => 0,
                "intelli_mode" => if fast {2} else {1}, "max_acceleration" => if fast {160} else {2}, "separate_support_exposure_delayed" => 0),
            "slicepara" => obj!("anti_count" => 1, "blur_level" => 0, "bott_layers" => if fast {3} else {5},
                    "bott_time" => if i==1 {15} else {25},
                    "exposure_time" => ["1.7000000476837158", "1.2999999523162842", "2.0999999046325684"][i],
                "gray_level" => 0, "off_time" => "0.5", "use_indivi_layerpara" => 0, "use_random_erode" => 0,
                "zdown_speed" => if fast {15} else {6}, "zthick" => if fast {"0.10000000149011612"} else {"0.05000000074505806"},
                "zup_height" => if fast {4} else {8}, "zup_speed" => if fast {15} else {6}))
    }).collect::<Vec<_>>())
}

const TIME_PARAMETERS: &str = concat!(
    "{\"version\":\"2\",\"MACHINE_AXIS_STEPS_PER_UNIT\":[100,100,3200,94],\"MACHINE_BLOCK_BUFFER_SIZE\":32,",
    "\"MACHINE_DEFAULT_ACCELERATION\":1000,\"MACHINE_DEFAULT_MINSEGMENTTIME\":20000,\"MACHINE_DEFAULT_XYJERK\":20,",
    "\"MACHINE_DEFAULT_ZJERK\":0.20000000298023224,\"MACHINE_GENERATE_FRAME_TIME\":450,\"MACHINE_MAX_ACCELERATION\":[1000,1000,160,1000],",
    "\"MACHINE_MAX_FEEDRATE\":[200,200,20,45],\"MACHINE_MAX_STEP_FREQUENCY\":256000,\"MACHINE_MINIMUM_PLANNER_SPEED\":0.05000000074505806,",
    "\"MACHINE_NOR_LAYER_DOWN_HEIGHT_DIV\":0.25,\"MACHINE_NOR_LAYER_DOWN_SPEED_DIV\":0.5,\"MACHINE_NOR_LAYER_UP_HEIGHT_DIV\":0.25,",
    "\"MACHINE_NOR_LAYER_UP_SPEED_DIV\":0.5,\"MACHINE_STEP_MUL\":1,\"MACHINE_TIME_COMPENSATE\":0,\"MACHINE_TIM_PRES\":30,\"MACHINE_TIM_RCC_CLK\":60,",
    "\"FUNCTION\":1,\"MACHINE_MODE_ACCELERATION\":[0,0,0,0],\"LAYER_COMPENSATE\":[0,0,0,0],\"HEIGHT_COMPENSATE\":[0,0,0,0],\"TIMES_COMPENSATE\":[0,0,0,0]}"
);
const EXPOSURE_PARAMETERS: &str = "{\"precision_range_branch\":[0,5,25],\"precision_per_volume\":5,\"precision_coeff_value\":[0.024000000208616257,0.009999999776482582,-0.20000000298023224],\"energy_coeff\":0,\"machine_exposure_ton\":0.4000000059604645}";

#[cfg(test)]
#[path = "tests_azf.rs"]
mod tests;
