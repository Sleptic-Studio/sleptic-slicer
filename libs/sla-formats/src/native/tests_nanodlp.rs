// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
use super::*;
use std::io::Read;

fn decode(bytes: &[u8]) -> (u32, u32, Vec<u8>) {
    let mut reader = png::Decoder::new(Cursor::new(bytes)).read_info().unwrap();
    let mut data = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut data).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgb);
    assert_eq!(info.bit_depth, png::BitDepth::Eight);
    data.truncate(info.buffer_size());
    (info.width, info.height, data)
}
fn crc(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for b in bytes {
        crc ^= *b as u32;
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb88320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    !crc
}
#[test]
fn png_packing_round_trips_and_checks_zip_crc() {
    let mut job = crate::native::tests_verify::job();
    job.resolution = [9, 31]; // Odd exposure and packed widths; rows stay top-down.
    for pixels in [
        vec![0; 279],
        vec![255; 279],
        (0..279).map(|v| (v % 256) as u8).collect(),
    ] {
        let facts = LayerFacts::of(&pixels, 9);
        let bytes = NanoDlp.encode_layer(&job, 0, &pixels, facts).unwrap();
        assert_eq!(decode(&bytes[PREFIX..]), (3, 31, pixels));
    }
    let layers = crate::native::tests_verify::encoded(&NanoDlp, &job);
    let mut file = Vec::new();
    NanoDlp.write_file(&job, &layers, &mut file).unwrap();
    let mut zip = zip::ZipArchive::new(Cursor::new(file)).unwrap();
    assert_eq!(zip.len(), 9);
    for i in 0..zip.len() {
        let mut member = zip.by_index(i).unwrap();
        let expected = member.crc32();
        let mut content = Vec::new();
        member.read_to_end(&mut content).unwrap();
        assert_eq!(crc(&content), expected);
    }
    let mut manifest = String::new();
    zip.by_name("slicer.json")
        .unwrap()
        .read_to_string(&mut manifest)
        .unwrap();
    assert!(manifest.contains("\"PWidth\":9"));
    assert!(manifest.contains("\"DisplayController\":1"));
    for (i, layer) in layers.iter().enumerate() {
        let mut png = Vec::new();
        zip.by_name(format!("{}.png", i + 1).as_str())
            .unwrap()
            .read_to_end(&mut png)
            .unwrap();
        assert_eq!(&png, &layer.bytes[PREFIX..]);
        assert_eq!(
            decode(&png).2,
            crate::native::tests_verify::pattern(&job, i)
        );
    }
}
#[test]
fn components_and_exclusive_bounds_are_recorded() {
    let mut job = crate::native::tests_verify::job();
    job.resolution = [3, 3];
    job.display_mm = [3.0, 3.0];
    let pixels = [255, 1, 0, 0, 0, 0, 0, 0, 7];
    let facts = LayerFacts::of(&pixels, 3);
    let layer = EncodedLayer {
        bytes: NanoDlp.encode_layer(&job, 0, &pixels, facts).unwrap(),
        facts,
    };
    let manifests = manifests(&job, &vec![layer; 3]).unwrap();
    let info = &manifests[4].1;
    for field in [
        "\"AreaCount\":2",
        "\"TotalSolidArea\":3",
        "\"LargestArea\":2",
        "\"SmallestArea\":1",
        "\"MaxX\":3",
        "\"MaxY\":3",
    ] {
        assert!(info.contains(field), "{info}");
    }
    assert_eq!(components(&[0; 9], 3), (0, 0, 0));
    assert_eq!(components(&[255; 9], 3), (1, 9, 9));
    assert_eq!(quote("a\"\\\n\t\0é"), "\"a\\\"\\\\\\u000a\\u0009\\u0000é\"");
}
#[test]
fn invalid_dimensions_and_layers_fail_before_writing() {
    let mut job = crate::native::tests_verify::job();
    job.resolution = [7, 1];
    assert!(
        NanoDlp
            .encode_layer(&job, 0, &[0; 7], LayerFacts::default())
            .is_err()
    );
    job.resolution = [0, 0];
    assert!(
        NanoDlp
            .encode_layer(&job, 0, &[], LayerFacts::default())
            .is_err()
    );
    job = crate::native::tests_verify::job();
    let mut file = Vec::new();
    assert!(NanoDlp.write_file(&job, &[], &mut file).is_err());
    assert!(file.is_empty());
    assert!(writer_for("nanodlp", "v1").is_none());
}

#[test]
fn manifest_settings_use_post_transition_defaults_and_sample_constants() {
    let mut job = crate::native::tests_verify::job();
    job.transition_layers = 1;
    let layers = crate::native::tests_verify::encoded(&NanoDlp, &job);
    let manifests = manifests(&job, &layers).unwrap();
    for field in [
        "\"FormatVersion\":2",
        "\"Distro\":\"generic\"",
        "\"Profile\":false",
    ] {
        assert!(manifests[0].1.contains(field));
    }
    for field in [
        "\"PWidth\":18",
        "\"PHeight\":11",
        "\"Thickness\":50",
        "\"SupportDepth\":50",
        "\"LayerCount\":3",
        "\"DisplayController\":1",
        "\"ImageMirror\":1",
    ] {
        assert!(manifests[1].1.contains(field));
    }
    for field in ["\"LayersCount\":3", "\"PrintTime\":123", "\"PrintEst\":123"] {
        assert!(manifests[2].1.contains(field));
    }
    for field in [
        "\"Depth\":50",
        "\"SupportDepth\":50",
        "\"SupportLayerNumber\":1",
        "\"TransitionalLayer\":1",
        "\"CureTime\":4",
        "\"SupportCureTime\":30",
        "\"WaitBeforePrint\":1.25",
        "\"SupportWaitBeforePrint\":0.75",
        "\"WaitAfterPrint\":0.75",
        "\"SupportWaitAfterPrint\":0.25",
        "\"WaitHeight\":6",
        "\"SupportWaitHeight\":4",
        "\"TopWait\":1",
        "\"SupportTopWait\":0.5",
        "\"UvPwmValue\":\"0.6\"",
        "\"ShieldBeforeLayer\":\"\"",
        "\"ShieldAfterLayer\":\"\"",
    ] {
        assert!(manifests[3].1.contains(field), "{field}");
    }
}

/// R290, from review: NanoDLP's plate has one thickness; variable layers
/// are refused.
#[test]
fn variable_layers_are_refused() {
    let mut job = crate::native::tests_verify::job();
    job.layers[2].height_mm = job.layers[1].height_mm / 2.0;
    let layers = crate::native::tests_verify::encoded(&NanoDlp, &job);
    let mut out = Vec::new();
    assert!(NanoDlp.write_file(&job, &layers, &mut out).is_err());
}
