// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! Tuning a resin (R338): the chooser's "..." menu changes the settings one
//! resin prints with on the printer in use. The tuned resin is a copy of the
//! profile in the user's library under the same id, which the user library
//! puts before the bundled one, so every plate on that resin slices with it.
//! Only the block for that printer changes; "Reset to manufacturer settings"
//! deletes the copy, so the bundled profile shows through again. A resin the
//! user made is changed in place and has nothing to reset to.
use sc_print_primitives::{MaterialId, PositiveFiniteMm, PositiveFiniteMmPerMin, PositiveFiniteSec, PrinterId};
use sc_print_profiles::{
    CalibrationTarget, MaterialPerPrinter, MaterialProfile, MaterialVariant, ProfileLibraries, ProfileSource,
    matching_variant, with_variant,
};

/// The fields, in the panel's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TuneField {
    Exposure,
    BottomExposure,
    BottomLayers,
    LightOff,
    LiftDistance,
    LiftSpeed,
    RetractSpeed,
}

pub(crate) const FIELDS: [TuneField; 7] = [
    TuneField::Exposure,
    TuneField::BottomExposure,
    TuneField::BottomLayers,
    TuneField::LightOff,
    TuneField::LiftDistance,
    TuneField::LiftSpeed,
    TuneField::RetractSpeed,
];

impl TuneField {
    /// The label and unit, in the user's language.
    pub(crate) fn label(self) -> (String, String) {
        use crate::i18n::tr;
        match self {
            Self::Exposure => (tr!("Exposure").to_string(), "s".into()),
            Self::BottomExposure => (tr!("Bottom exposure").to_string(), "s".into()),
            Self::BottomLayers => (tr!("Bottom layers").to_string(), String::new()),
            Self::LightOff => (tr!("Light-off delay").to_string(), "s".into()),
            Self::LiftDistance => (tr!("Lift distance").to_string(), "mm".into()),
            Self::LiftSpeed => (tr!("Lift speed").to_string(), "mm/min".into()),
            Self::RetractSpeed => (tr!("Retract speed").to_string(), "mm/min".into()),
        }
    }

    fn english(self) -> &'static str {
        match self {
            Self::Exposure => "Exposure",
            Self::BottomExposure => "Bottom exposure",
            Self::BottomLayers => "Bottom layers",
            Self::LightOff => "Light-off delay",
            Self::LiftDistance => "Lift distance",
            Self::LiftSpeed => "Lift speed",
            Self::RetractSpeed => "Retract speed",
        }
    }
}

/// What the panel shows for one resin on one printer.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ResinTuning {
    pub(crate) resin: MaterialId,
    pub(crate) printer: PrinterId,
    pub(crate) name: String,
    /// The values it prints with now, as texts, in [`FIELDS`] order.
    pub(crate) values: Vec<String>,
    /// The manufacturer's values (the bundled profile's), when the resin
    /// has been tuned; `None` when it was not, or the user made it.
    pub(crate) manufacturer: Option<Vec<String>>,
    /// The resin is the user's own (no bundled profile to reset to).
    pub(crate) custom: bool,
    /// The product and colour tuned (R341: a resin's settings can differ by
    /// both); `None`s when it has no colour list.
    pub(crate) product: Option<String>,
    pub(crate) color: Option<String>,
}

/// A value as a field shows it: the number as written, or nothing.
fn shown(value: Option<f64>) -> String {
    value.map_or_else(String::new, |v| {
        let text = format!("{v:.3}");
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    })
}

