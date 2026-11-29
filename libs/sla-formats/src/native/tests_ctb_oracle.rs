// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! Opt-in interoperability proof. Only the command-line oracle is invoked;
//! no external format source, prior writer or fixture job is consulted.
use super::*;
use std::{fs, path::Path, process::Command};

fn png_rgb(path: &Path) -> (u32, u32, Vec<[u8; 3]>) {
    let mut decoder = png::Decoder::new(std::io::BufReader::new(fs::File::open(path).unwrap()));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().unwrap();
    let mut bytes = vec![0; reader.output_buffer_size().unwrap()];
    let frame = reader.next_frame(&mut bytes).unwrap();
    assert_eq!(frame.bit_depth, png::BitDepth::Eight);
    let bytes = &bytes[..frame.buffer_size()];
    let pixels = match frame.color_type {
        png::ColorType::Grayscale => bytes.iter().map(|&g| [g; 3]).collect(),
        png::ColorType::GrayscaleAlpha => bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[g, a]| {
                assert_eq!(a, 255);
                [g; 3]
            })
            .collect(),
        png::ColorType::Rgb => bytes.as_chunks::<3>().0.to_vec(),
        png::ColorType::Rgba => bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&[r, g, b, a]| {
                assert_eq!(a, 255);
                [r, g, b]
            })
            .collect(),
        _ => panic!("PNG palette was not expanded"),
    };
    (frame.width, frame.height, pixels)
}

