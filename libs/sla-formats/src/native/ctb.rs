// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! CTB v4/v5 and original Photon v2, implemented from the supplied binary contract.
//! Addresses are planned before writing so output can be a non-seekable stream,
//! and the encoded layers need not be copied into a second whole-file buffer.

use super::{EncodedLayer, LayerFacts, NativeJob, NativeLayer, NativeWriter, Rgb};
use crate::WriterError;
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    time::{SystemTime, UNIX_EPOCH},
};

const STANDARD: &str = "Layout and record format for the ctb and cbddlp file types are the copyrighted programs or codes of CBD Technology (China) Inc..The Customer or User shall not in any manner reproduce, distribute, modify, decompile, disassemble, decrypt, extract, reverse engineer, lease, assign, or sublicense the said programs or codes.";
const GKTWO: &str = "Layout and record format for the jxs,ctb and cbddlp file types are the copyrighted programs or codes of CBD Technology (China) Inc.The Customer or User shall not in any manner reproduce, distribute, modify, decompile, disassemble, decrypt, extract, reverse engineer, lease, assign, or sublicense the said programs or codes.";
const MAX_RUN: usize = 0x0fff_ffff;

/// Plain v4 selects the GK container from the profile's UniFormation GK name.
#[derive(Clone, Copy, Debug, Default)]
pub struct CtbV4Writer;
/// Plain v5 permits a reproducible XOR seed; zero leaves the RLE unchanged.
#[derive(Clone, Copy, Debug, Default)]
pub struct CtbV5Writer {
    pub xor_seed: u32,
}
/// Encrypted v5 encrypts settings and signature, independently of image XOR.
#[derive(Clone, Copy, Debug, Default)]
pub struct CtbV5EncryptedWriter {
    pub xor_seed: u32,
}
/// Original Photon v2, with one to sixteen binary AA planes per physical layer.
#[derive(Clone, Copy, Debug, Default)]
pub struct PhotonV2Writer;

