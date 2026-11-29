// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
use super::*;
use crate::native::EncodedLayer;

fn decode(data: &[u8]) -> Vec<u8> {
    assert_eq!(data[0], 0x55);
    assert_eq!(data[1..].iter().fold(0u8, |a, &v| a.wrapping_add(v)), 255);
    let mut out = Vec::new();
    let mut i = 1;
    while i < data.len() - 1 {
        let tag = data[i];
        i += 1;
        let kind = tag >> 6;
        let value = match kind {
            0 => 0,
            3 => 255,
            1 => {
                let v = data[i];
                i += 1;
                v
            }
            _ => panic!("unexpected delta"),
        };
        let mut ext = 0usize;
        for _ in 0..((tag >> 4) & 3) {
            ext = (ext << 8) | data[i] as usize;
            i += 1;
        }
        let count = (ext << 4) | (tag as usize & 15);
        assert!(count > 0);
        out.extend(std::iter::repeat_n(value, count));
    }
    out
}
#[test]
fn runs_and_greys_round_trip() {
    let mut pixels: Vec<u8> = (0..=255).collect();
    pixels.extend(vec![0; 4097]);
    pixels.extend(vec![255; 65541]);
    pixels.extend(vec![37; 17]);
    assert_eq!(decode(&encode(&pixels)), pixels);
    assert!(decode(&encode(&[])).is_empty());
}
#[test]
fn header_and_records_have_documented_offsets() {
    let job = NativeJob {
        resolution: [3, 1],
        layers: vec![NativeLayer {
            z_mm: 0.05,
            exposure_s: 12.0,
            ..Default::default()
        }],
        ..Default::default()
    };
    let bytes = encode(&[0, 44, 255]);
    let mut file = Vec::new();
    GooV3
        .write_file(
            &job,
            &[EncodedLayer {
                bytes: bytes.clone(),
                facts: LayerFacts::default(),
            }],
            &mut file,
        )
        .unwrap();
    assert_eq!(&file[..12], b"V3.0\x07\0\0\0DLP\0");
    assert_eq!(&file[195470..195474], &(HEADER as u32).to_be_bytes());
    assert_eq!(&file[HEADER + 6..HEADER + 10], &0.05f32.to_be_bytes());
    assert_eq!(
        &file[HEADER + 66..HEADER + 70],
        &(bytes.len() as u32).to_be_bytes()
    );
    assert_eq!(&file[HEADER + 70..HEADER + 70 + bytes.len()], bytes);
    assert_eq!(&file[file.len() - 11..], &FOOTER);
}

#[test]
fn maximum_v3_run_splits_without_allocating_a_giant_image() {
    for value in [0, 37, 255] {
        let mut chunks = Vec::new();
        run(&mut chunks, value, MAX_RUN + 1);
        let grey = usize::from(value != 0 && value != 255);
        assert_eq!(chunks[0] & 0x3f, 0x3f);
        assert_eq!(&chunks[1 + grey..4 + grey], &[255, 255, 255]);
        assert_eq!(chunks[4 + grey] & 0x3f, 1);
        assert_eq!(chunks.len(), 5 + grey * 2);
    }
    for count in [1, 15, 16, 4095, 4096, 1_048_575, 1_048_576] {
        let mut chunks = vec![0x55];
        run(&mut chunks, 97, count);
        let sum = chunks[1..].iter().fold(0u8, |a, &b| a.wrapping_add(b));
        chunks.push(!sum);
        assert_eq!(decode(&chunks), vec![97; count]);
    }
    assert_eq!(encode(&[]), [0x55, 0xff]);
    assert_eq!(encode(&[0]), [0x55, 1, 0xfe]);
    assert_eq!(encode(&[255]), [0x55, 0xc1, 0x3e]);
    let mut job = crate::native::tests_verify::job();
    job.resolution = [7, 3];
    let pixels = [17u8; 21];
    let bytes = GooV3
        .encode_layer(&job, 0, &pixels, LayerFacts::default())
        .unwrap();
    assert_eq!(decode(&bytes), pixels);
}

