// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
use super::*;
use crate::native::Stage;
use std::io::{Cursor, Read};

// Intentionally independent of the writer: consume tokens, reject malformed
// counts and expand representatives, without using its run-grouping loop.
fn decode(data: &[u8], count: usize) -> Result<Vec<u8>, &'static str> {
    let mut iter = data.iter().copied();
    let mut out = Vec::with_capacity(count);
    while let Some(token) = iter.next() {
        let shade = token >> 4;
        let run = match shade {
            0 | 15 => ((token as usize & 15) << 8) + iter.next().ok_or("truncated")? as usize,
            _ => token as usize & 15,
        };
        if run == 0 || run > count - out.len() {
            return Err("invalid count");
        }
        out.resize(out.len() + run, shade * 17);
    }
    if out.len() == count {
        Ok(out)
    } else {
        Err("underfilled")
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for b in data {
        crc ^= *b as u32;
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 == 1 { 0xedb88320 } else { 0 };
        }
    }
    !crc
}
fn u16le(b: &[u8], at: usize) -> usize {
    u16::from_le_bytes(b[at..at + 2].try_into().unwrap()) as usize
}
fn u32le(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}
fn float(b: &[u8], at: usize) -> f32 {
    f32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

#[test]
fn codec_boundaries_quantization_and_row_crossing() {
    assert_eq!(encode(&[]), []);
    assert_eq!(decode(&[], 0), Ok(vec![]));
    for grey in [0, 17, 34, 136, 238, 255] {
        for len in [1, 15, 16, 30, 4095, 4096, 8190, 8191] {
            let pixels = vec![grey; len];
            let encoded = encode(&pixels);
            assert_eq!(decode(&encoded, len).unwrap(), pixels);
            assert_eq!(
                encoded.len(),
                len.div_ceil(if grey == 0 || grey == 255 { 4095 } else { 15 })
                    * if grey == 0 || grey == 255 { 2 } else { 1 }
            );
        }
    }
    assert_eq!(encode(&vec![0; 4096]), [0x0f, 0xff, 0, 1]);
    assert_eq!(encode(&vec![255; 4096]), [0xff, 0xff, 0xf0, 1]);
    assert_eq!(encode(&[136; 16]), [0x8f, 0x81]);
    let all: Vec<_> = (0..=255).collect();
    assert_eq!(
        decode(&encode(&all), 256).unwrap(),
        all.iter().map(|g| (g >> 4) * 17).collect::<Vec<_>>()
    );
    // A 7-wide, three-row image is one maximal group, including both row joins.
    assert_eq!(encode(&[85; 21]), [0x5f, 0x56]);
    assert_eq!(encode(&[128, 129, 135, 143]), [0x84]);
    assert_eq!(decode(&[0x81, 0xe1, 0xf0, 1], 3).unwrap(), [136, 238, 255]);
}

#[test]
fn malformed_streams_are_rejected() {
    for (data, size) in [
        (&[0x01][..], 1),
        (&[0x00, 0x00], 1),
        (&[0xf0, 0], 1),
        (&[0x10], 1),
        (&[0x12], 1),
        (&[0x11], 2),
        (&[0x11, 0x11], 1),
    ] {
        assert!(decode(data, size).is_err());
        assert!(validate_stream(data, size).is_err());
    }
}

fn job(extension: &str, resolution: [u32; 2]) -> NativeJob {
    let layers = [
        (0.05, 19.0, 4.0, 75.0),
        (0.07, 3.5, 5.0, 120.0),
        (0.09, 2.75, 6.0, 180.0),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (height, exposure, lift, speed))| NativeLayer {
        z_mm: [0.05, 0.12, 0.21][i],
        height_mm: height,
        exposure_s: exposure,
        wait_after_retract_s: if i == 0 { 1.5 } else { 0.75 },
        wait_before_lift_s: if i == 0 { 0.25 } else { 0.125 },
        wait_after_lift_s: if i == 0 { 0.5 } else { 0.375 },
        lift: [
            Stage {
                distance_mm: lift,
                speed_mm_min: speed,
            },
            Stage {
                distance_mm: 0.0,
                speed_mm_min: speed,
            },
        ],
        retract: [
            Stage {
                distance_mm: lift,
                speed_mm_min: 240.0,
            },
            Stage {
                distance_mm: 0.0,
                speed_mm_min: 240.0,
            },
        ],
        light_pwm: 255,
        is_bottom: i == 0,
        ..NativeLayer::default()
    })
    .collect();
    let mut job = NativeJob {
        version: extension.into(),
        resolution,
        layers,
        bottom_layers: 1,
        resin_name: "test_resin".into(),
        anti_aliasing: 4,
        nominal_layer_height_mm: Some(0.05),
        price_per_litre: Some(30.0),
        density_g_per_ml: Some(1.2),
        preview: Rgb {
            width: 2,
            height: 1,
            pixels: vec![[255, 0, 0], [0, 255, 0]],
        },
        ..NativeJob::default()
    };
    // Disable-stage speeds are global metadata, so all normal layers share them.
    job.layers[2].lift[1] = job.layers[1].lift[1];
    job
}

