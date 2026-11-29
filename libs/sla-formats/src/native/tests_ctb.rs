// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
use super::*;
use crate::native::{Stage, ctb_fips::tests::decrypt};

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}
fn f32_at(b: &[u8], at: usize) -> f32 {
    f32::from_bits(u32_at(b, at))
}

fn gray_runs(bytes: &[u8]) -> Vec<(u8, usize)> {
    let mut result = Vec::new();
    let mut cursor = 0;
    while cursor < bytes.len() {
        let color = bytes[cursor];
        cursor += 1;
        let count = if color & 128 == 0 {
            1
        } else {
            let prefix = bytes[cursor];
            cursor += 1;
            let (extra, mask) = match prefix {
                0..=127 => (0, 0x7f),
                128..=191 => (1, 0x3f),
                192..=223 => (2, 0x1f),
                224..=239 => (3, 0x0f),
                _ => panic!("invalid run prefix"),
            };
            let mut count = (prefix & mask) as usize;
            for _ in 0..extra {
                count = count * 256 + bytes[cursor] as usize;
                cursor += 1;
            }
            assert!(count > 1);
            count
        };
        let gray = color & 127;
        result.push((if gray == 0 { 0 } else { gray * 2 + 1 }, count));
    }
    result
}
fn gray_decode(bytes: &[u8]) -> Vec<u8> {
    gray_runs(bytes)
        .into_iter()
        .flat_map(|(g, n)| std::iter::repeat_n(g, n))
        .collect()
}
fn binary_decode(bytes: &[u8]) -> Vec<u8> {
    bytes
        .iter()
        .flat_map(|&b| {
            let n = b & 127;
            assert!((1..=125).contains(&n));
            std::iter::repeat_n(u8::from(b & 128 != 0), n as usize)
        })
        .collect()
}
fn preview_decode(bytes: &[u8]) -> Vec<[u8; 3]> {
    let mut out = Vec::new();
    let mut cursor = 0;
    while cursor < bytes.len() {
        let word = u16::from_le_bytes(bytes[cursor..cursor + 2].try_into().unwrap());
        cursor += 2;
        let count = if word & 32 == 0 {
            1
        } else {
            let repeat = u16::from_le_bytes(bytes[cursor..cursor + 2].try_into().unwrap());
            cursor += 2;
            assert_eq!(repeat & 0xf000, 0x3000);
            let n = (repeat & 4095) as usize + 1;
            assert!((2..=4095).contains(&n));
            n
        };
        let rgb = [
            ((word >> 11) & 31) as u8 * 8,
            ((word >> 6) & 31) as u8 * 8,
            (word & 31) as u8 * 8,
        ];
        out.extend(std::iter::repeat_n(rgb, count));
    }
    out
}

#[test]
fn grayscale_roundtrips_all_levels_empty_full_and_odd_width() {
    for pixels in [
        vec![],
        vec![0; 39],
        vec![255; 39],
        (0..=255).collect(),
        (0..91).map(|n| ((n * 73) % 256) as u8).collect(),
    ] {
        let expected: Vec<_> = pixels
            .iter()
            .map(|&p| if p < 2 { 0 } else { p | 1 })
            .collect();
        assert_eq!(gray_decode(&gray_rle(&pixels)), expected);
    }
    // Each count prefix boundary, plus a run beyond the format maximum,
    // is verified without allocating hundreds of millions of pixels.
    for n in [
        1,
        2,
        127,
        128,
        0x3fff,
        0x4000,
        0x1fffff,
        0x200000,
        MAX_RUN,
        MAX_RUN + 129,
    ] {
        let mut encoded = Vec::new();
        emit_gray(&mut encoded, 63, n);
        let runs = gray_runs(&encoded);
        assert_eq!(runs.iter().map(|r| r.1).sum::<usize>(), n);
        assert!(runs.iter().all(|&(g, count)| g == 127 && count <= MAX_RUN));
    }
    for n in [127, 128, 0x3fff, 0x4000, 0x200001] {
        assert_eq!(gray_decode(&gray_rle(&vec![255; n])), vec![255; n]);
    }
}