/// Profile spelling is deliberately exact, so an unknown version cannot silently
/// produce a different printer's container.
pub fn writer_for(format: &str, version: &str) -> Option<Box<dyn NativeWriter>> {
    Some(match (format, version) {
        ("ctb", "") => Box::new(CtbV4Writer),
        ("ctb", "v5") => Box::new(CtbV5Writer::default()),
        ("ctb", "v5enc") => Box::new(CtbV5EncryptedWriter::default()),
        ("aff", "photon") => Box::new(PhotonV2Writer),
        _ => return None,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    V4,
    V5,
    Encrypted,
    Photon,
}
impl Kind {
    fn photon(self) -> bool {
        self == Self::Photon
    }
    fn encrypted(self) -> bool {
        self == Self::Encrypted
    }
    fn version(self) -> u32 {
        if self.photon() {
            2
        } else if self == Self::V4 {
            4
        } else {
            5
        }
    }
}

macro_rules! writer {
    ($ty:ty, $kind:expr, $seed:expr) => {
        impl NativeWriter for $ty {
            fn encode_layer(
                &self,
                job: &NativeJob,
                index: usize,
                pixels: &[u8],
                _facts: LayerFacts,
            ) -> Result<Vec<u8>, WriterError> {
                let count = pixel_count(job)?;
                if index >= job.layers.len() || pixels.len() != count {
                    return Err(invalid("layer index or pixel count does not match the job"));
                }
                if $kind == Kind::Photon {
                    let a = planes(job)?;
                    // Private framing preserves plane boundaries through EncodedLayer;
                    // these lengths are removed when serializing the printer file.
                    let mut result = vec![0; a * 4];
                    for plane in 0..a {
                        let encoded = photon_rle(pixels, a, plane);
                        put_u32(&mut result, plane * 4, address(encoded.len() as u64)?);
                        result.extend_from_slice(&encoded);
                    }
                    Ok(result)
                } else {
                    let mut result = gray_rle(pixels);
                    xor(&mut result, $seed(self), index as u32);
                    Ok(result)
                }
            }
            fn write_file(
                &self,
                job: &NativeJob,
                layers: &[EncodedLayer],
                out: &mut dyn Write,
            ) -> Result<(), WriterError> {
                write(job, layers, out, $kind, $seed(self))
            }
        }
    };
}
writer!(CtbV4Writer, Kind::V4, |_: &CtbV4Writer| 0);
writer!(CtbV5Writer, Kind::V5, |w: &CtbV5Writer| w.xor_seed);
writer!(
    CtbV5EncryptedWriter,
    Kind::Encrypted,
    |w: &CtbV5EncryptedWriter| w.xor_seed
);
writer!(PhotonV2Writer, Kind::Photon, |_: &PhotonV2Writer| 0);

fn invalid(reason: impl Into<String>) -> WriterError {
    WriterError::OutputPathInvalid {
        reason: format!("CTB/Photon: {}", reason.into()),
    }
}
fn address(value: u64) -> Result<u32, WriterError> {
    u32::try_from(value).map_err(|_| invalid("file or field exceeds the 32-bit contract"))
}
fn pixel_count(job: &NativeJob) -> Result<usize, WriterError> {
    let [w, h] = job.resolution;
    if w == 0 || h == 0 {
        return Err(invalid("resolution must be nonzero"));
    }
    usize::try_from(u64::from(w) * u64::from(h)).map_err(|_| invalid("pixel count overflow"))
}
fn planes(job: &NativeJob) -> Result<usize, WriterError> {
    match job.anti_aliasing {
        1..=16 => Ok(job.anti_aliasing as usize),
        _ => Err(invalid("Photon AA must be 1..16")),
    }
}
fn put_u32(b: &mut [u8], offset: usize, value: u32) {
    b[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}
fn put_f32(b: &mut [u8], offset: usize, value: f32) {
    put_u32(b, offset, value.to_bits());
}
fn get_u32(b: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(b[offset..offset + 4].try_into().unwrap())
}
fn floats(b: &mut [u8], entries: &[(usize, f32)]) {
    for &(at, value) in entries {
        put_f32(b, at, value);
    }
}
fn words(b: &mut [u8], entries: &[(usize, u32)]) {
    for &(at, value) in entries {
        put_u32(b, at, value);
    }
}
fn nonnegative(value: f32) -> bool {
    value.is_finite() && value >= 0.0
}
fn total_lift(layer: &NativeLayer) -> f32 {
    layer.lift[0].distance_mm + layer.lift[1].distance_mm
}

fn process_valid(p: &NativeLayer) -> bool {
    [
        p.z_mm,
        p.height_mm,
        p.exposure_s,
        p.light_off_s,
        p.wait_before_lift_s,
        p.wait_after_lift_s,
        p.wait_after_retract_s,
        total_lift(p),
    ]
    .into_iter()
    .all(nonnegative)
        && p.lift
            .iter()
            .chain(&p.retract)
            .all(|s| nonnegative(s.distance_mm) && nonnegative(s.speed_mm_min))
        && p.retract[1].distance_mm <= total_lift(p)
}
fn photon_motion(p: &NativeLayer) -> bool {
    p.lift[1].distance_mm == 0.0
        && p.lift[1].speed_mm_min == 0.0
        && p.retract[1].distance_mm == 0.0
        && p.retract[1].speed_mm_min == 0.0
        && p.wait_before_lift_s == 0.0
        && p.wait_after_lift_s == 0.0
        && p.wait_after_retract_s == 0.0
}

struct Resolved<'a> {
    normal: &'a NativeLayer,
    bottom: &'a NativeLayer,
    nominal: f32,
    estimates: [f32; 3],
    timestamp: u32,
}
fn resolve<'a>(
    job: &'a NativeJob,
    layers: &[EncodedLayer],
    kind: Kind,
) -> Result<Resolved<'a>, WriterError> {
    let count = pixel_count(job)?;
    if job.layers.is_empty() || job.layers.len() != layers.len() {
        return Err(invalid("job must contain the matching nonempty layer list"));
    }
    address(job.layers.len() as u64)?;
    let normal = job
        .normal_process
        .as_ref()
        .or_else(|| job.layers.iter().find(|l| !l.is_bottom))
        .unwrap_or(&job.layers[0]);
    let bottom = job
        .bottom_process
        .as_ref()
        .or_else(|| job.layers.iter().find(|l| l.is_bottom))
        .unwrap_or(&job.layers[0]);
    let nominal = job
        .nominal_layer_height_mm
        .unwrap_or(job.layers[0].height_mm);
    if !job
        .display_mm
        .into_iter()
        .chain([job.machine_z_mm, nominal])
        .all(|v| v.is_finite() && v > 0.0)
        || ![job.print_time_s, job.volume_ml, job.weight_g, job.cost]
            .into_iter()
            .all(nonnegative)
        || ![job.density_g_per_ml, job.price_per_kg, job.price_per_litre]
            .into_iter()
            .flatten()
            .all(nonnegative)
        || f64::from(job.print_time_s).round() > f64::from(u32::MAX)
        || job.bottom_layers as usize > job.layers.len()
        || u64::from(job.bottom_layers) + u64::from(job.transition_layers) > job.layers.len() as u64
        || job.anti_aliasing == 0
        || !job.layers.iter().chain([normal, bottom]).all(process_valid)
    {
        return Err(invalid(
            "invalid, non-finite or overflowing process/settings value",
        ));
    }
    let mut previous_z = 0.0;
    for layer in &job.layers {
        if layer.z_mm <= previous_z || layer.z_mm > job.machine_z_mm || layer.height_mm <= 0.0 {
            return Err(invalid(
                "layer heights must be positive and top Z increasing within the machine",
            ));
        }
        previous_z = layer.z_mm;
    }
    if !kind.photon()
        && (job.machine_name.is_empty()
            || job.machine_name.contains('\0')
            || job.resin_name.contains('\0')
            || job.resin_type.contains('\0'))
    {
        return Err(invalid(
            "machine name is required and strings cannot contain NUL",
        ));
    }
    if kind.photon() {
        planes(job)?;
        if job.transition_layers != 0
            || !photon_motion(normal)
            || !photon_motion(bottom)
            || normal.retract[0].speed_mm_min != bottom.retract[0].speed_mm_min
        {
            return Err(invalid(
                "Photon cannot represent second stages, waits, transitions or separate bottom retract speed",
            ));
        }
        for (i, layer) in job.layers.iter().enumerate() {
            let group = if i < job.bottom_layers as usize {
                bottom
            } else {
                normal
            };
            if !photon_motion(layer)
                || layer.lift[0] != group.lift[0]
                || layer.retract[0].speed_mm_min != normal.retract[0].speed_mm_min
                || layer.light_pwm != group.light_pwm
            {
                return Err(invalid(
                    "Photon cannot represent per-layer motion or PWM overrides",
                ));
            }
        }
    }
    // NativeJob's estimate scalars have no absence marker. Zero means unknown;
    // positive supplied totals win independently over the coverage fallback.
    let pixel_area = f64::from(job.display_mm[0]) * f64::from(job.display_mm[1]) / count as f64;
    let mut volume = 0.0;
    for (encoded, layer) in layers.iter().zip(&job.layers) {
        if encoded.facts.gray_sum as f64 > count as f64 * 255.0 {
            return Err(invalid("coverage exceeds the layer area"));
        }
        volume += encoded.facts.gray_sum as f64 / 255.0 * pixel_area * f64::from(layer.height_mm)
            / 1000.0;
    }
    let volume = if job.volume_ml > 0.0 {
        f64::from(job.volume_ml)
    } else {
        volume
    };
    let weight = if job.weight_g > 0.0 {
        f64::from(job.weight_g)
    } else {
        volume * f64::from(job.density_g_per_ml.unwrap_or(1.1))
    };
    let cost = if job.cost > 0.0 {
        f64::from(job.cost)
    } else if let Some(price) = job.price_per_kg {
        weight * f64::from(price) / 1000.0
    } else {
        volume * f64::from(job.price_per_litre.unwrap_or(0.0)) / 1000.0
    };
    let estimates = [volume as f32, weight as f32, cost as f32];
    if !estimates.into_iter().all(nonnegative) {
        return Err(invalid("estimate overflow"));
    }
    let timestamp = match job.modified_minutes {
        Some(t) => t,
        None => address(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| invalid("clock is before Unix epoch"))?
                .as_secs()
                / 60,
        )?,
    };
    Ok(Resolved {
        normal,
        bottom,
        nominal,
        estimates,
        timestamp,
    })
}

