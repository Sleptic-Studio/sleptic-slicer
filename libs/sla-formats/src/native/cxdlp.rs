// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! Creality files written solely from the supplied CXDLP specification.
//!
//! Legacy files have only global settings: the first bottom and first normal
//! layers supply those settings. V4 preserves each layer's settings as well.
use super::{EncodedLayer, LayerFacts, NativeJob, NativeLayer, NativeWriter, Rgb};
use crate::WriterError;
use std::io::Write;

/// CXDLP v2, with vertical lines and the byte-XOR checksum.
#[derive(Debug)]
pub struct CxdlpV2Writer;
/// CXDLP v3, the unversioned CXDLP profile default.
#[derive(Debug)]
pub struct CxdlpV3Writer;
/// CXDLP v4, including the explicitly identified HALOT-X1 pixel-pair codec.
#[derive(Debug)]
pub struct CxdlpV4Writer;

/// Select only known profile versions; guessing a codec can corrupt a print.
pub fn writer_for(format: &str, version: &str) -> Option<Box<dyn NativeWriter>> {
    match (format, version) {
        ("cxdlp", "v2") => Some(Box::new(CxdlpV2Writer)),
        ("cxdlp", "" | "v3") => Some(Box::new(CxdlpV3Writer)),
        ("cxdlp", "v4") => Some(Box::new(CxdlpV4Writer)),
        _ => None,
    }
}

fn invalid(reason: impl Into<String>) -> WriterError {
    WriterError::OutputPathInvalid {
        reason: reason.into(),
    }
}

fn pair_codec(job: &NativeJob) -> bool {
    matches!(job.machine_name.as_str(), "HALOT-X1" | "R009") || job.resolution == [15120, 6230]
}

fn dimensions(job: &NativeJob, version: u16) -> Result<usize, WriterError> {
    let [w, h] = job.resolution;
    let [max_w, max_h] = if version < 4 {
        [16384, 8192]
    } else {
        [65535, 65535]
    };
    if w == 0 || h == 0 || w > max_w || h > max_h {
        return Err(invalid(
            "CXDLP resolution exceeds the codec's coordinate range",
        ));
    }
    if version == 4 && pair_codec(job) && w % 2 != 0 {
        return Err(invalid("CXDLP pixel-pair images require an even width"));
    }
    (w as usize)
        .checked_mul(h as usize)
        .ok_or_else(|| invalid("CXDLP image is too large"))
}

macro_rules! writer {
    ($name:ident, $version:literal) => {
        impl NativeWriter for $name {
            fn encode_layer(
                &self,
                job: &NativeJob,
                _index: usize,
                pixels: &[u8],
                _facts: LayerFacts,
            ) -> Result<Vec<u8>, WriterError> {
                if dimensions(job, $version)? != pixels.len() {
                    return Err(invalid("CXDLP raster length does not match its resolution"));
                }
                // The private prefix carries raster-derived contour area through
                // parallel encoding without changing the native writer contract.
                let mut bytes = area(job, pixels).to_le_bytes().to_vec();
                if $version < 4 {
                    bytes.extend(lines(pixels, job.resolution));
                } else if pair_codec(job) {
                    bytes.extend(pairs(pixels, job.resolution[0] as usize));
                } else {
                    bytes.extend(rle7(pixels));
                }
                Ok(bytes)
            }
            fn write_file(
                &self,
                job: &NativeJob,
                layers: &[EncodedLayer],
                out: &mut dyn Write,
            ) -> Result<(), WriterError> {
                super::one_layer_height(job)?;
                write(job, layers, out, $version)
            }
        }
    };
}
writer!(CxdlpV2Writer, 2);
writer!(CxdlpV3Writer, 3);
writer!(CxdlpV4Writer, 4);

fn lines(pixels: &[u8], [w, h]: [u32; 2]) -> Vec<u8> {
    let mut out = vec![0; 4];
    let mut count = 0u32;
    for x in 0..w as usize {
        let mut y = 0usize;
        while y < h as usize {
            let gray = pixels[y * w as usize + x];
            let start = y;
            y += 1;
            while y < h as usize && pixels[y * w as usize + x] == gray {
                y += 1;
            }
            if gray != 0 {
                let bits = ((start as u64) << 27) | (((y - 1) as u64) << 14) | x as u64;
                out.extend_from_slice(&bits.to_be_bytes()[3..]);
                out.push(gray);
                count += 1;
            }
        }
    }
    out[..4].copy_from_slice(&count.to_be_bytes());
    out.extend_from_slice(b"\r\n");
    out
}