fn black_layers(job: &NativeJob) -> Vec<EncodedLayer> {
    let n = pixel_count(job);
    let mut data = [0x0f, 0xff].repeat(n / 4095);
    if !n.is_multiple_of(4095) {
        data.extend_from_slice(&[((n % 4095) >> 8) as u8, (n % 4095) as u8]);
    }
    vec![
        EncodedLayer {
            bytes: data,
            facts: LayerFacts::default()
        };
        job.layers.len()
    ]
}

fn archive(job: &NativeJob, layers: &[EncodedLayer]) -> Vec<u8> {
    let mut bytes = Vec::new();
    writer_for("azf", &job.version)
        .unwrap()
        .write_file(job, layers, &mut bytes)
        .unwrap();
    bytes
}
fn member(zip: &mut zip::ZipArchive<Cursor<&[u8]>>, name: &str) -> Vec<u8> {
    let mut data = Vec::new();
    zip.by_name(name).unwrap().read_to_end(&mut data).unwrap();
    data
}

#[test]
fn all_machine_manifests_scene_offsets_and_deterministic_zip_checksums() {
    assert!(writer_for("azf", "518").is_none());
    assert!(writer_for("anycubic", "pwsz").is_none());
    assert_eq!(crc32(b"123456789"), 0xcbf43926);
    assert_eq!(crc32(&[]), 0);
    for machine in MACHINES {
        let job = job(machine.extension, machine.resolution);
        let layers = black_layers(&job);
        assert!(crate::native::writer_for("azf", machine.extension).is_some());
        let bytes = archive(&job, &layers);
        assert_eq!(bytes, archive(&job, &layers));
        assert_eq!(&bytes[..4], b"PK\x03\x04");
        let end = bytes.len() - 22;
        assert_eq!(u32le(&bytes, end), 0x06054b50);
        assert_eq!(u16le(&bytes, end + 8), 12);
        assert_eq!(u16le(&bytes, end + 10), 12);
        assert_eq!(u16le(&bytes, end + 20), 0);
        let mut central = u32le(&bytes, end + 16) as usize;
        assert_eq!(central + u32le(&bytes, end + 12) as usize, end);
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes.as_slice())).unwrap();
        let expected = [
            "anycubic_photon_resins.pwsp",
            "layers_controller.conf",
            "layer_images/",
            "layer_images/layer_0.pw0Img",
            "layer_images/layer_1.pw0Img",
            "layer_images/layer_2.pw0Img",
            "preview_images/",
            "preview_images/preview_0.png",
            "preview_images/preview_1.png",
            "print_info.json",
            "scene.slice",
            "software_info.conf",
        ];
        for name in expected {
            assert_eq!(u32le(&bytes, central), 0x02014b50);
            let filename_len = u16le(&bytes, central + 28);
            assert_eq!(
                &bytes[central + 46..central + 46 + filename_len],
                name.as_bytes()
            );
            assert_eq!(u16le(&bytes, central + 30), 0);
            assert_eq!(u16le(&bytes, central + 32), 0);
            assert_eq!(u16le(&bytes, central + 12), 0);
            assert_eq!(u16le(&bytes, central + 14), 33); // 1980-01-01
            let offset = u32le(&bytes, central + 42) as usize;
            assert_eq!(u32le(&bytes, offset), 0x04034b50);
            assert_eq!(
                u16le(&bytes, offset + 8),
                if name.ends_with('/') { 0 } else { 8 }
            );
            let data = member(&mut zip, name);
            assert_eq!(crc32(&data), u32le(&bytes, central + 16));
            assert_eq!(data.len(), u32le(&bytes, central + 24) as usize);
            if !name.ends_with('/') {
                assert_eq!(u16le(&bytes, offset + 6) & 8, 8);
                let descriptor = offset
                    + 30
                    + u16le(&bytes, offset + 26)
                    + u16le(&bytes, offset + 28)
                    + u32le(&bytes, central + 20) as usize;
                assert_eq!(u32le(&bytes, descriptor), 0x08074b50);
                assert_eq!(u32le(&bytes, descriptor + 4), crc32(&data));
                assert_eq!(u32le(&bytes, descriptor + 8), u32le(&bytes, central + 20));
                assert_eq!(u32le(&bytes, descriptor + 12), data.len() as u32);
            }
            central += 46 + filename_len;
        }
        assert_eq!(central, end);
        let manifest = String::from_utf8(member(&mut zip, "anycubic_photon_resins.pwsp")).unwrap();
        assert!(manifest.contains(&format!("\"name\": {}", quote(machine.name))));
        assert!(manifest.contains(&format!("\"key_suffix\": {}", quote(machine.extension))));
        assert_eq!(
            manifest.contains("\"rotate_z\": 180"),
            machine.extension == "pm4u"
        );
        assert_eq!(
            manifest.contains("\"brand_name\": \"Anycubic\""),
            matches!(machine.extension, "pp1" | "pp1m")
        );
        assert!(manifest.contains("\"intelli_mode\": 0"));
        assert!(manifest.contains("\"use_indivi_layerpara\": 1"));
        assert!(!manifest.ends_with('\n'));
        let scene = member(&mut zip, "scene.slice");
        assert_eq!(scene.len(), 592);
        assert_eq!(&scene[..16], b"ANYCUBIC-PWSZ\0\0\0");
        assert_eq!(u32le(&scene, 80), 3);
        assert_eq!(u32le(&scene, 84), 1);
        assert_eq!(float(&scene, 96), 1.0);
        assert_eq!(u32le(&scene, 100), 3);
        assert!(scene[104..388].iter().all(|b| *b == 0));
        assert_eq!(&scene[388..392], b"<---");
        assert_eq!(u32le(&scene, 392), 3);
        for (i, z) in [0.05, 0.12, 0.21].into_iter().enumerate() {
            let at = 396 + 64 * i;
            assert_eq!(float(&scene, at), z);
            assert_eq!(u32le(&scene, at + 24), 1);
            assert!(
                scene[at + 4..at + 24]
                    .iter()
                    .chain(&scene[at + 28..at + 64])
                    .all(|b| *b == 0)
            );
        }
        assert_eq!(&scene[588..], b"--->");
        for (i, (w, h)) in [(224, 168), (336, 252)].into_iter().enumerate() {
            let image = member(&mut zip, &format!("preview_images/preview_{i}.png"));
            assert_eq!(&image[..8], b"\x89PNG\r\n\x1a\n");
            let mut pos = 8;
            while pos < image.len() {
                let len = u32::from_be_bytes(image[pos..pos + 4].try_into().unwrap()) as usize;
                assert_eq!(
                    crc32(&image[pos + 4..pos + 8 + len]),
                    u32::from_be_bytes(image[pos + 8 + len..pos + 12 + len].try_into().unwrap())
                );
                pos += 12 + len;
            }
            assert_eq!(pos, image.len());
            let mut decoder = png::Decoder::new(Cursor::new(image)).read_info().unwrap();
            assert_eq!((decoder.info().width, decoder.info().height), (w, h));
            assert_eq!(decoder.info().color_type, png::ColorType::Rgba);
            let mut pixels = vec![0; decoder.output_buffer_size().unwrap()];
            decoder.next_frame(&mut pixels).unwrap();
            assert!(pixels.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
            let at = ((h / 2 * w + w / 4) * 4) as usize;
            assert_eq!(&pixels[at..at + 4], &[255, 0, 0, 255]);
        }
    }
}

