// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0

//! "Export Sliced File" support: pure functions over `&SceneDocument`
//! plus the worker-side write step, mirroring `scene_export.rs`'s
//! shape for the (unrelated) raw-model export flow.
//!
//! This writes the *slice*, not the model: the same contours and
//! layer schedule the Slice panel already computed and is holding.
//! Debug SVG/PNG exports need geometry alone. Printer ZIP exports additionally
//! snapshot resolved process settings and render their job script on the worker.

use std::path::Path;

use anyhow::Result;
use sc_sl1cer::VERSION;
use sc_sl1cer::contour::ContourStack;
use sc_sla_formats::{Format, WriterOptions, write_slice};

use crate::scene_document::SceneDocument;

/// Snapshots the held slice's merged contours and builds the writer
/// options from the exact profile they were produced under. `None`
/// when no slice is held (the caller gates the menu item on this
/// same condition, but a stray callback could still race a scene
/// close).
pub(crate) fn prepare_slice_export(doc: &SceneDocument) -> Option<(std::sync::Arc<ContourStack>, WriterOptions)> {
    let (merged, profile) = doc.slice_export_data()?;
    let options = WriterOptions::from_profile(&profile, VERSION);
    Some((merged, options))
}

/// Writes a snapshotted slice to `target` in `format`. Pure with
/// respect to the document, so it runs on a worker thread; the caller
/// surfaces the error on the UI thread. `sc_sla_formats::write_slice`
/// has no incremental progress signal to report (unlike the mesh
/// exporter), so there is no progress callback here either -- showing
/// a fabricated percentage would be worse than showing none.
pub(crate) fn write_slice_export(
    stack: &ContourStack,
    target: &Path,
    format: Format,
    options: &WriterOptions,
) -> Result<()> {
    write_slice(stack, target, format, options).map_err(anyhow::Error::from)
}

/// Process settings snapshotted before dispatching export to a worker.
#[derive(Clone, Debug)]
pub(crate) struct JobExportSettings {
    config: sc_print_profiles::ResolvedPrintConfig,
    pub(crate) regions: Vec<sc_print_glue::calibration::Region>,
    density: Option<f64>,
    price: Option<f64>,
}

pub(crate) fn prepare_job_export(doc: &SceneDocument) -> Result<JobExportSettings> {
    let params = doc
        .slicing_inputs()
        .ok_or_else(|| anyhow::anyhow!("No slice parameters"))?;
    let mut settings = prepare_job_export_for(&params, &doc.process_overrides.borrow())?;
    settings.regions = doc
        .read_scene(|s| {
            let scene = s
                .graph()
                .plate_scene(doc.active_plate())
                .map_err(|e| e.to_string())?;
            sc_print_glue::calibration::regions(&scene).map_err(crate::calibration::error_message)
        })
        .transpose()
        .map_err(|e| anyhow::anyhow!(e))?
        .unwrap_or_default();
    Ok(settings)
}

pub(crate) fn prepare_job_export_for(
    params: &crate::slice_result::SliceParams,
    overrides: &sc_print_profiles::SceneOverrides,
) -> Result<JobExportSettings> {
    let (printer, material) =
        crate::slice_projection::load_chosen_profiles(&params.printer, &params.resin)?;
    let config = sc_print_profiles::resolve(&printer, &material, overrides)?;
    Ok(JobExportSettings {
        regions: Vec::new(),
        config,
        density: material.defaults().density_g_ml,
        price: material.defaults().price_per_liter.map(|p| p.value()),
    })
}

