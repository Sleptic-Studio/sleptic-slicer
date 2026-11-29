// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
use super::*;
use crate::native::{NativeLayer, Rgb, Stage};

const PROFILES: [(&str, u32); 20] = [
    ("pws", 1),
    ("pw0", 1),
    ("pwx", 1),
    ("dlp", 1),
    ("dl2p", 517),
    ("pwmx", 1),
    ("pmx2", 517),
    ("pwmb", 517),
    ("px6s", 517),
    ("pwmo", 1),
    ("pm3n", 517),
    ("pwms", 1),
    ("pwma", 516),
    ("pmsq", 1),
    ("pm3", 516),
    ("pm3m", 516),
    ("pm3r", 517),
    ("pm5", 517),
    ("pm5s", 518),
    ("m5sp", 518),
];

fn read(v: &[u8], p: usize) -> u32 {
    u32::from_le_bytes(v[p..p + 4].try_into().unwrap())
}
fn float(v: &[u8], p: usize) -> f32 {
    f32::from_bits(read(v, p))
}
fn close(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() < 0.00001,
        "{actual} != {expected}"
    );
}
fn text_at(v: &[u8], p: usize, n: usize) -> &str {
    let b = &v[p..p + n];
    let end = b.iter().position(|&x| x == 0).expect("terminated string");
    assert!(b[end..].iter().all(|&x| x == 0));
    std::str::from_utf8(&b[..end]).unwrap()
}

// These decoders consume the entire stream; an appended CRC fails the test.
fn decode_pw0(bytes: &[u8], count: usize) -> Vec<u8> {
    let mut pixels = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let grey = bytes[at] >> 4;
        let run = if grey == 0 || grey == 15 {
            let value = u16::from_be_bytes([bytes[at], bytes[at + 1]]) & 0xfff;
            at += 2;
            usize::from(value)
        } else {
            let value = bytes[at] & 15;
            at += 1;
            usize::from(value)
        };
        assert!(run > 0);
        pixels.resize(pixels.len() + run, grey * 17);
    }
    assert_eq!(pixels.len(), count);
    pixels
}
fn decode_pws(bytes: &[u8], count: usize, aa: u8) -> Vec<u8> {
    let mut counts = vec![0u16; count];
    let mut at = 0;
    for _ in 0..aa {
        let mut pos = 0;
        while pos < count {
            let byte = bytes[at];
            at += 1;
            let run = usize::from(byte & 127);
            assert!((1..=125).contains(&run));
            assert!(pos + run <= count);
            if byte & 128 != 0 {
                for pixel in &mut counts[pos..pos + run] {
                    *pixel += 1;
                }
            }
            pos += run;
        }
    }
    assert_eq!(at, bytes.len());
    counts
        .into_iter()
        .map(|n| {
            if n == 0 {
                0
            } else {
                (n * (256 / u16::from(aa)) - 1) as u8
            }
        })
        .collect()
}
fn quantized(pixels: &[u8], pws: bool, aa: u8) -> Vec<u8> {
    pixels
        .iter()
        .map(|&p| {
            if !pws {
                return (p >> 4) * 17;
            }
            let n = (1..=u32::from(aa))
                .filter(|k| u32::from(p) > 255 * k / (u32::from(aa) + 1))
                .count();
            if n == 0 {
                0
            } else {
                (n * (256 / usize::from(aa)) - 1) as u8
            }
        })
        .collect()
}