fn run7(out: &mut Vec<u8>, gray: u8, mut length: usize) {
    while length != 0 {
        let n = length.min(0x0fff_ffff);
        out.push(gray | if n > 1 { 0x80 } else { 0 });
        match n {
            1 => (),
            2..=127 => out.push(n as u8),
            128..=16383 => out.extend_from_slice(&((n as u16) | 0x8000).to_be_bytes()),
            16384..=2097151 => out.extend_from_slice(&((n as u32) | 0xc00000).to_be_bytes()[1..]),
            _ => out.extend_from_slice(&((n as u32) | 0xe0000000).to_be_bytes()),
        }
        length -= n;
    }
}

fn rle7(pixels: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < pixels.len() {
        let gray = pixels[at] >> 1;
        let start = at;
        at += 1;
        while at < pixels.len() && pixels[at] >> 1 == gray {
            at += 1;
        }
        run7(&mut out, gray, at - start);
    }
    out
}

fn pairs(pixels: &[u8], width: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for row in pixels.chunks_exact(width) {
        let value = |x: usize| 0x80 | (row[x] >> 5) | ((row[x + 1] >> 5) << 3);
        let mut x = 0;
        while x < width {
            let v = value(x);
            let start = x;
            x += 2;
            while x < width && value(x) == v {
                x += 2;
            }
            out.push(v);
            let n = (x - start) / 2 - 1;
            if n != 0 {
                let digits = (usize::BITS - n.leading_zeros()).div_ceil(7);
                for i in (0..digits).rev() {
                    out.push(((n >> (i * 7)) & 127) as u8);
                }
            }
        }
    }
    out
}

// Moore tracing follows pixel centres, so a filled W by H rectangle has
// contour area (W-1)*(H-1), not W*H. Holes do not reduce an external contour.
fn area(job: &NativeJob, pixels: &[u8]) -> u32 {
    let w = job.resolution[0] as usize;
    let h = job.resolution[1] as usize;
    let mut seen = vec![false; pixels.len()];
    let mut largest = 0i64;
    const DIR: [(isize, isize); 8] = [
        (-1, 0),
        (-1, -1),
        (0, -1),
        (1, -1),
        (1, 0),
        (1, 1),
        (0, 1),
        (-1, 1),
    ];
    let lit = |x: isize, y: isize| {
        x >= 0
            && y >= 0
            && x < w as isize
            && y < h as isize
            && pixels[y as usize * w + x as usize] != 0
    };
    for seed in 0..pixels.len() {
        if seen[seed] || pixels[seed] == 0 {
            continue;
        }
        let start = ((seed % w) as isize, (seed / w) as isize);
        let mut p = start;
        let mut back = 0;
        let mut first = None;
        let mut twice = 0i64;
        loop {
            let next = (0..8)
                .map(|i| (back + i) % 8)
                .find(|&d| lit(p.0 + DIR[d].0, p.1 + DIR[d].1));
            let Some(d) = next else {
                break;
            };
            let q = (p.0 + DIR[d].0, p.1 + DIR[d].1);
            if p == start && first == Some(q) {
                break;
            }
            first.get_or_insert(q);
            twice += (p.0 * q.1 - q.0 * p.1) as i64;
            // The pixel preceding q in the search becomes q's backtrack neighbour.
            let preceding = DIR[(d + 7) % 8];
            let relative = (p.0 + preceding.0 - q.0, p.1 + preceding.1 - q.1);
            back = DIR.iter().position(|&v| v == relative).unwrap();
            p = q;
        }
        largest = largest.max(twice.abs());
        // Mark the entire 8-connected component with horizontal spans, avoiding
        // a stack entry for every interior pixel of a full-resolution image.
        let mut stack = vec![seed];
        while let Some(s) = stack.pop() {
            if seen[s] {
                continue;
            }
            let y = s / w;
            let mut left = s % w;
            let mut right = left;
            while left > 0 && pixels[y * w + left - 1] != 0 && !seen[y * w + left - 1] {
                left -= 1;
            }
            while right + 1 < w && pixels[y * w + right + 1] != 0 && !seen[y * w + right + 1] {
                right += 1;
            }
            seen[y * w + left..=y * w + right].fill(true);
            for ny in [y.checked_sub(1), (y + 1 < h).then_some(y + 1)]
                .into_iter()
                .flatten()
            {
                let mut in_run = false;
                for nx in left.saturating_sub(1)..=(right + 1).min(w - 1) {
                    let i = ny * w + nx;
                    let active = pixels[i] != 0 && !seen[i];
                    if active && !in_run {
                        stack.push(i);
                    }
                    in_run = active;
                }
            }
        }
    }
    (largest as f64 * 0.5 * f64::from(job.display_mm[0]) / w as f64 * f64::from(job.display_mm[1])
        / h as f64
        * 1000.0) as u32
}