/// Raster integration and script rendering run on the export worker.
pub(crate) fn build_job_export(
    settings: &JobExportSettings,
    stack: &ContourStack,
    options: &WriterOptions,
) -> Result<sc_sla_formats::PreparedJob> {
    let profile = sc_sl1cer::profile::SliceProfile::new(
        *options.build_volume(),
        *options.pixel_resolution(),
        options.layer_schedule().clone(),
        options.mirror(),
        options.aa(),
        sc_sl1cer::profile::PackingMode::None,
    )
    .with_calibration(options.calibration());
    let mut schedule = sc_print_job::ExposureSchedule::new(
        &settings.config.material_resolved,
        profile.layer_schedule(),
    );
    let exposures: Vec<Vec<f64>> = settings
        .regions
        .iter()
        .map(|r| {
            let mut material = settings.config.material_resolved.clone();
            material.normal_exposure_sec =
                sc_print_primitives::PositiveFiniteSec::new(r.exposure_s)
                    .expect("validated calibration exposure");
            sc_print_job::ExposureSchedule::new(&material, profile.layer_schedule())
                .layers
                .iter()
                .map(|l| l.exposure_s)
                .collect()
        })
        .collect();
    if !exposures.is_empty() {
        for (i, layer) in schedule.layers.iter_mut().enumerate() {
            layer.exposure_s = exposures.iter().map(|v| v[i]).sum();
        }
    }
    let estimate = sc_print_job::PrintEstimate::new(
        &schedule,
        sc_print_job::raster_volume_ml(stack, &profile),
        settings.density,
        settings.price,
    );
    for diagnostic in &estimate.diagnostics {
        eprintln!("warning: {diagnostic}");
    }
    let script = if exposures.is_empty() {
        sc_print_job::render_job(&settings.config, &schedule, &estimate)?
    } else {
        sc_print_job::render_multi_job(&settings.config, &schedule, &estimate, &exposures)?
    };
    Ok(sc_sla_formats::PreparedJob {
        regions: settings.regions.iter().map(|r| (r.min, r.max)).collect(),
        layer_z_mm: schedule.layers.iter().map(|l| l.z_mm).collect(),
        exposure_s: schedule.layers.iter().map(|l| l.exposure_s).collect(),
        script,
    })
}

/// The printer's own file format, when Sleptic writes it (R282): the writer
/// and the file extension to save under.
pub(crate) fn native_writer(
    settings: &JobExportSettings,
) -> Option<(Box<dyn sc_sla_formats::native::NativeWriter>, String)> {
    // An exposure calibration plate needs one mask per exposure, which only
    // the G-code ZIP can carry (R289 review: native files dropped them).
    if !settings.regions.is_empty() {
        return None;
    }
    let binding = settings.config.printer.capabilities.output_formats.first();
    let format = binding.format.as_canonical();
    let version = binding.version.as_ref().map_or("", |v| v.as_str());
    let writer = sc_sla_formats::native::writer_for(format, version)?;
    // Anycubic files take their version as extension (pwmx, pm3...).
    let extension = match format {
        "aff" | "azf" => version.to_string(),
        "cxdlp" => "cxdlp".into(),
        "nanodlp" => "nanodlp".into(),
        other => other.to_string(),
    };
    Some((writer, extension))
}

/// The extension a printer job export of `doc` is saved under: the
/// printer's own format's when Sleptic writes it, else "zip".
pub(crate) fn job_extension(doc: &SceneDocument) -> String {
    prepare_job_export(doc).map_or_else(|_| "zip".into(), |settings| job_extension_for(&settings))
}

fn job_extension_for(settings: &JobExportSettings) -> String {
    native_writer(settings).map_or_else(|| "zip".into(), |(_, extension)| extension)
}

/// One layer's moves for a native file. A resin with its own motion
/// (slow and fast lift and retract, waits) keeps both stages; otherwise
/// the plate moves in one stage at the resin's lift and retract speeds.
pub(crate) fn native_layer(l: &sc_print_job::ExposureLayer) -> sc_sla_formats::native::NativeLayer {
    use sc_sla_formats::native::{NativeLayer, Stage};
    let stage = |distance: Option<f64>, speed: Option<f64>| match (distance, speed) {
        (Some(d), Some(s)) if d > 0.0 && s > 0.0 => Stage { distance_mm: d as f32, speed_mm_min: s as f32 },
        _ => Stage::default(),
    };
    let m = &l.motion;
    let (lift, retract) = if l.has_motion_override && m.total_lift_distance_mm() > 0.0 {
        let lift = [
            stage(m.lift_slow_distance_mm, m.lift_slow_speed_mm_min),
            stage(m.lift_fast_distance_mm, m.lift_fast_speed_mm_min),
        ];
        let retract = [
            stage(m.retract_fast_distance_mm, m.retract_fast_speed_mm_min),
            stage(m.retract_slow_distance_mm, m.retract_slow_speed_mm_min),
        ];
        // A single stage always comes first.
        let first = |[a, b]: [Stage; 2]| if a.distance_mm > 0.0 { [a, b] } else { [b, a] };
        (first(lift), first(retract))
    } else {
        let distance = l.lift_distance_mm as f32;
        (
            [Stage { distance_mm: distance, speed_mm_min: l.lift_speed as f32 }, Stage::default()],
            [Stage { distance_mm: distance, speed_mm_min: l.retract_speed as f32 }, Stage::default()],
        )
    };
    let wait = |v: Option<f64>| v.unwrap_or(0.0).max(0.0) as f32;
    NativeLayer {
        z_mm: l.z_mm as f32,
        height_mm: l.height_mm as f32,
        exposure_s: l.exposure_s as f32,
        light_off_s: l.light_off_delay_s as f32,
        wait_after_lift_s: wait(m.wait_after_lift_s),
        // The wait before curing follows the wait after the plate comes back;
        // the printer's own G-code waits for both (R289 review: max lost one).
        wait_after_retract_s: wait(m.wait_after_retract_s) + wait(m.wait_before_cure_s),
        lift,
        retract,
        light_pwm: 255,
        is_bottom: l.is_bottom,
        ..Default::default()
    }
}