#[test]
fn codecs_cover_empty_full_long_runs_every_grey_and_odd_rows() {
    let cases = [
        vec![],
        vec![0; 8197],
        vec![255; 8197],
        vec![81; 91],
        (0..=255).collect(),
        (0..=255).cycle().take(7 * 41).collect(),
    ];
    for pixels in cases {
        for aa in [1, 2, 4, 8, 16] {
            let job = NativeJob {
                resolution: [pixels.len() as u32, 1],
                anti_aliasing: aa,
                ..Default::default()
            };
            for pws in [false, true] {
                let bytes = encode(&job, &pixels, pws).unwrap();
                let decoded = if pws {
                    decode_pws(&bytes, pixels.len(), aa)
                } else {
                    decode_pw0(&bytes, pixels.len())
                };
                assert_eq!(decoded, quantized(&pixels, pws, aa));
                assert_eq!(
                    lit_count(&bytes, pixels.len() as u64, aa, pws).unwrap() as usize,
                    decoded.iter().filter(|&&p| p != 0).count()
                );
            }
        }
    }
    let job = NativeJob {
        resolution: [7, 41],
        anti_aliasing: 8,
        ..Default::default()
    };
    let pixels: Vec<_> = (0..=255).cycle().take(287).collect();
    assert_eq!(
        decode_pw0(&encode(&job, &pixels, false).unwrap(), 287),
        quantized(&pixels, false, 8)
    );
    assert_eq!(
        decode_pws(&encode(&job, &pixels, true).unwrap(), 287, 8),
        quantized(&pixels, true, 8)
    );
}

#[test]
fn exact_runs_thresholds_and_absence_of_checksums() {
    let mut job = NativeJob {
        resolution: [4096, 1],
        anti_aliasing: 1,
        ..Default::default()
    };
    assert_eq!(
        encode(&job, &vec![0; 4096], false).unwrap(),
        [0x0f, 0xff, 0, 1]
    );
    assert_eq!(
        encode(&job, &vec![255; 4096], false).unwrap(),
        [0xff, 0xff, 0xf0, 1]
    );
    job.resolution = [16, 1];
    assert_eq!(encode(&job, &[17; 16], false).unwrap(), [0x1f, 0x11]);
    job.resolution = [126, 1];
    assert_eq!(encode(&job, &[0; 126], true).unwrap(), [125, 1]);
    assert_eq!(encode(&job, &[255; 126], true).unwrap(), [253, 129]);
    job.resolution = [2, 1];
    assert_eq!(encode(&job, &[127, 128], true).unwrap(), [1, 129]);
    job.anti_aliasing = 8;
    for (plane, threshold) in [29u8, 57, 86, 114, 142, 171, 199, 227]
        .into_iter()
        .enumerate()
    {
        let bytes = encode(&job, &[threshold - 1, threshold], true).unwrap();
        let mut at = 0;
        for k in 0..8 {
            let expected: &[u8] = if k < plane {
                &[130]
            } else if k == plane {
                &[1, 129]
            } else {
                &[2]
            };
            assert_eq!(&bytes[at..at + expected.len()], expected);
            at += expected.len();
        }
        assert_eq!(at, bytes.len());
    }
}

fn fixture(extension: &str, advanced: bool) -> (NativeJob, Vec<Vec<u8>>) {
    let mut z = 0.0;
    let job = NativeJob {
        version: extension.into(),
        machine_name: "Sleptic test machine".into(),
        resolution: [7, 5],
        display_mm: [14.0, 5.0],
        machine_z_mm: 150.0,
        anti_aliasing: 8,
        bottom_layers: 1,
        transition_layers: 0,
        print_time_s: 1234.0,
        volume_ml: 1.25,
        weight_g: 1.5,
        cost: 2.75,
        currency: "$".into(),
        preview: Rgb {
            width: 2,
            height: 2,
            pixels: vec![[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 0]],
        },
        layers: (0..3)
            .map(|i| {
                let height = 0.05 + i as f32 * 0.02;
                z += height;
                NativeLayer {
                    z_mm: z,
                    height_mm: height,
                    exposure_s: if i == 0 { 20.0 } else { 2.0 + i as f32 },
                    wait_after_retract_s: 0.75,
                    light_pwm: 255,
                    is_bottom: i == 0,
                    lift: [
                        Stage {
                            distance_mm: 5.0 + i as f32,
                            speed_mm_min: 60.0 + i as f32 * 30.0,
                        },
                        Stage {
                            distance_mm: if advanced { 1.0 } else { 0.0 },
                            speed_mm_min: 240.0,
                        },
                    ],
                    retract: [
                        Stage {
                            distance_mm: 5.0,
                            speed_mm_min: 120.0,
                        },
                        Stage {
                            distance_mm: if advanced { 1.0 } else { 0.0 },
                            speed_mm_min: 90.0,
                        },
                    ],
                    ..Default::default()
                }
            })
            .collect(),
        ..Default::default()
    };
    let images = (0..3)
        .map(|i| {
            let mut p = vec![0; 35];
            p[0] = 255;
            p[6] = 85;
            p[28] = 170;
            p[34] = 255;
            p[8 + i] = 255;
            p[15 + i] = 128;
            p[22] = 1;
            p[23] = 15;
            p[24] = 16;
            p[25] = 29;
            p
        })
        .collect();
    (job, images)
}
fn encoded(writer: &dyn NativeWriter, job: &NativeJob, images: &[Vec<u8>]) -> Vec<EncodedLayer> {
    images
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let facts = LayerFacts::of(p, job.resolution[0]);
            EncodedLayer {
                bytes: writer.encode_layer(job, i, p, facts).unwrap(),
                facts,
            }
        })
        .collect()
}
fn named(bytes: &[u8], at: usize, name: &str, len: u32) {
    assert_eq!(text_at(bytes, at, 12), name);
    assert_eq!(read(bytes, at + 12), len, "{name}");
}