/// The texts of `profile`'s values on `printer` for one product and colour:
/// its block for that printer (or the generic one) with the variant that
/// fits laid over, the defaults where the block has none.
fn texts_of(profile: &MaterialProfile, printer: &PrinterId, product: Option<&str>, color: Option<&str>) -> Vec<String> {
    let blocks = with_variant(&profile.per_printer, matching_variant(&profile.variants, product, color));
    let block = blocks
        .get(&CalibrationTarget::from_printer(printer))
        .or_else(|| blocks.get(&CalibrationTarget::Generic))
        .copied()
        .unwrap_or_default();
    let d = &profile.defaults;
    FIELDS
        .iter()
        .map(|field| match field {
            TuneField::Exposure => shown(block.normal_exposure_sec.map(|v| v.value())),
            TuneField::BottomExposure => shown(block.bottom_exposure_sec.map(|v| v.value())),
            TuneField::BottomLayers => shown(block.bottom_layer_count.or(d.bottom_layer_count).map(f64::from)),
            // No delay is what a resin without one prints with.
            TuneField::LightOff => shown(block.light_off_delay_s.or(d.light_off_delay_s).or(Some(0.0))),
            TuneField::LiftDistance => shown(block.lift_distance_mm.map(|v| v.value())),
            TuneField::LiftSpeed => shown(block.lift_speed_mm_min.map(|v| v.value())),
            TuneField::RetractSpeed => shown(block.retract_speed_mm_min.map(|v| v.value())),
        })
        .collect()
}

/// The bundled profile of `resin`, if the app ships one.
fn bundled(libraries: &ProfileLibraries, resin: &MaterialId) -> Option<MaterialProfile> {
    libraries
        .roots()
        .filter(|(_, source)| *source == ProfileSource::Bundled)
        .find_map(|(root, _)| sc_print_profiles::load_material_profile_from_library(root, resin).ok())
}

/// Whether the user's library holds a tuned copy of a bundled resin.
pub(crate) fn is_tuned(libraries: &ProfileLibraries, resin: &MaterialId) -> bool {
    libraries
        .user_library_dir()
        .is_some_and(|dir| sc_print_profiles::material_profile_path_in_library(dir, resin).exists())
        && bundled(libraries, resin).is_some()
}

/// What the panel opens with for `resin` on `printer`.
pub(crate) fn tuning(
    libraries: &ProfileLibraries,
    resin: &MaterialId,
    printer: &PrinterId,
    product: Option<&str>,
    color: Option<&str>,
) -> Result<ResinTuning, String> {
    let (profile, source) = libraries.material_by_id(resin).map_err(|e| e.to_string())?;
    let original = bundled(libraries, resin);
    let custom = original.is_none();
    let manufacturer = match source {
        ProfileSource::User => original.as_ref().map(|p| texts_of(p, printer, product, color)),
        ProfileSource::Bundled => None,
    };
    Ok(ResinTuning {
        resin: resin.clone(),
        printer: printer.clone(),
        name: format!("{} {}", profile.identity.brand.as_str(), profile.identity.name.as_str()),
        values: texts_of(&profile, printer, product, color),
        manufacturer,
        custom,
        product: product.map(str::to_owned),
        color: color.map(str::to_owned),
    })
}

fn out_of_range(field: TuneField) -> String {
    format!("{} is out of range", field.english())
}

/// The typed texts as `printer`'s block. Every field must hold a number:
/// tuning sets what the resin prints with, it does not leave gaps.
fn block_from(values: &[String]) -> Result<MaterialPerPrinter, String> {
    let number = |field: TuneField| -> Result<f64, String> {
        let at = FIELDS.iter().position(|f| *f == field).unwrap_or(0);
        values
            .get(at)
            .map(|t| t.trim())
            .and_then(|t| t.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v >= 0.0)
            .ok_or_else(|| crate::i18n::tr!("{} must be a number", field.label().0).to_string())
    };
    let positive = |field: TuneField| -> Result<f64, String> {
        number(field).and_then(|v| {
            if v > 0.0 {
                Ok(v)
            } else {
                Err(crate::i18n::tr!("{} must be more than 0", field.label().0).to_string())
            }
        })
    };
    let layers = number(TuneField::BottomLayers)?;
    if layers.fract() != 0.0 || layers > 1000.0 {
        return Err(crate::i18n::tr!("Bottom layers must be a whole number").to_string());
    }
    Ok(MaterialPerPrinter {
        normal_exposure_sec: Some(
            PositiveFiniteSec::new(positive(TuneField::Exposure)?).map_err(|_| out_of_range(TuneField::Exposure))?,
        ),
        bottom_exposure_sec: Some(
            PositiveFiniteSec::new(positive(TuneField::BottomExposure)?).map_err(|_| out_of_range(TuneField::BottomExposure))?,
        ),
        bottom_layer_count: Some(layers as u32),
        light_off_delay_s: Some(number(TuneField::LightOff)?),
        lift_distance_mm: Some(
            PositiveFiniteMm::new(positive(TuneField::LiftDistance)?).map_err(|_| out_of_range(TuneField::LiftDistance))?,
        ),
        lift_speed_mm_min: Some(
            PositiveFiniteMmPerMin::new(positive(TuneField::LiftSpeed)?).map_err(|_| out_of_range(TuneField::LiftSpeed))?,
        ),
        retract_speed_mm_min: Some(
            PositiveFiniteMmPerMin::new(positive(TuneField::RetractSpeed)?)
                .map_err(|_| out_of_range(TuneField::RetractSpeed))?,
        ),
        ..MaterialPerPrinter::default()
    })
}

