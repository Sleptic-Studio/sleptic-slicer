// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
use super::*;
use crate::native::Stage;
use std::{fs, path::Path, process::Command};

fn job(w: u32, h: u32) -> NativeJob {
    NativeJob {
        machine_name: "HALOT-ONE".into(),
        resolution: [w, h],
        display_mm: [w as f32, h as f32],
        machine_z_mm: 180.0,
        anti_aliasing: 1,
        bottom_layers: 1,
        transition_layers: 1,
        print_time_s: 123.0,
        volume_ml: 1.5,
        weight_g: 1.8,
        cost: 0.25,
        preview: Rgb {
            width: 2,
            height: 2,
            pixels: vec![[255, 0, 0], [0, 255, 0], [0, 0, 255], [80, 120, 160]],
        },
        layers: (0..3)
            .map(|i| NativeLayer {
                z_mm: (i + 1) as f32 * 0.05,
                height_mm: 0.05,
                exposure_s: [30.0, 2.5, 3.5][i],
                light_off_s: (i + 1) as f32,
                wait_before_lift_s: 0.5 + i as f32,
                wait_after_lift_s: 0.75 + i as f32,
                wait_after_retract_s: 1.0 + i as f32,
                lift: [
                    Stage {
                        distance_mm: 4.0 + i as f32,
                        speed_mm_min: 60.0 + 60.0 * i as f32,
                    },
                    Stage {
                        distance_mm: 1.0,
                        speed_mm_min: 240.0,
                    },
                ],
                retract: [
                    Stage {
                        distance_mm: 4.0 + i as f32,
                        speed_mm_min: 180.0,
                    },
                    Stage {
                        distance_mm: 1.0,
                        speed_mm_min: 90.0,
                    },
                ],
                light_pwm: 230 + i as u8,
                is_bottom: i == 0,
            })
            .collect(),
        ..NativeJob::default()
    }
}
fn u32le(b: &[u8], p: usize) -> u32 {
    u32::from_le_bytes(b[p..p + 4].try_into().unwrap())
}
fn u32be(b: &[u8], p: usize) -> u32 {
    u32::from_be_bytes(b[p..p + 4].try_into().unwrap())
}
fn f32le(b: &[u8], p: usize) -> f32 {
    f32::from_bits(u32le(b, p))
}
fn header(b: &[u8]) -> usize {
    19 + u32be(b, 15) as usize
}

fn decode_lines(b: &[u8], w: usize, h: usize) -> Vec<u8> {
    let count = u32be(b, 0) as usize;
    assert_eq!(b.len(), 6 + count * 6);
    assert_eq!(&b[b.len() - 2..], b"\r\n");
    let mut image = vec![0; w * h];
    let mut previous = None;
    for line in b[4..4 + count * 6].as_chunks::<6>().0 {
        let bits = line[..5].iter().fold(0u64, |n, &b| (n << 8) | u64::from(b));
        let x = (bits & 16383) as usize;
        let y0 = (bits >> 27) as usize;
        let y1 = ((bits >> 14) & 8191) as usize;
        assert!(previous.is_none_or(|p| p < (x, y0)));
        previous = Some((x, y0));
        for y in y0..=y1 {
            image[y * w + x] = line[5];
        }
    }
    image
}
fn decode7(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < b.len() {
        let token = b[at];
        at += 1;
        let mut n = 1;
        if token & 128 != 0 {
            let first = b[at];
            at += 1;
            let (extra, mask) = if first & 128 == 0 {
                (0, 127)
            } else if first & 64 == 0 {
                (1, 63)
            } else if first & 32 == 0 {
                (2, 31)
            } else {
                (3, 15)
            };
            n = (first & mask) as usize;
            for _ in 0..extra {
                n = (n << 8) | b[at] as usize;
                at += 1;
            }
        }
        let g = token & 127;
        out.resize(out.len() + n, if g == 0 { 0 } else { g * 2 + 1 });
    }
    out
}
fn expand(g: u8) -> u8 {
    (g << 5) | (g << 2) | (g >> 1)
}
fn decode_pairs(b: &[u8], width: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < b.len() {
        let pair = b[at];
        at += 1;
        assert_eq!(pair & 0xc0, 0x80);
        let mut n = 0;
        while at < b.len() && b[at] & 128 == 0 {
            n = n * 128 + b[at] as usize;
            at += 1;
        }
        let row_left = width - out.len() % width;
        assert!((n + 1) * 2 <= row_left);
        for _ in 0..=n {
            out.extend_from_slice(&[expand(pair & 7), expand((pair >> 3) & 7)]);
        }
    }
    out
}
fn encoded(writer: &dyn NativeWriter, j: &NativeJob, image: &[u8]) -> Vec<EncodedLayer> {
    j.layers
        .iter()
        .enumerate()
        .map(|(i, _)| {
            let facts = LayerFacts::of(image, j.resolution[0]);
            EncodedLayer {
                bytes: writer.encode_layer(j, i, image, facts).unwrap(),
                facts,
            }
        })
        .collect()
}
fn file(writer: &dyn NativeWriter, j: &NativeJob, image: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    writer
        .write_file(j, &encoded(writer, j, image), &mut bytes)
        .unwrap();
    bytes
}