fn be16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_be_bytes());
}
fn be32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_be_bytes());
}
fn le32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn float(out: &mut Vec<u8>, v: f32) {
    le32(out, v.to_bits());
}
fn string(out: &mut Vec<u8>, s: &str) {
    be32(out, s.len() as u32 + 1);
    out.extend_from_slice(s.as_bytes());
    out.push(0);
}
fn decimal(out: &mut Vec<u8>, v: f32) {
    let text = v.to_string();
    be32(out, text.len() as u32 * 2);
    for c in text.encode_utf16() {
        be16(out, c);
    }
}
fn rounded(v: f32) -> u16 {
    v.round().clamp(0.0, u16::MAX as f32) as u16
}
fn lift(v: f32) -> f32 {
    if v > 0.0 { v } else { 5.0 }
}
fn globals(job: &NativeJob) -> (NativeLayer, NativeLayer) {
    let bottom = job
        .layers
        .iter()
        .find(|l| l.is_bottom)
        .copied()
        .unwrap_or(job.layers[0]);
    // The layer after the bottom and transition bands: the first non-bottom
    // layer is a transition layer when there are any, and its blended
    // exposure became every normal layer's (R290, from review).
    let normal = super::normal_layer(job).copied().unwrap_or(bottom);
    (bottom, normal)
}

fn preview(image: &Rgb, w: usize, h: usize, v4: bool) -> Vec<u8> {
    let colors: Vec<u16> = (0..h)
        .flat_map(|y| {
            (0..w).map(move |x| {
                let [r, g, b] = if image.pixels.is_empty() {
                    [0; 3]
                } else {
                    image.pixels[y * image.height as usize / h * image.width as usize
                        + x * image.width as usize / w]
                };
                if v4 {
                    (u16::from(r >> 3) << 11) | (u16::from(g >> 3) << 6) | u16::from(b >> 3)
                } else {
                    (u16::from(r >> 3) << 11) | (u16::from(g >> 2) << 5) | u16::from(b >> 3)
                }
            })
        })
        .collect();
    let mut out = Vec::new();
    let mut at = 0;
    while at < colors.len() {
        if !v4 {
            be16(&mut out, colors[at]);
            at += 1;
            continue;
        }
        let color = colors[at];
        let start = at;
        at += 1;
        while at < colors.len() && at - start < 4095 && colors[at] == color {
            at += 1;
        }
        let n = at - start;
        if n >= 3 {
            out.extend_from_slice(&(color | 32).to_le_bytes());
            out.extend_from_slice(&(0x3000 | (n - 1) as u16).to_le_bytes());
        } else {
            for _ in 0..n {
                out.extend_from_slice(&color.to_le_bytes());
            }
        }
    }
    out
}

fn checksum(bytes: &[u8], version: u16) -> u32 {
    if version == 2 {
        return u32::from(bytes.iter().fold(0, |a, b| a ^ b));
    }
    let mut crc = 0u32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 != 0 { 0xedb88320 } else { 0 };
        }
    }
    crc
}