/// Runs merge quantized colors, because adjacent input grays may reduce to the
/// same stored value. No row padding or orientation transform is introduced.
fn gray_rle(pixels: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < pixels.len() {
        let gray = pixels[at] >> 1;
        let mut end = at + 1;
        while end < pixels.len() && pixels[end] >> 1 == gray {
            end += 1;
        }
        emit_gray(&mut out, gray, end - at);
        at = end;
    }
    out
}
fn emit_gray(out: &mut Vec<u8>, gray: u8, mut count: usize) {
    while count > 0 {
        let n = count.min(MAX_RUN);
        out.push(gray | if n > 1 { 0x80 } else { 0 });
        if n > 1 {
            let (bytes, prefix) = if n <= 0x7f {
                (1, 0)
            } else if n <= 0x3fff {
                (2, 0x80)
            } else if n <= 0x1f_ffff {
                (3, 0xc0)
            } else {
                (4, 0xe0)
            };
            for i in (0..bytes).rev() {
                out.push(((n >> (8 * i)) as u8) | if i == bytes - 1 { prefix } else { 0 });
            }
        }
        count -= n;
    }
}
fn xor(bytes: &mut [u8], seed: u32, index: u32) {
    if seed == 0 {
        return;
    }
    let step = seed.wrapping_mul(0x2d83_cdac).wrapping_add(0xd8a8_3423);
    let mut word = index
        .wrapping_mul(0x1e15_30cd)
        .wrapping_add(0xec3d_47cd)
        .wrapping_mul(step);
    for group in bytes.chunks_mut(4) {
        for (b, mask) in group.iter_mut().zip(word.to_le_bytes()) {
            *b ^= mask;
        }
        word = word.wrapping_add(step);
    }
}
fn photon_rle(pixels: &[u8], planes: usize, plane: usize) -> Vec<u8> {
    let threshold = if planes == 1 {
        127
    } else {
        ((256 / planes * plane).wrapping_sub(1) & 255) as u8
    };
    let mut out = Vec::new();
    let mut at = 0;
    while at < pixels.len() {
        let on = pixels[at] >= threshold;
        let mut end = at + 1;
        while end < pixels.len() && end - at < 125 && (pixels[end] >= threshold) == on {
            end += 1;
        }
        out.push(if on { 128 } else { 0 } | (end - at) as u8);
        at = end;
    }
    out
}
fn preview(image: &Rgb, width: u32, height: u32) -> Result<Vec<u8>, WriterError> {
    if !image.pixels.is_empty()
        && (image.width == 0
            || image.height == 0
            || u64::from(image.width) * u64::from(image.height) != image.pixels.len() as u64)
    {
        return Err(invalid("preview dimensions do not match its pixels"));
    }
    let mut out = Vec::new();
    let mut color = 0;
    let mut count = 0;
    for y in 0..height {
        for x in 0..width {
            let [r, g, b] = if image.pixels.is_empty() {
                [0; 3]
            } else {
                let sx = u64::from(x) * u64::from(image.width) / u64::from(width);
                let sy = u64::from(y) * u64::from(image.height) / u64::from(height);
                image.pixels[(sy * u64::from(image.width) + sx) as usize]
            };
            let next = (u16::from(r >> 3) << 11) | (u16::from(g >> 3) << 6) | u16::from(b >> 3);
            if count > 0 && (next != color || count == 4095) {
                emit_preview(&mut out, color, count);
                count = 0;
            }
            color = next;
            count += 1;
        }
    }
    if count > 0 {
        emit_preview(&mut out, color, count);
    }
    Ok(out)
}
fn emit_preview(out: &mut Vec<u8>, color: u16, count: u16) {
    out.extend_from_slice(&(color | if count > 1 { 32 } else { 0 }).to_le_bytes());
    if count > 1 {
        out.extend_from_slice(&(0x3000 | (count - 1)).to_le_bytes());
    }
}