#[test]
fn codec_round_trips_and_coordinate_limits() {
    for (w, h) in [(1, 1), (17, 19), (1, 8192), (16384, 1)] {
        let j = job(w, h);
        for pixels in [
            vec![0; (w * h) as usize],
            vec![255; (w * h) as usize],
            (0..w * h).map(|i| i as u8).collect(),
        ] {
            let b = CxdlpV3Writer
                .encode_layer(&j, 0, &pixels, LayerFacts::default())
                .unwrap();
            assert_eq!(decode_lines(&b[4..], w as usize, h as usize), pixels);
            assert_eq!(
                decode7(&rle7(&pixels)),
                pixels
                    .iter()
                    .map(|p| if p >> 1 == 0 { 0 } else { (p >> 1) * 2 + 1 })
                    .collect::<Vec<_>>()
            );
        }
    }
    assert!(rle7(&[]).is_empty());
    assert!(pairs(&[], 2).is_empty());
    assert_eq!(decode_lines(&lines(&[], [0, 0]), 0, 0), Vec::<u8>::new());
    for width in [2, 258, 33000] {
        for pixels in [
            vec![255; width * 2],
            (0..width * 2).map(|i| i as u8).collect(),
        ] {
            assert_eq!(
                decode_pairs(&pairs(&pixels, width), width),
                pixels.iter().map(|p| expand(p >> 5)).collect::<Vec<_>>()
            );
        }
    }
    let mut j = job(3, 2);
    j.machine_name = "HALOT-X1".into();
    assert!(
        CxdlpV4Writer
            .encode_layer(&j, 0, &[0; 6], LayerFacts::default())
            .is_err()
    );
    j.machine_name = "HALOT-X1 Max".into();
    assert!(!pair_codec(&j));
    assert!(
        CxdlpV4Writer
            .encode_layer(&j, 0, &[0; 5], LayerFacts::default())
            .is_err()
    );
    assert!(
        CxdlpV3Writer
            .encode_layer(&job(16385, 1), 0, &[], LayerFacts::default())
            .is_err()
    );
}

