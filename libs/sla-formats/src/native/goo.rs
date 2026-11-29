// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! GOO serialization from the supplied clean-room specification.
//! V5.1 remains unverified against a vendor-produced file.
use super::{LayerFacts, NativeJob, NativeLayer, NativeWriter};
use crate::WriterError;
use std::io::Write;

const HEADER: usize = 195_477;
const FOOTER: [u8; 11] = [0, 0, 0, 7, 0, 0, 0, 68, 76, 80, 0];
const MAX_RUN: usize = 0x0fff_ffff;

/// Writer for the V3.0 GOO layout.
#[derive(Debug)]
pub struct GooV3;

fn invalid(reason: &str) -> WriterError {
    WriterError::OutputPathInvalid {
        reason: reason.to_owned(),
    }
}
#[derive(Clone, Copy)]
struct Order(bool);
impl Order {
    fn u16(self, b: &mut [u8], at: usize, value: u16) {
        let bytes = if self.0 {
            value.to_le_bytes()
        } else {
            value.to_be_bytes()
        };
        b[at..at + 2].copy_from_slice(&bytes);
    }
    fn u32(self, b: &mut [u8], at: usize, value: u32) {
        let bytes = if self.0 {
            value.to_le_bytes()
        } else {
            value.to_be_bytes()
        };
        b[at..at + 4].copy_from_slice(&bytes);
    }
    fn f32(self, b: &mut [u8], at: usize, value: f32) {
        self.u32(b, at, value.to_bits());
    }
}
fn string_at(b: &mut [u8], at: usize, size: usize, value: &str) {
    let n = value
        .bytes()
        .take(size - 1)
        .take_while(u8::is_ascii)
        .count();
    b[at..at + n].copy_from_slice(&value.as_bytes()[..n]);
}

// Explicit runs preserve all grey levels and avoid dependence on delta state.
fn encode(pixels: &[u8]) -> Vec<u8> {
    let mut out = vec![0x55];
    let mut i = 0;
    while i < pixels.len() {
        let value = pixels[i];
        let mut end = i + 1;
        while end < pixels.len() && pixels[end] == value && end - i < MAX_RUN {
            end += 1;
        }
        run(&mut out, value, end - i);
        i = end;
    }
    let sum = out[1..].iter().fold(0u8, |a, &v| a.wrapping_add(v));
    out.push(!sum);
    out
}

fn run(out: &mut Vec<u8>, value: u8, mut count: usize) {
    while count > 0 {
        let part = count.min(MAX_RUN);
        run_part(out, value, part);
        count -= part;
    }
}
fn run_part(out: &mut Vec<u8>, value: u8, count: usize) {
    let ext = count >> 4;
    let n = if ext == 0 {
        0
    } else if ext <= 0xff {
        1
    } else if ext <= 0xffff {
        2
    } else {
        3
    };
    let kind = if value == 0 {
        0
    } else if value == 255 {
        0xc0
    } else {
        0x40
    };
    out.push(kind | ((n as u8) << 4) | (count as u8 & 15));
    if kind == 0x40 {
        out.push(value);
    }
    for shift in (0..n).rev() {
        out.push((ext >> (shift * 8)) as u8);
    }
}