fn images<'a>(
    job: &NativeJob,
    layers: &'a [EncodedLayer],
    kind: Kind,
) -> Result<Vec<&'a [u8]>, WriterError> {
    if !kind.photon() {
        if layers.iter().any(|l| l.bytes.is_empty()) {
            return Err(invalid("encoded layer image is empty"));
        }
        return Ok(layers.iter().map(|l| l.bytes.as_slice()).collect());
    }
    let a = planes(job)?;
    let mut result = vec![&[][..]; layers.len() * a];
    for (i, layer) in layers.iter().enumerate() {
        if layer.bytes.len() < a * 4 {
            return Err(invalid("missing encoded Photon plane lengths"));
        }
        let mut offset = a * 4;
        for plane in 0..a {
            let length = get_u32(&layer.bytes, plane * 4) as usize;
            if length == 0 {
                return Err(invalid("encoded Photon plane is empty"));
            }
            let end = offset
                .checked_add(length)
                .ok_or_else(|| invalid("plane size overflow"))?;
            result[plane * layers.len() + i] = layer
                .bytes
                .get(offset..end)
                .ok_or_else(|| invalid("truncated encoded Photon plane"))?;
            offset = end;
        }
        if offset != layer.bytes.len() {
            return Err(invalid("trailing encoded Photon bytes"));
        }
    }
    Ok(result)
}