#[test]
fn rle_run_prefixes_and_splitting() {
    for (n, expected) in [
        (1, vec![7]),
        (2, vec![135, 2]),
        (127, vec![135, 127]),
        (128, vec![135, 128, 128]),
        (16383, vec![135, 191, 255]),
        (16384, vec![135, 192, 64, 0]),
        (2097151, vec![135, 223, 255, 255]),
        (2097152, vec![135, 224, 32, 0, 0]),
        (268435455, vec![135, 239, 255, 255, 255]),
        (268435456, vec![135, 239, 255, 255, 255, 7]),
    ] {
        let mut b = Vec::new();
        run7(&mut b, 7, n);
        assert_eq!(b, expected);
        if n < 3000000 {
            assert_eq!(decode7(&b), vec![15; n]);
        }
    }
    assert_eq!(
        pairs(&[0, 255, 0, 255, 0, 255, 0, 255], 4),
        [184, 1, 184, 1]
    );
}

#[test]
fn external_area_ignores_holes_and_smaller_components() {
    let j = job(12, 10);
    let mut p = vec![0; 120];
    for y in 1..7 {
        for x in 1..8 {
            p[y * 12 + x] = 1;
        }
    }
    assert_eq!(area(&j, &p), 30000);
    for y in 2..6 {
        for x in 2..7 {
            p[y * 12 + x] = 0;
        }
    }
    p[9 * 12 + 11] = 255;
    assert_eq!(area(&j, &p), 30000);
    assert_eq!(area(&j, &[0; 120]), 0);
    let p = (0..120)
        .map(|i| if i % 12 == i / 12 { 255 } else { 0 })
        .collect::<Vec<_>>();
    assert_eq!(area(&j, &p), 0);
}