#[test]
fn zip_layers_are_lexicographic_and_json_escapes_stay_inside_strings() {
    let mut job = job("pm7m", [6480, 3600]);
    job.layers = vec![job.layers[1]; 12];
    job.bottom_layers = 0;
    for (i, l) in job.layers.iter_mut().enumerate() {
        l.z_mm = (i + 1) as f32 * 0.07;
    }
    job.currency = "U\"S\\D\n".into();
    let bytes = archive(&job, &black_layers(&job));
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes.as_slice())).unwrap();
    assert_eq!(
        zip.by_index(5).unwrap().name().unwrap(),
        "layer_images/layer_10.pw0Img"
    );
    let text = String::from_utf8(member(&mut zip, "print_info.json")).unwrap();
    assert!(text.contains("\"currency\": \"U\\\"S\\\\D\\u000a\""));
    assert_eq!(
        pretty("{\"a\":[1],\"b\":[],\"c\":\"x, y: [z]\\\"\"}"),
        b"{\n\t\"a\": [\n\t\t1\n\t],\n\t\"b\": [],\n\t\"c\": \"x, y: [z]\\\"\"\n}"
    );
}

#[test]
fn unsupported_controls_and_invalid_jobs_fail_before_output() {
    let source = job("pwsz", [13312, 5120]);
    let layers = black_layers(&source);
    let reject = |job: &NativeJob, layers: &[EncodedLayer]| {
        let mut out = Vec::new();
        assert!(Pwsz.write_file(job, layers, &mut out).is_err());
        assert!(out.is_empty());
    };
    let changes: Vec<fn(&mut NativeJob)> = vec![
        |j| j.resolution[0] -= 1,
        |j| j.version = "pm7".into(),
        |j| j.layers[2].light_pwm = 128,
        |j| j.layers[1].height_mm = 0.0,
        |j| j.layers[1].exposure_s = f32::NAN,
        |j| j.layers[1].z_mm = 0.13,
        |j| j.layers[1].lift[0].speed_mm_min = 0.0,
        |j| j.layers[1].retract[0].distance_mm = 1.0,
        |j| {
            j.preview.pixels.pop();
        },
        |j| j.density_g_per_ml = Some(f32::INFINITY),
        |j| j.bottom_layers = 5,
        |j| j.software_version = Some("bad\nversion".into()),
    ];
    for change in changes {
        let mut j = source.clone();
        change(&mut j);
        reject(&j, &layers);
    }
    reject(&source, &layers[..2]);
    let mut bad = layers.clone();
    bad[0].bytes.pop();
    reject(&source, &bad);
    let mut empty = source.clone();
    empty.layers.clear();
    reject(&empty, &[]);
    assert!(
        Pwsz.encode_layer(&source, 0, &[0], LayerFacts::default())
            .is_err()
    );
    let mut sink = Vec::new();
    let mut bounded = ClassicZip {
        out: &mut sink,
        written: u32::MAX as u64 - 1,
    };
    assert!(bounded.write_all(&[0]).is_err());
}