fn preview(header: &mut [u8], at: usize, size: usize, job: &NativeJob, order: Order) {
    let p = &job.preview;
    if p.width == 0 || p.height == 0 || p.pixels.len() != p.width as usize * p.height as usize {
        return;
    }
    for y in 0..size {
        for x in 0..size {
            let sx = x * p.width as usize / size;
            let sy = y * p.height as usize / size;
            let [r, g, b] = p.pixels[sy * p.width as usize + sx];
            let v = ((r as u16 >> 3) << 11) | ((g as u16 >> 2) << 5) | (b as u16 >> 3);
            order.u16(header, at + 2 * (y * size + x), v);
        }
    }
}
fn definition(layer: &NativeLayer, order: Order) -> [u8; 66] {
    let mut b = [0; 66];
    for (at, v) in [
        (6, layer.z_mm),
        (10, layer.exposure_s),
        (14, layer.light_off_s),
        (18, layer.wait_before_lift_s),
        (22, layer.wait_after_lift_s),
        (26, layer.wait_after_retract_s),
        (30, layer.lift[0].distance_mm),
        (34, layer.lift[0].speed_mm_min),
        (38, layer.lift[1].distance_mm),
        (42, layer.lift[1].speed_mm_min),
        (46, layer.retract[0].distance_mm),
        (50, layer.retract[0].speed_mm_min),
        (54, layer.retract[1].distance_mm),
        (58, layer.retract[1].speed_mm_min),
    ] {
        order.f32(&mut b, at, v);
    }
    order.u16(&mut b, 62, layer.light_pwm.into());
    b[64..66].copy_from_slice(b"\r\n");
    b
}
fn header(
    job: &NativeJob,
    layers: &[super::EncodedLayer],
    order: Order,
) -> Result<Vec<u8>, WriterError> {
    if layers.len() != job.layers.len()
        || layers.len() > u32::MAX as usize
        || job
            .resolution
            .iter()
            .any(|&v| v == 0 || v > u16::MAX as u32)
        || job.transition_layers > u16::MAX as u32
    {
        return Err(invalid(
            "GOO layer count, resolution, or transition count is invalid",
        ));
    }
    if layers.iter().any(|l| l.bytes.len() > u32::MAX as usize) {
        return Err(invalid("GOO image is too large"));
    }
    let mut h = vec![0; HEADER];
    h[..4].copy_from_slice(b"V3.0");
    h[4..12].copy_from_slice(&FOOTER[3..]);
    string_at(&mut h, 12, 32, "Sleptic");
    string_at(&mut h, 44, 24, env!("CARGO_PKG_VERSION"));
    // NativeJob has no creation time. A fixed conventional timestamp keeps
    // identical jobs reproducible instead of inventing a new public setting.
    string_at(&mut h, 68, 24, "1970-01-01 00:00:00");
    string_at(&mut h, 92, 32, &job.machine_name);
    string_at(&mut h, 124, 32, "DLP");
    string_at(&mut h, 156, 32, &job.resin_name);
    string_at(&mut h, 195462, 8, &job.currency);
    order.u16(&mut h, 188, job.anti_aliasing.into());
    order.u16(&mut h, 190, 1);
    preview(&mut h, 194, 116, job, order);
    preview(&mut h, 27108, 290, job, order);
    h[27106..27108].copy_from_slice(b"\r\n");
    h[195308..195310].copy_from_slice(b"\r\n");
    order.u32(&mut h, 195310, layers.len() as u32);
    order.u16(&mut h, 195314, job.resolution[0] as u16);
    order.u16(&mut h, 195316, job.resolution[1] as u16);
    for (at, v) in [
        (195320, job.display_mm[0]),
        (195324, job.display_mm[1]),
        (195328, job.machine_z_mm),
        (195446, job.print_time_s),
        (195450, job.volume_ml * 1000.0),
        (195454, job.weight_g),
        (195458, job.cost),
    ] {
        if at == 195446 {
            order.u32(&mut h, at, v.max(0.0) as u32);
        } else {
            order.f32(&mut h, at, v);
        }
    }
    order.u32(&mut h, 195373, job.bottom_layers);
    order.u32(&mut h, 195470, HEADER as u32);
    order.u16(&mut h, 195475, job.transition_layers as u16);
    h[195340] = 1;
    h[195445] = 1;
    h[195474] = 1;
    let bottom = job
        .layers
        .iter()
        .find(|l| l.is_bottom)
        .or_else(|| job.layers.first());
    let normal = super::normal_layer(job);
    if let Some(l) = normal {
        order.f32(&mut h, 195332, l.height_mm);
        order.f32(&mut h, 195336, l.exposure_s);
        order.f32(&mut h, 195341, l.light_off_s);
    }
    for (l, offsets) in [
        (
            bottom,
            [
                195345, 195349, 195353, 195369, 195377, 195381, 195393, 195397, 195409, 195413,
                195425, 195429, 195441,
            ],
        ),
        (
            normal,
            [
                195357, 195361, 195365, 195336, 195385, 195389, 195401, 195405, 195417, 195421,
                195433, 195437, 195443,
            ],
        ),
    ] {
        if let Some(l) = l {
            let values = [
                l.wait_before_lift_s,
                l.wait_after_lift_s,
                l.wait_after_retract_s,
                l.exposure_s,
                l.lift[0].distance_mm,
                l.lift[0].speed_mm_min,
                l.retract[0].distance_mm,
                l.retract[0].speed_mm_min,
                l.lift[1].distance_mm,
                l.lift[1].speed_mm_min,
                l.retract[1].distance_mm,
                l.retract[1].speed_mm_min,
            ];
            for (at, v) in offsets[..12].iter().zip(values) {
                order.f32(&mut h, *at, v);
            }
            order.u16(&mut h, offsets[12], l.light_pwm.into());
        }
    }
    Ok(h)
}
impl NativeWriter for GooV3 {
    fn encode_layer(
        &self,
        job: &NativeJob,
        _index: usize,
        pixels: &[u8],
        _facts: LayerFacts,
    ) -> Result<Vec<u8>, WriterError> {
        let expected = (job.resolution[0] as usize)
            .checked_mul(job.resolution[1] as usize)
            .ok_or_else(|| invalid("resolution overflow"))?;
        if pixels.len() != expected {
            return Err(invalid("layer pixel count does not match resolution"));
        }
        Ok(encode(pixels))
    }
    fn write_file(
        &self,
        job: &NativeJob,
        layers: &[super::EncodedLayer],
        out: &mut dyn Write,
    ) -> Result<(), WriterError> {
        let h = header(job, layers, Order(false))?;
        out.write_all(&h)?;
        for (settings, image) in job.layers.iter().zip(layers) {
            out.write_all(&definition(settings, Order(false)))?;
            out.write_all(&(image.bytes.len() as u32).to_be_bytes())?;
            out.write_all(&image.bytes)?;
            out.write_all(b"\r\n")?;
        }
        out.write_all(&FOOTER)?;
        Ok(())
    }
}