#[test]
fn identity_headers_boundaries_settings_and_checksums() {
    for version in ["v2", "", "v4"] {
        let writer = writer_for("cxdlp", version).unwrap();
        let j = job(17, 19);
        let bytes = file(writer.as_ref(), &j, &vec![255; 17 * 19]);
        let v = if version == "v2" {
            2
        } else if version.is_empty() {
            3
        } else {
            4
        };
        assert_eq!(
            &bytes[..15],
            &[
                0, 0, 0, 9, b'C', b'X', b'S', b'W', b'3', b'D', b'V', b'2', 0, 0, v
            ]
        );
        assert_eq!(
            u32be(&bytes, bytes.len() - 4),
            checksum(&bytes[..bytes.len() - 4], v as u16)
        );
        let mut bad = bytes.clone();
        bad[50] ^= 1;
        assert_ne!(
            u32be(&bad, bad.len() - 4),
            checksum(&bad[..bad.len() - 4], v as u16)
        );
        let h = header(&bytes);
        if v < 4 {
            assert_eq!(&bytes[h..h + 6], &[0, 3, 0, 17, 0, 19]);
            assert_eq!(&bytes[h + 6..h + 70], &[0; 64]);
            let mut p = h + 70;
            for n in [116 * 116 * 2, 290 * 290 * 2, 290 * 290 * 2] {
                assert_eq!(&bytes[p + n..p + n + 2], b"\r\n");
                p += n + 2;
            }
            for text in ["17", "19", "0.05"] {
                let n = u32be(&bytes, p) as usize;
                p += 4;
                assert_eq!(
                    bytes[p..p + n],
                    text.encode_utf16()
                        .flat_map(u16::to_be_bytes)
                        .collect::<Vec<_>>()
                );
                p += n;
            }
            // The normal settings come from layer 2, after the bottom and
            // transition layers (R290, from review: layer 1 is a transition layer).
            let expected: [u16; 11] = [35, 3, 30, 1, 5, 1, 7, 3, 3, 230, 232];
            assert_eq!(
                bytes[p..p + 22],
                expected
                    .into_iter()
                    .flat_map(u16::to_be_bytes)
                    .collect::<Vec<_>>()
            );
            p += 22;
            for _ in 0..3 {
                assert_eq!(u32be(&bytes, p), 288000);
                p += 4;
            }
            assert_eq!(&bytes[p..p + 2], b"\r\n");
            p += 2;
            if v == 3 {
                for s in ["Sleptic\0", "\0"] {
                    let n = u32be(&bytes, p) as usize;
                    p += 4;
                    assert_eq!(&bytes[p..p + n], s.as_bytes());
                    p += n;
                }
                assert_eq!(u32le(&bytes, p + 1), 600);
                assert_eq!(u32le(&bytes, p + 5), 300000);
                assert_eq!(&bytes[p + 20..p + 22], b"\r\n");
                p += 22;
            }
            for _ in 0..3 {
                assert_eq!(u32be(&bytes, p), 288000);
                p += 4;
                let size = 6 + u32be(&bytes, p) as usize * 6;
                assert_eq!(decode_lines(&bytes[p..p + size], 17, 19), vec![255; 323]);
                p += size;
            }
            assert_eq!(&bytes[p..p + 13], b"\0\0\0\x09CXSW3DV2\0");
            assert_eq!(p + 17, bytes.len());
        } else {
            assert_eq!(&bytes[h..h + 4], &[17, 0, 19, 0]);
            assert_eq!(f32le(&bytes, h + 4), 17.0);
            assert_eq!(f32le(&bytes, h + 20), 0.05);
            assert_eq!(u32le(&bytes, h + 36), 3);
            assert_eq!(u32le(&bytes, h + 56), 68);
            assert_eq!(u32le(&bytes, h + 76), 76);
            let mut next = h + 80;
            for (slot, size) in [(28, 120), (40, 300)] {
                assert_eq!(u32le(&bytes, h + slot) as usize, next);
                assert_eq!(u32le(&bytes, next), size);
                assert_eq!(u32le(&bytes, next + 4), size);
                assert_eq!(u32le(&bytes, next + 8) as usize, next + 32);
                let end = next + 32 + u32le(&bytes, next + 12) as usize;
                assert_eq!(
                    decode_preview(&bytes[next + 32..end]).len(),
                    size as usize * size as usize
                );
                next = end;
            }
            assert_eq!(u32le(&bytes, h + 52) as usize, next);
            for (i, expected) in [5.0, 60.0, 7.0, 180.0, 180.0, 1.5, 1.8, 0.25, 1.0, 3.0]
                .into_iter()
                .enumerate()
            {
                assert_eq!(f32le(&bytes, next + i * 4), expected);
            }
            assert_eq!(u32le(&bytes, next + 40), 1);
            assert_eq!(f32le(&bytes, next + 44), 3.5);
            assert_eq!(f32le(&bytes, next + 48), 30.0);
            assert_eq!(&bytes[next + 52..next + 68], &[0; 16]);
            next += 68;
            assert_eq!(u32le(&bytes, h + 72) as usize, next);
            assert_eq!(u32le(&bytes, next + 28), 1);
            assert!(u32le(&bytes, next + 32) > 29000000);
            for (i, expected) in [1.0, 240.0, 1.0, 240.0, 1.0, 90.0, 2.75]
                .into_iter()
                .enumerate()
            {
                assert_eq!(f32le(&bytes, next + i * 4), expected);
            }
            assert_eq!(u32le(&bytes, next + 36), 1);
            assert_eq!(u32le(&bytes, next + 40), 0);
            for (i, expected) in [3.0, 2.5, 3.5, 30.0, 2.75].into_iter().enumerate() {
                assert_eq!(f32le(&bytes, next + 44 + i * 4), expected);
            }
            assert_eq!(u32le(&bytes, next + 64), 1);
            assert_eq!(&bytes[next + 68..next + 76], &[0; 8]);
            next += 76;
            assert_eq!(u32le(&bytes, h + 32) as usize, next);
            let table = next;
            next += 120;
            for (i, l) in j.layers.iter().enumerate() {
                let p = table + i * 40;
                assert_eq!(f32le(&bytes, p), l.z_mm);
                assert_eq!(f32le(&bytes, p + 4), l.exposure_s);
                assert_eq!(f32le(&bytes, p + 8), l.light_off_s);
                assert_eq!(u32le(&bytes, p + 12) as usize, next);
                assert_eq!(u32le(&bytes, p + 28), 288000);
                assert_eq!(
                    f32le(&bytes, next),
                    l.lift[0].distance_mm + l.lift[1].distance_mm
                );
                assert_eq!(f32le(&bytes, next + 40), f32::from(l.light_pwm));
                let expected = [
                    l.lift[0].distance_mm + l.lift[1].distance_mm,
                    l.lift[0].speed_mm_min,
                    l.lift[1].distance_mm,
                    l.lift[1].speed_mm_min,
                    l.retract[0].speed_mm_min,
                    l.retract[1].distance_mm,
                    l.retract[1].speed_mm_min,
                    l.wait_before_lift_s,
                    l.wait_after_lift_s,
                    l.wait_after_retract_s,
                    f32::from(l.light_pwm),
                ];
                for (k, v) in expected.into_iter().enumerate() {
                    assert_eq!(f32le(&bytes, next + k * 4), v);
                }
                let end = next + u32le(&bytes, p + 16) as usize;
                assert_eq!(decode7(&bytes[next + 44..end]), vec![255; 323]);
                next = end;
            }
            assert_eq!(next + 4, bytes.len());
        }
    }
    assert!(writer_for("other", "").is_none());
    assert!(writer_for("cxdlp", "v5").is_none());
    assert_eq!(checksum(b"123456789", 3), 0x2dfd2d88);
    assert_eq!(checksum(b"123456789", 2), 49);
}

