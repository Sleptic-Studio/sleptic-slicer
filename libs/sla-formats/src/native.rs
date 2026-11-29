// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! Printers' own file formats (CTB, GOO, the Anycubic and Creality files...).
//!
//! Every format gets the same two things: a [`NativeJob`], which holds the
//! print settings in plain numbers, and each layer's image as 8-bit grey
//! pixels. A format implements [`NativeWriter`]: it encodes one layer at a
//! time (called in parallel), then writes the file from the job and the
//! encoded layers in order.
use crate::{WriterError, WriterOptions};
use rayon::prelude::*;
use sc_sl1cer::contour::ContourStack;
use std::{io::Write, path::Path};


/// One lift or retract stage of the plate between two layers.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stage {
    pub distance_mm: f32,
    pub speed_mm_min: f32,
}

/// What the printer does for one layer. A second stage with a zero
/// distance means the printer moves in one stage.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NativeLayer {
    /// Height of the layer's top above the plate.
    pub z_mm: f32,
    pub height_mm: f32,
    pub exposure_s: f32,
    /// Light off before the plate moves (the "light-off delay").
    pub light_off_s: f32,
    pub wait_before_lift_s: f32,
    pub wait_after_lift_s: f32,
    pub wait_after_retract_s: f32,
    /// Slow then fast lift: `lift[0]` first.
    pub lift: [Stage; 2],
    /// Fast then slow retract: `retract[0]` first.
    pub retract: [Stage; 2],
    /// UV power, 0 to 255.
    pub light_pwm: u8,
    pub is_bottom: bool,
}

/// An RGB picture, row 0 at the top.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rgb {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<[u8; 3]>,
}

/// Everything a native format records besides the layer images.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NativeJob {
    /// The profile's format version string ("v5enc", "pwmx", "v4"...).
    pub version: String,
    /// Application version for descriptive software metadata. If absent,
    /// writers may identify their own library version instead.
    pub software_version: Option<String>,
    /// The printer's name as its own software writes it.
    pub machine_name: String,
    pub resin_name: String,
    /// Resin classification stored separately from its product name in CTB v5.
    pub resin_type: String,
    /// BGRA resin color; absent colors serialize as transparent black.
    pub resin_bgra: Option<[u8; 4]>,
    /// Resin density for estimates and v5 metadata; absent means 1.1 g/ml.
    pub density_g_per_ml: Option<f32>,
    /// Optional price used when no total cost estimate was supplied.
    pub price_per_kg: Option<f32>,
    /// Volume-based price, used when no mass-based price was supplied.
    pub price_per_litre: Option<f32>,
    /// Global normal process defaults, independent of scheduled layer overrides.
    /// If absent, native writers use the first non-bottom layer (or first layer).
    pub normal_process: Option<NativeLayer>,
    /// Global bottom process defaults; absent means the first bottom (or first) layer.
    pub bottom_process: Option<NativeLayer>,
    /// Nominal thickness, distinct from scheduled thicknesses; defaults to layer zero's.
    pub nominal_layer_height_mm: Option<f32>,
    /// UTC Unix minutes, allowing reproducible CTB metadata; absent uses the clock.
    pub modified_minutes: Option<u32>,
    pub resolution: [u32; 2],
    /// The screen's size in mm.
    pub display_mm: [f32; 2],
    pub machine_z_mm: f32,
    /// 1 for no anti-aliasing, else 2, 4 or 8.
    pub anti_aliasing: u8,
    pub bottom_layers: u32,
    pub transition_layers: u32,
    pub layers: Vec<NativeLayer>,
    pub print_time_s: f32,
    pub volume_ml: f32,
    pub weight_g: f32,
    pub cost: f32,
    pub currency: String,
    /// The preview of the plate; formats scale it to their own sizes.
    pub preview: Rgb,
}

/// Facts about one layer image every format may need.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LayerFacts {
    /// Sum of original gray8 coverage, so native estimates do not lose AA precision.
    pub gray_sum: u64,
    /// Pixels brighter than 0.
    pub lit_pixels: u64,
    /// Lit pixels' bounds, `[x0, y0, x1, y1]` inclusive, row 0 at the top.
    pub bounds: Option<[u32; 4]>,
}

impl LayerFacts {
    pub fn of(pixels: &[u8], width: u32) -> Self {
        let mut facts = LayerFacts::default();
        let width = width as usize;
        for (y, row) in pixels.chunks_exact(width).enumerate() {
            let Some(first) = row.iter().position(|&p| p != 0) else {
                continue;
            };
            let last = row.iter().rposition(|&p| p != 0).unwrap_or(first);
            facts.lit_pixels += row.iter().filter(|&&p| p != 0).count() as u64;
            facts.gray_sum += row.iter().map(|&p| u64::from(p)).sum::<u64>();
            let (x0, x1, y) = (first as u32, last as u32, y as u32);
            facts.bounds = Some(match facts.bounds {
                None => [x0, y, x1, y],
                Some([a, b, c, _]) => [a.min(x0), b, c.max(x1), y],
            });
        }
        facts
    }
}

/// One layer in a format's own encoding.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EncodedLayer {
    pub bytes: Vec<u8>,
    pub facts: LayerFacts,
}

/// A printer file format.
pub trait NativeWriter: Sync {
    /// Encode layer `index`. `pixels` is `width * height` grey values, row 0
    /// at the top, exactly as the layer PNGs of a gcode-zip export.
    fn encode_layer(
        &self,
        job: &NativeJob,
        index: usize,
        pixels: &[u8],
        facts: LayerFacts,
    ) -> Result<Vec<u8>, WriterError>;