/// Each layer's moves on `schedule` with these settings' resin, as a
/// printer's own file records them (the Simulation view's clock, R282).
pub(crate) fn layer_moves(
    settings: &JobExportSettings,
    schedule: &sc_sl1cer::profile::LayerSchedule,
) -> Vec<sc_sla_formats::native::NativeLayer> {
    let exposure = sc_print_job::ExposureSchedule::new(&settings.config.material_resolved, schedule);
    exposure.layers.iter().map(native_layer).collect()
}

/// Everything a printer's own file records besides the layer images, from
/// the print's settings and the slice (R282).
pub(crate) fn native_job(
    settings: &JobExportSettings,
    stack: &ContourStack,
    options: &WriterOptions,
) -> Result<sc_sla_formats::native::NativeJob> {
    use sc_sla_formats::native::{NativeJob, Rgb};
    let config = &settings.config;
    let material = &config.material_resolved;
    let profile = sc_sl1cer::profile::SliceProfile::new(
        *options.build_volume(),
        *options.pixel_resolution(),
        options.layer_schedule().clone(),
        options.mirror(),
        options.aa(),
        sc_sl1cer::profile::PackingMode::None,
    )
    .with_calibration(options.calibration());
    let schedule = sc_print_job::ExposureSchedule::new(material, profile.layer_schedule());
    let estimate = sc_print_job::PrintEstimate::new(
        &schedule,
        sc_print_job::raster_volume_ml(stack, &profile),
        settings.density,
        settings.price,
    );
    let layers: Vec<_> = schedule.layers.iter().map(native_layer).collect();
    let (version, identity) = {
        let binding = config.printer.capabilities.output_formats.first();
        (binding.version.as_ref().map_or(String::new(), |v| v.as_str().to_string()), &config.printer.identity)
    };
    let volume = options.build_volume();
    let resolution = options.pixel_resolution();
    let preview = options.preview_rgb().map_or_else(Rgb::default, |rgb| Rgb {
        width: 256,
        height: 256,
        pixels: rgb.chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect(),
    });
    Ok(NativeJob {
        version,
        software_version: Some(env!("CARGO_PKG_VERSION").into()),
        machine_name: format!("{} {}", identity.manufacturer.as_str(), identity.name.as_str()),
        resin_name: material.identity.name.as_str().to_string(),
        resolution: [resolution.x(), resolution.y()],
        display_mm: [volume.x_mm() as f32, volume.y_mm() as f32],
        machine_z_mm: volume.z_mm() as f32,
        anti_aliasing: match options.aa() {
            sc_sl1cer::profile::AaLevel::Off => 1,
            sc_sl1cer::profile::AaLevel::X2 => 2,
            sc_sl1cer::profile::AaLevel::X4 => 4,
            sc_sl1cer::profile::AaLevel::X8 => 8,
        },
        // A print shorter than its bottom and transition layers: the
        // counts may not run past the layers there are (CTB refuses that).
        bottom_layers: material.bottom_layer_count.min(layers.len() as u32),
        transition_layers: material
            .transition_layers
            .min((layers.len() as u32).saturating_sub(material.bottom_layer_count)),
        layers,
        print_time_s: estimate.total_time_s as f32,
        volume_ml: estimate.volume_ml as f32,
        weight_g: estimate.weight_g as f32,
        cost: estimate.cost.unwrap_or(0.0) as f32,
        // The symbol the cost is shown in, as in the app (Preferences).
        currency: crate::app_settings::AppSettings::load().currency_symbol(),
        preview,
        resin_type: material.identity.family.as_str().to_string(),
        density_g_per_ml: settings.density.map(|d| d as f32),
        price_per_litre: settings.price.map(|p| p as f32),
        nominal_layer_height_mm: Some(options.layer_schedule().nominal_height_mm() as f32),
        ..Default::default()
    })
}

