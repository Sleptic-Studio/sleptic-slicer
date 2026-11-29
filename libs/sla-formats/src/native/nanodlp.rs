// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! NanoDLP v2 exchange archives, from the supplied partial specification.
//!
//! Controller scripts and speed units are unspecified. These archives contain
//! images and the documented global bottom/normal settings, with empty scripts;
//! they are not validated Athena II printer programs. Arbitrary per-layer
//! overrides, individual motion stages/speeds and separate bottom PWM have no
//! specified manifest mapping and are not represented. Lift height is the sum
//! of the stages.
use super::{EncodedLayer, LayerFacts, NativeJob, NativeWriter};
use crate::WriterError;
use std::io::{Cursor, Write};

/// Writes the specified RGB-packed v2 archive. Width must be divisible by three.
#[derive(Debug)]
pub struct NanoDlp;

/// Select the archive only for its specified profile spelling.
pub fn writer_for(format: &str, version: &str) -> Option<Box<dyn NativeWriter>> {
    match (format, version) {
        ("nanodlp", "") => Some(Box::new(NanoDlp)),
        _ => None,
    }
}

fn invalid(reason: impl ToString) -> WriterError {
    WriterError::OutputPathInvalid {
        reason: reason.to_string(),
    }
}

fn image(pixels: &[u8], width: u32, height: u32) -> Result<Vec<u8>, WriterError> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(invalid)?;
    writer.write_image_data(pixels).map_err(invalid)?;
    writer.finish().map_err(invalid)?;
    Ok(bytes)
}

// NativeWriter's layer bytes are private to this writer: component statistics
// precede the PNG so write_file need not inflate all images a second time.
const PREFIX: usize = 20;
// The partial specification does not fix contour/connectivity conventions.
// Measure lit pixel area with four-connected components rather than inventing
// vector geometry from the greyscale raster.
fn components(pixels: &[u8], width: usize) -> (u32, u64, u64) {
    let mut seen = vec![false; pixels.len()];
    let mut stack = Vec::new();
    let (mut count, mut largest, mut smallest) = (0, 0, u64::MAX);
    for start in 0..pixels.len() {
        if seen[start] || pixels[start] == 0 {
            continue;
        }
        count += 1;
        seen[start] = true;
        stack.push(start);
        let mut area = 0;
        while let Some(at) = stack.pop() {
            area += 1;
            let x = at % width;
            let candidates = [
                (x > 0).then(|| at - 1),
                (x + 1 < width).then_some(at + 1),
                (at >= width).then(|| at - width),
                (at + width < pixels.len()).then_some(at + width),
            ];
            for next in candidates.into_iter().flatten() {
                if !seen[next] && pixels[next] != 0 {
                    seen[next] = true;
                    stack.push(next);
                }
            }
        }
        largest = largest.max(area);
        smallest = smallest.min(area);
    }
    (count, largest, if count == 0 { 0 } else { smallest })
}