    /// Write the whole file.
    fn write_file(
        &self,
        job: &NativeJob,
        layers: &[EncodedLayer],
        out: &mut dyn Write,
    ) -> Result<(), WriterError>;
}

/// Each layer's grey image, row 0 at the top (the gcode-zip orientation).
pub fn layer_pixels(stack: &ContourStack, options: &WriterOptions, index: usize) -> Vec<u8> {
    let map = options.pixel_map();
    let layer = &stack.layers()[index];
    let raster = sc_sl1cer::raster::accuracy::rasterize_accurate(
        layer,
        &map,
        options.aa(),
        options.min_alpha_pct(),
        options.accuracy(),
        index,
    );
    let (w, h) = (raster.width() as usize, raster.height() as usize);
    let mut data = vec![0u8; w * h];
    let mut at = 0usize;
    for run in raster.runs() {
        let end = at + run.length as usize;
        while at < end {
            let (x, y) = (at % w, h - 1 - at / w);
            let n = (end - at).min(w - x);
            data[y * w + x..y * w + x + n].fill(run.value);
            at += n;
        }
    }
    data
}

/// Slice every layer, encode it with `writer` and write the file at `path`.
pub fn write_native(
    stack: &ContourStack,
    path: &Path,
    options: &WriterOptions,
    job: &NativeJob,
    writer: &dyn NativeWriter,
) -> Result<(), WriterError> {
    // Writers may assume at least one layer.
    if job.layers.is_empty() || job.layers.len() != stack.layers().len() {
        return Err(WriterError::OutputPathInvalid {
            reason: format!(
                "the job has {} layers but the slice has {}",
                job.layers.len(),
                stack.layers().len()
            ),
        });
    }
    let width = options.pixel_resolution().x();
    let layers = (0..stack.layers().len())
        .into_par_iter()
        .map(|index| {
            let pixels = layer_pixels(stack, options, index);
            let facts = LayerFacts::of(&pixels, width);
            let bytes = writer.encode_layer(job, index, &pixels, facts)?;
            Ok(EncodedLayer { bytes, facts })
        })
        .collect::<Result<Vec<_>, WriterError>>()?;
    // Written beside the target and moved over it only once complete: a
    // writer that refuses the job, or a failed write, leaves an existing
    // file as it was (R289 review: it was emptied).
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".part");
    let temporary = std::path::PathBuf::from(temporary);
    let written = (|| {
        let mut out = std::io::BufWriter::new(std::fs::File::create(&temporary)?);
        writer.write_file(job, &layers, &mut out)?;
        out.flush()?;
        Ok::<_, WriterError>(())
    })();
    if let Err(error) = written {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    std::fs::rename(&temporary, path)?;
    Ok(())
}

/// Classic Photon Workshop formats.
pub mod anycubic;
/// Newer Anycubic ZIP jobs (PW0 rasters).
pub mod azf;
/// Chitubox .ctb (v4, v5, encrypted v5) and the original Photon file (R282).
pub mod ctb;
/// AES for encrypted CTB.
mod ctb_fips;
/// Creality Halot .cxdlp.
pub mod cxdlp;
/// Elegoo .goo.
pub mod goo;
/// NanoDLP archives.
pub mod nanodlp;

#[cfg(test)]
mod tests_verify;

// Header defaults must come after the exposure ramp; otherwise a transition
// layer's intermediate exposure becomes the nominal normal exposure.
fn normal_layer(job: &NativeJob) -> Option<&NativeLayer> {
    let index = job.bottom_layers as u64 + job.transition_layers as u64;
    usize::try_from(index)
        .ok()
        .and_then(|i| job.layers.get(i))
        .or_else(|| job.layers.last())
}

/// For writers whose file has one layer height: refuses a job on
/// variable layers (any layer past the first of another height), which
/// would otherwise print on a uniform grid with every image at the wrong
/// height (R290, from review).
pub(crate) fn one_layer_height(job: &NativeJob) -> Result<(), WriterError> {
    let mut heights = job.layers.iter().skip(1).map(|l| l.height_mm);
    if let Some(first) = heights.next()
        && heights.any(|h| (h - first).abs() > 1e-5)
    {
        return Err(WriterError::OutputPathInvalid {
            reason: "This printer's file has one layer height: turn off variable layers for its models.".into(),
        });
    }
    Ok(())
}

/// The writer for a printer profile's output format and version, if Sleptic
/// writes it (R282).
pub fn writer_for(format: &str, version: &str) -> Option<Box<dyn NativeWriter>> {
    anycubic::writer_for(format, version)
        .or_else(|| azf::writer_for(format, version))
        .or_else(|| ctb::writer_for(format, version))
        .or_else(|| cxdlp::writer_for(format, version))
        .or_else(|| goo::writer_for(format, version))
        .or_else(|| nanodlp::writer_for(format, version))
}

#[cfg(test)]
mod tests {
    use super::LayerFacts;

    #[test]
    fn facts_count_lit_pixels_and_bound_them() {
        #[rustfmt::skip]
        let image = [
            0, 0, 0, 0,
            0, 9, 0, 0,
            0, 0, 0, 7,
            0, 0, 0, 0,
        ];
        let facts = LayerFacts::of(&image, 4);
        assert_eq!(facts.lit_pixels, 2);
        assert_eq!(facts.bounds, Some([1, 1, 3, 2]));
        assert_eq!(LayerFacts::of(&[0; 16], 4), LayerFacts::default());
    }
}
