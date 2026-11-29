// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! Opt-in black-box checks; no format implementation or vendor scripts are read.
use super::*;
use std::{io::Cursor, path::Path, process::Command};

pub(super) fn job() -> NativeJob {
    NativeJob {
        machine_name: "Sleptic test printer".into(),
        resin_name: "Test resin".into(),
        resolution: [18, 11],
        display_mm: [1.8, 2.2],
        machine_z_mm: 150.0,
        anti_aliasing: 8,
        bottom_layers: 1,
        transition_layers: 0,
        layers: (0..3)
            .map(|i| NativeLayer {
                z_mm: (i + 1) as f32 * 0.05,
                height_mm: 0.05,
                exposure_s: [30.0, 2.5, 4.0][i],
                light_off_s: 0.0,
                wait_before_lift_s: 0.25 + i as f32 * 0.25,
                wait_after_lift_s: 0.5 + i as f32 * 0.25,
                wait_after_retract_s: 0.75 + i as f32 * 0.25,
                lift: [
                    Stage {
                        distance_mm: 3.0 + i as f32,
                        speed_mm_min: 60.0 + i as f32 * 5.0,
                    },
                    Stage {
                        distance_mm: 1.0,
                        speed_mm_min: 120.0 + i as f32 * 5.0,
                    },
                ],
                retract: [
                    Stage {
                        distance_mm: 3.0 + i as f32,
                        speed_mm_min: 180.0 + i as f32 * 5.0,
                    },
                    Stage {
                        distance_mm: 1.0,
                        speed_mm_min: 90.0 + i as f32 * 5.0,
                    },
                ],
                light_pwm: [255, 204, 153][i],
                is_bottom: i == 0,
            })
            .collect(),
        print_time_s: 123.0,
        volume_ml: 1.25,
        weight_g: 1.5,
        cost: 2.0,
        currency: "$".into(),
        preview: Rgb {
            width: 2,
            height: 2,
            pixels: vec![[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]],
        },
        ..Default::default()
    }
}
pub(super) fn pattern(job: &NativeJob, layer: usize) -> Vec<u8> {
    let [w, h] = job.resolution;
    (0..h)
        .flat_map(|y| {
            (0..w).map(move |x| {
                if (x < 3 + layer as u32 && y < 8) || (y == 7 && x < 13) {
                    255
                } else if x == 3 + layer as u32 && y < 6 {
                    [17, 93, 201][layer]
                } else if x == 15 && y == 9 {
                    128
                } else {
                    0
                }
            })
        })
        .collect()
}
pub(super) fn encoded(writer: &dyn NativeWriter, job: &NativeJob) -> Vec<EncodedLayer> {
    (0..job.layers.len())
        .map(|i| {
            let pixels = pattern(job, i);
            let facts = LayerFacts::of(&pixels, job.resolution[0]);
            EncodedLayer {
                bytes: writer.encode_layer(job, i, &pixels, facts).unwrap(),
                facts,
            }
        })
        .collect()
}

fn run(exe: &Path, args: &[&str], log: &Path) -> String {
    println!(
        "{} {}",
        exe.display(),
        args.iter()
            .map(|v| format!("\"{v}\""))
            .collect::<Vec<_>>()
            .join(" ")
    );
    let output = Command::new(exe)
        .args(args)
        .env("DOTNET_SYSTEM_GLOBALIZATION_INVARIANT", "0")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr);
    std::fs::write(log, format!("Exit: {}\n{stdout}\n{stderr}", output.status)).unwrap();
    // This installed CLI returns 1 for successful print-properties and extract.
    // Require its completion message as well, so an error exit is not enough.
    let completed = if args[0] == "print-properties" {
        stdout.contains("Total properties:")
    } else {
        stdout.contains("Done in") && stdout.contains("Extracting to")
    };
    assert!(
        (output.status.success() || output.status.code() == Some(1))
            && completed
            && stderr.trim().is_empty(),
        "UVtools failed: {stdout}\n{stderr}"
    );
    stdout
}
fn value(properties: &str, name: &str, expected: f32) {
    let line = properties
        .lines()
        .find_map(|line| line.trim().strip_prefix(&format!("{name}: ")))
        .unwrap_or_else(|| panic!("missing {name}"));
    let actual: f32 = line.trim().parse().unwrap();
    assert!(
        (actual - expected).abs() < 0.001,
        "{name}: expected {expected}, got {actual}"
    );
}
fn read_png(path: &Path) -> (u32, u32, Vec<u8>) {
    let mut decoder = png::Decoder::new(Cursor::new(std::fs::read(path).unwrap()));
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info().unwrap();
    let mut data = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut data).unwrap();
    data.truncate(info.buffer_size());
    assert_eq!(info.bit_depth, png::BitDepth::Eight);
    let grey = match info.color_type {
        png::ColorType::Grayscale => data,
        png::ColorType::Rgb => data
            .as_chunks::<3>()
            .0
            .iter()
            .map(|p| {
                assert_eq!(p[0], p[1]);
                assert_eq!(p[0], p[2]);
                p[0]
            })
            .collect(),
        other => panic!("unexpected extracted PNG type {other:?}"),
    };
    (info.width, info.height, grey)
}
fn layer_properties(text: &str, layer: &NativeLayer, goo: bool) {
    for (name, expected) in [
        ("ExposureTime", layer.exposure_s),
        ("WaitTimeBeforeCure", layer.wait_after_retract_s),
        ("WaitTimeAfterCure", layer.wait_before_lift_s),
        ("WaitTimeAfterLift", layer.wait_after_lift_s),
        (
            "LiftHeight",
            if goo {
                layer.lift[0].distance_mm
            } else {
                layer.lift.iter().map(|s| s.distance_mm).sum()
            },
        ),
    ] {
        value(text, name, expected);
    }
    if goo {
        for (name, expected) in [
            ("PositionZ", layer.z_mm),
            ("LayerHeight", layer.height_mm),
            ("LightOffDelay", layer.light_off_s),
            ("LiftSpeed", layer.lift[0].speed_mm_min),
            ("LiftHeight2", layer.lift[1].distance_mm),
            ("LiftSpeed2", layer.lift[1].speed_mm_min),
            ("RetractHeight", layer.retract[0].distance_mm),
            ("RetractSpeed", layer.retract[0].speed_mm_min),
            ("RetractHeight2", layer.retract[1].distance_mm),
            ("RetractSpeed2", layer.retract[1].speed_mm_min),
            ("LightPWM", layer.light_pwm as f32),
        ] {
            value(text, name, expected);
        }
    }
}