const V51_HEADER: usize = HEADER + 19;
const PARTITIONS: usize = 2;
const BITS: u8 = 3;

/// V5.1 uses two vertical strips and three-bit intensities. Its vendor
/// compatibility remains unverified; this implements the supplied layout.
#[derive(Debug)]
pub struct GooV51;

/// Select only the profile spellings covered by this family's specification.
pub fn writer_for(format: &str, version: &str) -> Option<Box<dyn NativeWriter>> {
    match (format, version) {
        ("goo", "") => Some(Box::new(GooV3)),
        ("goo", "v5.1") => Some(Box::new(GooV51)),
        _ => None,
    }
}

fn checksum_frame(mut bytes: Vec<u8>) -> Vec<u8> {
    let sum = bytes[1..].iter().fold(0u8, |a, &v| a.wrapping_add(v));
    bytes.push(!sum);
    bytes.extend_from_slice(b"\r\n");
    bytes
}

fn vuf_repeat(out: &mut Vec<u8>, mut count: usize) {
    // A repeat stores count minus one in four low bits and up to three bytes.
    while count != 0 {
        let part = count.min(MAX_RUN + 1);
        let stored = part - 1;
        let mut ext = stored >> 4;
        let n = if ext == 0 {
            0
        } else if ext <= 255 {
            1
        } else if ext <= 65535 {
            2
        } else {
            3
        };
        out.push(0x40 | (n << 4) | (stored as u8 & 15));
        for _ in 0..n {
            out.push(ext as u8);
            ext >>= 8;
        }
        count -= part;
    }
}