/// Saves `values` as what `resin` prints with on `printer`: the profile as
/// it loads now (a tuned copy, or the bundled one) with that printer's
/// block replaced, written to the user's library under the same id. The
/// rest of the block (transition layers, motion...) is kept.
pub(crate) fn save_tuning(
    libraries: &ProfileLibraries,
    resin: &MaterialId,
    printer: &PrinterId,
    product: Option<&str>,
    color: Option<&str>,
    values: &[String],
) -> Result<(), String> {
    let typed = block_from(values)?;
    let (mut profile, _) = libraries.material_by_id(resin).map_err(|e| e.to_string())?;
    let target = CalibrationTarget::from_printer(printer);
    let shown = with_variant(&profile.per_printer, matching_variant(&profile.variants, product, color));
    let kept = shown
        .get(&target)
        .or_else(|| shown.get(&CalibrationTarget::Generic))
        .copied()
        .unwrap_or_default();
    // R341: a resin whose settings differ by product or colour keeps the
    // tuning to the product and colour the user has, so tuning a black
    // bottle never changes the grey one.
    let blocks = if profile.variants.is_empty() || (product.is_none() && color.is_none()) {
        &mut profile.per_printer
    } else {
        let exact = |v: &MaterialVariant| {
            let same = |a: &Option<String>, b: Option<&str>| a.as_deref().map(str::trim) == b.map(str::trim);
            same(&v.product, product) && same(&v.color, color)
        };
        let at = match profile.variants.iter().position(exact) {
            Some(at) => at,
            None => {
                profile.variants.push(MaterialVariant {
                    product: product.map(str::to_owned),
                    color: color.map(str::to_owned),
                    per_printer: Default::default(),
                });
                profile.variants.len() - 1
            }
        };
        &mut profile.variants[at].per_printer
    };
    blocks.insert(
        target,
        MaterialPerPrinter {
            normal_exposure_sec: typed.normal_exposure_sec,
            bottom_exposure_sec: typed.bottom_exposure_sec,
            bottom_layer_count: typed.bottom_layer_count,
            light_off_delay_s: typed.light_off_delay_s,
            lift_distance_mm: typed.lift_distance_mm,
            lift_speed_mm_min: typed.lift_speed_mm_min,
            retract_speed_mm_min: typed.retract_speed_mm_min,
            ..kept
        },
    );
    let dir = libraries
        .user_library_dir()
        .ok_or_else(|| crate::i18n::tr!("No user profile folder on this computer").to_string())?;
    sc_print_profiles::save_material_profile_to_library(dir, &profile).map_err(|e| e.to_string())
}

/// Takes the tuning away: the bundled profile is used again. Refused for a
/// resin the user made (deleting it would lose the resin itself).
pub(crate) fn reset_tuning(libraries: &ProfileLibraries, resin: &MaterialId) -> Result<(), String> {
    if bundled(libraries, resin).is_none() {
        return Err(crate::i18n::tr!("This is your own resin: there are no manufacturer settings to go back to")
            .to_string());
    }
    let Some(dir) = libraries.user_library_dir() else {
        return Ok(());
    };
    if !sc_print_profiles::material_profile_path_in_library(dir, resin).exists() {
        return Ok(());
    }
    sc_print_profiles::delete_material_profile_from_library(dir, resin).map_err(|e| e.to_string())
}

#[cfg(test)]
#[path = "tests_resin_tuning.rs"]
mod tests;