#[test]
fn two_stage_globals_retract_order_and_estimates() {
    let mut job = job("pm7m", [6480, 3600]);
    for l in &mut job.layers {
        l.lift = [
            Stage {
                distance_mm: 2.0,
                speed_mm_min: 120.0,
            },
            Stage {
                distance_mm: 3.0,
                speed_mm_min: 180.0,
            },
        ];
        l.retract = [
            Stage {
                distance_mm: 3.0,
                speed_mm_min: 300.0,
            },
            Stage {
                distance_mm: 2.0,
                speed_mm_min: 240.0,
            },
        ];
    }
    let bytes = archive(&job, &black_layers(&job));
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes.as_slice())).unwrap();
    let s = String::from_utf8(member(&mut zip, "anycubic_photon_resins.pwsp")).unwrap();
    assert!(s.contains("\"multi_state_used\": 1"));
    assert!(s.contains("\"zdown_speed\": 4"));
    assert!(s.contains("\"normal_0\": {\n\t\t\t\t\t\t\t\"down_speed\": 4,"));
    assert!(s.contains("\"normal_1\": {\n\t\t\t\t\t\t\t\"down_speed\": 5,"));
    let info = String::from_utf8(member(&mut zip, "print_info.json")).unwrap();
    // All-black volume is zero; exposure, all waits, both travel stages count.
    assert!(info.contains("\"volume\": 0"));
    assert!(info.contains("\"print_time\": 39.3"));
}

#[test]
fn inactive_stages_and_priced_estimates_preserve_application_inputs() {
    let mut job = job("pp1", [13312, 5120]);
    job.resin_name = "Chosen resin @ 25°C".into();
    job.software_version = Some("0.5.0-test".into());
    for layer in &mut job.layers {
        layer.lift[1] = Stage::default();
        layer.retract[1] = Stage::default();
    }
    job.display_mm = [223.642, 125.976];
    job.volume_ml = 10.0;
    job.price_per_kg = Some(20.0);
    job.print_time_s = 123.5;
    let bytes = archive(&job, &black_layers(&job));
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes.as_slice())).unwrap();
    let s = String::from_utf8(member(&mut zip, "anycubic_photon_resins.pwsp")).unwrap();
    assert!(s.contains("\"resin_name\": \"Chosen resin @ 25°C\""));
    assert!(s.contains("\"Anycubic@Chosen resin @ 25°C@NFEP@normal_print\""));
    assert!(s.contains("\"print_xsize\": 223.642,"));
    assert!(s.contains("\"print_ysize\": 125.976,"));
    assert!(s.contains("\"price\": 24,"));
    let info = String::from_utf8(member(&mut zip, "print_info.json")).unwrap();
    assert!(info.contains("\"cost\": 0.24,"));
    assert!(info.contains("\"print_time\": 123.5,"));
    assert!(info.contains("\"weight\": 12,"));
    let software = String::from_utf8(member(&mut zip, "software_info.conf")).unwrap();
    assert!(software.contains("\"version\": \"0.5.0-test\""));
    job.layers[2].lift[0].distance_mm = 0.0;
    job.layers[2].lift[0].speed_mm_min = 0.0;
    job.layers[2].retract[0].distance_mm = 0.0;
    job.layers[2].retract[0].speed_mm_min = 0.0;
    job.print_time_s = 0.0;
    // Stationary motion does not evaluate 0/0 while estimating time.
    archive(&job, &black_layers(&job));
}