fn le32(bytes: &[u8], at: usize) -> usize {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize
}
// Independent decoder, including the short explicit and delta forms even
// though the writer chooses only long explicit and repeat chunks.
fn decode_vuf(bytes: &[u8]) -> Vec<u8> {
    assert_eq!(bytes[0], 0x55);
    assert_eq!(&bytes[bytes.len() - 2..], b"\r\n");
    let end = bytes.len() - 3;
    assert_eq!(
        bytes[1..=end].iter().fold(0u8, |a, &b| a.wrapping_add(b)),
        255
    );
    let mut at = 1;
    let mut out = Vec::new();
    let mut previous = 0i16;
    while at < end {
        let tag = bytes[at];
        at += 1;
        let count = match tag >> 6 {
            0 => {
                let short_count = (tag >> 3) & 7;
                if short_count > 0 {
                    previous = (tag & 7) as i16;
                    short_count as usize
                } else {
                    previous = bytes[at] as i16;
                    at += 1;
                    (tag as usize & 7) + 1
                }
            }
            1 => {
                let n = (tag >> 4) & 3;
                let mut ext = 0;
                for i in 0..n {
                    ext |= (bytes[at] as usize) << (8 * i);
                    at += 1;
                }
                ((ext << 4) | (tag as usize & 15)) + 1
            }
            2 => {
                previous += if tag == 0xa0 {
                    32
                } else {
                    (tag & 63) as i16 - 32
                };
                1
            }
            _ => panic!("unused VUF tag"),
        };
        assert!((0..=7).contains(&previous));
        out.extend(std::iter::repeat_n(
            ((previous as u16 * 255 + 3) / 7) as u8,
            count,
        ));
    }
    assert_eq!(at, end);
    out
}
fn quantize(v: u8) -> u8 {
    let q = (v as u32 * 7 + 127) / 255;
    ((q * 255 + 3) / 7) as u8
}
#[test]
fn vuf_edges_all_levels_and_long_repeats() {
    let mut pixels: Vec<_> = (0..=255).collect();
    pixels.extend(vec![0; 17]);
    pixels.extend(vec![255; 4098]);
    pixels.extend(vec![93; 70_000]);
    assert_eq!(
        decode_vuf(&vuf(pixels.clone())),
        pixels.into_iter().map(quantize).collect::<Vec<_>>()
    );
    for pixels in [vec![], vec![0; 8193], vec![255; 8193]] {
        assert_eq!(decode_vuf(&vuf(pixels.clone())), pixels);
    }
    let mut chunks = Vec::new();
    vuf_repeat(&mut chunks, MAX_RUN + 2);
    assert_eq!(chunks, [0x7f, 255, 255, 255, 0x40]);
    assert_eq!(vuf([255]), [0x55, 0, 7, 0xf8, 13, 10]);
}