#[test]
fn pair_files_and_selection_use_only_specified_machine_identifiers() {
    for machine in ["HALOT-X1", "R009"] {
        let mut j = job(258, 3);
        j.machine_name = machine.into();
        let image = (0..258 * 3).map(|p| p as u8).collect::<Vec<_>>();
        let bytes = file(&CxdlpV4Writer, &j, &image);
        let table = u32le(&bytes, header(&bytes) + 32) as usize;
        for i in 0..3 {
            let a = u32le(&bytes, table + i * 40 + 12) as usize;
            let n = u32le(&bytes, table + i * 40 + 16) as usize;
            assert_eq!(
                decode_pairs(&bytes[a + 44..a + n], 258),
                image.iter().map(|p| expand(p >> 5)).collect::<Vec<_>>()
            );
        }
    }
    let mut j = job(15120, 6230);
    assert!(pair_codec(&j));
    j.resolution = [258, 3];
    for name in ["HALOT-X1 Max", "HALOT-X1 Neo", "HALOT-MAGE"] {
        j.machine_name = name.into();
        assert!(!pair_codec(&j));
    }
}

#[test]
fn invalid_jobs_are_rejected_before_writing() {
    let baseline = job(2, 2);
    let encoded = encoded(&CxdlpV4Writer, &baseline, &[0; 4]);
    let mut cases = Vec::new();
    let mut j = baseline.clone();
    j.layers.clear();
    cases.push(j);
    let mut j = baseline.clone();
    j.layers[0].exposure_s = f32::NAN;
    cases.push(j);
    let mut j = baseline.clone();
    j.machine_name = "bad\0name".into();
    cases.push(j);
    let mut j = baseline.clone();
    j.machine_name = "\u{e9}".into();
    cases.push(j);
    let mut j = baseline.clone();
    j.preview.pixels.clear();
    cases.push(j);
    let mut j = baseline.clone();
    j.display_mm[0] = 0.0;
    cases.push(j);
    let mut j = baseline.clone();
    j.bottom_layers = 4;
    cases.push(j);
    for j in cases {
        let mut out = Vec::new();
        assert!(CxdlpV4Writer.write_file(&j, &encoded, &mut out).is_err());
        assert!(out.is_empty());
    }
    let mut j = baseline.clone();
    j.layers = vec![baseline.layers[0]; 65536];
    let mut out = Vec::new();
    assert!(
        CxdlpV3Writer
            .write_file(&j, &vec![EncodedLayer::default(); 65536], &mut out)
            .is_err()
    );
    assert!(out.is_empty());
    assert_eq!(rounded(2.5), 3);
    assert_eq!(rounded(70000.0), 65535);
    assert_eq!(lift(0.0), 5.0);
}

