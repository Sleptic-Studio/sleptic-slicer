// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! Classic ANYCUBIC files, implemented from the clean-room specification.
//!
//! Speeds are converted from mm/min to mm/s. Only height, exposure and the
//! first lift distance/speed have per-layer fields. Wait before cure and
//! retract speeds are global (bottom/normal retract groups in v516+).
//! PWM, light-off delay and waits after cure/lift have no serialized fields;
//! requests for those settings are refused rather than silently discarded.
//! Retract distances are implicit in lift motion; there is no retract-height
//! field. Versions 1/515 have no machine table, so the extension identifies
//! the machine and only the maximum pixel pitch is stored for its display.
//! Previews use top-down, little-endian RGB565, checked by black-box extraction.
use super::{EncodedLayer, LayerFacts, NativeJob, NativeWriter};
use crate::WriterError;
use std::io::Write;

macro_rules! writers {
    ($($name:ident: $version:expr, $pws:expr;)+) => {$ (
        /// Writer for one measured file version and image codec.
        #[derive(Debug)]
        pub struct $name;
        impl NativeWriter for $name {
            fn encode_layer(&self, job: &NativeJob, _: usize, pixels: &[u8], _: LayerFacts) -> Result<Vec<u8>, WriterError> {
                encode(job, pixels, $pws)
            }
            fn write_file(&self, job: &NativeJob, layers: &[EncodedLayer], out: &mut dyn Write) -> Result<(), WriterError> {
                write(job, layers, out, $version, $pws)
            }
        }
    )+};
}
writers! { PwsWriter: 1, true; V1Writer: 1, false; V515Writer: 515, false; V516Writer: 516, false; V517Writer: 517, false; V518Writer: 518, false; }

/// Select the measured file version for a printer profile extension.
pub fn writer_for(format: &str, version: &str) -> Option<Box<dyn NativeWriter>> {
    if format != "aff" {
        return None;
    }
    Some(match version {
        "pws" => Box::new(PwsWriter),
        "pw0" | "pwx" | "dlp" | "pwmx" | "pwmo" | "pwms" | "pmsq" => Box::new(V1Writer),
        "pwma" | "pm3" | "pm3m" => Box::new(V516Writer),
        "dl2p" | "pmx2" | "pwmb" | "px6s" | "pm3n" | "pm3r" | "pm5" | "pm4n" => Box::new(V517Writer),
        "pm5s" | "m5sp" => Box::new(V518Writer),
        _ => return None,
    })
}
fn invalid(reason: &str) -> WriterError {
    WriterError::OutputPathInvalid {
        reason: reason.into(),
    }
}
fn encode(job: &NativeJob, pixels: &[u8], pws: bool) -> Result<Vec<u8>, WriterError> {
    if u64::from(job.resolution[0]) * u64::from(job.resolution[1]) != pixels.len() as u64 {
        return Err(invalid("layer dimensions do not match pixel count"));
    }
    if !matches!(job.anti_aliasing, 1 | 2 | 4 | 8 | 16) {
        return Err(invalid(
            "unsupported anti-aliasing level (expected 1, 2, 4, 8 or 16)",
        ));
    }
    let mut out = Vec::new();
    if pws {
        for k in 1..=u32::from(job.anti_aliasing) {
            let threshold = 255 * k / (u32::from(job.anti_aliasing) + 1) + 1;
            let mut i = 0;
            while i < pixels.len() {
                let on = u32::from(pixels[i]) >= threshold;
                let mut n = 1;
                while i + n < pixels.len()
                    && n < 125
                    && (u32::from(pixels[i + n]) >= threshold) == on
                {
                    n += 1;
                }
                out.push((if on { 128 } else { 0 }) | n as u8);
                i += n;
            }
        }
    } else {
        let mut i = 0;
        while i < pixels.len() {
            let g = pixels[i] >> 4;
            let max = if g == 0 || g == 15 { 4095 } else { 15 };
            let mut n = 1;
            while i + n < pixels.len() && n < max && pixels[i + n] >> 4 == g {
                n += 1;
            }
            if max == 4095 {
                out.extend_from_slice(&((u16::from(g) << 12) | n as u16).to_be_bytes());
            } else {
                out.push((g << 4) | n as u8);
            }
            i += n;
        }
    }
    Ok(out)
}
fn u32le(v: &mut Vec<u8>, n: u32) {
    v.extend_from_slice(&n.to_le_bytes());
}
fn f32le(v: &mut Vec<u8>, n: f32) {
    v.extend_from_slice(&n.to_le_bytes());
}
fn string(v: &mut Vec<u8>, s: &str, n: usize) {
    // Keep the terminator even for long profile names; non-ASCII bytes cannot
    // be represented by the specified fixed-width ASCII fields.
    let start = v.len();
    v.extend(s.chars().take(n - 1).map(|c| {
        if c.is_ascii() && c != '\0' {
            c as u8
        } else {
            b'?'
        }
    }));
    v.resize(start + n, 0);
}
fn table(v: &mut Vec<u8>, name: &str, len: u32) {
    string(v, name, 12);
    u32le(v, len);
}
fn patch(v: &mut [u8], at: usize, n: u32) {
    v[at..at + 4].copy_from_slice(&n.to_le_bytes());
}
fn address(v: &[u8]) -> Result<u32, WriterError> {
    u32::try_from(v.len()).map_err(|_| invalid("file exceeds 4 GiB"))
}