struct Layout {
    lp: u32,
    sp: u32,
    pp: u32,
    si: u32,
    ma: u32,
    da: u32,
    p4: u32,
    rp: u32,
    lt: u32,
    data: u32,
    sg: u32,
    end: u32,
}
fn layout(
    job: &NativeJob,
    kind: Kind,
    pl: usize,
    ps: usize,
    disclaimer: &str,
    images: &[&[u8]],
) -> Result<Layout, WriterError> {
    let descriptor = if kind.encrypted() { 16 } else { 32 };
    let lp = if kind.encrypted() { 336 } else { 112 };
    let sp = address(u64::from(lp) + descriptor + pl as u64)?;
    let after = u64::from(sp) + descriptor + ps as u64;
    let pp = if kind.encrypted() { 0 } else { address(after)? };
    let si = if kind.photon() || kind.encrypted() {
        0
    } else {
        address(after + 60)?
    };
    let ma = if kind.photon() {
        0
    } else if kind.encrypted() {
        address(after)?
    } else {
        address(u64::from(si) + 80)?
    };
    let da = if kind.photon() {
        0
    } else {
        address(u64::from(ma) + job.machine_name.len() as u64)?
    };
    let p4 = if kind.photon() || kind.encrypted() {
        0
    } else {
        address(u64::from(da) + disclaimer.len() as u64)?
    };
    let rp = if kind == Kind::V5 {
        address(u64::from(p4) + 468)?
    } else if kind.encrypted() {
        address(u64::from(da) + disclaimer.len() as u64)?
    } else {
        0
    };
    let lt = if kind.photon() {
        address(u64::from(pp) + 60)?
    } else if kind == Kind::V4 {
        address(u64::from(p4) + 468)?
    } else {
        address(
            u64::from(rp)
                + 40
                + job.resin_type.len() as u64
                + job.resin_name.len() as u64
                + job.machine_name.len() as u64,
        )?
    };
    let data =
        address(u64::from(lt) + images.len() as u64 * if kind.encrypted() { 16 } else { 36 })?;
    let record = if kind.photon() {
        0
    } else if kind.encrypted() {
        88
    } else {
        84
    };
    let mut cursor = u64::from(data);
    for image in images {
        cursor = u64::from(address(cursor + record + image.len() as u64)?);
    }
    let sg = if kind.encrypted() {
        address(cursor + 8)?
    } else {
        0
    };
    let end = address(if kind.encrypted() {
        u64::from(sg) + 36
    } else {
        cursor
    })?;
    Ok(Layout {
        lp,
        sp,
        pp,
        si,
        ma,
        da,
        p4,
        rp,
        lt,
        data,
        sg,
        end,
    })
}