fn decode_preview(bytes: &[u8]) -> Vec<u16> {
    let mut out = Vec::new();
    let mut words = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| u16::from_le_bytes(*b));
    while let Some(color) = words.next() {
        let n = if color & 32 != 0 {
            (words.next().unwrap() & 4095) as usize + 1
        } else {
            1
        };
        out.resize(out.len() + n, color & !32);
    }
    out
}

#[test]
fn preview_quantization_and_long_runs() {
    let j = job(2, 2);
    let b = preview(&j.preview, 2, 2, false);
    assert_eq!(b, [0xf8, 0, 7, 0xe0, 0, 31, 0x53, 0xd4]);
    let b = preview(&j.preview, 2, 2, true);
    assert_eq!(decode_preview(&b), [0xf800, 0x7c0, 31, 0x53d4]);
    let solid = Rgb {
        width: 1,
        height: 1,
        pixels: vec![[255; 3]],
    };
    assert_eq!(
        decode_preview(&preview(&solid, 8191, 1, true)),
        vec![0xffdf; 8191]
    );
}

fn run(cmd: &Path, args: &[&std::ffi::OsStr]) -> String {
    eprintln!(
        "COMMAND: {} {}",
        cmd.display(),
        args.iter()
            .map(|s| s.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ")
    );
    let result = Command::new(cmd).args(args).output().unwrap();
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    eprintln!("RESULT: {}", result.status);
    // The installed CLI returns 1 even after successfully printing properties.
    // Content assertions below, rather than that exit code alone, prove success.
    assert!(
        matches!(result.status.code(), Some(0 | 1)) && !output.contains("Exception"),
        "{output}"
    );
    output
}

fn property<'a>(text: &'a str, name: &str) -> &'a str {
    text.lines()
        .filter_map(|line| line.split_once(": "))
        .filter(|(key, _)| *key == name)
        .map(|(_, value)| value.trim())
        .next_back()
        .unwrap_or_else(|| panic!("missing {name}"))
}

fn settings(text: &str, expected: &[(&str, f32)]) {
    for &(key, value) in expected {
        let actual: f32 = property(text, key).parse().unwrap();
        assert!(
            (actual - value).abs() < 0.00001,
            "{key}: expected {value}, got {actual}"
        );
    }
}

fn check_properties(text: &str, j: &NativeJob, modern: bool) {
    assert_eq!(property(text, "MachineName"), j.machine_name);
    assert_eq!(property(text, "HaveThumbnails"), "True");
    settings(
        text,
        &[
            ("ResolutionX", 260.0),
            ("ResolutionY", 129.0),
            ("LayerCount", 3.0),
            ("LayerHeight", 0.05),
            ("BottomLayerCount", 1.0),
            ("BottomExposureTime", 30.0),
            ("ExposureTime", 3.5),
            ("BottomLiftSpeed", 60.0),
            ("LiftSpeed", 180.0),
            ("RetractSpeed", 180.0),
            ("BottomLightPWM", 230.0),
            ("LightPWM", 232.0),
            ("WaitTimeBeforeCure", 3.0),
            ("ThumbnailsCount", if modern { 2.0 } else { 3.0 }),
        ],
    );
    if modern {
        settings(
            text,
            &[
                ("BottomLiftHeight", 4.0),
                ("LiftHeight", 6.0),
                ("BottomLiftHeight2", 1.0),
                ("LiftHeight2", 1.0),
                ("BottomLiftSpeed2", 240.0),
                ("LiftSpeed2", 240.0),
                ("RetractHeight2", 1.0),
                ("RetractSpeed2", 90.0),
                ("WaitTimeAfterCure", 2.5),
                ("WaitTimeAfterLift", 2.75),
                ("TransitionLayerCount", 1.0),
                ("MachineZ", 180.0),
            ],
        );
    } else {
        settings(text, &[("BottomLiftHeight", 5.0), ("LiftHeight", 7.0)]);
    }
}