fn write(
    job: &NativeJob,
    layers: &[EncodedLayer],
    out: &mut dyn Write,
    version: u16,
) -> Result<(), WriterError> {
    dimensions(job, version)?;
    if layers.len() != job.layers.len()
        || layers.is_empty()
        || (version < 4 && layers.len() > 65535)
    {
        return Err(invalid(
            "CXDLP requires matching, nonempty layer lists within the version's layer limit",
        ));
    }
    if !job.machine_name.is_ascii()
        || job.machine_name.contains('\0')
        || job.machine_name.len() > 65535
    {
        return Err(invalid(
            "CXDLP printer model must be a short ASCII string without NUL",
        ));
    }
    if job.preview.pixels.len() as u64
        != u64::from(job.preview.width) * u64::from(job.preview.height)
    {
        return Err(invalid("CXDLP preview dimensions do not match its pixels"));
    }
    let numbers = [
        job.display_mm[0],
        job.display_mm[1],
        job.machine_z_mm,
        job.print_time_s,
        job.volume_ml,
        job.weight_g,
        job.cost,
    ];
    if numbers.iter().any(|v| !v.is_finite() || *v < 0.0)
        || job.display_mm.contains(&0.0)
        || job.bottom_layers as usize > layers.len()
    {
        return Err(invalid(
            "CXDLP job settings must be finite, nonnegative and consistent",
        ));
    }
    for l in &job.layers {
        let values = [
            l.z_mm,
            l.height_mm,
            l.exposure_s,
            l.light_off_s,
            l.wait_before_lift_s,
            l.wait_after_lift_s,
            l.wait_after_retract_s,
            l.lift[0].distance_mm,
            l.lift[0].speed_mm_min,
            l.lift[1].distance_mm,
            l.lift[1].speed_mm_min,
            l.retract[0].distance_mm,
            l.retract[0].speed_mm_min,
            l.retract[1].distance_mm,
            l.retract[1].speed_mm_min,
        ];
        if values.iter().any(|v| !v.is_finite() || *v < 0.0) {
            return Err(invalid(
                "CXDLP layer settings must be finite and nonnegative",
            ));
        }
    }
    if layers
        .iter()
        .any(|l| l.bytes.len() < if version < 4 { 10 } else { 5 })
    {
        return Err(invalid("CXDLP encoded layer is truncated"));
    }
    let mut file = Vec::new();
    be32(&mut file, 9);
    file.extend_from_slice(b"CXSW3DV2\0");
    be16(&mut file, version);
    string(&mut file, &job.machine_name);
    if version < 4 {
        legacy(&mut file, job, layers, version);
    } else {
        modern(&mut file, job, layers)?;
    }
    let sum = checksum(&file, version);
    be32(&mut file, sum);
    out.write_all(&file)?;
    Ok(())
}

fn legacy(file: &mut Vec<u8>, job: &NativeJob, layers: &[EncodedLayer], version: u16) {
    be16(file, layers.len() as u16);
    be16(file, job.resolution[0] as u16);
    be16(file, job.resolution[1] as u16);
    file.extend_from_slice(&[0; 64]);
    for (w, h) in [(116, 116), (290, 290), (290, 290)] {
        file.extend(preview(&job.preview, w, h, false));
        file.extend_from_slice(b"\r\n");
    }
    decimal(file, job.display_mm[0]);
    decimal(file, job.display_mm[1]);
    decimal(file, job.layers[0].height_mm);
    let (b, n) = globals(job);
    for v in [
        n.exposure_s * 10.0,
        n.wait_after_retract_s.max(1.0),
        b.exposure_s,
        job.bottom_layers as f32,
        lift(b.lift[0].distance_mm + b.lift[1].distance_mm),
        b.lift[0].speed_mm_min / 60.0,
        lift(n.lift[0].distance_mm + n.lift[1].distance_mm),
        n.lift[0].speed_mm_min / 60.0,
        n.retract[0].speed_mm_min / 60.0,
        f32::from(b.light_pwm),
        f32::from(n.light_pwm),
    ] {
        be16(file, rounded(v));
    }
    for l in layers {
        be32(file, u32::from_le_bytes(l.bytes[..4].try_into().unwrap()));
    }
    file.extend_from_slice(b"\r\n");
    if version == 3 {
        string(file, "Sleptic");
        string(file, "");
        file.push(0);
        le32(file, 600);
        le32(file, 300000);
        file.push(1);
        file.extend_from_slice(&0u16.to_le_bytes());
        file.push(0);
        file.extend_from_slice(&1000u16.to_le_bytes());
        file.extend_from_slice(&[1, 1, 255, 0, 2, 13, 10]);
    }
    for l in layers {
        be32(file, u32::from_le_bytes(l.bytes[..4].try_into().unwrap()));
        file.extend_from_slice(&l.bytes[4..]);
    }
    be32(file, 9);
    file.extend_from_slice(b"CXSW3DV2\0");
}