/// Writes the print in the printer's own format when Sleptic writes it,
/// else as gcode-zip; the path actually written (its extension follows the
/// format).
pub(crate) fn write_job_export(
    settings: &JobExportSettings,
    stack: &ContourStack,
    target: &Path,
    options: &WriterOptions,
) -> Result<std::path::PathBuf> {
    if let Some((writer, extension)) = native_writer(settings) {
        let job = native_job(settings, stack, options)?;
        let path = target.with_extension(extension);
        sc_sla_formats::native::write_native(stack, &path, options, &job, writer.as_ref())?;
        return Ok(path);
    }
    let prepared = build_job_export(settings, stack, options)?;
    sc_sla_formats::write_gcode_zip(stack, target, options, &prepared)?;
    Ok(target.to_path_buf())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use sc_mesh_core::transform::Transform3D;
    use sc_scene::Scene;
    use sc_scene::node::LeafPayload;
    use sc_sl1cer::contour::{ClosedRing, ContourLayer, Polygon};
    use sc_sl1cer::geom2d::Point2D;
    use sc_sl1cer::profile::{
        AaLevel, BuildVolume, LayerSchedule, Mirror, PackingMode, PixelResolution, SliceProfile,
    };
    use tempfile::tempdir;

    use super::*;
    use crate::slice_result::{SliceParams, SliceResult};
    use sc_mesh_fixtures::unit_cube_mesh;
    use sc_print_primitives::{MaterialId, PrinterId};

    fn installed_document() -> std::rc::Rc<SceneDocument> {
        let doc = SceneDocument::new();
        let mut scene = Scene::new();
        let leaf = scene
            .add_leaf(
                None,
                Transform3D::Identity,
                LeafPayload::Mesh(Arc::new(unit_cube_mesh())),
            )
            .expect("add leaf");
        scene.add_root(leaf).expect("leaf becomes root");
        doc.take_mesh_scene(scene, std::path::PathBuf::from("/tmp/cube.stl"));
        doc
    }

    fn sample_stack() -> ContourStack {
        let outer = ClosedRing::new(
            [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)]
                .into_iter()
                .map(|(x, y)| Point2D::new(x, y))
                .collect(),
        );
        let square = Polygon::new(outer, vec![]).expect("a CCW square is valid");
        ContourStack::new(vec![ContourLayer::new(0.05, vec![square])])
            .expect("a one-layer stack is valid")
    }

    fn sample_profile() -> SliceProfile {
        SliceProfile::new(
            BuildVolume::new(60.0, 60.0, 100.0).expect("valid build volume"),
            PixelResolution::new(1920, 1080).expect("valid resolution"),
            LayerSchedule::uniform(0.05, 0.05, 1).expect("a positive, non-empty schedule"),
            Mirror::default(),
            AaLevel::Off,
            PackingMode::None,
        )
    }

    fn hold_a_slice(doc: &SceneDocument) {
        doc.keep_slice(SliceResult {
            merged: Arc::new(sample_stack()),
            schedule: sample_profile().layer_schedule().clone(),
            token: "test-token".to_string(),
            params: SliceParams {
                printer: PrinterId::new("elegoo-saturn-4-ultra").expect("valid id"),
                resin: MaterialId::new("standard-405").expect("valid id"),
                first_layer_height: None,
                aa_level: AaLevel::Off,
                geometry: doc.revision(),
            },
            profile: sample_profile(),
        });
    }

    #[test]
    fn prepare_slice_export_is_none_without_a_held_slice() {
        let doc = installed_document();
        assert!(prepare_slice_export(&doc).is_none());
    }

    #[test]
    fn prepare_slice_export_returns_the_held_stack_and_options() {
        let doc = installed_document();
        hold_a_slice(&doc);
        let (stack, options) = prepare_slice_export(&doc).expect("a slice is held");
        assert_eq!(stack.layers().len(), 1);
        assert_eq!(options.layer_schedule(), sample_profile().layer_schedule());
        assert_eq!(options.slicer_version(), VERSION);
    }

    #[test]
    fn sliced_project_export_contains_only_the_requested_plate() {
        let doc = installed_document();
        let source = doc.read_scene(|s| s.graph().clone()).unwrap();
        doc.add_plate();
        doc.import_geometry(
            &[source],
            crate::build_volume::BuildVolume::new(60.0, 60.0, 100.0),
        )
        .unwrap();
        hold_a_slice(&doc);
        let (index, result) = doc.all_plate_slices().into_iter().next().unwrap();
        assert_eq!(index, 2);
        let temporary = tempdir().unwrap();
        let target = temporary.path().join("project_plate2.3mf");
        let bundle =
            crate::scene_save::ProjectSnapshot::of_plate(&doc, index, &result, target.clone()).unwrap();
        bundle.write(|_, _, _| {}).unwrap();
        let loaded = sc_project_formats::load_scene(&target, None, |_| {}).unwrap();
        assert_eq!(loaded.scene.plates().order.len(), 1);
        assert_eq!(loaded.scene.plates().order[0].id, 2);
        assert_eq!(
            loaded
                .scene
                .reachable_leaves(
                    sc_scene::CsgPolicy::Descend,
                    sc_scene::ReferencePolicy::Skip
                )
                .unwrap()
                .len(),
            1
        );
        assert!(loaded.slices.is_some());
        assert_eq!(doc.read_scene(|s| s.leaf_ids().len()), Some(2));
    }

    #[test]
    fn write_slice_export_writes_a_combined_svg() {
        let doc = installed_document();
        hold_a_slice(&doc);
        let (stack, options) = prepare_slice_export(&doc).expect("a slice is held");

        let dir = tempdir().expect("temp dir");
        let target = dir.path().join("plate.svg");
        write_slice_export(&stack, &target, Format::SvgCombined, &options)
            .expect("the write succeeds");
        assert!(target.is_file());
        assert!(std::fs::metadata(&target).unwrap().len() > 0);
    }

    #[test]
    fn write_slice_export_writes_png_layers_into_a_directory() {
        let doc = installed_document();
        hold_a_slice(&doc);
        let (stack, options) = prepare_slice_export(&doc).expect("a slice is held");

        let dir = tempdir().expect("temp dir");
        let target = dir.path().join("layers");
        write_slice_export(&stack, &target, Format::PngPerLayer, &options)
            .expect("the write succeeds");
        assert!(target.is_dir());
        let entries: Vec<_> = std::fs::read_dir(&target).unwrap().collect();
        assert_eq!(entries.len(), 1, "one layer should produce one PNG file");
    }

    #[test]
    fn write_slice_export_surfaces_the_underlying_writer_error() {
        // ThreeMf cannot be written from a merged stack; the merged-
        // stack entry point must refuse it with a real error, not
        // panic or silently no-op.
        let doc = installed_document();
        hold_a_slice(&doc);
        let (stack, options) = prepare_slice_export(&doc).expect("a slice is held");

        let dir = tempdir().expect("temp dir");
        let target = dir.path().join("plate.slices.3mf");
        let err = write_slice_export(&stack, &target, Format::ThreeMf, &options).unwrap_err();
        assert!(
            err.to_string().contains("merged contour stack"),
            "err: {err}"
        );
    }
    #[test]
    fn gui_job_export_uses_held_geometry_grid_and_shared_estimates() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/profiles");
        let printer = sc_print_profiles::load_printer_profile_from_path(
            &root.join("printers/sleptic-diy-msla.toml"),
        )
        .unwrap();
        let material = sc_print_profiles::EffectiveMaterial::from(
            sc_print_profiles::load_material_profile_from_path(
                &root.join("materials/standard-405.toml"),
            )
            .unwrap(),
        );
        let config = sc_print_profiles::resolve(
            &printer,
            &material,
            &sc_print_profiles::SceneOverrides::default(),
        )
        .unwrap();
        let settings = JobExportSettings {
            regions: Vec::new(),
            config,
            density: Some(1.2),
            price: Some(40.0),
        };
        let options = WriterOptions::from_profile(&sample_profile(), VERSION);
        let job = build_job_export(&settings, &sample_stack(), &options).unwrap();
        assert_eq!(job.layer_z_mm, vec![0.05]);
        assert_eq!(job.exposure_s, vec![30.0]);
        assert!(job.script.contains(";LAYER_START:1"));
        let dir = tempdir().unwrap();
        let target = dir.path().join("gui.zip");
        sc_sla_formats::write_gcode_zip(&sample_stack(), &target, &options, &job).unwrap();
        assert!(target.is_file());
    }

    /// R282: a printer whose own format Sleptic writes gets that file (an
    /// Anycubic Photon M3 a .pm3, Elegoo's Mars 4 a .goo); one without a
    /// writer (the Sleptic DIY printer) still gets the gcode-zip.
    #[test]
    fn a_resins_two_stage_lift_reaches_the_native_layers() {
        use sc_print_profiles::motion::Motion;
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/profiles");
        let printer = sc_print_profiles::load_printer_profile_from_path(&root.join("printers/elegoo-mars-4-goo.toml")).unwrap();
        let material = sc_print_profiles::EffectiveMaterial::from(
            sc_print_profiles::load_material_profile_from_path(&root.join("materials/standard-405.toml")).unwrap(),
        );
        let config = sc_print_profiles::resolve(&printer, &material, &sc_print_profiles::SceneOverrides::default()).unwrap();
        let mut resin = config.material_resolved.clone();
        let two_stage = Motion {
            lift_slow_distance_mm: Some(2.0),
            lift_slow_speed_mm_min: Some(60.0),
            lift_fast_distance_mm: Some(4.0),
            lift_fast_speed_mm_min: Some(300.0),
            retract_fast_distance_mm: Some(5.0),
            retract_fast_speed_mm_min: Some(240.0),
            retract_slow_distance_mm: Some(1.0),
            retract_slow_speed_mm_min: Some(90.0),
            wait_before_cure_s: Some(1.5),
            wait_after_retract_s: Some(0.5),
            ..Motion::default()
        };
        resin.motion.normal = two_stage;
        resin.motion.bottom = two_stage;
        let grid = LayerSchedule::uniform(0.05, 0.05, 3).unwrap();
        let schedule = sc_print_job::ExposureSchedule::new(&resin, &grid);
        let layer = native_layer(&schedule.layers[2]);
        let stage = |d: f32, s: f32| sc_sla_formats::native::Stage { distance_mm: d, speed_mm_min: s };
        assert_eq!(layer.lift, [stage(2.0, 60.0), stage(4.0, 300.0)]);
        assert_eq!(layer.retract, [stage(5.0, 240.0), stage(1.0, 90.0)]);
        // Both waits, as the printer's G-code waits both (R289 review).
        assert_eq!(layer.wait_after_retract_s, 2.0);
        // A resin without its own motion moves in one stage.
        let plain = sc_print_job::ExposureSchedule::new(&config.material_resolved, &grid);
        let layer = native_layer(&plain.layers[2]);
        if !plain.layers[2].has_motion_override {
            assert_eq!(layer.lift[1], sc_sla_formats::native::Stage::default());
            assert!(layer.lift[0].distance_mm > 0.0);
        }
    }

    /// R289 review: a refused export leaves the file already there as it
    /// was (it was emptied before the writer checked the job).
    #[test]
    fn a_refused_export_keeps_the_existing_file() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/profiles");
        let material = sc_print_profiles::EffectiveMaterial::from(
            sc_print_profiles::load_material_profile_from_path(&root.join("materials/standard-405.toml")).unwrap(),
        );
        let printer = sc_print_profiles::load_printer_profile_from_path(
            &root.join("printers/anycubic-photon-mono-m7-pro-pwsz.toml"),
        )
        .unwrap();
        let config = sc_print_profiles::resolve(&printer, &material, &sc_print_profiles::SceneOverrides::default()).unwrap();
        let settings = JobExportSettings { regions: Vec::new(), config, density: None, price: None };
        let dir = tempdir().unwrap();
        let existing = dir.path().join("out.pwsz");
        std::fs::write(&existing, b"an earlier print").unwrap();
        // The sample profile's 1920 x 1080 screen is not the M7 Pro's: refused.
        let options = WriterOptions::from_profile(&sample_profile(), VERSION);
        assert!(write_job_export(&settings, &sample_stack(), &dir.path().join("out.zip"), &options).is_err());
        assert_eq!(std::fs::read(&existing).unwrap(), b"an earlier print");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "no partial file left");
    }

    /// R288: every bundled printer exports its own file, except the ones
    /// listed here (no writer yet), which get the G-code ZIP.
    #[test]
    fn every_bundled_printer_has_its_own_format_writer() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/profiles");
        let material = sc_print_profiles::EffectiveMaterial::from(
            sc_print_profiles::load_material_profile_from_path(&root.join("materials/standard-405.toml")).unwrap(),
        );
        let mut missing = Vec::new();
        for entry in std::fs::read_dir(root.join("printers")).unwrap() {
            let path = entry.unwrap().path();
            let printer = sc_print_profiles::load_printer_profile_from_path(&path).unwrap();
            let config = sc_print_profiles::resolve(&printer, &material, &sc_print_profiles::SceneOverrides::default()).unwrap();
            let settings = JobExportSettings { regions: Vec::new(), config, density: None, price: None };
            if native_writer(&settings).is_none() {
                missing.push(path.file_stem().unwrap().to_string_lossy().into_owned());
            }
        }
        missing.sort();
        // The generic and DIY printers use the G-code ZIP.
        assert_eq!(missing, ["generic-machine", "sleptic-diy-msla"]);
    }

    #[test]
    fn export_writes_the_printers_own_format() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/profiles");
        let material = sc_print_profiles::EffectiveMaterial::from(
            sc_print_profiles::load_material_profile_from_path(&root.join("materials/standard-405.toml")).unwrap(),
        );
        let dir = tempdir().unwrap();
        for (printer, written, starts) in [
            ("anycubic-photon-m3-pm3", "out.pm3", &b"ANYCUBIC"[..]),
            ("elegoo-mars-4-goo", "out.goo", &b"V3.0"[..]),
            // CTB's own tests check its bytes against UVtools.
            ("elegoo-mars-2-ctb", "out.ctb", &[][..]),
            ("anycubic-photon-mono-m7-pro-pwsz", "out.pwsz", &b"PK"[..]),
            ("anycubic-photon-mono-4-pm4n", "out.pm4n", &b"ANYCUBIC"[..]),
            ("sleptic-diy-msla", "out.zip", &b"PK"[..]),
        ] {
            let printer = sc_print_profiles::load_printer_profile_from_path(
                &root.join(format!("printers/{printer}.toml")),
            )
            .unwrap();
            // The printer's own screen, as a real export slices for it
            // (the zipped Anycubic files refuse any other resolution).
            let hardware = printer.hardware.clone();
            let options = WriterOptions::from_profile(
                &SliceProfile::new(
                    hardware.build_volume(),
                    hardware.pixel_resolution(),
                    LayerSchedule::uniform(0.05, 0.05, 1).unwrap(),
                    Mirror::default(),
                    AaLevel::Off,
                    PackingMode::None,
                ),
                VERSION,
            );
            let config = sc_print_profiles::resolve(&printer, &material, &sc_print_profiles::SceneOverrides::default()).unwrap();
            let settings = JobExportSettings { regions: Vec::new(), config, density: Some(1.2), price: Some(40.0) };
            // The save dialog offers the extension actually written.
            let offered = job_extension_for(&settings);
            // An exposure calibration plate stays a G-code ZIP (R289 review).
            let calibration = JobExportSettings {
                regions: vec![sc_print_glue::calibration::Region { min: [0.0, 0.0], max: [5.0, 5.0], exposure_s: 2.0 }],
                ..settings.clone()
            };
            assert_eq!(job_extension_for(&calibration), "zip");
            let path = write_job_export(&settings, &sample_stack(), &dir.path().join("out.zip"), &options).unwrap();
            assert_eq!(path.file_name().unwrap().to_str().unwrap(), written);
            assert_eq!(format!("out.{offered}"), written);
            let bytes = std::fs::read(&path).unwrap();
            assert!(bytes.starts_with(starts), "{written}");
            // To check a file with an outside decoder: SLEPTIC_EXPORT_KEEP=<dir>.
            if let Some(keep) = std::env::var_os("SLEPTIC_EXPORT_KEEP") {
                std::fs::copy(&path, Path::new(&keep).join(written)).unwrap();
            }
        }
    }
}