fn vuf(pixels: impl IntoIterator<Item = u8>) -> Vec<u8> {
    let mut out = vec![0x55];
    let mut pixels = pixels
        .into_iter()
        .map(|v| ((v as u16 * 7 + 127) / 255) as u8)
        .peekable();
    let mut previous = 0;
    while let Some(value) = pixels.next() {
        let mut count = 1;
        while pixels.peek() == Some(&value) {
            pixels.next();
            count += 1;
        }
        if value != previous {
            // The long explicit form also works for zero, which has no short tag.
            let explicit = count.min(8);
            out.extend_from_slice(&[(explicit - 1) as u8, value]);
            count -= explicit;
            previous = value;
        }
        vuf_repeat(&mut out, count);
    }
    checksum_frame(out)
}

fn partitions(bytes: &[u8]) -> Result<[&[u8]; 2], WriterError> {
    let prefix = bytes
        .get(..4)
        .ok_or_else(|| invalid("missing V5 partition lengths"))?;
    let n = u32::from_le_bytes(prefix.try_into().unwrap()) as usize;
    let tail = &bytes[4..];
    if n > tail.len() {
        return Err(invalid("invalid V5 partition length"));
    }
    let (a, b) = tail.split_at(n);
    for image in [a, b] {
        if image.len() < 4 || image[0] != 0x55 || !image.ends_with(b"\r\n") {
            return Err(invalid("invalid V5 image frame"));
        }
    }
    Ok([a, b])
}

impl NativeWriter for GooV51 {
    fn encode_layer(
        &self,
        job: &NativeJob,
        _index: usize,
        pixels: &[u8],
        _facts: LayerFacts,
    ) -> Result<Vec<u8>, WriterError> {
        let [w, h] = job.resolution.map(|v| v as usize);
        if w == 0
            || h == 0
            || !w.is_multiple_of(PARTITIONS)
            || w.checked_mul(h) != Some(pixels.len())
        {
            return Err(invalid(
                "V5 requires a positive resolution, an even width and matching pixels",
            ));
        }
        let strip = w / PARTITIONS;
        let images: Vec<_> = (0..PARTITIONS)
            .map(|p| {
                vuf(pixels
                    .chunks_exact(w)
                    .flat_map(|row| row[p * strip..(p + 1) * strip].iter().copied()))
            })
            .collect();
        let first =
            u32::try_from(images[0].len()).map_err(|_| invalid("V5 partition is too large"))?;
        let mut bytes = first.to_le_bytes().to_vec();
        for image in images {
            bytes.extend(image);
        }
        Ok(bytes)
    }