#[test]
fn every_profile_selects_its_measured_version_and_codec() {
    assert!(writer_for("aff", "photon").is_none());
    assert!(writer_for("aff", "unknown").is_none());
    assert!(writer_for("ctb", "pws").is_none());
    for (ext, version) in PROFILES {
        let (job, images) = fixture(ext, version >= 516);
        let writer = writer_for("aff", ext).unwrap();
        let layers = encoded(writer.as_ref(), &job, &images);
        assert_eq!(
            layers[0].bytes,
            encode(&job, &images[0], ext == "pws").unwrap()
        );
        let mut bytes = Vec::new();
        writer.write_file(&job, &layers, &mut bytes).unwrap();
        assert_eq!(read(&bytes, 12), version, "{ext}");
    }
}

#[test]
fn all_table_offsets_sizes_fields_and_image_counts() {
    for version in [1, 515, 516, 517, 518] {
        for with_preview in [false, true] {
            let (mut job, images) = fixture("test", version >= 516);
            if !with_preview {
                job.preview = Rgb::default();
            }
            let layers = encoded(&V1Writer, &job, &images);
            let mut b = Vec::new();
            write(&job, &layers, &mut b, version, false).unwrap();
            assert_eq!(text_at(&b, 0, 12), "ANYCUBIC");
            assert_eq!(read(&b, 12), version);
            let (mark, hlen, tables) = match version {
                1 => (48, 80, 4),
                515 => (48, 80, 5),
                516 => (52, 84, 8),
                517 => (56, 92, 9),
                _ => (64, 96, 11),
            };
            assert_eq!(read(&b, 16), tables);
            assert_eq!(read(&b, 20), mark as u32);
            let h = mark;
            named(&b, h, "HEADER", hlen);
            for (off, n) in [
                (16, 2000.0),
                (20, 0.07),
                (24, 3.0),
                (28, 0.75),
                (32, 20.0),
                (36, 1.0),
                (40, 6.0),
                (44, 1.5),
                (48, 2.0),
                (52, 1.25),
                (68, 1.5),
                (72, 2.75),
            ] {
                close(float(&b, h + off), n);
            }
            for (off, n) in [
                (56, 8),
                (60, 7),
                (64, 5),
                (80, 1),
                (84, 1234),
                (88, 0),
                (92, 0),
            ] {
                assert_eq!(read(&b, h + off), n);
            }
            assert_eq!(text_at(&b, h + 76, 4), "$");
            if version >= 516 {
                assert_eq!(read(&b, h + 96), 1);
            }
            if version >= 517 {
                assert_eq!(&b[h + 100..h + 108], [0; 8]);
            }
            if version >= 518 {
                assert_eq!(read(&b, h + 108), 0);
            }
            let mut next = h + 16 + hlen as usize;
            if version >= 517 {
                assert_eq!(read(&b, 24) as usize, next);
                assert_eq!(text_at(&b, next, 32), "Sleptic Slicer");
                assert_eq!(read(&b, next + 32), 164);
                assert_eq!(text_at(&b, next + 36, 32), env!("CARGO_PKG_VERSION"));
                assert_eq!(text_at(&b, next + 68, 64), std::env::consts::OS);
                next += 164;
            } else {
                assert_eq!(read(&b, 24), 0);
            }
            if version >= 515 {
                assert_eq!(read(&b, 32) as usize, next);
                assert_eq!(read(&b, next), 0);
                assert_eq!(read(&b, next + 4), 16);
                assert_eq!(
                    &b[next + 8..next + 24],
                    &[
                        31, 63, 95, 127, 159, 191, 223, 255, 255, 255, 255, 255, 255, 255, 255, 255
                    ]
                );
                assert_eq!(read(&b, next + 24), 0);
                next += 28;
            } else {
                assert_eq!(read(&b, 32), 0);
            }
            if with_preview {
                assert_eq!(read(&b, 28) as usize, next);
                check_preview_bytes(&b, next, false, &job.preview);
                next += 28 + 224 * 168 * 2;
            } else {
                assert_eq!(read(&b, 28), 0);
            }
            let l = next;
            assert_eq!(read(&b, 36) as usize, l);
            named(&b, l, "LAYERDEF", 100);
            assert_eq!(read(&b, l + 16), 3);
            next += 116;
            if version >= 516 {
                assert_eq!(read(&b, 40) as usize, next);
                named(&b, next, "EXTRA", 24);
                for (group, setting) in [job.layers[0], job.layers[1]].iter().enumerate() {
                    let p = next + 16 + group * 28;
                    assert_eq!(read(&b, p), 2);
                    for (off, n) in [
                        (4, setting.lift[0].distance_mm),
                        (8, setting.lift[0].speed_mm_min / 60.0),
                        (12, 1.5),
                        (16, 1.0),
                        (20, 4.0),
                        (24, 2.0),
                    ] {
                        close(float(&b, p + off), n);
                    }
                }
                next += 72;
                assert_eq!(read(&b, 44) as usize, next);
                let size = if version == 518 { 224 } else { 156 };
                named(&b, next, "MACHINE", size);
                assert_eq!(text_at(&b, next + 16, 96), job.machine_name);
                assert_eq!(text_at(&b, next + 112, 16), "pw0Img");
                assert_eq!(read(&b, next + 128), 16);
                assert_eq!(
                    read(&b, next + 132),
                    if version == 516 {
                        1
                    } else if version == 517 {
                        7
                    } else {
                        15
                    }
                );
                for (off, n) in [(136, 14.0), (140, 5.0), (144, 150.0)] {
                    close(float(&b, next + off), n);
                }
                assert_eq!(read(&b, next + 148), version);
                assert_eq!(read(&b, next + 152), 0x00634701);
                if version == 518 {
                    close(float(&b, next + 156), 2000.0);
                    close(float(&b, next + 160), 1000.0);
                    assert_eq!(&b[next + 164..next + 196], [0; 32]);
                    assert_eq!(read(&b, next + 196), 1);
                    assert_eq!(read(&b, next + 200), 0);
                    assert_eq!(read(&b, next + 204), 7 | (5 << 16));
                    assert_eq!(&b[next + 208..next + 224], [0; 16]);
                }
                next += size as usize;
            } else if version == 1 {
                assert_eq!(read(&b, 40), 0);
            }
            if version >= 517 {
                assert_eq!(read(&b, 52) as usize, next);
                named(&b, next, "MODEL", 48);
                for (off, n) in [
                    (16, -7.0),
                    (20, -2.5),
                    (24, 0.0),
                    (28, 7.0),
                    (32, 2.5),
                    (36, 0.21),
                    (40, 0.0),
                    (44, 0.0),
                ] {
                    close(float(&b, next + off), n);
                }
                next += 48;
            }
            let sub = next;
            if version == 518 {
                assert_eq!(read(&b, 56) as usize, next);
                named(&b, next, "SUBIMGS", 156);
                assert_eq!(read(&b, next + 16), 3);
                assert_eq!(read(&b, next + 20), 1);
                next += 156;
                if with_preview {
                    assert_eq!(read(&b, 60) as usize, next);
                    check_preview_bytes(&b, next, true, &job.preview);
                    next += 28 + 330 * 190 * 2;
                } else {
                    assert_eq!(read(&b, 60), 0);
                }
            }
            assert_eq!(
                read(&b, if version >= 516 { 48 } else { 44 }) as usize,
                next
            );
            if version == 515 {
                assert_eq!(read(&b, 40) as usize, next);
            }
            for (i, layer) in layers.iter().enumerate() {
                let p = l + 20 + i * 32;
                assert_eq!(read(&b, p) as usize, next);
                assert_eq!(read(&b, p + 4) as usize, layer.bytes.len());
                let setting = job.layers[i];
                for (off, n) in [
                    (8, setting.lift[0].distance_mm),
                    (12, setting.lift[0].speed_mm_min / 60.0),
                    (16, setting.exposure_s),
                    (20, setting.height_mm),
                ] {
                    close(float(&b, p + off), n);
                }
                let decoded = decode_pw0(&layer.bytes, 35);
                assert_eq!(
                    read(&b, p + 24) as usize,
                    decoded.iter().filter(|&&p| p != 0).count()
                );
                assert_eq!(read(&b, p + 28), 0);
                if version == 518 {
                    assert_eq!(
                        &b[sub + 24 + i * 44..sub + 36 + i * 44],
                        &b[p..p + 8]
                            .iter()
                            .chain(b[p + 24..p + 28].iter())
                            .copied()
                            .collect::<Vec<_>>()
                    );
                    assert_eq!(&b[sub + 36 + i * 44..sub + 68 + i * 44], [0; 32]);
                }
                assert_eq!(&b[next..next + layer.bytes.len()], layer.bytes);
                next += layer.bytes.len();
            }
            assert_eq!(next, b.len(), "no file-wide checksum or padding");
        }
    }
}
fn check_preview_bytes(b: &[u8], p: usize, second: bool, image: &Rgb) {
    let (w, h) = if second { (330, 190) } else { (224, 168) };
    named(
        b,
        p,
        if second { "PREVIEW2" } else { "PREVIEW" },
        28 + w * h * 2,
    );
    assert_eq!(read(b, p + 16), w);
    assert_eq!(read(b, p + 24), h);
    assert_eq!(read(b, p + 20), if second { 4293 } else { u32::from(b'x') });
    for y in 0..h {
        for x in 0..w {
            let [r, g, blue] =
                image.pixels[((y * image.height / h) * image.width + x * image.width / w) as usize];
            let expected =
                ((u16::from(r) >> 3) << 11) | ((u16::from(g) >> 2) << 5) | (u16::from(blue) >> 3);
            let at = p + 28 + ((y * w + x) * 2) as usize;
            assert_eq!(&b[at..at + 2], expected.to_le_bytes());
        }
    }
}