fn descriptor(b: &mut [u8], at: u32, width: u32, height: u32, data: &[u8], encrypted: bool) {
    let size = if encrypted { 16 } else { 32 };
    let at = at as usize;
    words(
        &mut b[at..],
        &[
            (0, width),
            (4, height),
            (8, (at + size) as u32),
            (12, data.len() as u32),
        ],
    );
    b[at + size..at + size + data.len()].copy_from_slice(data);
}
fn resin(b: &mut [u8], job: &NativeJob, rp: u32) {
    let at = rp as usize;
    let rt = job.resin_type.len() as u32;
    let rn = job.resin_name.len() as u32;
    b[at + 4..at + 8].copy_from_slice(&job.resin_bgra.unwrap_or([0; 4]));
    words(
        &mut b[at..],
        &[
            (8, rp + 40 + rt + rn),
            (12, rt),
            (16, rp + 40),
            (20, rn),
            (24, rp + 40 + rt),
            (28, job.machine_name.len() as u32),
        ],
    );
    put_f32(b, at + 32, job.density_g_per_ml.unwrap_or(1.1));
    let mut cursor = at + 40;
    for text in [&job.resin_type, &job.resin_name, &job.machine_name] {
        b[cursor..cursor + text.len()].copy_from_slice(text.as_bytes());
        cursor += text.len();
    }
}
fn motion(record: &mut [u8], layer: &NativeLayer) {
    floats(
        record,
        &[
            (40, total_lift(layer)),
            (44, layer.lift[0].speed_mm_min),
            (48, layer.lift[1].distance_mm),
            (52, layer.lift[1].speed_mm_min),
            (56, layer.retract[0].speed_mm_min),
            (60, layer.retract[1].distance_mm),
            (64, layer.retract[1].speed_mm_min),
            (68, layer.wait_before_lift_s),
            (72, layer.wait_after_lift_s),
            (76, layer.wait_after_retract_s),
            (80, f32::from(layer.light_pwm)),
        ],
    );
}

fn plain_header(
    b: &mut [u8],
    job: &NativeJob,
    r: &Resolved<'_>,
    l: &Layout,
    kind: Kind,
    seed: u32,
    gk: bool,
) {
    let (n, bottom) = (r.normal, r.bottom);
    words(
        b,
        &[
            (
                0,
                if kind.photon() {
                    0x12fd0019
                } else if gk {
                    0xff220810
                } else {
                    0x12fd0086
                },
            ),
            (4, kind.version()),
            (48, job.bottom_layers),
            (52, job.resolution[0]),
            (56, job.resolution[1]),
            (60, l.lp),
            (64, l.lt),
            (68, job.layers.len() as u32),
            (72, l.sp),
            (76, job.print_time_s.round() as u32),
            (80, 1),
            (84, l.pp),
            (88, 60),
            (
                92,
                if kind.photon() {
                    u32::from(job.anti_aliasing)
                } else {
                    1
                },
            ),
            (100, seed),
            (104, l.si),
            (108, if kind.photon() { 0 } else { 80 }),
        ],
    );
    floats(
        b,
        &[
            (8, job.display_mm[0]),
            (12, job.display_mm[1]),
            (16, job.machine_z_mm),
            (28, job.layers.last().unwrap().z_mm),
            (32, r.nominal),
            (36, n.exposure_s),
            (40, bottom.exposure_s),
            (44, n.light_off_s),
        ],
    );
    b[96..98].copy_from_slice(&u16::from(n.light_pwm).to_le_bytes());
    b[98..100].copy_from_slice(&u16::from(bottom.light_pwm).to_le_bytes());
    let p = &mut b[l.pp as usize..];
    floats(
        p,
        &[
            (
                0,
                if kind.photon() {
                    bottom.lift[0].distance_mm
                } else {
                    total_lift(bottom)
                },
            ),
            (4, bottom.lift[0].speed_mm_min),
            (
                8,
                if kind.photon() {
                    n.lift[0].distance_mm
                } else {
                    total_lift(n)
                },
            ),
            (12, n.lift[0].speed_mm_min),
            (16, n.retract[0].speed_mm_min),
            (20, r.estimates[0]),
            (24, r.estimates[1]),
            (28, r.estimates[2]),
            (32, bottom.light_off_s),
            (36, n.light_off_s),
        ],
    );
    put_u32(p, 40, job.bottom_layers);
    if kind.photon() {
        return;
    }
    let si = &mut b[l.si as usize..];
    floats(
        si,
        &[
            (0, bottom.lift[1].distance_mm),
            (4, bottom.lift[1].speed_mm_min),
            (8, n.lift[1].distance_mm),
            (12, n.lift[1].speed_mm_min),
            (16, n.retract[1].distance_mm),
            (20, n.retract[1].speed_mm_min),
            (24, n.wait_after_lift_s),
            (52, n.wait_after_retract_s),
            (56, n.wait_after_lift_s),
        ],
    );
    words(
        si,
        &[
            (28, l.ma),
            (32, job.machine_name.len() as u32),
            (40, r.timestamp),
            (44, u32::from(job.anti_aliasing.min(16))),
            (
                48,
                if kind == Kind::V4 {
                    0x01090000
                } else {
                    0x02000000
                },
            ),
            (60, job.transition_layers),
            (64, l.p4),
        ],
    );
    si[36] = if job.anti_aliasing == 1 { 7 } else { 15 };
    si[39] = if kind == Kind::V4 { 0x40 } else { 0x50 };
    let p4 = &mut b[l.p4 as usize..];
    floats(
        p4,
        &[
            (0, bottom.retract[0].speed_mm_min),
            (4, bottom.retract[1].speed_mm_min),
            (12, 4.0),
            (20, 4.0),
            (24, n.wait_after_retract_s),
            (28, n.wait_after_lift_s),
            (32, n.wait_before_lift_s),
            (36, bottom.retract[1].distance_mm),
        ],
    );
    words(
        p4,
        &[
            (48, 5),
            (52, job.layers.len() as u32 - 1),
            (72, l.da),
            (76, l.p4 - l.da),
            (80, l.rp),
        ],
    );
}