fn check_layer_properties(text: &str, j: &NativeJob, modern: bool) {
    let sections: Vec<_> = text.split("# Layer: ").skip(1).collect();
    assert_eq!(sections.len(), 3);
    for (i, section) in sections.iter().enumerate() {
        // The legacy file has only bottom and normal settings: every
        // non-bottom layer reads the normal ones, from after the transition
        // band (layer 2 here; R290, from review).
        let l = j.layers[if modern { i } else if i == 0 { 0 } else { 2 }];
        settings(
            section,
            &[
                ("PositionZ", j.layers[i].z_mm),
                ("LayerHeight", 0.05),
                ("ExposureTime", l.exposure_s),
                ("LightPWM", f32::from(l.light_pwm)),
                ("LiftSpeed", l.lift[0].speed_mm_min),
                ("RetractSpeed", l.retract[0].speed_mm_min),
            ],
        );
        if modern {
            settings(
                section,
                &[
                    ("LightOffDelay", l.light_off_s),
                    ("LiftHeight", l.lift[0].distance_mm),
                    ("LiftHeight2", l.lift[1].distance_mm),
                    ("LiftSpeed2", l.lift[1].speed_mm_min),
                    ("RetractHeight2", l.retract[1].distance_mm),
                    ("RetractSpeed2", l.retract[1].speed_mm_min),
                    ("WaitTimeAfterCure", l.wait_before_lift_s),
                    ("WaitTimeAfterLift", l.wait_after_lift_s),
                    ("WaitTimeBeforeCure", l.wait_after_retract_s),
                ],
            );
        } else {
            settings(
                section,
                &[
                    ("LiftHeight", l.lift[0].distance_mm + l.lift[1].distance_mm),
                    ("WaitTimeBeforeCure", 3.0),
                    ("LightOffDelay", 0.0),
                ],
            );
        }
    }
}