#[test]
#[ignore = "requires SLEPTIC_UVTOOLS_CMD; writes artifacts below TEMP"]
fn uvtools_reads_native_files() {
    let exe = std::env::var_os("SLEPTIC_UVTOOLS_CMD").expect("set SLEPTIC_UVTOOLS_CMD");
    let dir = tempfile::Builder::new()
        .prefix("sleptic-native-")
        .tempdir()
        .unwrap()
        .keep();
    println!("Verification artifacts: {}", dir.display());
    let job = job();
    for (format, version, name) in [
        ("goo", "", "v3.goo"),
        ("goo", "v5.1", "v51.goo"),
        ("nanodlp", "", "pattern.nanodlp"),
    ] {
        let writer = writer_for(format, version).unwrap();
        let file = dir.join(name);
        writer
            .write_file(
                &job,
                &encoded(writer.as_ref(), &job),
                &mut std::fs::File::create(&file).unwrap(),
            )
            .unwrap();
        if version == "v5.1" {
            println!(
                "V5.1: generated; installed UVtools cannot check it (independent decoder unit tests cover it)"
            );
            continue;
        }
        let file_str = file.to_str().unwrap();
        let properties = run(
            Path::new(&exe),
            &["print-properties", file_str],
            &dir.join(format!("{name}-properties.txt")),
        );
        for (name, expected) in [
            ("ResolutionX", 18.0),
            ("ResolutionY", 11.0),
            ("DisplayWidth", 1.8),
            ("DisplayHeight", 2.2),
            ("AntiAliasing", 8.0),
            ("LayerCount", 3.0),
            ("BottomLayerCount", 1.0),
            ("TransitionLayerCount", 0.0),
            ("LayerHeight", 0.05),
            ("ExposureTime", 2.5),
            ("BottomExposureTime", 30.0),
        ] {
            value(&properties, name, expected);
        }
        // UVtools recomputes its public PrintTime and volume. Check the stored
        // estimate on the raw header/plate property instead of that projection.
        let raw = if format == "goo" {
            "Header: "
        } else {
            "PlateManifest: "
        };
        let raw = properties
            .lines()
            .find_map(|l| l.strip_prefix(raw))
            .unwrap();
        assert!(raw.contains("PrintTime: 123,"));
        if format == "goo" {
            value(&properties, "MachineZ", 150.0);
            value(&properties, "MaterialGrams", 1.5);
            value(&properties, "MaterialCost", 2.0);
            assert!(raw.contains("Volume: 1250,"));
        }
        for i in 0..3 {
            let props = run(
                Path::new(&exe),
                &["print-properties", file_str, "-i", &i.to_string()],
                &dir.join(format!("{name}-layer{i}.txt")),
            );
            // NanoDLP only specifies bottom/normal global settings. The third
            // layer deliberately differs to make that loss visible in this test.
            let settings = if format == "nanodlp" {
                &job.layers[usize::from(i != 0)]
            } else {
                &job.layers[i]
            };
            layer_properties(&props, settings, format == "goo");
            if format == "nanodlp" {
                value(&props, "LightPWM", 204.0);
            }
        }
        let extracted = dir.join(format!("{name}-layers"));
        run(
            Path::new(&exe),
            &[
                "extract",
                file_str,
                extracted.to_str().unwrap(),
                "-c",
                "Layers",
            ],
            &dir.join(format!("{name}-extract.txt")),
        );
        let mut pngs: Vec<_> = std::fs::read_dir(extracted)
            .unwrap()
            .map(|p| p.unwrap().path())
            .filter(|p| p.extension().is_some_and(|v| v == "png"))
            .collect();
        pngs.sort();
        assert_eq!(pngs.len(), 3);
        for (i, png) in pngs.iter().enumerate() {
            let (w, h, pixels) = read_png(png);
            assert_eq!([w, h], job.resolution);
            assert_eq!(pixels, pattern(&job, i), "pixels differ: {name}, layer {i}");
        }
        println!("{name}: all 594 pixels and documented settings match");
    }
}