#[test]
fn v51_tables_partitions_settings_resin_and_digest() {
    let job = crate::native::tests_verify::job(); // Each strip has odd width 9.
    let layers = crate::native::tests_verify::encoded(&GooV51, &job);
    let mut file = Vec::new();
    GooV51.write_file(&job, &layers, &mut file).unwrap();
    assert_eq!(&file[..4], b"V5.1");
    assert_eq!(le32(&file, 195310), 3);
    assert_eq!(&file[195314..195316], &18u16.to_le_bytes());
    assert_eq!(&file[194..196], &0xf800u16.to_le_bytes());
    assert_eq!(&file[195320..195324], &1.8f32.to_le_bytes());
    assert_eq!(le32(&file, 195470), HEADER);
    assert_eq!(file[HEADER], 2);
    assert_eq!(&file[HEADER + 13..HEADER + 15], &[1, 3]);
    assert_eq!(le32(&file, HEADER + 15), 0);
    let lt = le32(&file, HEADER + 1);
    let it = le32(&file, HEADER + 5);
    let rt = le32(&file, HEADER + 9);
    assert_eq!(lt, 195496);
    assert_eq!(it, lt + 25);
    assert_eq!(rt, it + 49);
    assert_eq!(file[lt], 0xa1);
    assert_eq!(file[it], 0xa2);
    assert_eq!(file[rt], 0xa3);
    let mut next = rt + 13;
    for (i, l) in job.layers.iter().enumerate() {
        let at = le32(&file, lt + 1 + i * 8);
        assert_eq!(at, next);
        assert_eq!(le32(&file, lt + 5 + i * 8), 66);
        assert_eq!(&file[at..at + 6], &[0; 6]); // Pause and pause Z.
        for (offset, value) in [
            (6, l.z_mm),
            (10, l.exposure_s),
            (14, l.light_off_s),
            (18, l.wait_before_lift_s),
            (22, l.wait_after_lift_s),
            (26, l.wait_after_retract_s),
            (30, l.lift[0].distance_mm),
            (34, l.lift[0].speed_mm_min),
            (38, l.lift[1].distance_mm),
            (42, l.lift[1].speed_mm_min),
            (46, l.retract[0].distance_mm),
            (50, l.retract[0].speed_mm_min),
            (54, l.retract[1].distance_mm),
            (58, l.retract[1].speed_mm_min),
        ] {
            assert_eq!(&file[at + offset..at + offset + 4], &value.to_le_bytes());
        }
        assert_eq!(&file[at + 62..at + 64], &(l.light_pwm as u16).to_le_bytes());
        assert_eq!(&file[at + 64..at + 66], b"\r\n");
        next += 66;
    }
    for i in 0..3 {
        let mut reconstructed = vec![0; 18 * 11];
        for p in 0..2 {
            let at = le32(&file, it + 1 + (i * 2 + p) * 8);
            let size = le32(&file, it + 5 + (i * 2 + p) * 8);
            assert_eq!(at, next);
            next += size;
            let pixels = decode_vuf(&file[at..at + size]);
            assert_eq!(pixels.len(), 9 * 11);
            for y in 0..11 {
                reconstructed[y * 18 + p * 9..y * 18 + p * 9 + 9]
                    .copy_from_slice(&pixels[y * 9..y * 9 + 9]);
            }
        }
        assert_eq!(
            reconstructed,
            crate::native::tests_verify::pattern(&job, i)
                .into_iter()
                .map(quantize)
                .collect::<Vec<_>>()
        );
    }
    assert_eq!(le32(&file, rt + 1), 1);
    assert_eq!(le32(&file, rt + 5), next);
    assert_eq!(le32(&file, rt + 9), 270);
    assert_eq!(file[next], 0x66);
    assert_eq!(&file[next + 257..next + 260], &[128; 3]);
    assert_eq!(&file[next + 260..next + 264], &1f32.to_le_bytes());
    assert_eq!(&file[next + 264..next + 268], &0.5f32.to_le_bytes());
    assert_eq!(&file[next + 268..next + 270], b"\r\n");
    assert_eq!(file.len(), next + 270 + 32);
    let mut digest = Md5::default();
    for byte in &file[..file.len() - 32] {
        digest.update(&[*byte]);
    }
    assert_eq!(digest.finish().as_bytes(), &file[file.len() - 32..]);
}

#[test]
fn md5_matches_published_vectors_across_block_boundaries() {
    for (input, expected) in [
        ("", "d41d8cd98f00b204e9800998ecf8427e"),
        ("a", "0cc175b9c0f1b6a831c399e269772661"),
        ("abc", "900150983cd24fb0d6963f7d28e17f72"),
        ("message digest", "f96b697d7cb7938d525a2f31aaf161d0"),
        (
            "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
            "d174ab98d277d9f5a5611c2c9f419d9f",
        ),
        (
            "12345678901234567890123456789012345678901234567890123456789012345678901234567890",
            "57edf4a22be3c955ac49da2e2107b67a",
        ),
    ] {
        for size in [1, 7, 64, 100] {
            let mut md5 = Md5::default();
            for part in input.as_bytes().chunks(size) {
                md5.update(part);
            }
            assert_eq!(md5.finish(), expected);
        }
    }
}

#[test]
fn writers_reject_invalid_inputs_and_select_exact_versions() {
    let mut job = crate::native::tests_verify::job();
    job.resolution = [7, 1];
    assert!(
        GooV51
            .encode_layer(&job, 0, &[0; 7], LayerFacts::default())
            .is_err()
    );
    assert!(
        GooV3
            .encode_layer(&job, 0, &[], LayerFacts::default())
            .is_err()
    );
    assert!(GooV51.write_file(&job, &[], &mut Vec::new()).is_err());
    assert!(writer_for("goo", "v3").is_none());
    for (format, version) in [("goo", ""), ("goo", "v5.1"), ("nanodlp", "")] {
        assert!(crate::native::writer_for(format, version).is_some());
    }
}