type Properties = std::collections::BTreeMap<String, String>;
fn properties(text: &str, separator: char) -> Properties {
    text.lines()
        .filter_map(|line| line.split_once(separator))
        .map(|(k, v)| (k.trim().into(), v.trim().into()))
        .collect()
}
fn ini(text: &str) -> std::collections::BTreeMap<String, Properties> {
    let mut sections = std::collections::BTreeMap::<String, Properties>::new();
    let mut section = "";
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') && line.ends_with(']') {
            section = &line[1..line.len() - 1];
        } else if let Some((k, v)) = line.split_once('=').or_else(|| line.split_once(':')) {
            sections
                .entry(section.into())
                .or_default()
                .insert(k.trim().into(), v.trim().into());
        }
    }
    sections
}
fn number(p: &Properties, key: &str, expected: f32) {
    let value = p
        .get(key)
        .unwrap_or_else(|| panic!("missing oracle setting {key}"));
    let numeric: String = value
        .chars()
        .take_while(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E'))
        .collect();
    let actual: f32 = numeric
        .parse()
        .unwrap_or_else(|_| panic!("non-numeric {key}: {value}"));
    assert!(
        (actual - expected).abs() < 0.00001,
        "{key}: expected {expected}, got {actual}"
    );
}
fn numbers(p: &Properties, expected: &[(&str, f32)]) {
    for &(key, value) in expected {
        number(p, key, value);
    }
}

fn layer_settings(p: &Properties, layer: &NativeLayer) {
    numbers(
        p,
        &[
            ("PositionZ", layer.z_mm),
            ("LayerHeight", layer.height_mm),
            ("ExposureTime", layer.exposure_s),
            ("LightOffDelay", layer.light_off_s),
            ("WaitTimeBeforeCure", layer.wait_after_retract_s),
            ("WaitTimeAfterCure", layer.wait_before_lift_s),
            ("WaitTimeAfterLift", layer.wait_after_lift_s),
            ("LiftHeight", layer.lift[0].distance_mm),
            ("LiftSpeed", layer.lift[0].speed_mm_min),
            ("LiftHeight2", layer.lift[1].distance_mm),
            ("LiftSpeed2", layer.lift[1].speed_mm_min),
            (
                "RetractHeight",
                layer.lift[0].distance_mm + layer.lift[1].distance_mm
                    - layer.retract[1].distance_mm,
            ),
            ("RetractSpeed", layer.retract[0].speed_mm_min),
            ("RetractHeight2", layer.retract[1].distance_mm),
            ("RetractSpeed2", layer.retract[1].speed_mm_min),
            ("LightPWM", layer.light_pwm as f32),
        ],
    );
}

fn check_oracle(
    properties_text: &str,
    extracted: &Path,
    job: &NativeJob,
    pixels: &[Vec<u8>],
    kind: Kind,
    gk: bool,
) {
    let p = properties(properties_text, ':');
    let config = ini(&fs::read_to_string(extracted.join("Configuration.ini")).unwrap());
    let layers = ini(&fs::read_to_string(extracted.join("Layers.ini")).unwrap());
    let n = job.normal_process.unwrap();
    let b = job.bottom_process.unwrap();
    numbers(
        &p,
        &[
            (
                "Version",
                if kind.photon() {
                    2.
                } else if kind == Kind::V4 {
                    4.
                } else {
                    5.
                },
            ),
            ("ResolutionX", 32.),
            ("ResolutionY", 24.),
            ("DisplayWidth", 100.),
            ("DisplayHeight", 75.),
            ("MachineZ", 150.),
            ("LayerCount", 3.),
            ("LayerHeight", 0.05),
            ("PrintHeight", 0.15),
            ("BottomLayerCount", 1.),
            ("TransitionLayerCount", 0.),
            ("AntiAliasing", 2.),
            ("ExposureTime", 2.),
            ("BottomExposureTime", 20.),
            ("LightOffDelay", 0.75),
            ("BottomLightOffDelay", 1.25),
            ("LiftHeight", n.lift[0].distance_mm),
            ("LiftHeight2", n.lift[1].distance_mm),
            ("LiftSpeed", n.lift[0].speed_mm_min),
            ("LiftSpeed2", n.lift[1].speed_mm_min),
            ("BottomLiftHeight", b.lift[0].distance_mm),
            ("BottomLiftHeight2", b.lift[1].distance_mm),
            ("BottomLiftSpeed", b.lift[0].speed_mm_min),
            ("BottomLiftSpeed2", b.lift[1].speed_mm_min),
            ("RetractSpeed", n.retract[0].speed_mm_min),
            ("RetractHeight2", n.retract[1].distance_mm),
            ("RetractSpeed2", n.retract[1].speed_mm_min),
            ("BottomRetractSpeed", b.retract[0].speed_mm_min),
            ("BottomRetractHeight2", b.retract[1].distance_mm),
            ("BottomRetractSpeed2", b.retract[1].speed_mm_min),
            ("WaitTimeBeforeCure", n.wait_after_retract_s),
            ("WaitTimeAfterCure", n.wait_before_lift_s),
            ("WaitTimeAfterLift", n.wait_after_lift_s),
            (
                "BottomWaitTimeBeforeCure",
                job.layers[0].wait_after_retract_s,
            ),
            ("BottomWaitTimeAfterCure", job.layers[0].wait_before_lift_s),
            ("BottomWaitTimeAfterLift", job.layers[0].wait_after_lift_s),
            ("LightPWM", 220.),
            ("BottomLightPWM", 240.),
            ("MaterialGrams", 1.375),
            ("MaterialCost", 0.055),
            ("ThumbnailsCount", 2.),
        ],
    );
    if !kind.encrypted() {
        assert_eq!(p["IsMagicValid"], "True");
    }
    if !kind.photon() {
        assert_eq!(p["MachineName"], job.machine_name);
    }
    if kind == Kind::V4 {
        assert_eq!(p["IsGkTwoFile"], if gk { "True" } else { "False" });
    }
    let stored = &config[if kind.encrypted() {
        "SlicerSettings"
    } else {
        "Header"
    }];
    numbers(stored, &[("PrintTime", 60.), ("ProjectorType", 1.)]);
    let process = &config[if kind.encrypted() {
        "SlicerSettings"
    } else {
        "PrintParameters"
    }];
    numbers(
        process,
        &[
            (
                "BottomLiftHeight",
                b.lift[0].distance_mm + b.lift[1].distance_mm,
            ),
            ("LiftHeight", n.lift[0].distance_mm + n.lift[1].distance_mm),
            ("BottomLiftSpeed", b.lift[0].speed_mm_min),
            ("LiftSpeed", n.lift[0].speed_mm_min),
            ("RetractSpeed", 120.),
        ],
    );
    if !kind.photon() {
        let slicer = &config[if kind.encrypted() {
            "SlicerSettings"
        } else {
            "SlicerInfo"
        }];
        numbers(
            slicer,
            &[
                ("AntiAliasFlag", 15.),
                ("AntiAliasLevel", 2.),
                ("PerLayerSettings", if kind == Kind::V5 { 80. } else { 64. }),
                ("ModifiedTimestampMinutes", 0.),
                ("TransitionLayerCount", 0.),
                ("RestTimeAfterRetract", 0.5),
                ("RestTimeAfterLift", 0.75),
                ("RestTimeAfterLift2", 0.75),
            ],
        );
        if !kind.encrypted() {
            number(
                slicer,
                "SoftwareVersion",
                if kind == Kind::V4 {
                    0x01090000 as f32
                } else {
                    0x02000000 as f32
                },
            );
        }
        let p4 = &config[if kind.encrypted() {
            "SlicerSettings"
        } else {
            "PrintParametersV4"
        }];
        numbers(
            p4,
            &[
                ("Four1", 4.),
                ("Four2", 4.),
                ("RestTimeBeforeLift", 0.25),
                ("BottomRetractHeight2", 2.5),
                ("BottomRetractSpeed", 110.),
                ("BottomRetractSpeed2", 170.),
            ],
        );
    }
    if matches!(kind, Kind::V5 | Kind::Encrypted) {
        let resin = &config["ResinParameters"];
        numbers(
            resin,
            &[
                ("ResinColorB", 16.),
                ("ResinColorG", 32.),
                ("ResinColorR", 48.),
                ("ResinColorA", 255.),
                ("ResinDensity", 1.1),
            ],
        );
        assert_eq!(resin["ResinType"], job.resin_type);
        assert_eq!(resin["ResinName"], job.resin_name);
        assert_eq!(resin["MachineName"], job.machine_name);
    }
    for i in 0..3 {
        let (width, height, actual) = png_rgb(&extracted.join(format!("layer{i}.png")));
        assert_eq!((width, height), (32, 24));
        assert_eq!(
            actual,
            pixels[i].iter().map(|&g| [g; 3]).collect::<Vec<_>>()
        );
        if kind.photon() {
            // Photon exposes only Z/exposure in Layers.ini. The complete layer
            // objects printed by the oracle also preserve its individual delays.
            let key = ["FirstLayer", "FirstNormalLayer", "LastLayer"][i];
            let full: Properties = p[key]
                .split(',')
                .filter_map(|s| s.split_once(':'))
                .map(|(k, v)| (k.trim().into(), v.trim().into()))
                .collect();
            layer_settings(&full, &job.layers[i]);
            numbers(
                &layers[&i.to_string()],
                &[
                    ("PositionZ", job.layers[i].z_mm),
                    ("ExposureTime", job.layers[i].exposure_s),
                ],
            );
        } else {
            layer_settings(&layers[&i.to_string()], &job.layers[i]);
        }
    }
    let mut dimensions = Vec::new();
    for i in 0..2 {
        let (w, h, rgb) = png_rgb(&extracted.join(format!("Thumbnail{i}.png")));
        assert_eq!(rgb, vec![[0; 3]; (w * h) as usize]);
        dimensions.push((w, h));
    }
    dimensions.sort();
    assert_eq!(dimensions, [(200, 125), (400, 300)]);
}

fn run(
    command: &Path,
    verb: &str,
    file: &Path,
    output: Option<&Path>,
    root: &Path,
    name: &str,
) -> String {
    let mut cmd = Command::new(command);
    cmd.arg(verb).arg(file);
    if let Some(output) = output {
        cmd.arg(output);
    }
    let result = cmd.output().expect("run UVtoolsCmd");
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    fs::write(root.join(format!("{name}.{verb}.txt")), &text).unwrap();
    println!(
        "{} {verb} {} {} => {:?}",
        command.display(),
        file.display(),
        output.map(|p| p.display().to_string()).unwrap_or_default(),
        result.status.code()
    );
    assert!(matches!(result.status.code(), Some(0 | 1)), "{text}");
    assert!(!text.trim().is_empty(), "oracle returned no output");
    text
}

#[test]
#[ignore = "requires SLEPTIC_UVTOOLS_CMD pointing to the independent black-box checker"]
fn uvtools_all_five_containers() {
    let command = std::env::var_os("SLEPTIC_UVTOOLS_CMD").expect("set SLEPTIC_UVTOOLS_CMD");
    let root = tempfile::Builder::new()
        .prefix("sleptic-ctb-oracle-")
        .tempdir()
        .unwrap()
        .keep();
    println!("CTB oracle artifacts: {}", root.display());
    for (name, kind, gk) in [
        ("v4", Kind::V4, false),
        ("gktwo", Kind::V4, true),
        ("v5", Kind::V5, false),
        ("v5enc", Kind::Encrypted, false),
        ("photon", Kind::Photon, false),
    ] {
        let (job, pixels) = fixture(kind, gk);
        let bytes = serialize(kind, &job, &pixels);
        check_binary(&bytes, &job, &pixels, kind, gk);
        let file = root.join(format!(
            "{name}.{}",
            if kind.photon() { "photon" } else { "ctb" }
        ));
        fs::write(&file, &bytes).unwrap();
        let properties = run(
            Path::new(&command),
            "print-properties",
            &file,
            None,
            &root,
            name,
        );
        let extracted = root.join(format!("{name}-extracted"));
        run(
            Path::new(&command),
            "extract",
            &file,
            Some(&extracted),
            &root,
            name,
        );
        assert!(extracted.join("Configuration.ini").is_file());
        assert!(extracted.join("Layers.ini").is_file());
        for i in 0..3 {
            assert!(extracted.join(format!("layer{i}.png")).is_file());
        }
        check_oracle(&properties, &extracted, &job, &pixels, kind, gk);
        println!(
            "{name}: {} bytes, 2304 layer pixels, 145000 preview pixels, all supported settings matched",
            bytes.len()
        );
    }
}