#[test]
fn model_bounds_use_pixel_edges_and_empty_jobs_have_no_model_extent() {
    let (mut job, _) = fixture("pm5s", true);
    job.preview = Rgb::default();
    let mut pixels = vec![0; 35];
    pixels[8] = 255; // (1, 1), away from every display edge.
    pixels[17] = 255; // (3, 2), asymmetric about the display centre.
    let layers = encoded(&V518Writer, &job, &vec![pixels; 3]);
    let mut b = Vec::new();
    V518Writer.write_file(&job, &layers, &mut b).unwrap();
    let model = read(&b, 52) as usize;
    for (offset, n) in [
        (16, -5.0),
        (20, -0.5),
        (24, 0.0),
        (28, 1.0),
        (32, 1.5),
        (36, 0.21),
    ] {
        close(float(&b, model + offset), n);
    }
    job.layers.clear();
    b.clear();
    V518Writer.write_file(&job, &[], &mut b).unwrap();
    let model = read(&b, 52) as usize;
    assert_eq!(&b[model + 16..model + 48], [0; 32]);
    let definitions = read(&b, 36) as usize;
    named(&b, definitions, "LAYERDEF", 4);
    assert_eq!(read(&b, definitions + 16), 0);
    assert_eq!(read(&b, 48) as usize, b.len());
}