/// The installed executable may predate AZF. The fallback independently reads
/// ZIP/JSON/scene/PNG/PW0 from the supplied spec using Python's standard library.
/// Set SLEPTIC_AZF_SAMPLE to the permitted vendor sample (read only).
#[test]
#[ignore = "requires UVtoolsCmd, Python and the local AZF vendor sample"]
fn verify_azf_all_versions_and_sample_first_layer() {
    let command = std::env::var_os("SLEPTIC_UVTOOLS_CMD").expect("set SLEPTIC_UVTOOLS_CMD");
    let sample = std::env::var_os("SLEPTIC_AZF_SAMPLE").expect("set SLEPTIC_AZF_SAMPLE");
    let scratch = tempfile::Builder::new()
        .prefix("sleptic-azf-")
        .tempdir()
        .unwrap();
    for machine in MACHINES {
        let job = job(machine.extension, machine.resolution);
        let writer = writer_for("azf", machine.extension).unwrap();
        let mut layers = Vec::new();
        for i in 0..3 {
            let pixels = pattern(machine.resolution, i);
            layers.push(EncodedLayer {
                bytes: writer
                    .encode_layer(&job, i, &pixels, LayerFacts::default())
                    .unwrap(),
                facts: LayerFacts::of(&pixels, job.resolution[0]),
            });
        }
        let file = scratch
            .path()
            .join(format!("pattern.{}", machine.extension));
        writer
            .write_file(&job, &layers, &mut std::fs::File::create(&file).unwrap())
            .unwrap();
        for args in [
            vec!["print-properties".into(), file.as_os_str().to_owned()],
            vec![
                "extract".into(),
                file.as_os_str().to_owned(),
                scratch.path().join(machine.extension).into_os_string(),
                "-c".into(),
                "Layers".into(),
            ],
        ] {
            let output = std::process::Command::new(&command)
                .args(&args)
                .output()
                .unwrap();
            let result = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            println!(
                "UVtoolsCmd {}: status={}\n{}",
                args.iter()
                    .map(|s| s.to_string_lossy())
                    .collect::<Vec<_>>()
                    .join(" "),
                output.status,
                result
                    .lines()
                    .find(|line| line.contains("Invalid file"))
                    .unwrap_or_else(|| result.lines().next().unwrap_or("(no output)"))
            );
            std::fs::write(
                scratch.path().join(format!(
                    "{}_{}.log",
                    machine.extension,
                    args[0].to_string_lossy()
                )),
                &result,
            )
            .unwrap();
            // A failure is only a supported fallback when the reader explicitly
            // reports this unsupported archive. Other errors must remain visible.
            assert!(
                output.status.success() || result.to_lowercase().contains("invalid file"),
                "unexpected checker failure"
            );
        }
    }
    let script = scratch.path().join("verify.py");
    std::fs::write(&script, VERIFY).unwrap();
    let output = std::process::Command::new("python")
        .arg(&script)
        .arg(scratch.path())
        .arg(&sample)
        .output()
        .unwrap();
    println!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.status.success(),
        "independent AZF verification failed"
    );
    let mut zip = zip::ZipArchive::new(std::fs::File::open(sample).unwrap()).unwrap();
    let mut first = Vec::new();
    zip.by_name("layer_images/layer_0.pw0Img")
        .unwrap()
        .read_to_end(&mut first)
        .unwrap();
    let pixels = decode(&first, 13312 * 5120).unwrap();
    let sample_job = job("pwsz", [13312, 5120]);
    assert_eq!(
        Pwsz.encode_layer(&sample_job, 0, &pixels, LayerFacts::default())
            .unwrap(),
        first,
        "canonical sample first-layer payload"
    );
    println!(
        "vendor sample first layer: {} pixels, {} payload bytes; canonical re-encode byte-identical",
        pixels.len(),
        first.len()
    );
    // Keep a caller-selected artifact folder only when requested; the default
    // temporary directory is removed without touching any source sample.
    if std::env::var_os("SLEPTIC_AZF_KEEP_PROOF").is_some() {
        println!("AZF artifacts: {}", scratch.keep().display());
    }
}