/// Both previews are derived from the one job image so the native contract
/// needs no format-specific thumbnail fields. Nearest-neighbour resampling
/// preserves diagnostic corner colours without introducing a dependency.
fn preview(v: &mut Vec<u8>, image: &super::Rgb, second: bool) {
    let (w, h) = if second { (330u32, 190u32) } else { (224, 168) };
    table(
        v,
        if second { "PREVIEW2" } else { "PREVIEW" },
        28 + w * h * 2,
    );
    u32le(v, w);
    if second {
        v.extend_from_slice(&4293u16.to_le_bytes());
        v.extend_from_slice(&0u16.to_le_bytes());
    } else {
        string(v, "x", 4);
    }
    u32le(v, h);
    for y in 0..h {
        for x in 0..w {
            let sx = u64::from(x) * u64::from(image.width) / u64::from(w);
            let sy = u64::from(y) * u64::from(image.height) / u64::from(h);
            let [r, g, b] = image.pixels[(sy * u64::from(image.width) + sx) as usize];
            let rgb = (u16::from(r >> 3) << 11) | (u16::from(g >> 2) << 5) | u16::from(b >> 3);
            v.extend_from_slice(&rgb.to_le_bytes());
        }
    }
}

/// LayerFacts describes the input raster. Quantization can turn faint input
/// pixels black, so record counts must instead describe the encoded image.
/// Checking run extents also prevents malformed EncodedLayer inputs from
/// producing a file whose absolute image addresses look valid.
fn lit_count(bytes: &[u8], pixels: u64, aa: u8, pws: bool) -> Result<u32, WriterError> {
    let mut at = 0;
    let mut lit = 0u64;
    for plane in 0..if pws { aa } else { 1 } {
        let mut total = 0u64;
        while total < pixels {
            let byte = *bytes
                .get(at)
                .ok_or_else(|| invalid("truncated layer image"))?;
            at += 1;
            let (n, on) = if pws {
                let n = byte & 127;
                if n > 125 {
                    return Err(invalid("invalid PWS run"));
                }
                (u64::from(n), byte & 128 != 0)
            } else {
                let g = byte >> 4;
                let n = if g == 0 || g == 15 {
                    let low = *bytes.get(at).ok_or_else(|| invalid("truncated PW0 run"))?;
                    at += 1;
                    (u64::from(byte & 15) << 8) | u64::from(low)
                } else {
                    u64::from(byte & 15)
                };
                (n, g != 0)
            };
            if n == 0 || n > pixels - total {
                return Err(invalid("invalid layer run length"));
            }
            total += n;
            if plane == 0 && on {
                lit += n;
            }
        }
    }
    if at != bytes.len() {
        return Err(invalid("trailing layer bytes (no CRC is specified)"));
    }
    u32::try_from(lit).map_err(|_| invalid("pixel count exceeds 32 bits"))
}
fn write(
    job: &NativeJob,
    layers: &[EncodedLayer],
    out: &mut dyn Write,
    version: u32,
    pws: bool,
) -> Result<(), WriterError> {
    if layers.len() != job.layers.len() || layers.len() > (u32::MAX as usize - 24) / 44 {
        return Err(invalid("invalid layer count"));
    }
    if !matches!(job.anti_aliasing, 1 | 2 | 4 | 8 | 16) || job.resolution.contains(&0) {
        return Err(invalid("invalid resolution or anti-aliasing"));
    }
    if version >= 518 && job.resolution.iter().any(|&x| x > u16::MAX.into()) {
        return Err(invalid("resolution exceeds machine table capacity"));
    }
    if job.layers.iter().any(|l| {
        l.light_pwm != 255
            || l.light_off_s != 0.0
            || l.wait_before_lift_s != 0.0
            || l.wait_after_lift_s != 0.0
    }) {
        return Err(invalid(
            "Anycubic has no fields for requested PWM, light-off or after-cure/after-lift waits",
        ));
    }
    let has_preview = job.preview.width != 0 && job.preview.height != 0;
    if (has_preview
        && u64::from(job.preview.width) * u64::from(job.preview.height)
            != job.preview.pixels.len() as u64)
        || (!has_preview
            && (job.preview.width != 0
                || job.preview.height != 0
                || !job.preview.pixels.is_empty()))
    {
        return Err(invalid("preview dimensions do not match pixel count"));
    }
    let mut v = Vec::new();
    string(&mut v, "ANYCUBIC", 12);
    u32le(&mut v, version);
    u32le(
        &mut v,
        match version {
            1 => 4,
            515 => 5,
            516 => 8,
            517 => 9,
            _ => 11,
        },
    );
    v.resize(
        match version {
            1 | 515 => 48,
            516 => 52,
            517 => 56,
            _ => 64,
        },
        0,
    );
    let header = address(&v)?;
    patch(&mut v, 20, header);
    table(
        &mut v,
        "HEADER",
        match version {
            1 | 515 => 80,
            516 => 84,
            517 => 92,
            _ => 96,
        },
    );
    let first = job.layers.first().copied().unwrap_or_default();
    let normal = job
        .layers
        .iter()
        .find(|l| !l.is_bottom)
        .copied()
        .unwrap_or(first);
    if job.layers.iter().any(|l| {
        l.wait_after_retract_s != normal.wait_after_retract_s
            || l.retract
                != (if version >= 516 && l.is_bottom {
                    first.retract
                } else {
                    normal.retract
                })
            || (version < 516 && l.lift[1].distance_mm != 0.0)
            || (version >= 516
                && l.lift[1]
                    != (if l.is_bottom {
                        first.lift[1]
                    } else {
                        normal.lift[1]
                    }))
    }) {
        return Err(invalid(
            "requested per-layer wait, retract or second lift stage has no field in this version",
        ));
    }
    let pitch = (job.display_mm[0] / job.resolution[0] as f32)
        .max(job.display_mm[1] / job.resolution[1] as f32)
        * 1000.0;
    for n in [
        pitch,
        normal.height_mm,
        normal.exposure_s,
        normal.wait_after_retract_s,
        first.exposure_s,
        job.bottom_layers as f32,
        normal.lift[0].distance_mm,
        normal.lift[0].speed_mm_min / 60.0,
        normal.retract[0].speed_mm_min / 60.0,
        job.volume_ml,
    ] {
        f32le(&mut v, n);
    }
    u32le(&mut v, u32::from(job.anti_aliasing));
    u32le(&mut v, job.resolution[0]);
    u32le(&mut v, job.resolution[1]);
    f32le(&mut v, job.weight_g);
    f32le(&mut v, job.cost);
    string(&mut v, &job.currency, 4);
    u32le(&mut v, 1);
    u32le(&mut v, job.print_time_s.max(0.0) as u32);
    u32le(&mut v, job.transition_layers);
    u32le(&mut v, 0);
    if version >= 516 {
        u32le(&mut v, 1);
    }
    if version >= 517 {
        u32le(&mut v, 0);
        u32le(&mut v, 0);
    }
    if version >= 518 {
        u32le(&mut v, 0);
    }
    if version >= 517 {
        let a = address(&v)?;
        patch(&mut v, 24, a);
        string(&mut v, "Sleptic Slicer", 32);
        u32le(&mut v, 164);
        string(&mut v, env!("CARGO_PKG_VERSION"), 32);
        string(&mut v, std::env::consts::OS, 64);
        string(&mut v, "", 32);
    }
    if version >= 515 {
        let a = address(&v)?;
        patch(&mut v, 32, a);
        u32le(&mut v, 0);
        u32le(&mut v, 16);
        for i in 1..=16 {
            v.push((i * 255 / u32::from(job.anti_aliasing)).min(255) as u8);
        }
        u32le(&mut v, 0);
    }
    if has_preview {
        let a = address(&v)?;
        patch(&mut v, 28, a);
        preview(&mut v, &job.preview, false);
    }
    let a = address(&v)?;
    patch(&mut v, 36, a);
    table(&mut v, "LAYERDEF", 4 + 32 * layers.len() as u32);
    u32le(&mut v, layers.len() as u32);
    let records = v.len();
    v.resize(v.len() + 32 * layers.len(), 0);
    if version >= 516 {
        let a = address(&v)?;
        patch(&mut v, 40, a);
        // EXTRA's historical length says 24 despite its 56-byte payload.
        // Subsequent absolute addresses use the physical 72 bytes.
        table(&mut v, "EXTRA", 24);
        for l in [first, normal] {
            u32le(&mut v, 2);
            for n in [
                l.lift[0].distance_mm,
                l.lift[0].speed_mm_min / 60.0,
                l.retract[1].speed_mm_min / 60.0,
                l.lift[1].distance_mm,
                l.lift[1].speed_mm_min / 60.0,
                l.retract[0].speed_mm_min / 60.0,
            ] {
                f32le(&mut v, n);
            }
        }
        let a = address(&v)?;
        patch(&mut v, 44, a);
        table(&mut v, "MACHINE", if version >= 518 { 224 } else { 156 });
        string(&mut v, &job.machine_name, 96);
        string(&mut v, if pws { "pwsImg" } else { "pw0Img" }, 16);
        u32le(&mut v, 16);
        u32le(
            &mut v,
            if version == 516 {
                1
            } else if version == 517 {
                7
            } else {
                15
            },
        );
        for n in [job.display_mm[0], job.display_mm[1], job.machine_z_mm] {
            f32le(&mut v, n);
        }
        u32le(&mut v, version);
        u32le(&mut v, 6506241);
        if version >= 518 {
            f32le(
                &mut v,
                job.display_mm[0] / job.resolution[0] as f32 * 1000.0,
            );
            f32le(
                &mut v,
                job.display_mm[1] / job.resolution[1] as f32 * 1000.0,
            );
            v.resize(v.len() + 32, 0);
            u32le(&mut v, 1);
            u32le(&mut v, 0);
            v.extend_from_slice(&(job.resolution[0] as u16).to_le_bytes());
            v.extend_from_slice(&(job.resolution[1] as u16).to_le_bytes());
            v.resize(v.len() + 16, 0);
        }
    }
    if version >= 517 {
        let a = address(&v)?;
        patch(&mut v, 52, a);
        table(&mut v, "MODEL", 48);
        // Bounds enclose complete lit pixels, in mm relative to display centre.
        // Raster row zero is +Y in the slicer's coordinate convention.
        let bounds = layers.iter().filter_map(|l| l.facts.bounds).reduce(|a, b| {
            [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[2].max(b[2]),
                a[3].max(b[3]),
            ]
        });
        let [min_x, min_y, max_x, max_y] = bounds.map_or([0.0; 4], |[x0, y0, x1, y1]| {
            let [w, h] = job.display_mm;
            let dx = w / job.resolution[0] as f32;
            let dy = h / job.resolution[1] as f32;
            [
                x0 as f32 * dx - w / 2.0,
                h / 2.0 - (y1 as f32 + 1.0) * dy,
                (x1 as f32 + 1.0) * dx - w / 2.0,
                h / 2.0 - y0 as f32 * dy,
            ]
        });
        for n in [
            min_x,
            min_y,
            0.0,
            max_x,
            max_y,
            job.layers.last().map_or(0.0, |l| l.z_mm),
        ] {
            f32le(&mut v, n);
        }
        u32le(&mut v, 0);
        f32le(&mut v, 0.0);
    }
    let sub = if version >= 518 {
        let a = address(&v)?;
        patch(&mut v, 56, a);
        table(&mut v, "SUBIMGS", 24 + 44 * layers.len() as u32);
        u32le(&mut v, layers.len() as u32);
        u32le(&mut v, 1);
        let pos = v.len();
        v.resize(v.len() + 44 * layers.len(), 0);
        Some(pos)
    } else {
        None
    };
    if version >= 518 && has_preview {
        let a = address(&v)?;
        patch(&mut v, 60, a);
        preview(&mut v, &job.preview, true);
    }
    let image = address(&v)?;
    patch(&mut v, if version >= 516 { 48 } else { 44 }, image);
    if version == 515 {
        patch(&mut v, 40, image);
    }
    let mut addr = image;
    for (i, (layer, setting)) in layers.iter().zip(&job.layers).enumerate() {
        let len =
            u32::try_from(layer.bytes.len()).map_err(|_| invalid("layer image exceeds 4 GiB"))?;
        let count = lit_count(
            &layer.bytes,
            u64::from(job.resolution[0]) * u64::from(job.resolution[1]),
            job.anti_aliasing,
            pws,
        )?;
        let p = records + i * 32;
        patch(&mut v, p, addr);
        patch(&mut v, p + 4, len);
        for (j, n) in [
            setting.lift[0].distance_mm,
            setting.lift[0].speed_mm_min / 60.0,
            setting.exposure_s,
            setting.height_mm,
        ]
        .iter()
        .enumerate()
        {
            patch(&mut v, p + 8 + j * 4, n.to_bits());
        }
        patch(&mut v, p + 24, count);
        if let Some(s) = sub {
            patch(&mut v, s + i * 44, addr);
            patch(&mut v, s + i * 44 + 4, len);
            patch(&mut v, s + i * 44 + 8, count);
        }
        addr = addr
            .checked_add(len)
            .ok_or_else(|| invalid("file exceeds 4 GiB"))?;
    }
    // Images are already owned by EncodedLayer; streaming them avoids a second
    // full job-sized allocation merely to patch small metadata tables.
    out.write_all(&v)?;
    for layer in layers {
        out.write_all(&layer.bytes)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "tests_anycubic.rs"]
mod tests;