fn encrypted_header(b: &mut [u8], job: &NativeJob, r: &Resolved<'_>, l: &Layout, seed: u32) {
    words(
        b,
        &[
            (0, 0x12fd0107),
            (4, 288),
            (8, 48),
            (16, 5),
            (20, 32),
            (24, l.sg),
            (32, 0x00010001),
            (40, 42),
        ],
    );
    let p = &mut b[48..336];
    let (n, bottom) = (r.normal, r.bottom);
    words(
        p,
        &[
            (0, 0xcafebabe),
            (8, l.lt),
            (52, job.bottom_layers),
            (56, job.resolution[0]),
            (60, job.resolution[1]),
            (64, job.layers.len() as u32),
            (68, l.lp),
            (72, l.sp),
            (76, job.print_time_s.round() as u32),
            (80, 1),
            (120, 1),
            (128, seed),
            (160, l.ma),
            (164, job.machine_name.len() as u32),
            (172, r.timestamp),
            (176, u32::from(job.anti_aliasing.min(16))),
            (188, job.transition_layers),
            (240, 4),
            (244, job.layers.len() as u32 - 1),
            (264, l.da),
            (268, STANDARD.len() as u32),
            (276, l.rp),
        ],
    );
    floats(
        p,
        &[
            (12, job.display_mm[0]),
            (16, job.display_mm[1]),
            (20, job.machine_z_mm),
            (32, job.layers.last().unwrap().z_mm),
            (36, r.nominal),
            (40, n.exposure_s),
            (44, bottom.exposure_s),
            (48, n.light_off_s),
            (84, total_lift(bottom)),
            (88, bottom.lift[0].speed_mm_min),
            (92, total_lift(n)),
            (96, n.lift[0].speed_mm_min),
            (100, n.retract[0].speed_mm_min),
            (104, r.estimates[0]),
            (108, r.estimates[1]),
            (112, r.estimates[2]),
            (116, bottom.light_off_s),
            (132, bottom.lift[1].distance_mm),
            (136, bottom.lift[1].speed_mm_min),
            (140, n.lift[1].distance_mm),
            (144, n.lift[1].speed_mm_min),
            (148, n.retract[1].distance_mm),
            (152, n.retract[1].speed_mm_min),
            (156, n.wait_after_lift_s),
            (180, n.wait_after_retract_s),
            (184, n.wait_after_lift_s),
            (192, bottom.retract[0].speed_mm_min),
            (196, bottom.retract[1].speed_mm_min),
            (204, 4.0),
            (212, 4.0),
            (216, n.wait_after_retract_s),
            (220, n.wait_after_lift_s),
            (224, n.wait_before_lift_s),
            (228, bottom.retract[1].distance_mm),
        ],
    );
    p[124..126].copy_from_slice(&u16::from(n.light_pwm).to_le_bytes());
    p[126..128].copy_from_slice(&u16::from(bottom.light_pwm).to_le_bytes());
    p[168] = if job.anti_aliasing == 1 { 7 } else { 15 };
    p[171] = 0x40;
    super::ctb_fips::encrypt(p);
}