fn pattern([w, h]: [u32; 2], i: usize) -> Vec<u8> {
    let (w, h) = (w as usize, h as usize);
    let mut pixels = vec![0; w * h];
    // Section 13.2 says half-open, but Appendix B's published SHA-256 values
    // match inclusive upper bounds for this L. Use those reproducible hashes.
    for y in 3..16 {
        for x in 2 + i..5 + i {
            pixels[y * w + x] = 255;
        }
    }
    for y in 13..16 {
        for x in 2 + i..19 + i {
            pixels[y * w + x] = 255;
        }
    }
    pixels[w + 1] = 17;
    pixels[2 * w - 2] = 85;
    pixels[(h - 2) * w + 1] = 170;
    for q in 0..16 {
        pixels[(20 + i) * w + 7 + q] = q as u8 * 17;
    }
    pixels[(30 + i) * w + 100..(30 + i) * w + 4200].fill(255);
    pixels[(31 + i) * w + 100..(31 + i) * w + 132].fill(136);
    pixels
}

const VERIFY: &str = r#"import sys, json, zipfile, struct, zlib, pathlib, hashlib
root, sample = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2])
def unpack(fmt, b, at=0): return struct.unpack_from(fmt,b,at)
def close(a,b): assert abs(a-b)<1e-8,(a,b)
def pw0(data,n):
    out=bytearray(n); pos=0; at=0
    while at<len(data):
        t=data[at]; at+=1; q=t>>4; run=t&15
        if q in (0,15):
            assert at<len(data),'truncated token'
            run=run*256+data[at]; at+=1
        assert run>0 and pos+run<=n,'bad run'
        out[pos:pos+run]=bytes([q*17])*run;pos+=run
    assert pos==n,'underfilled raster'
    return out
def png(data):
    assert data[:8]==b'\x89PNG\r\n\x1a\n'
    at=8; payload=bytearray(); size=None
    while at<len(data):
        n,=unpack('>I',data,at); kind=data[at+4:at+8]; block=data[at+8:at+8+n]
        assert zlib.crc32(kind+block)==unpack('>I',data,at+8+n)[0]
        if kind==b'IHDR':
            w,h,depth,color,comp,filt,interlace=unpack('>IIBBBBB',block)
            assert depth==8 and color in (0,2,4,6) and (comp,filt,interlace)==(0,0,0)
            size=w,h; channels={0:1,2:3,4:2,6:4}[color]
        if kind==b'IDAT':payload.extend(block)
        at+=12+n
        if kind==b'IEND':break
    assert at==len(data)
    raw=zlib.decompress(payload);stride=w*channels;out=bytearray();previous=bytes(stride)
    assert len(raw)==h*(stride+1)
    for y in range(h):
        f=raw[y*(stride+1)];row=bytearray(raw[y*(stride+1)+1:(y+1)*(stride+1)])
        for x in range(stride):
            a=row[x-channels] if x>=channels else 0;b=previous[x];c=previous[x-channels] if x>=channels else 0
            if f==0:p=0
            elif f==1:p=a
            elif f==2:p=b
            elif f==3:p=(a+b)//2
            elif f==4:
                v=a+b-c;ds=[abs(v-a),abs(v-b),abs(v-c)];p=[a,b,c][ds.index(min(ds))]
            else:raise AssertionError('PNG filter')
            row[x]=(row[x]+p)&255
        out.extend(row);previous=row
    return size,channels,out
models=[('pwsz','Anycubic Photon Mono M7 Pro',13312,5120,223.642,126.48,230,16.8,24.8),
 ('pm7','Anycubic Photon Mono M7',13312,5120,223.642,126.48,230,16.8,24.8),
 ('pm7m','Anycubic Photon Mono M7 Max',6480,3600,297.5,164,300,46,46),
 ('pm4u','Anycubic Photon Mono 4 Ultra',9024,5120,153.408,87.04,165,17,17),
 ('pp1','Anycubic Photon P1',13312,5120,223.642,125.976,230,16.8,24.8),
 ('pp1m','Anycubic Photon P1 Max',11520,8640,285.696,214.272,300,24.8,24.8)]
with zipfile.ZipFile(sample) as z:
    measured=json.loads(z.read('anycubic_photon_resins.pwsp'))