fn quote(value: &str) -> String {
    let mut out = String::from("\"");
    for c in value.chars() {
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

fn manifests(
    job: &NativeJob,
    layers: &[EncodedLayer],
) -> Result<Vec<(&'static str, String)>, WriterError> {
    let normal = super::normal_layer(job).ok_or_else(|| invalid("NanoDLP requires layers"))?;
    let bottom = job.layers.iter().find(|l| l.is_bottom).unwrap_or(normal);
    let [w, h] = job.resolution;
    if w == 0 || h == 0 || !w.is_multiple_of(3) || layers.len() != job.layers.len() {
        return Err(invalid(
            "NanoDLP needs positive dimensions, width divisible by 3 and matching layer count",
        ));
    }
    let values = [
        job.display_mm[0],
        job.display_mm[1],
        job.print_time_s,
        normal.height_mm,
        bottom.height_mm,
        normal.exposure_s,
        bottom.exposure_s,
        normal.wait_after_retract_s,
        bottom.wait_after_retract_s,
        normal.wait_before_lift_s,
        bottom.wait_before_lift_s,
        normal.wait_after_lift_s,
        bottom.wait_after_lift_s,
        normal.lift[0].distance_mm,
        bottom.lift[0].distance_mm,
        normal.lift[1].distance_mm,
        bottom.lift[1].distance_mm,
    ];
    if values.iter().any(|v| !v.is_finite() || *v < 0.0) {
        return Err(invalid("NanoDLP settings must be finite and nonnegative"));
    }
    let thickness = normal.height_mm * 1000.0;
    let support_depth = bottom.height_mm * 1000.0;
    let meta = object(&[
        ("FormatVersion", "2".into()),
        ("Distro", quote("generic")),
        ("Program", quote("Sleptic")),
        ("Version", quote(env!("CARGO_PKG_VERSION"))),
        ("Profile", "false".into()),
    ]);
    let slicer = object(&[
        ("Type", quote("stl")),
        ("PWidth", w.to_string()),
        ("PHeight", h.to_string()),
        ("XPixelSize", (job.display_mm[0] / w as f32).to_string()),
        ("YPixelSize", (job.display_mm[1] / h as f32).to_string()),
        ("Thickness", thickness.to_string()),
        ("SupportDepth", support_depth.to_string()),
        ("SupportLayerNumber", job.bottom_layers.to_string()),
        ("LayerCount", layers.len().to_string()),
        ("AntiAlias", job.anti_aliasing.clamp(1, 16).to_string()),
        ("DisplayController", "1".into()),
        ("ImageMirror", "1".into()),
        ("ImageRotate", "0".into()),
        ("XOffset", (w / 2).to_string()),
        ("YOffset", (h / 2).to_string()),
        ("PreviewWidth", job.preview.width.max(1).to_string()),
        ("PreviewHeight", job.preview.height.max(1).to_string()),
    ]);
    let plate = object(&[
        ("Path", quote("Sleptic")),
        ("LayersCount", layers.len().to_string()),
        ("PrintTime", job.print_time_s.to_string()),
        ("PrintEst", job.print_time_s.to_string()),
    ]);
    let profile = object(&[
        ("Title", quote(&job.machine_name)),
        ("Desc", quote(&job.resin_name)),
        ("Depth", thickness.to_string()),
        ("SupportDepth", support_depth.to_string()),
        ("SupportLayerNumber", job.bottom_layers.to_string()),
        ("TransitionalLayer", job.transition_layers.to_string()),
        ("CureTime", normal.exposure_s.to_string()),
        ("SupportCureTime", bottom.exposure_s.to_string()),
        ("WaitBeforePrint", normal.wait_after_retract_s.to_string()),
        (
            "SupportWaitBeforePrint",
            bottom.wait_after_retract_s.to_string(),
        ),
        ("WaitAfterPrint", normal.wait_before_lift_s.to_string()),
        (
            "SupportWaitAfterPrint",
            bottom.wait_before_lift_s.to_string(),
        ),
        (
            "WaitHeight",
            normal
                .lift
                .iter()
                .map(|s| s.distance_mm as f64)
                .sum::<f64>()
                .to_string(),
        ),
        (
            "SupportWaitHeight",
            bottom
                .lift
                .iter()
                .map(|s| s.distance_mm as f64)
                .sum::<f64>()
                .to_string(),
        ),
        ("TopWait", normal.wait_after_lift_s.to_string()),
        ("SupportTopWait", bottom.wait_after_lift_s.to_string()),
        (
            "CustomValues",
            object(&[(
                "UvPwmValue",
                quote(&(normal.light_pwm as f64 / 255.0).to_string()),
            )]),
        ),
        ("AntiAlias", job.anti_aliasing.clamp(1, 16).to_string()),
        ("ShieldBeforeLayer", quote("")),
        ("ShieldAfterLayer", quote("")),
    ]);
    let pixel_area = job.display_mm[0] as f64 * job.display_mm[1] as f64 / (w as f64 * h as f64);
    let mut info = Vec::new();
    for layer in layers {
        if layer.bytes.len() < PREFIX + 8
            || &layer.bytes[PREFIX..PREFIX + 8] != b"\x89PNG\r\n\x1a\n"
        {
            return Err(invalid("invalid NanoDLP encoded layer"));
        }
        let count = u32::from_le_bytes(layer.bytes[..4].try_into().unwrap());
        let largest = u64::from_le_bytes(layer.bytes[4..12].try_into().unwrap());
        let smallest = u64::from_le_bytes(layer.bytes[12..20].try_into().unwrap());
        let [x0, y0, x1, y1] = layer
            .facts
            .bounds
            .map(|[a, b, c, d]| [a, b, c + 1, d + 1])
            .unwrap_or([0; 4]);
        info.push(object(&[
            (
                "TotalSolidArea",
                (layer.facts.lit_pixels as f64 * pixel_area).to_string(),
            ),
            ("LargestArea", (largest as f64 * pixel_area).to_string()),
            ("SmallestArea", (smallest as f64 * pixel_area).to_string()),
            ("AreaCount", count.to_string()),
            ("MinX", x0.to_string()),
            ("MinY", y0.to_string()),
            ("MaxX", x1.to_string()),
            ("MaxY", y1.to_string()),
        ]));
    }
    Ok(vec![
        ("meta.json", meta),
        ("slicer.json", slicer),
        ("plate.json", plate),
        ("profile.json", profile),
        ("info.json", format!("[{}]", info.join(","))),
    ])
}

impl NativeWriter for NanoDlp {
    fn encode_layer(
        &self,
        job: &NativeJob,
        _index: usize,
        pixels: &[u8],
        _facts: LayerFacts,
    ) -> Result<Vec<u8>, WriterError> {
        let [w, h] = job.resolution;
        if w == 0
            || h == 0
            || !w.is_multiple_of(3)
            || (w as usize).checked_mul(h as usize) != Some(pixels.len())
        {
            return Err(invalid(
                "NanoDLP requires width divisible by three and matching pixels",
            ));
        }
        let (count, largest, smallest) = components(pixels, w as usize);
        let mut bytes = count.to_le_bytes().to_vec();
        bytes.extend_from_slice(&largest.to_le_bytes());
        bytes.extend_from_slice(&smallest.to_le_bytes());
        bytes.extend(image(pixels, w / 3, h)?);
        Ok(bytes)
    }
    fn write_file(
        &self,
        job: &NativeJob,
        layers: &[EncodedLayer],
        out: &mut dyn Write,
    ) -> Result<(), WriterError> {
        super::one_layer_height(job)?;
        let manifests = manifests(job, layers)?;
        let p = &job.preview;
        let preview = if p.width == 0 || p.height == 0 {
            image(&[0, 0, 0], 1, 1)?
        } else {
            if p.pixels.len() != p.width as usize * p.height as usize {
                return Err(invalid("preview pixel count mismatch"));
            }
            image(
                &p.pixels.iter().flatten().copied().collect::<Vec<_>>(),
                p.width,
                p.height,
            )?
        };
        // The trait exposes Write, whereas ZIP needs Seek for its directory.
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, content) in manifests {
            zip.start_file(name, options).map_err(invalid)?;
            zip.write_all(content.as_bytes())?;
        }
        zip.start_file("3d.png", options).map_err(invalid)?;
        zip.write_all(&preview)?;
        for (index, layer) in layers.iter().enumerate() {
            zip.start_file(format!("{}.png", index + 1), options)
                .map_err(invalid)?;
            zip.write_all(&layer.bytes[PREFIX..])?;
        }
        out.write_all(&zip.finish().map_err(invalid)?.into_inner())?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "tests_nanodlp.rs"]
mod tests;