#[test]
fn rejects_invalid_inputs_and_unsupported_settings_before_writing() {
    let (job, images) = fixture("pm5s", true);
    let layers = encoded(&V518Writer, &job, &images);
    let mut variants = Vec::new();
    let mut j = job.clone();
    j.resolution = [0, 5];
    variants.push(j);
    let mut j = job.clone();
    j.resolution = [65536, 5];
    variants.push(j);
    let mut j = job.clone();
    j.anti_aliasing = 0;
    variants.push(j);
    let mut j = job.clone();
    j.anti_aliasing = 3;
    variants.push(j);
    let mut j = job.clone();
    j.layers.pop();
    variants.push(j);
    let mut j = job.clone();
    j.preview.pixels.pop();
    variants.push(j);
    let mut j = job.clone();
    j.layers[0].light_pwm = 128;
    variants.push(j);
    let mut j = job.clone();
    j.layers[0].light_off_s = 1.0;
    variants.push(j);
    let mut j = job.clone();
    j.layers[0].wait_before_lift_s = 1.0;
    variants.push(j);
    let mut j = job.clone();
    j.layers[0].wait_after_lift_s = 1.0;
    variants.push(j);
    let mut j = job.clone();
    j.layers[2].wait_after_retract_s = 1.0;
    variants.push(j);
    let mut j = job.clone();
    j.layers[2].retract[0].speed_mm_min = 777.0;
    variants.push(j);
    let mut j = job.clone();
    j.layers[2].lift[1].distance_mm = 777.0;
    variants.push(j);
    for j in variants {
        let mut out = Vec::new();
        assert!(V518Writer.write_file(&j, &layers, &mut out).is_err());
        assert!(out.is_empty());
    }
    assert!(
        V1Writer
            .encode_layer(&job, 0, &[0; 3], LayerFacts::default())
            .is_err()
    );
    let mut broken = layers.clone();
    broken[0].bytes.push(0);
    assert!(
        V518Writer
            .write_file(&job, &broken, &mut Vec::new())
            .is_err()
    );
    for (bytes, pws) in [
        (&[0u8][..], false),
        (&[0, 0][..], false),
        (&[0x11][..], false),
        (&[126][..], true),
        (&[0][..], true),
    ] {
        assert!(lit_count(bytes, 35, 1, pws).is_err());
    }
    let mut bytes = Vec::new();
    string(&mut bytes, "a\u{e9}\0long", 5);
    assert_eq!(bytes, b"a??l\0");
}