#[test]
fn photon_planes_quantize_all_grays_and_split_long_runs() {
    let pixels: Vec<_> = (0..=255).cycle().take(13 * 41).collect();
    for a in 1..=16 {
        let mut sum = vec![0_u16; pixels.len()];
        for plane in 0..a {
            let decoded = binary_decode(&photon_rle(&pixels, a, plane));
            assert_eq!(decoded.len(), pixels.len());
            for (count, on) in sum.iter_mut().zip(decoded) {
                *count += u16::from(on);
            }
        }
        for (&gray, &count) in pixels.iter().zip(&sum) {
            let expected = if a == 1 {
                u16::from(gray >= 127)
            } else {
                (0..a)
                    .filter(|&p| u16::from(gray) >= ((256 / a * p + 255) % 256) as u16)
                    .count() as u16
            };
            assert_eq!(count, expected);
        }
        for color in [0, 255] {
            for plane in 0..a {
                assert_eq!(
                    binary_decode(&photon_rle(&vec![color; 377], a, plane)).len(),
                    377
                );
            }
        }
        assert!(photon_rle(&[], a, 0).is_empty());
    }
    assert_eq!(photon_rle(&[0, 126, 127, 254, 255], 2, 0), vec![4, 129]);
    assert_eq!(photon_rle(&[0, 126, 127, 254, 255], 2, 1), vec![2, 131]);
}

#[test]
fn preview_rgb15_run_limits_and_top_down_resize() {
    let input = Rgb {
        width: 3,
        height: 2,
        pixels: vec![
            [255, 0, 0],
            [0, 255, 0],
            [0, 0, 255],
            [91, 131, 201],
            [0; 3],
            [255; 3],
        ],
    };
    let decoded = preview_decode(&preview(&input, 9, 4).unwrap());
    for y in 0..4 {
        for x in 0..9 {
            assert_eq!(
                decoded[y * 9 + x],
                input.pixels[(y / 2) * 3 + x / 3].map(|v| v & 248)
            );
        }
    }
    for n in [1, 2, 4094, 4095, 4096, 120000] {
        assert_eq!(
            preview_decode(&preview(&Rgb::default(), n, 1).unwrap()),
            vec![[0; 3]; n as usize]
        );
    }
}

#[test]
fn xor_uses_layer_index_and_handles_partial_words() {
    for n in 0..19 {
        let original: Vec<_> = (0..n).collect();
        let mut encoded = original.clone();
        xor(&mut encoded, 0x12345678, 7);
        let step = (0x12345678_u64 * 0x2d83cdac + 0xd8a83423) & 0xffffffff;
        let initial = (((7_u64 * 0x1e1530cd + 0xec3d47cd) & 0xffffffff) * step) & 0xffffffff;
        for (j, &byte) in encoded.iter().enumerate() {
            let word = (initial + (j / 4) as u64 * step) & 0xffffffff;
            assert_eq!(byte, original[j] ^ (word >> ((j % 4) * 8)) as u8);
        }
        xor(&mut encoded, 0x12345678, 7);
        assert_eq!(encoded, original);
        xor(&mut encoded, 0, 7);
        assert_eq!(encoded, original);
    }
}