for ext,name,w,h,dx,dy,dz,px,py in models:
    path=root/('pattern.'+ext)
    with zipfile.ZipFile(path) as z:
        assert z.testzip() is None
        manifest=json.loads(z.read('anycubic_photon_resins.pwsp'));m=manifest['machine_type'];e=manifest['machine_extern']
        assert manifest['version']=='3'
        for k,v in dict(version='3',name=name,key_suffix=ext,key_image_format='pwszImg',res_x=w,res_y=h,
            print_xsize=dx,print_ysize=dy,print_zsize=dz,xy_pixel=px,xy_pixel_y=py,max_samples=16,
            max_file_version=518,property=119,raster_antialiasing=4,raster_segments_capacity=100000).items(): assert m[k]==v,(ext,k,m[k],v)
        assert m.get('rotate_z',0)==(180 if ext=='pm4u' else 0)
        assert m['child_screen']==[dict(x=0,y=0,width=w,height=h)]
        assert e['alias']==name and e['version']=='3'
        assert len(e['user_resins'])==1 and len(e['factory_resins'])==3
        def differences(a,b,path=''):
            if isinstance(a,dict) and isinstance(b,dict):
                for k in a.keys()|b.keys():
                    if k not in a or k not in b: print(path+'/'+k,'missing',k in a,k in b)
                    else: differences(a[k],b[k],path+'/'+k)
            elif isinstance(a,list) and isinstance(b,list):
                for i,(x,y) in enumerate(zip(a,b)):differences(x,y,path+'/'+str(i))
                assert len(a)==len(b)
            elif a!=b:print(path,repr(a),'!=',repr(b))
        if e['factory_resins']!=measured['machine_extern']['factory_resins']:
            differences(e['factory_resins'],measured['machine_extern']['factory_resins'],'factory')
            raise AssertionError('factory preset values differ')
        for key in ('firmware_calc_print_time','firmware_calc_print_time_paras','firmware_calc_exp_time_paras'):
            assert e[key]==measured['machine_extern'][key],key
        resin=e['user_resins'][0];p=resin['property'];s=resin['slicepara'];x=resin['slice_extpara']
        assert resin['depth_penetration_curve']==measured['machine_extern']['user_resins'][0]['depth_penetration_curve']
        assert resin['version']=='2' and x['version']=='3' and e['active_resins']==[p['name']]
        modern=ext in ('pp1','pp1m');assert p['version']==('4' if modern else '3')
        if modern:
            assert p['brand_name']=='Anycubic' and p['resin_name']=='test_resin' and p['film_name']=='NFEP' and p['setting_name']=='normal_print'
            assert p['name']=='Anycubic@test_resin@NFEP@normal_print'
        else:
            assert p['name']=='sleptic_resin'
            assert not any(k in p for k in ('brand_name','resin_name','film_name','setting_name'))
        assert p['price']==30 and p['volume']==1000 and p['density']==1.2 and p['currency']=='USD' and p['code']=='10'
        expected=dict(anti_count=1,blur_level=0,gray_level=0,bott_layers=1,bott_time=19,exposure_time=3.5,
            off_time=.75,use_indivi_layerpara=1,use_random_erode=0,zdown_speed=4,zthick=.05,zup_height=5,zup_speed=2,
            bott_off_time=1.5,bott_wait_before_lift=.25,wait_before_lift=.125,bott_wait_after_lift=.5,wait_after_lift=.375)
        assert s==expected,(s,expected)
        assert x==dict(version='3',multi_state_used=0,transition_layercount=0,transition_type=0,intelli_mode=0,max_acceleration=2,
            exposure_compensate=0,separate_support_exposure_delayed=0,multi_state_paras={
              'bott_0':dict(down_speed=4,height=4,up_speed=1.25),'bott_1':dict(down_speed=4,height=0,up_speed=1.25),
              'normal_0':dict(down_speed=4,height=5,up_speed=2),'normal_1':dict(down_speed=4,height=0,up_speed=2)})
        ctl=json.loads(z.read('layers_controller.conf'));assert ctl['count']==3
        scene=z.read('scene.slice');assert len(scene)==592
        assert scene[:16]==b'ANYCUBIC-PWSZ\0\0\0' and scene[16:80]==bytes(64)
        assert unpack('<4IfI',scene,80)==(3,1,0,0,1.0,3)
        assert scene[104:388]==bytes(284) and scene[388:396]==b'<---'+struct.pack('<I',3) and scene[-4:]==b'--->'
        volume=0.;time=0.
        for i,(thickness,exposure,lift,velocity,zmin) in enumerate([(.05,19,4,1.25,0),(.07,3.5,5,2,.05),(.09,2.75,6,3,.12)]):
            assert ctl['paras'][i]==dict(exposure_time=exposure,layer_index=i,layer_minheight=zmin,layer_thickness=thickness,zup_height=lift,zup_speed=velocity)
            at=396+64*i;assert scene[at:at+4]==struct.pack('<f',zmin+thickness)
            assert scene[at+4:at+24]==bytes(20) and unpack('<I',scene,at+24)==(1,) and scene[at+28:at+64]==bytes(36)
            pixels=pw0(z.read(f'layer_images/layer_{i}.pw0Img'),w*h)
            expect=bytearray(w*h)
            for y in range(3,16):expect[y*w+2+i:y*w+5+i]=b'\xff'*3
            for y in range(13,16):expect[y*w+2+i:y*w+19+i]=b'\xff'*17
            expect[w+1]=17;expect[2*w-2]=85;expect[(h-2)*w+1]=170
            expect[(20+i)*w+7:(20+i)*w+23]=bytes(q*17 for q in range(16))
            expect[(30+i)*w+100:(30+i)*w+4200]=b'\xff'*4100
            expect[(31+i)*w+100:(31+i)*w+132]=b'\x88'*32
            assert pixels==expect,(ext,i,'pixels')
            if (w,h)==(13312,5120):
                assert hashlib.sha256(pixels).hexdigest()==[
                    '4ae36e81f4f500d40ba3c1eb9ef82c2f41d9d384aa626c828c82cee493308490',
                    '7cf5f272f6c0e7658803d8f6e27fc3e93abf4954f44d050a856dfb2cca018e80',
                    'ba52d1c00b5bec5a116f3852460d05a11c1bea1ad298bad090d9dd86020e44f9'][i]
            # If a future UVtools supports AZF, compare its actual extracted
            # PNG bytes too; an unsupported checker leaves no layer images.
            extracted=sorted((root/ext).glob('**/*.png'))
            if extracted:
                assert len(extracted)==3
                dims,ch,uv=png(extracted[i].read_bytes());assert dims==(w,h)
                if ch==1:assert uv==pixels
                else:assert all(uv[k*ch]==v and all(uv[k*ch+j]==v for j in (1,2) if j<ch) for k,v in enumerate(pixels))
            volume+=sum(pixels)/255*dx*dy/(w*h)*thickness/1000
            time+=exposure+sum((1.5,.25,.5) if i==0 else (.75,.125,.375))+lift/velocity+lift/4
            print(ext,'layer',i,hashlib.sha256(pixels).hexdigest())
        info=json.loads(z.read('print_info.json'));close(info['volume'],volume);close(info['weight'],volume*1.2);close(info['cost'],volume*.03);close(info['print_time'],time)
        assert info['currency']=='USD' and info['model_layers_count']==3
        sw=json.loads(z.read('software_info.conf'));assert sw['mark']=='Sleptic Slicer' and sw['version'] and sw['os'] and sw['opengl']=='3.3-CoreProfile'
        for i,dims in enumerate(((224,168),(336,252))):
            size,ch,rgba=png(z.read(f'preview_images/preview_{i}.png'));assert size==dims and ch==4
            assert all(rgba[i]==255 for i in range(3,len(rgba),4))
        print(ext,'PASS: every pixel, controller field, global print setting, scene record, estimates, preview and ZIP/PNG CRC')