fn address(n: usize) -> Result<u32, WriterError> {
    u32::try_from(n).map_err(|_| invalid("CXDLP v4 file exceeds its 32-bit address space"))
}
fn patch(file: &mut [u8], at: usize, v: u32) {
    file[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

fn modern(file: &mut Vec<u8>, job: &NativeJob, layers: &[EncodedLayer]) -> Result<(), WriterError> {
    let h = file.len();
    file.extend_from_slice(&(job.resolution[0] as u16).to_le_bytes());
    file.extend_from_slice(&(job.resolution[1] as u16).to_le_bytes());
    for v in [
        job.display_mm[0],
        job.display_mm[1],
        job.machine_z_mm,
        job.layers.last().unwrap().z_mm,
        job.layers[0].height_mm,
    ] {
        float(file, v);
    }
    file.resize(h + 80, 0);
    patch(file, h + 24, job.bottom_layers);
    patch(file, h + 36, address(layers.len())?);
    patch(file, h + 44, job.print_time_s.round() as u32);
    patch(file, h + 56, 68);
    patch(file, h + 60, u32::from(job.anti_aliasing.max(1)));
    let (b, n) = globals(job);
    file[h + 64..h + 66].copy_from_slice(&u16::from(n.light_pwm).to_le_bytes());
    file[h + 66..h + 68].copy_from_slice(&u16::from(b.light_pwm).to_le_bytes());
    patch(file, h + 76, 76);
    for (slot, w, height) in [(28, 120, 120), (40, 300, 300)] {
        let a = address(file.len())?;
        patch(file, h + slot, a);
        let image = preview(&job.preview, w, height, true);
        for v in [
            w as u32,
            height as u32,
            a + 32,
            address(image.len())?,
            0,
            0,
            0,
            0,
        ] {
            le32(file, v);
        }
        file.extend(image);
    }
    let a = address(file.len())?;
    patch(file, h + 52, a);
    for v in [
        // UVtools subtracts the second stage from this global distance.
        b.lift[0].distance_mm + b.lift[1].distance_mm,
        b.lift[0].speed_mm_min,
        n.lift[0].distance_mm + n.lift[1].distance_mm,
        n.lift[0].speed_mm_min,
        n.retract[0].speed_mm_min,
        job.volume_ml,
        job.weight_g,
        job.cost,
        b.light_off_s,
        n.light_off_s,
    ] {
        float(file, v);
    }
    le32(file, job.bottom_layers);
    float(file, n.exposure_s);
    float(file, b.exposure_s);
    file.extend_from_slice(&[0; 16]);
    let a = address(file.len())?;
    patch(file, h + 72, a);
    for v in [
        b.lift[1].distance_mm,
        b.lift[1].speed_mm_min,
        n.lift[1].distance_mm,
        n.lift[1].speed_mm_min,
        n.retract[1].distance_mm,
        n.retract[1].speed_mm_min,
        n.wait_after_lift_s,
    ] {
        float(file, v);
    }
    le32(file, 1); // Preserve deliberately different per-layer settings.
    let minutes = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| invalid("CXDLP timestamp predates the Unix epoch"))?
        .as_secs()
        / 60;
    le32(
        file,
        u32::try_from(minutes).map_err(|_| invalid("CXDLP timestamp is out of range"))?,
    );
    le32(file, u32::from(job.anti_aliasing.max(1)));
    le32(file, 0);
    for v in [
        n.wait_after_retract_s,
        n.wait_before_lift_s,
        n.exposure_s,
        b.exposure_s,
        n.wait_after_lift_s,
    ] {
        float(file, v);
    }
    le32(file, job.transition_layers);
    le32(file, 0);
    le32(file, 0);
    let table = file.len();
    patch(file, h + 32, address(table)?);
    let table_size = layers
        .len()
        .checked_mul(40)
        .and_then(|n| table.checked_add(n))
        .ok_or_else(|| invalid("CXDLP table is too large"))?;
    address(table_size)?;
    file.resize(table_size, 0);
    for (i, (encoded, l)) in layers.iter().zip(&job.layers).enumerate() {
        let entry = table + i * 40;
        let size = encoded
            .bytes
            .len()
            .checked_add(40)
            .ok_or_else(|| invalid("CXDLP layer is too large"))?;
        for (offset, value) in [
            (0, l.z_mm.to_bits()),
            (4, l.exposure_s.to_bits()),
            (8, l.light_off_s.to_bits()),
            (12, address(file.len())?),
            (16, address(size)?),
            (
                28,
                u32::from_le_bytes(encoded.bytes[..4].try_into().unwrap()),
            ),
        ] {
            patch(file, entry + offset, value);
        }
        for v in [
            l.lift[0].distance_mm + l.lift[1].distance_mm,
            l.lift[0].speed_mm_min,
            l.lift[1].distance_mm,
            l.lift[1].speed_mm_min,
            l.retract[0].speed_mm_min,
            l.retract[1].distance_mm,
            l.retract[1].speed_mm_min,
            l.wait_before_lift_s,
            l.wait_after_lift_s,
            l.wait_after_retract_s,
            f32::from(l.light_pwm),
        ] {
            float(file, v);
        }
        file.extend_from_slice(&encoded.bytes[4..]);
        address(
            file.len()
                .checked_add(4)
                .ok_or_else(|| invalid("CXDLP file is too large"))?,
        )?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "tests_cxdlp.rs"]
mod tests;