#[test]
fn common_header_fields_and_transition_defaults_match_both_byte_orders() {
    let mut job = crate::native::tests_verify::job();
    job.transition_layers = 1;
    let layers = crate::native::tests_verify::encoded(&GooV3, &job);
    let bottom = &job.layers[0];
    let normal = &job.layers[2];
    for little in [false, true] {
        let h = header(&job, &layers, Order(little)).unwrap();
        assert_eq!(h.len(), 195477);
        for (at, size, text) in [
            (12, 32, "Sleptic"),
            (44, 24, env!("CARGO_PKG_VERSION")),
            (68, 24, "1970-01-01 00:00:00"),
            (92, 32, "Sleptic test printer"),
            (124, 32, "DLP"),
            (156, 32, "Test resin"),
            (195462, 8, "$"),
        ] {
            assert_eq!(&h[at..at + text.len()], text.as_bytes());
            assert!(h[at + text.len()..at + size].iter().all(|&v| v == 0));
        }
        let read16 = |at| {
            let b = h[at..at + 2].try_into().unwrap();
            if little {
                u16::from_le_bytes(b)
            } else {
                u16::from_be_bytes(b)
            }
        };
        let read32 = |at| {
            let b = h[at..at + 4].try_into().unwrap();
            if little {
                u32::from_le_bytes(b)
            } else {
                u32::from_be_bytes(b)
            }
        };
        for (at, value) in [
            (188, 8),
            (190, 1),
            (192, 0),
            (195314, 18),
            (195316, 11),
            (195441, 255),
            (195443, 153),
            (195475, 1),
        ] {
            assert_eq!(read16(at), value);
        }
        for (at, value) in [(195310, 3), (195373, 1), (195446, 123), (195470, 195477)] {
            assert_eq!(read32(at), value);
        }
        for (at, value) in [
            (195320, 1.8f32),
            (195324, 2.2),
            (195328, 150.0),
            (195332, 0.05),
            (195336, 4.0),
            (195341, 0.0),
            (195450, 1250.0),
            (195454, 1.5),
            (195458, 2.0),
        ] {
            assert_eq!(read32(at), value.to_bits());
        }
        for (l, offsets) in [
            (
                bottom,
                [
                    195345, 195349, 195353, 195369, 195377, 195381, 195393, 195397, 195409, 195413,
                    195425, 195429,
                ],
            ),
            (
                normal,
                [
                    195357, 195361, 195365, 195336, 195385, 195389, 195401, 195405, 195417, 195421,
                    195433, 195437,
                ],
            ),
        ] {
            let values = [
                l.wait_before_lift_s,
                l.wait_after_lift_s,
                l.wait_after_retract_s,
                l.exposure_s,
                l.lift[0].distance_mm,
                l.lift[0].speed_mm_min,
                l.retract[0].distance_mm,
                l.retract[0].speed_mm_min,
                l.lift[1].distance_mm,
                l.lift[1].speed_mm_min,
                l.retract[1].distance_mm,
                l.retract[1].speed_mm_min,
            ];
            for (at, v) in offsets.into_iter().zip(values) {
                assert_eq!(read32(at), v.to_bits());
            }
        }
        assert_eq!(&h[195318..195320], &[0, 0]);
        for at in [195340, 195445, 195474] {
            assert_eq!(h[at], 1);
        }
        for (at, size) in [(194, 116), (27108, 290)] {
            assert_eq!(read16(at), 0xf800);
            assert_eq!(read16(at + (size - 1) * 2), 0x07e0);
            assert_eq!(read16(at + (size - 1) * size * 2), 0x001f);
            assert_eq!(read16(at + (size * size - 1) * 2), 0xffff);
            assert_eq!(&h[at + size * size * 2..at + size * size * 2 + 2], b"\r\n");
        }
    }
}