with zipfile.ZipFile(sample) as z:
    first=z.read('layer_images/layer_0.pw0Img');pixels=pw0(first,13312*5120)
    assert hashlib.sha256(pixels).hexdigest()=='96d9bc7b118fb5b9f72eab630171b93722cfbba61b453cb64b8de9d39187acd9'
    print('vendor first-layer pixel SHA-256 verified independently')
"#;

/// R287 review: a layer that differs from its bottom or normal set (a
/// transition layer blending the two) prints with that set instead of
/// refusing the whole job, and a light-off delay is written as the wait
/// before the lift (the same pause).
#[test]
fn transition_layers_and_light_off_delays_export() {
    let mut job = job("pwsz", [13312, 5120]);
    let layers = black_layers(&job);
    job.layers[2].wait_after_retract_s += 1.0;
    job.layers[2].retract[0].speed_mm_min += 1.0;
    for l in &mut job.layers {
        l.light_off_s = 1.5;
    }
    let mut out = Vec::new();
    Pwsz.write_file(&job, &layers, &mut out).unwrap();
    let mut zip = zip::ZipArchive::new(Cursor::new(out.as_slice())).unwrap();
    let names: Vec<String> = zip.file_names().filter_map(|n| n.ok()).map(|n| n.to_string()).collect();
    let text: String = names
        .iter()
        .filter(|n| n.ends_with(".json") || n.ends_with(".pwsp") || n.ends_with(".conf"))
        .map(|n| String::from_utf8_lossy(&member(&mut zip, n)).into_owned())
        .collect();
    let expected = job.layers.last().unwrap().wait_before_lift_s + 1.5;
    assert!(text.contains(&format!("\"wait_before_lift\": {expected}")), "{expected} not written");
}