// UVtoolsCmd 4.4.3 returns 1 for successful commands, including --help. Never
// treat that code alone as success: require the operation's output and then
// validate every property/image below. Full diagnostics stay in TEMP.
fn checker(exe: &str, args: &[&std::ffi::OsStr], log: &std::path::Path) -> String {
    let output = std::process::Command::new(exe).args(args).output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    std::fs::write(
        log,
        format!(
            "command: {exe:?} {args:?}\nstatus: {}\n{stdout}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ),
    )
    .unwrap();
    assert!(
        output.status.success() || output.status.code() == Some(1),
        "{}: {stdout}",
        log.display()
    );
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(stdout.contains("Done in "), "{stdout}");
    stdout
}
fn property<'a>(text: &'a str, key: &str) -> &'a str {
    text.lines()
        .find_map(|line| line.strip_prefix(&format!("{key}: ")))
        .unwrap_or_else(|| panic!("missing {key} in {text}"))
}
fn numeric_property(text: &str, key: &str, n: f32) {
    close(property(text, key).parse().unwrap(), n);
}
fn png_pixels(path: &std::path::Path) -> (u32, u32, png::ColorType, Vec<u8>) {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut bytes = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut bytes).unwrap();
    bytes.truncate(info.buffer_size());
    (info.width, info.height, info.color_type, bytes)
}