fn process(values: [f32; 13], bottom: bool) -> NativeLayer {
    let [e, d, l1, l2, v1, v2, r2, u1, u2, wb, wc, wl, pwm] = values;
    NativeLayer {
        z_mm: 0.05,
        height_mm: 0.05,
        exposure_s: e,
        light_off_s: d,
        wait_after_retract_s: wb,
        wait_before_lift_s: wc,
        wait_after_lift_s: wl,
        lift: [
            Stage {
                distance_mm: l1,
                speed_mm_min: v1,
            },
            Stage {
                distance_mm: l2,
                speed_mm_min: v2,
            },
        ],
        retract: [
            Stage {
                distance_mm: l1 + l2 - r2,
                speed_mm_min: u1,
            },
            Stage {
                distance_mm: r2,
                speed_mm_min: u2,
            },
        ],
        light_pwm: pwm as u8,
        is_bottom: bottom,
    }
}
fn fixture(kind: Kind, gk: bool) -> (NativeJob, Vec<Vec<u8>>) {
    let normal = process(
        [
            2., 0.75, 4., 1., 60., 90., 1.5, 120., 180., 0.5, 0.25, 0.75, 220.,
        ],
        false,
    );
    let bottom = process(
        [
            20., 1.25, 5., 2., 50., 80., 2.5, 110., 170., 0.8, 0.4, 1.2, 240.,
        ],
        true,
    );
    let mut layers = vec![
        process(
            [
                21., 1.5, 5.25, 2.25, 51., 81., 2.75, 111., 171., 0.9, 0.45, 1.3, 241.,
            ],
            true,
        ),
        process(
            [
                3., 0.8, 4.25, 1.25, 61., 91., 1.75, 121., 181., 0.6, 0.3, 0.8, 221.,
            ],
            false,
        ),
        process(
            [
                4., 0.9, 4.5, 1.5, 62., 92., 2., 122., 182., 0.7, 0.35, 0.9, 222.,
            ],
            false,
        ),
    ];
    for (i, l) in layers.iter_mut().enumerate() {
        l.z_mm = (i + 1) as f32 * 0.05;
    }
    let mut job = NativeJob {
        machine_name: if gk {
            "UniFormation GKtwo"
        } else {
            "Proof Model"
        }
        .into(),
        resin_type: "Standard".into(),
        resin_name: "Proof Resin".into(),
        resin_bgra: Some([16, 32, 48, 255]),
        density_g_per_ml: Some(1.1),
        normal_process: Some(normal),
        bottom_process: Some(bottom),
        nominal_layer_height_mm: Some(0.05),
        modified_minutes: Some(0),
        resolution: [32, 24],
        display_mm: [100., 75.],
        machine_z_mm: 150.,
        anti_aliasing: 2,
        bottom_layers: 1,
        layers,
        print_time_s: 60.,
        volume_ml: 1.25,
        weight_g: 1.375,
        cost: 0.055,
        ..NativeJob::default()
    };
    if kind.photon() {
        for p in [
            job.normal_process.as_mut().unwrap(),
            job.bottom_process.as_mut().unwrap(),
        ] {
            p.lift[1] = Stage::default();
            p.retract[1] = Stage::default();
            p.retract[0] = Stage {
                distance_mm: p.lift[0].distance_mm,
                speed_mm_min: 120.,
            };
            p.wait_after_lift_s = 0.;
            p.wait_after_retract_s = 0.;
            p.wait_before_lift_s = 0.;
        }
        for (i, p) in job.layers.iter_mut().enumerate() {
            let group = if i == 0 {
                job.bottom_process.unwrap()
            } else {
                job.normal_process.unwrap()
            };
            p.lift = group.lift;
            p.retract = group.retract;
            p.light_pwm = group.light_pwm;
            p.wait_after_lift_s = 0.;
            p.wait_after_retract_s = 0.;
            p.wait_before_lift_s = 0.;
        }
    }
    let pixels = (0..3)
        .map(|k| {
            let mut pixels = vec![0; 32 * 24];
            for y in 3 + k..=16 {
                for x in 2..=7 + k {
                    pixels[y * 32 + x] = 255;
                }
            }
            for y in 12..=16 {
                for x in 8..=19 + k {
                    pixels[y * 32 + x] = 255;
                }
            }
            for y in 3 + k..=16 {
                pixels[y * 32 + 8 + k] = 127;
            }
            pixels
        })
        .collect();
    (job, pixels)
}
fn encode(writer: &dyn NativeWriter, job: &NativeJob, pixels: &[Vec<u8>]) -> Vec<EncodedLayer> {
    pixels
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
fn writer(kind: Kind) -> Box<dyn NativeWriter> {
    match kind {
        Kind::V4 => Box::new(CtbV4Writer),
        Kind::V5 => Box::new(CtbV5Writer {
            xor_seed: 0x12345678,
        }),
        Kind::Encrypted => Box::new(CtbV5EncryptedWriter {
            xor_seed: 0x12345678,
        }),
        Kind::Photon => Box::new(PhotonV2Writer),
    }
}
fn serialize(kind: Kind, job: &NativeJob, pixels: &[Vec<u8>]) -> Vec<u8> {
    let w = writer(kind);
    let layers = encode(&*w, job, pixels);
    let mut bytes = Vec::new();
    w.write_file(job, &layers, &mut bytes).unwrap();
    bytes
}

/// Construct a zero-filled expectation independently, so every unspecified byte
/// is checked as reserved, in addition to the fields readers happen to expose.
fn block(
    actual: &[u8],
    size: usize,
    integers: &[(usize, u32)],
    reals: &[(usize, f32)],
    singles: &[(usize, u8)],
) {
    let mut expected = vec![0; size];
    for &(at, v) in integers {
        expected[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    for &(at, v) in reals {
        expected[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    for &(at, v) in singles {
        expected[at] = v;
    }
    assert_eq!(&actual[..size], expected);
}

fn check_binary(bytes: &[u8], job: &NativeJob, pixels: &[Vec<u8>], kind: Kind, gk: bool) {
    let encrypted = kind.encrypted();
    let photon = kind.photon();
    let settings = if encrypted {
        decrypt(&bytes[48..336])
    } else {
        bytes[..112].to_vec()
    };
    let n = job.normal_process.unwrap();
    let bottom = job.bottom_process.unwrap();
    let (lp, sp, lt) = if encrypted {
        (
            u32_at(&settings, 68),
            u32_at(&settings, 72),
            u32_at(&settings, 8),
        )
    } else {
        (u32_at(bytes, 60), u32_at(bytes, 72), u32_at(bytes, 64))
    };
    assert_eq!(lp, if encrypted { 336 } else { 112 });
    let descriptor_size = if encrypted { 16 } else { 32 };
    let mut after = lp as usize;
    for (at, w, h) in [(lp, 400, 300), (sp, 200, 125)] {
        assert_eq!(at as usize, after);
        let length = u32_at(bytes, at as usize + 12) as usize;
        block(
            &bytes[at as usize..],
            descriptor_size,
            &[
                (0, w),
                (4, h),
                (8, at + descriptor_size as u32),
                (12, length as u32),
            ],
            &[],
            &[],
        );
        after = at as usize + descriptor_size + length;
        assert_eq!(
            preview_decode(&bytes[at as usize + descriptor_size..after]),
            vec![[0; 3]; (w * h) as usize]
        );
    }
    let pp = after;
    let si = pp + 60;
    let ma = if encrypted { after } else { si + 80 };
    let da = ma + job.machine_name.len();
    let disclaimer = if gk { GKTWO } else { STANDARD };
    let p4 = da + disclaimer.len();
    let rp = if encrypted {
        da + disclaimer.len()
    } else {
        p4 + 468
    };
    if !photon {
        assert_eq!(&bytes[ma..da], job.machine_name.as_bytes());
        assert_eq!(&bytes[da..da + disclaimer.len()], disclaimer.as_bytes());
    }
    if encrypted || kind == Kind::V5 {
        let rt = job.resin_type.len() as u32;
        let rn = job.resin_name.len() as u32;
        block(
            &bytes[rp..],
            40,
            &[
                (8, rp as u32 + 40 + rt + rn),
                (12, rt),
                (16, rp as u32 + 40),
                (20, rn),
                (24, rp as u32 + 40 + rt),
                (28, job.machine_name.len() as u32),
            ],
            &[(32, 1.1)],
            &[(4, 16), (5, 32), (6, 48), (7, 255)],
        );
        assert_eq!(
            &bytes[rp + 40..lt as usize],
            format!("{}{}{}", job.resin_type, job.resin_name, job.machine_name).as_bytes()
        );
        assert_eq!(
            lt as usize,
            rp + 40 + rt as usize + rn as usize + job.machine_name.len()
        );
    } else {
        assert_eq!(lt as usize, if photon { pp + 60 } else { p4 + 468 });
    }
    let seed = if matches!(kind, Kind::V5 | Kind::Encrypted) {
        0x12345678
    } else {
        0
    };
    if !encrypted {
        block(
            bytes,
            112,
            &[
                (
                    0,
                    if photon {
                        0x12fd0019
                    } else if gk {
                        0xff220810
                    } else {
                        0x12fd0086
                    },
                ),
                (
                    4,
                    if photon {
                        2
                    } else if kind == Kind::V4 {
                        4
                    } else {
                        5
                    },
                ),
                (48, 1),
                (52, 32),
                (56, 24),
                (60, lp),
                (64, lt),
                (68, 3),
                (72, sp),
                (76, 60),
                (80, 1),
                (84, pp as u32),
                (88, 60),
                (92, if photon { 2 } else { 1 }),
                (96, 220 | (240 << 16)),
                (100, seed),
                (104, if photon { 0 } else { si as u32 }),
                (108, if photon { 0 } else { 80 }),
            ],
            &[
                (8, 100.),
                (12, 75.),
                (16, 150.),
                (28, job.layers[2].z_mm),
                (32, 0.05),
                (36, 2.),
                (40, 20.),
                (44, 0.75),
            ],
            &[],
        );
        block(
            &bytes[pp..],
            60,
            &[(40, 1)],
            &[
                (0, if photon { 5. } else { 7. }),
                (4, 50.),
                (8, if photon { 4. } else { 5. }),
                (12, 60.),
                (16, 120.),
                (20, 1.25),
                (24, 1.375),
                (28, 0.055),
                (32, 1.25),
                (36, 0.75),
            ],
            &[],
        );
        if !photon {
            block(
                &bytes[si..],
                80,
                &[
                    (28, ma as u32),
                    (32, job.machine_name.len() as u32),
                    (40, 0),
                    (44, 2),
                    (
                        48,
                        if kind == Kind::V4 {
                            0x01090000
                        } else {
                            0x02000000
                        },
                    ),
                    (60, 0),
                    (64, p4 as u32),
                ],
                &[
                    (0, 2.),
                    (4, 80.),
                    (8, 1.),
                    (12, 90.),
                    (16, 1.5),
                    (20, 180.),
                    (24, 0.75),
                    (52, 0.5),
                    (56, 0.75),
                ],
                &[(36, 15), (39, if kind == Kind::V4 { 0x40 } else { 0x50 })],
            );
            block(
                &bytes[p4..],
                468,
                &[
                    (48, 5),
                    (52, 2),
                    (72, da as u32),
                    (76, disclaimer.len() as u32),
                    (80, if kind == Kind::V5 { rp as u32 } else { 0 }),
                ],
                &[
                    (0, 110.),
                    (4, 170.),
                    (12, 4.),
                    (20, 4.),
                    (24, 0.5),
                    (28, 0.75),
                    (32, 0.25),
                    (36, 2.5),
                ],
                &[],
            );
        }
    } else {
        let sg = u32_at(bytes, 24);
        block(
            bytes,
            48,
            &[
                (0, 0x12fd0107),
                (4, 288),
                (8, 48),
                (16, 5),
                (20, 32),
                (24, sg),
                (32, 0x10001),
                (40, 42),
            ],
            &[],
            &[],
        );
        block(
            &settings,
            288,
            &[
                (0, 0xcafebabe),
                (8, lt),
                (52, 1),
                (56, 32),
                (60, 24),
                (64, 3),
                (68, lp),
                (72, sp),
                (76, 60),
                (80, 1),
                (120, 1),
                (124, 220 | (240 << 16)),
                (128, seed),
                (160, ma as u32),
                (164, job.machine_name.len() as u32),
                (172, 0),
                (176, 2),
                (188, 0),
                (240, 4),
                (244, 2),
                (264, da as u32),
                (268, 320),
                (276, rp as u32),
            ],
            &[
                (12, 100.),
                (16, 75.),
                (20, 150.),
                (32, job.layers[2].z_mm),
                (36, 0.05),
                (40, 2.),
                (44, 20.),
                (48, 0.75),
                (84, 7.),
                (88, 50.),
                (92, 5.),
                (96, 60.),
                (100, 120.),
                (104, 1.25),
                (108, 1.375),
                (112, 0.055),
                (116, 1.25),
                (132, 2.),
                (136, 80.),
                (140, 1.),
                (144, 90.),
                (148, 1.5),
                (152, 180.),
                (156, 0.75),
                (180, 0.5),
                (184, 0.75),
                (192, 110.),
                (196, 170.),
                (204, 4.),
                (212, 4.),
                (216, 0.5),
                (220, 0.75),
                (224, 0.25),
                (228, 2.5),
            ],
            &[(168, 15), (171, 0x40)],
        );
        let sg = sg as usize;
        assert_eq!(&bytes[sg - 8..sg], &[0xfa, 0x52, 0x20, 0x42, 0, 0, 0, 0]);
        assert_eq!(
            decrypt(&bytes[sg..sg + 32]),
            Sha256::digest(&settings[..8]).as_slice()
        );
        assert_eq!(&bytes[sg + 32..], &[0xb3, 0x32, 0x42, 0x6d]);
    }
    let a = if photon { 2 } else { 1 };
    let mut cursor = lt as usize + if encrypted { 16 } else { 36 } * 3 * a;
    let mut photon_counts = vec![vec![0_u16; 768]; 3];
    for j in 0..3 * a {
        let i = j % 3;
        let layer = job.layers[i];
        let table = lt as usize + j * if encrypted { 16 } else { 36 };
        let record_start = cursor;
        let (image_at, length) = if encrypted {
            block(
                &bytes[table..],
                16,
                &[(0, cursor as u32), (8, 88)],
                &[],
                &[],
            );
            assert_eq!(u32_at(bytes, cursor), 88);
            assert_eq!(u32_at(bytes, cursor + 16) as usize, cursor + 88);
            (cursor + 88, u32_at(bytes, cursor + 24) as usize)
        } else {
            let image_at = u32_at(bytes, table + 12) as usize;
            let length = u32_at(bytes, table + 16) as usize;
            assert_eq!(image_at, cursor + if photon { 0 } else { 84 });
            block(
                &bytes[table..],
                36,
                &[
                    (12, image_at as u32),
                    (16, length as u32),
                    (24, if photon { 36 } else { 84 }),
                ],
                &[
                    (0, layer.z_mm),
                    (4, layer.exposure_s),
                    (8, layer.light_off_s),
                ],
                &[],
            );
            if !photon {
                assert_eq!(&bytes[cursor..cursor + 36], &bytes[table..table + 36]);
            }
            (image_at, length)
        };
        if !photon {
            let reals = [
                (40, layer.lift[0].distance_mm + layer.lift[1].distance_mm),
                (44, layer.lift[0].speed_mm_min),
                (48, layer.lift[1].distance_mm),
                (52, layer.lift[1].speed_mm_min),
                (56, layer.retract[0].speed_mm_min),
                (60, layer.retract[1].distance_mm),
                (64, layer.retract[1].speed_mm_min),
                (68, layer.wait_before_lift_s),
                (72, layer.wait_after_lift_s),
                (76, layer.wait_after_retract_s),
                (80, layer.light_pwm as f32),
            ];
            if encrypted {
                let mut all = reals.to_vec();
                all.extend([
                    (4, layer.z_mm),
                    (8, layer.exposure_s),
                    (12, layer.light_off_s),
                ]);
                block(
                    &bytes[record_start..],
                    88,
                    &[(0, 88), (16, image_at as u32), (24, length as u32)],
                    &all,
                    &[],
                );
            } else {
                assert_eq!(u32_at(bytes, record_start + 36), 84 + length as u32);
                block(
                    &bytes[record_start + 40..],
                    44,
                    &[],
                    &reals.map(|(at, v)| (at - 40, v)),
                    &[],
                );
            }
        }
        let mut encoded = bytes[image_at..image_at + length].to_vec();
        if photon {
            for (sum, on) in photon_counts[i].iter_mut().zip(binary_decode(&encoded)) {
                *sum += u16::from(on);
            }
            assert_eq!(binary_decode(&encoded).len(), 768);
        } else {
            // Independent per-byte keystream rather than the encoder's xor helper.
            if seed != 0 {
                let step = seed.wrapping_mul(0x2d83cdac).wrapping_add(0xd8a83423);
                let base = (i as u32)
                    .wrapping_mul(0x1e1530cd)
                    .wrapping_add(0xec3d47cd)
                    .wrapping_mul(step);
                for (at, byte) in encoded.iter_mut().enumerate() {
                    *byte ^= (base.wrapping_add(((at / 4) as u32).wrapping_mul(step))
                        >> ((at % 4) * 8)) as u8;
                }
            }
            assert_eq!(gray_decode(&encoded), pixels[i]);
        }
        cursor = image_at + length;
    }
    if photon {
        for i in 0..3 {
            assert_eq!(
                photon_counts[i]
                    .iter()
                    .map(|&c| if c == 0 { 0 } else { (c * 128 - 1) as u8 })
                    .collect::<Vec<_>>(),
                pixels[i]
            );
        }
    }
    assert_eq!(cursor + if encrypted { 44 } else { 0 }, bytes.len());
    assert_eq!(STANDARD.len(), 320);
    assert_eq!(GKTWO.len(), 323);
    assert_eq!(n.exposure_s, 2.);
    assert_eq!(bottom.exposure_s, 20.);
}

#[test]
fn canonical_layouts_fields_reserved_bytes_copies_signatures_and_eof() {
    for (kind, gk) in [
        (Kind::V4, false),
        (Kind::V4, true),
        (Kind::V5, false),
        (Kind::Encrypted, false),
        (Kind::Photon, false),
    ] {
        let (job, pixels) = fixture(kind, gk);
        check_binary(&serialize(kind, &job, &pixels), &job, &pixels, kind, gk);
    }
}

#[test]
fn profile_dispatch_and_all_gk_names() {
    for pair in [
        ("ctb", ""),
        ("ctb", "v5"),
        ("ctb", "v5enc"),
        ("aff", "photon"),
    ] {
        assert!(writer_for(pair.0, pair.1).is_some());
    }
    for pair in [
        ("ctb", "v4"),
        ("photon", ""),
        ("aff", ""),
        ("CTB", ""),
        ("ctb", "v6"),
    ] {
        assert!(writer_for(pair.0, pair.1).is_none());
    }
    let (mut job, pixels) = fixture(Kind::V4, false);
    for name in [
        "UniFormation GKtwo",
        "UniFormation GK3",
        "UniFormation GK3 Pro",
        "UniFormation GK3 Ultra",
    ] {
        job.machine_name = name.into();
        let bytes = serialize(Kind::V4, &job, &pixels);
        assert_eq!(u32_at(&bytes, 0), 0xff220810);
        assert_eq!(u32_at(&bytes, 100), 0);
    }
}

#[test]
fn public_default_writers_preserve_odd_width_and_defined_gray_quantization() {
    for (format, version, kind) in [
        ("ctb", "", Kind::V4),
        ("ctb", "v5", Kind::V5),
        ("ctb", "v5enc", Kind::Encrypted),
        ("aff", "photon", Kind::Photon),
    ] {
        let (mut job, _) = fixture(kind, false);
        job.resolution = [13, 21];
        let pixels: Vec<Vec<u8>> = (0..3)
            .map(|i| (0..273).map(|n| ((n + 37 * i) % 256) as u8).collect())
            .collect();
        let writer = writer_for(format, version).unwrap();
        let encoded = encode(&*writer, &job, &pixels);
        let mut bytes = Vec::new();
        writer.write_file(&job, &encoded, &mut bytes).unwrap();
        let settings = if kind.encrypted() {
            decrypt(&bytes[48..336])
        } else {
            bytes[..112].to_vec()
        };
        assert_eq!(
            u32_at(&settings, if kind.encrypted() { 128 } else { 100 }),
            0
        );
        let table = u32_at(&settings, if kind.encrypted() { 8 } else { 64 }) as usize;
        for (i, input) in pixels.iter().enumerate() {
            let mut actual = Vec::new();
            if kind.photon() {
                let mut count = vec![0_u16; 273];
                for plane in 0..2 {
                    let at = table + (plane * 3 + i) * 36;
                    let start = u32_at(&bytes, at + 12) as usize;
                    let end = start + u32_at(&bytes, at + 16) as usize;
                    let decoded = binary_decode(&bytes[start..end]);
                    assert_eq!(decoded.len(), 273);
                    for (total, on) in count.iter_mut().zip(decoded) {
                        *total += u16::from(on);
                    }
                }
                actual.extend(
                    count
                        .into_iter()
                        .map(|n| if n == 0 { 0 } else { (n * 128 - 1) as u8 }),
                );
            } else {
                let record = if kind.encrypted() {
                    u32_at(&bytes, table + i * 16) as usize
                } else {
                    table + i * 36
                };
                let start =
                    u32_at(&bytes, record + if kind.encrypted() { 16 } else { 12 }) as usize;
                let length =
                    u32_at(&bytes, record + if kind.encrypted() { 24 } else { 16 }) as usize;
                actual = gray_decode(&bytes[start..start + length]);
            }
            let expected: Vec<_> = input
                .iter()
                .map(|&p| {
                    if kind.photon() {
                        if p == 255 {
                            255
                        } else if p >= 127 {
                            127
                        } else {
                            0
                        }
                    } else if p < 2 {
                        0
                    } else {
                        p | 1
                    }
                })
                .collect();
            assert_eq!(actual, expected);
        }
        let mut empty = encoded.clone();
        empty[0].bytes.clear();
        assert!(writer.write_file(&job, &empty, &mut vec![]).is_err());
    }
}

#[test]
fn invalid_values_fail_before_output_and_photon_refuses_unsupported_fields() {
    let (job, pixels) = fixture(Kind::V4, false);
    let w = CtbV4Writer;
    let encoded = encode(&w, &job, &pixels);
    let mut bad = vec![];
    let mut x = job.clone();
    x.layers.clear();
    bad.push(x);
    let mut x = job.clone();
    x.resolution[0] = 0;
    bad.push(x);
    let mut x = job.clone();
    x.machine_name.clear();
    bad.push(x);
    let mut x = job.clone();
    x.machine_name.push('\0');
    bad.push(x);
    let mut x = job.clone();
    x.layers[0].exposure_s = f32::NAN;
    bad.push(x);
    let mut x = job.clone();
    x.layers[0].retract[1].distance_mm = 20.;
    bad.push(x);
    let mut x = job.clone();
    x.display_mm[1] = f32::INFINITY;
    bad.push(x);
    let mut x = job.clone();
    x.print_time_s = 4294967296.;
    bad.push(x);
    let mut x = job.clone();
    x.anti_aliasing = 0;
    bad.push(x);
    let mut x = job.clone();
    x.layers[1].z_mm = 0.01;
    bad.push(x);
    let mut x = job.clone();
    x.density_g_per_ml = Some(-1.);
    bad.push(x);
    let mut x = job.clone();
    x.volume_ml = f32::MAX;
    x.weight_g = 0.;
    bad.push(x);
    for job in bad {
        let mut bytes = vec![];
        assert!(w.write_file(&job, &encoded, &mut bytes).is_err());
        assert!(bytes.is_empty());
    }
    assert!(
        w.encode_layer(&job, 3, &pixels[0], LayerFacts::default())
            .is_err()
    );
    assert!(
        w.encode_layer(&job, 0, &[0], LayerFacts::default())
            .is_err()
    );
    assert!(address(1_u64 << 32).is_err());
    assert!(layout(&job, Kind::V4, u32::MAX as usize, 0, STANDARD, &[]).is_err());
    let (job, pixels) = fixture(Kind::Photon, false);
    let w = PhotonV2Writer;
    let encoded = encode(&w, &job, &pixels);
    let mut bad = vec![];
    let mut x = job.clone();
    x.layers[0].wait_before_lift_s = 1.;
    bad.push(x);
    let mut x = job.clone();
    x.layers[1].light_pwm = 17;
    bad.push(x);
    let mut x = job.clone();
    x.normal_process.as_mut().unwrap().lift[1].distance_mm = 1.;
    bad.push(x);
    let mut x = job.clone();
    x.transition_layers = 1;
    bad.push(x);
    let mut x = job.clone();
    x.bottom_process.as_mut().unwrap().retract[0].speed_mm_min = 99.;
    bad.push(x);
    let mut x = job.clone();
    x.anti_aliasing = 17;
    bad.push(x);
    for job in bad {
        assert!(w.write_file(&job, &encoded, &mut vec![]).is_err());
    }
    let mut truncated = encoded.clone();
    truncated[0].bytes.pop();
    assert!(w.write_file(&job, &truncated, &mut vec![]).is_err());
}

#[test]
fn coverage_estimates_schedule_defaults_unicode_and_aa_cap() {
    let (mut job, pixels) = fixture(Kind::V5, false);
    job.volume_ml = 0.;
    job.weight_g = 0.;
    job.cost = 0.;
    job.price_per_kg = Some(40.);
    job.layers[1].height_mm = 0.1;
    job.machine_name = "Proof 模型".into();
    job.resin_type = "樹脂".into();
    job.resin_name = "Grey é".into();
    job.anti_aliasing = 64;
    let bytes = serialize(Kind::V5, &job, &pixels);
    let pp = u32_at(&bytes, 84) as usize;
    let si = u32_at(&bytes, 104) as usize;
    let expected: f64 = pixels
        .iter()
        .zip(&job.layers)
        .map(|(p, l)| {
            p.iter().map(|&g| f64::from(g)).sum::<f64>() / 255.
                * (7500. / 768.)
                * f64::from(l.height_mm)
                / 1000.
        })
        .sum();
    assert!((f64::from(f32_at(&bytes, pp + 20)) - expected).abs() < 1e-7);
    assert!((f32_at(&bytes, pp + 24) - expected as f32 * 1.1).abs() < 1e-7);
    assert!((f32_at(&bytes, pp + 28) - expected as f32 * 1.1 * 0.04).abs() < 1e-7);
    assert_eq!(u32_at(&bytes, si + 44), 16);
    assert_eq!(u32_at(&bytes, si + 32) as usize, job.machine_name.len());
    job.price_per_kg = None;
    job.price_per_litre = Some(25.);
    job.normal_process = None;
    job.bottom_process = None;
    let bytes = serialize(Kind::V5, &job, &pixels);
    assert_eq!(f32_at(&bytes, 36), 3.);
    assert_eq!(f32_at(&bytes, 40), 21.);
    assert!((f32_at(&bytes, pp + 28) - expected as f32 * 0.025).abs() < 1e-7);
}

#[test]
fn empty_resin_strings_defaults_timestamps_and_transition_metadata() {
    for kind in [Kind::V4, Kind::V5, Kind::Encrypted] {
        let (mut job, pixels) = fixture(kind, false);
        let before = serialize(kind, &job, &pixels);
        job.resin_type.clear();
        job.resin_name.clear();
        job.resin_bgra = None;
        job.density_g_per_ml = None;
        job.modified_minutes = Some(u32::MAX);
        job.transition_layers = 2;
        job.anti_aliasing = 1;
        let bytes = serialize(kind, &job, &pixels);
        let (settings, timestamp, aa, flag, transition) = if kind.encrypted() {
            (decrypt(&bytes[48..336]), 172, 176, 168, 188)
        } else {
            let si = u32_at(&bytes, 104) as usize;
            (bytes[si..si + 80].to_vec(), 40, 44, 36, 60)
        };
        assert_eq!(u32_at(&settings, timestamp), u32::MAX);
        assert_eq!(u32_at(&settings, aa), 1);
        assert_eq!(settings[flag], 7);
        assert_eq!(u32_at(&settings, transition), 2);
        // Resolved exposures must survive unchanged even when a transition count
        // is present; the file writer does not apply a second exposure ramp.
        let table = if kind.encrypted() {
            u32_at(&settings, 8)
        } else {
            u32_at(&bytes, 64)
        } as usize;
        for i in 0..3 {
            let at = if kind.encrypted() {
                u32_at(&bytes, table + 16 * i) as usize + 8
            } else {
                table + 36 * i + 4
            };
            assert_eq!(f32_at(&bytes, at), job.layers[i].exposure_s);
        }
        if kind == Kind::V4 {
            continue;
        }
        let rp = if kind.encrypted() {
            u32_at(&settings, 276) as usize
        } else {
            let p4 = u32_at(&settings, 64) as usize;
            u32_at(&bytes, p4 + 80) as usize
        };
        block(
            &bytes[rp..],
            40,
            &[
                (8, rp as u32 + 40),
                (16, rp as u32 + 40),
                (24, rp as u32 + 40),
                (28, 11),
            ],
            &[(32, 1.1)],
            &[],
        );
        assert_eq!(&bytes[rp + 40..rp + 51], b"Proof Model");
        if kind.encrypted() {
            let sg = u32_at(&bytes, 24) as usize;
            let previous_sg = u32_at(&before, 24) as usize;
            assert_eq!(&bytes[sg..sg + 32], &before[previous_sg..previous_sg + 32]);
            assert_eq!(u32_at(&settings, 0), 0xcafebabe);
            assert_eq!(u32_at(&settings, 4), 0);
        }
    }
}

#[path = "tests_ctb_oracle.rs"]
mod oracle;