/// Black-box verification is opt-in because UVtools is not a build dependency.
#[test]
#[ignore]
fn uvtools_all_versions() {
    let cmd = std::env::var_os("SLEPTIC_UVTOOLS_CMD").expect("set SLEPTIC_UVTOOLS_CMD");
    let cmd = Path::new(&cmd);
    let dir = tempfile::Builder::new()
        .prefix("sleptic-cxdlp-")
        .tempdir()
        .unwrap();
    let dir = dir.keep();
    eprintln!("SCRATCH: {}", dir.display());
    // UVtools 4.4.3 reads v4 images as seven-bit RLE even for HALOT-X1/R009.
    // Pair encoding therefore has independent codec tests, not a false claim
    // that this older black-box checker can verify it.
    for (name, version) in [("v2", "v2"), ("v3", ""), ("v4", "v4")] {
        let j = job(260, 129);
        let mut image = vec![0u8; 260 * 129];
        // An L, every gray value, asymmetric corners, and runs across rows.
        for y in 3..40 {
            for x in 5..12 {
                image[y * 260 + x] = 255;
            }
        }
        for x in 5..90 {
            image[39 * 260 + x] = 255;
        }
        for g in 0..256 {
            image[60 * 260 + g] = g as u8;
        }
        image[65 * 260..65 * 260 + 16384].fill(127);
        image[0] = 255;
        image[259] = 65;
        image[128 * 260] = 129;
        image[129 * 260 - 1] = 193;
        let writer = writer_for("cxdlp", version).unwrap();
        let path = dir.join(format!(
            "{name}.{}",
            if version == "v4" { "cxdlpv4" } else { "cxdlp" }
        ));
        fs::write(&path, file(writer.as_ref(), &j, &image)).unwrap();
        let props = run(
            cmd,
            &[
                "print-properties".as_ref(),
                path.as_os_str(),
                "--all".as_ref(),
            ],
        );
        fs::write(dir.join(format!("{name}-properties.txt")), &props).unwrap();
        check_properties(&props, &j, version == "v4");
        if name == "v3" {
            settings(
                &props,
                &[
                    ("DistortionCompensationThickness", 600.0),
                    ("DistortionCompensationFocalLength", 300000.0),
                    ("ZPenetrationCompensationLevel", 1000.0),
                ],
            );
            assert_eq!(property(&props, "SoftwareName"), "Sleptic");
        }
        let layer_props = run(
            cmd,
            &[
                "print-properties".as_ref(),
                path.as_os_str(),
                "--range".as_ref(),
                "0:2".as_ref(),
            ],
        );
        fs::write(dir.join(format!("{name}-layers.txt")), &layer_props).unwrap();
        check_layer_properties(&layer_props, &j, version == "v4");
        let folder = dir.join(name);
        run(
            cmd,
            &["extract".as_ref(), path.as_os_str(), folder.as_os_str()],
        );
        let mut pngs = fs::read_dir(&folder)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|s| s == "png"))
            .collect::<Vec<_>>();
        pngs.sort();
        let expected = image
            .iter()
            .map(|&p| {
                if version == "v4" {
                    if p >> 1 == 0 { 0 } else { (p >> 1) * 2 + 1 }
                } else {
                    p
                }
            })
            .collect::<Vec<_>>();
        let mut count = 0;
        for png in pngs {
            let decoder = png::Decoder::new(std::io::BufReader::new(fs::File::open(&png).unwrap()));
            let mut reader = decoder.read_info().unwrap();
            if reader.info().width != 260 || reader.info().height != 129 {
                continue;
            }
            let mut data = vec![0; reader.output_buffer_size().unwrap()];
            let info = reader.next_frame(&mut data).unwrap();
            assert_eq!(info.color_type, png::ColorType::Grayscale);
            assert_eq!(&data[..info.buffer_size()], expected, "{}", png.display());
            count += 1;
        }
        assert_eq!(count, 3);
        let mut bad = fs::read(&path).unwrap();
        let h = header(&bad);
        bad[h + if version == "v4" { 48 } else { 6 }] ^= 1;
        let bad_path = dir.join(format!(
            "bad-{}",
            path.file_name().unwrap().to_string_lossy()
        ));
        fs::write(&bad_path, bad).unwrap();
        let args = ["print-properties".as_ref(), bad_path.as_os_str()];
        eprintln!(
            "COMMAND: {} print-properties {}",
            cmd.display(),
            bad_path.display()
        );
        let result = Command::new(cmd).args(args).output().unwrap();
        let output = format!(
            "{}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(output.contains("Checksum fails"), "{output}");
        fs::write(dir.join(format!("{name}-checksum-rejection.txt")), output).unwrap();
        eprintln!(
            "RESULT: checksum mutation rejected; 3 layer rasters and settings matched ({name})"
        );
    }
    // Retain logs and generated fixtures for an independent review after running.
    eprintln!("RETAINED: {}", dir.display());
}

/// R290, from review: these files have one layer height, so a job on
/// variable layers is refused instead of printing on the wrong grid.
#[test]
fn variable_layers_are_refused() {
    for version in ["", "v4"] {
        let writer = crate::native::writer_for("cxdlp", version).unwrap();
        let mut j = job(8, 4);
        j.layers[2].height_mm = 0.02;
        j.layers[2].z_mm = 0.12;
        let image = vec![0u8; 32];
        let layers = encoded(writer.as_ref(), &j, &image);
        let mut out = Vec::new();
        let error = writer.write_file(&j, &layers, &mut out).unwrap_err();
        assert!(error.to_string().contains("one layer height"), "{error}");
    }
}