#[test]
#[ignore = "requires SLEPTIC_UVTOOLS_CMD; black-box acceptance for all 20 extensions and v515"]
fn uvtools_verification() {
    use std::{ffi::OsStr, fs};
    let exe = std::env::var("SLEPTIC_UVTOOLS_CMD").expect("set SLEPTIC_UVTOOLS_CMD");
    let temp = tempfile::Builder::new()
        .prefix("sleptic-anycubic-verify-")
        .tempdir()
        .unwrap()
        .keep();
    println!("UVtools verification artifacts: {}", temp.display());
    // No supplied profile selects v515, but its public writer is exercised
    // under an extension that the SPEC lists as supporting that version.
    for (extension, version) in PROFILES.into_iter().chain([("pwma", 515)]) {
        let label = format!("{extension}-v{version}");
        let (job, images) = fixture(extension, version >= 516);
        let writer: Box<dyn NativeWriter> = if version == 515 {
            Box::new(V515Writer)
        } else {
            writer_for("aff", extension).unwrap()
        };
        let layers = encoded(writer.as_ref(), &job, &images);
        let file = temp.join(format!("pattern-v{version}.{extension}"));
        let mut b = Vec::new();
        writer.write_file(&job, &layers, &mut b).unwrap();
        fs::write(&file, &b).unwrap();
        let props = checker(
            &exe,
            &[OsStr::new("print-properties"), file.as_os_str()],
            &temp.join(format!("{label}-properties.log")),
        );
        for (key, n) in [
            ("Version", version as f32),
            ("ResolutionX", 7.0),
            ("ResolutionY", 5.0),
            ("LayerCount", 3.0),
            ("AntiAliasing", 8.0),
            ("BottomLayerCount", 1.0),
            ("TransitionLayerCount", 0.0),
            ("BottomExposureTime", 20.0),
            ("ExposureTime", 3.0),
            ("WaitTimeBeforeCure", 0.75),
            ("LiftHeight", 6.0),
            ("LiftSpeed", 90.0),
            ("BottomLiftHeight", 5.0),
            ("BottomLiftSpeed", 60.0),
            ("RetractSpeed", 120.0),
            ("MaterialGrams", 1.5),
            ("MaterialCost", 2.75),
        ] {
            numeric_property(&props, key, n);
        }
        // Full decoding recalculates volume (and the top-level print time).
        // Partial mode preserves the serialized volume in HeaderSettings.
        let partial = checker(
            &exe,
            &[
                OsStr::new("print-properties"),
                file.as_os_str(),
                OsStr::new("--partial-mode"),
            ],
            &temp.join(format!("{label}-partial-properties.log")),
        );
        assert!(property(&partial, "HeaderSettings").contains("VolumeMl: 1.25,"));
        assert!(
            property(&partial, "HeaderSettings")
                .contains("PriceCurrencySymbol: $, PerLayerOverride: True,")
        );
        let mark = property(&partial, "FileMarkSettings");
        for (name, offset) in [
            ("HeaderAddress", Some(20)),
            ("SoftwareAddress", Some(24)),
            ("PreviewAddress", Some(28)),
            ("LayerImageColorTableAddress", Some(32)),
            ("LayerDefinitionAddress", Some(36)),
            ("ExtraAddress", Some(40)),
            ("MachineAddress", (version >= 516).then_some(44)),
            (
                "LayerImageAddress",
                Some(if version >= 516 { 48 } else { 44 }),
            ),
            ("ModelAddress", (version >= 517).then_some(52)),
            ("SubLayerDefinitionAddress", (version >= 518).then_some(56)),
            ("Preview2Address", (version >= 518).then_some(60)),
        ] {
            let prefix = format!("{name}: ");
            let actual: u32 = mark
                .split(", ")
                .find_map(|s| s.strip_prefix(&prefix))
                .unwrap()
                .parse()
                .unwrap();
            assert_eq!(
                actual,
                offset.map_or(0, |off| read(&b, off)),
                "{label} {name}"
            );
        }
        if version >= 516 {
            assert_eq!(property(&props, "MachineName"), job.machine_name);
            for (key, n) in [
                ("DisplayWidth", 14.0),
                ("DisplayHeight", 5.0),
                ("MachineZ", 150.0),
                ("LiftHeight2", 1.0),
                ("LiftSpeed2", 240.0),
                ("RetractSpeed2", 90.0),
                ("BottomLiftHeight2", 1.0),
                ("BottomLiftSpeed2", 240.0),
                ("BottomRetractSpeed", 120.0),
                ("BottomRetractSpeed2", 90.0),
            ] {
                numeric_property(&props, key, n);
            }
        }
        assert!(property(&props, "HeaderSettings").contains("PrintTime: 1234"));
        // Three layers means these three properties expose every layer record.
        for (i, key) in ["FirstLayer", "FirstNormalLayer", "LastLayer"]
            .into_iter()
            .enumerate()
        {
            let line = property(&props, key);
            let l = job.layers[i];
            for field in [
                format!("Index: {i},"),
                format!("ExposureTime: {}s,", l.exposure_s),
                format!("LiftHeight: {}mm,", l.lift[0].distance_mm),
                format!("LiftSpeed: {}mm/mim,", l.lift[0].speed_mm_min),
                format!("LayerHeight: {}mm,", (l.height_mm * 100.0).round() / 100.0),
                format!("PositionZ: {}mm,", (l.z_mm * 100.0).round() / 100.0),
                "WaitTimeBeforeCure: 0.75s,".into(),
                "RetractSpeed: 120mm/mim,".into(),
                "LightPWM: 255,".into(),
                format!(
                    "NonZeroPixelCount: {},",
                    quantized(&images[i], extension == "pws", 8)
                        .iter()
                        .filter(|&&p| p != 0)
                        .count()
                ),
            ] {
                assert!(
                    line.contains(&field),
                    "{extension}: missing {field} in {line}"
                );
            }
        }
        let dir = temp.join(&label);
        checker(
            &exe,
            &[
                OsStr::new("extract"),
                file.as_os_str(),
                dir.as_os_str(),
                OsStr::new("--content"),
                OsStr::new("Layers"),
            ],
            &temp.join(format!("{label}-layers.log")),
        );
        let mut pngs: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|s| s == "png"))
            .collect();
        pngs.sort();
        assert_eq!(pngs.len(), 3);
        for (i, path) in pngs.iter().enumerate() {
            let (w, h, color, pixels) = png_pixels(path);
            assert_eq!((w, h, color), (7, 5, png::ColorType::Grayscale));
            let expected = quantized(&images[i], extension == "pws", 8);
            assert_eq!(pixels, expected, "{extension}, layer {i}");
            let record = read(&b, 36) as usize + 20 + i * 32;
            let start = read(&b, record) as usize;
            let len = read(&b, record + 4) as usize;
            let decoded = if extension == "pws" {
                decode_pws(&b[start..start + len], 35, 8)
            } else {
                decode_pw0(&b[start..start + len], 35)
            };
            assert_eq!(decoded, pixels);
        }
        let thumbs = temp.join(format!("{label}-thumbnails"));
        checker(
            &exe,
            &[
                OsStr::new("extract"),
                file.as_os_str(),
                thumbs.as_os_str(),
                OsStr::new("--content"),
                OsStr::new("Thumbnails"),
            ],
            &temp.join(format!("{label}-thumbnails.log")),
        );
        for (i, (w, h)) in [(224, 168), (330, 190)].into_iter().enumerate() {
            // Older versions' second thumbnail is synthesized by UVtools.
            if i == 1 && version < 518 {
                continue;
            }
            let (actual_w, actual_h, color, pixels) =
                png_pixels(&thumbs.join(format!("Thumbnail{i}.png")));
            assert_eq!((actual_w, actual_h, color), (w, h, png::ColorType::Rgb));
            for (x, y, expected) in [
                (0, 0, [248, 0, 0]),
                (w - 1, 0, [0, 252, 0]),
                (0, h - 1, [0, 0, 248]),
                (w - 1, h - 1, [248, 252, 0]),
            ] {
                let p = ((y * w + x) * 3) as usize;
                assert_eq!(
                    &pixels[p..p + 3],
                    expected,
                    "{extension}, preview {i}, ({x},{y})"
                );
            }
        }
        println!(
            "PASS {extension}: v{version}, all 105 layer pixels, 3 distinct layer settings, globals, previews"
        );
    }
}