    fn write_file(
        &self,
        job: &NativeJob,
        layers: &[super::EncodedLayer],
        out: &mut dyn Write,
    ) -> Result<(), WriterError> {
        if !job.resolution[0].is_multiple_of(PARTITIONS as u32) {
            return Err(invalid("V5 requires an even display width"));
        }
        let order = Order(true);
        let mut h = header(job, layers, order)?;
        h[..4].copy_from_slice(b"V5.1");
        h.resize(V51_HEADER, 0);
        h[HEADER] = PARTITIONS as u8;
        h[HEADER + 13] = u8::from(job.anti_aliasing > 1);
        h[HEADER + 14] = BITS;
        let images = layers
            .iter()
            .map(|l| partitions(&l.bytes))
            .collect::<Result<Vec<_>, _>>()?;
        let layer_table = V51_HEADER;
        let image_table = layer_table + 1 + layers.len() * 8;
        let resin_table = image_table + 1 + layers.len() * PARTITIONS * 8;
        let mut address = resin_table + 13;
        let address32 = |n| u32::try_from(n).map_err(|_| invalid("V5 file exceeds 32-bit offsets"));
        order.u32(&mut h, HEADER + 1, address32(layer_table)?);
        order.u32(&mut h, HEADER + 5, address32(image_table)?);
        order.u32(&mut h, HEADER + 9, address32(resin_table)?);
        let mut tables = vec![0xa1];
        for _ in layers {
            tables.extend_from_slice(&address32(address)?.to_le_bytes());
            tables.extend_from_slice(&66u32.to_le_bytes());
            address += 66;
        }
        tables.push(0xa2);
        for image in images.iter().flatten() {
            tables.extend_from_slice(&address32(address)?.to_le_bytes());
            tables.extend_from_slice(&address32(image.len())?.to_le_bytes());
            address = address
                .checked_add(image.len())
                .ok_or_else(|| invalid("V5 file size overflow"))?;
        }
        tables.push(0xa3);
        tables.extend_from_slice(&1u32.to_le_bytes());
        tables.extend_from_slice(&address32(address)?.to_le_bytes());
        tables.extend_from_slice(&270u32.to_le_bytes());
        address32(
            address
                .checked_add(270)
                .ok_or_else(|| invalid("V5 file size overflow"))?,
        )?;
        let mut resin = [0u8; 270];
        resin[0] = 0x66;
        string_at(&mut resin, 1, 128, &job.resin_name);
        resin[257..260].fill(0x80);
        order.f32(&mut resin, 260, 1.0);
        order.f32(&mut resin, 264, 0.5);
        resin[268..].copy_from_slice(b"\r\n");
        // Hash while streaming, avoiding a second whole-file allocation.
        let mut digest = Md5::default();
        let mut emit = |bytes: &[u8]| -> Result<(), WriterError> {
            out.write_all(bytes)?;
            digest.update(bytes);
            Ok(())
        };
        emit(&h)?;
        emit(&tables)?;
        for layer in &job.layers {
            emit(&definition(layer, order))?;
        }
        for image in images.iter().flatten() {
            emit(image)?;
        }
        emit(&resin)?;
        out.write_all(digest.finish().as_bytes())?;
        Ok(())
    }
}

// MD5 is mandated by the container, used only as an integrity checksum.
struct Md5 {
    state: [u32; 4],
    buffer: [u8; 64],
    used: usize,
    length: u64,
}
impl Default for Md5 {
    fn default() -> Self {
        Self {
            state: [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476],
            buffer: [0; 64],
            used: 0,
            length: 0,
        }
    }
}
impl Md5 {
    fn update(&mut self, mut bytes: &[u8]) {
        self.length = self.length.wrapping_add(bytes.len() as u64);
        while !bytes.is_empty() {
            let n = bytes.len().min(64 - self.used);
            self.buffer[self.used..self.used + n].copy_from_slice(&bytes[..n]);
            self.used += n;
            bytes = &bytes[n..];
            if self.used == 64 {
                self.block();
                self.used = 0;
            }
        }
    }
    fn block(&mut self) {
        const K: [u32; 64] = [
            0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
            0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
            0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
            0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
            0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
            0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
            0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
            0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
            0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
            0xeb86d391,
        ];
        const S: [[u32; 4]; 4] = [
            [7, 12, 17, 22],
            [5, 9, 14, 20],
            [4, 11, 16, 23],
            [6, 10, 15, 21],
        ];
        let words: [u32; 16] =
            std::array::from_fn(|i| u32::from_le_bytes(self.buffer.as_chunks::<4>().0[i]));
        let [mut a, mut b, mut c, mut d] = self.state;
        for i in 0..64 {
            let (f, g) = match i {
                0..16 => ((b & c) | (!b & d), i),
                16..32 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                32..48 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let next = b.wrapping_add(
                a.wrapping_add(f)
                    .wrapping_add(K[i])
                    .wrapping_add(words[g])
                    .rotate_left(S[i / 16][i % 4]),
            );
            (a, b, c, d) = (d, next, b, c);
        }
        for (state, value) in self.state.iter_mut().zip([a, b, c, d]) {
            *state = state.wrapping_add(value);
        }
    }
    fn finish(mut self) -> String {
        let bits = self.length.wrapping_mul(8);
        self.update(&[0x80]);
        while self.used != 56 {
            self.update(&[0]);
        }
        self.update(&bits.to_le_bytes());
        self.state
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .map(|v| format!("{v:02x}"))
            .collect()
    }
}

#[cfg(test)]
#[path = "tests_goo.rs"]
mod tests;