fn write(
    job: &NativeJob,
    layers: &[EncodedLayer],
    out: &mut dyn Write,
    kind: Kind,
    seed: u32,
) -> Result<(), WriterError> {
    let r = resolve(job, layers, kind)?;
    let images = images(job, layers, kind)?;
    let large = preview(&job.preview, 400, 300)?;
    let small = preview(&job.preview, 200, 125)?;
    let gk = kind == Kind::V4 && job.machine_name.starts_with("UniFormation GK");
    let disclaimer = if gk { GKTWO } else { STANDARD };
    let l = layout(job, kind, large.len(), small.len(), disclaimer, &images)?;
    let mut prefix = vec![0; l.data as usize];
    if kind.encrypted() {
        encrypted_header(&mut prefix, job, &r, &l, seed);
    } else {
        plain_header(&mut prefix, job, &r, &l, kind, seed, gk);
    }
    descriptor(&mut prefix, l.lp, 400, 300, &large, kind.encrypted());
    descriptor(&mut prefix, l.sp, 200, 125, &small, kind.encrypted());
    if !kind.photon() {
        prefix[l.ma as usize..l.da as usize].copy_from_slice(job.machine_name.as_bytes());
        prefix[l.da as usize..l.da as usize + disclaimer.len()]
            .copy_from_slice(disclaimer.as_bytes());
        if l.rp != 0 {
            resin(&mut prefix, job, l.rp);
        }
    }
    let mut cursor = l.data;
    for (j, image) in images.iter().enumerate() {
        let layer = &job.layers[j % job.layers.len()];
        let record_size = if kind.encrypted() {
            88
        } else if kind.photon() {
            0
        } else {
            84
        };
        let at = l.lt as usize + j * if kind.encrypted() { 16 } else { 36 };
        let record = &mut prefix[at..];
        if kind.encrypted() {
            words(record, &[(0, cursor), (8, 88)]);
        } else {
            floats(
                record,
                &[
                    (0, layer.z_mm),
                    (4, layer.exposure_s),
                    (8, layer.light_off_s),
                ],
            );
            words(
                record,
                &[
                    (12, cursor + record_size),
                    (16, image.len() as u32),
                    (24, if kind.photon() { 36 } else { 84 }),
                ],
            );
        }
        cursor += record_size + image.len() as u32;
    }
    out.write_all(&prefix)?;
    cursor = l.data;
    for (j, image) in images.iter().enumerate() {
        let layer = &job.layers[j % job.layers.len()];
        if !kind.photon() {
            let mut record = [0; 88];
            if kind.encrypted() {
                words(
                    &mut record,
                    &[(0, 88), (16, cursor + 88), (24, image.len() as u32)],
                );
                floats(
                    &mut record,
                    &[
                        (4, layer.z_mm),
                        (8, layer.exposure_s),
                        (12, layer.light_off_s),
                    ],
                );
            } else {
                let table = l.lt as usize + j * 36;
                record[..36].copy_from_slice(&prefix[table..table + 36]);
                put_u32(&mut record, 36, 84 + image.len() as u32);
            }
            motion(&mut record, layer);
            let length = if kind.encrypted() { 88 } else { 84 };
            out.write_all(&record[..length])?;
            cursor += length as u32;
        }
        out.write_all(image)?;
        cursor += image.len() as u32;
    }
    if kind.encrypted() {
        out.write_all(&0x422052fa_u32.to_le_bytes())?;
        out.write_all(&[0; 4])?;
        let mut signature = Sha256::digest([0xbe, 0xba, 0xfe, 0xca, 0, 0, 0, 0]).to_vec();
        super::ctb_fips::encrypt(&mut signature);
        out.write_all(&signature)?;
        out.write_all(&0x6d4232b3_u32.to_le_bytes())?;
        cursor += 44;
    }
    debug_assert_eq!(cursor, l.end);
    Ok(())
}

#[cfg(test)]
#[path = "tests_ctb.rs"]
mod tests;
