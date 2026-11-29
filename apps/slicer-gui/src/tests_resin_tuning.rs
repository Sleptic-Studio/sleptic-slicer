// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
use super::*;

fn libraries(user: &std::path::Path) -> ProfileLibraries {
    let bundled = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/profiles");
    ProfileLibraries::new(Some(user.to_path_buf()), vec![bundled])
}

fn exposure(libraries: &ProfileLibraries, resin: &MaterialId, printer: &PrinterId) -> f64 {
    let (material, _) = libraries.effective_material_by_id(resin).unwrap();
    let printer_profile = libraries.load_printer_by_id(printer).unwrap();
    sc_print_profiles::resolve(&printer_profile, &material, &Default::default())
        .unwrap()
        .material_resolved
        .normal_exposure_sec
        .value()
}

/// R338: tuning a bundled resin changes what it slices with on that
/// printer only, keeps its id (plates and projects still name it), marks it
/// tuned with the manufacturer's values beside, and Reset brings those back.
#[test]
fn a_tuned_resin_slices_with_the_tuned_values_until_reset() {
    let user = tempfile::tempdir().unwrap();
    let libraries = libraries(user.path());
    let resin = MaterialId::new("anycubic-craftsman").unwrap();
    let printer = PrinterId::new("anycubic-photon-mono-m7-pro-pwsz").unwrap();
    let other = PrinterId::new("elegoo-mars-3-ctb").unwrap();
    let before = tuning(&libraries, &resin, &printer, None, None).unwrap();
    assert!(!before.custom && before.manufacturer.is_none());
    let other_before = exposure(&libraries, &resin, &other);

    let mut values = before.values.clone();
    values[0] = "3.3".into();
    save_tuning(&libraries, &resin, &printer, None, None, &values).unwrap();
    assert!(is_tuned(&libraries, &resin));
    assert_eq!(exposure(&libraries, &resin, &printer), 3.3);
    assert_eq!(exposure(&libraries, &resin, &other), other_before, "other printers are untouched");
    let after = tuning(&libraries, &resin, &printer, None, None).unwrap();
    assert_eq!(after.values[0], "3.3");
    assert_eq!(after.manufacturer.as_deref(), Some(before.values.as_slice()));

    reset_tuning(&libraries, &resin).unwrap();
    assert!(!is_tuned(&libraries, &resin));
    assert_eq!(tuning(&libraries, &resin, &printer, None, None).unwrap().values, before.values);
}

/// Every field must be a number; a bad one names the field and saves
/// nothing.
#[test]
fn tuning_refuses_a_field_that_is_not_a_number() {
    let user = tempfile::tempdir().unwrap();
    let libraries = libraries(user.path());
    let resin = MaterialId::new("anycubic-craftsman").unwrap();
    let printer = PrinterId::new("anycubic-photon-mono-m7-pro-pwsz").unwrap();
    let mut values = tuning(&libraries, &resin, &printer, None, None).unwrap().values;
    values[1] = "abc".into();
    let error = save_tuning(&libraries, &resin, &printer, None, None, &values).unwrap_err();
    assert!(error.contains("Bottom exposure"), "{error}");
    values[1] = "20".into();
    values[2] = "4.5".into();
    assert!(save_tuning(&libraries, &resin, &printer, None, None, &values).is_err());
    assert!(!is_tuned(&libraries, &resin));
}

/// A resin the user made has no manufacturer settings: tuning changes it in
/// place and Reset refuses (it would delete the resin).
#[test]
fn the_users_own_resin_is_tuned_in_place_and_never_reset() {
    let user = tempfile::tempdir().unwrap();
    let libraries = libraries(user.path());
    let (mut own, _) = libraries.material_by_id(&MaterialId::new("anycubic-craftsman").unwrap()).unwrap();
    own.identity.id = MaterialId::new("my-resin").unwrap();
    sc_print_profiles::save_material_profile_to_library(user.path(), &own).unwrap();
    let printer = PrinterId::new("anycubic-photon-mono-m7-pro-pwsz").unwrap();
    let mine = MaterialId::new("my-resin").unwrap();
    let opened = tuning(&libraries, &mine, &printer, None, None).unwrap();
    assert!(opened.custom && opened.manufacturer.is_none());
    assert!(!is_tuned(&libraries, &mine));
    let mut values = opened.values;
    values[0] = "4".into();
    save_tuning(&libraries, &mine, &printer, None, None, &values).unwrap();
    assert_eq!(exposure(&libraries, &mine, &printer), 4.0);
    assert!(reset_tuning(&libraries, &mine).is_err());
    assert!(libraries.material_by_id(&mine).is_ok(), "the resin is still there");
}

/// R341: tuning a resin whose settings differ by colour tunes the colour
/// the user has: Black V5 changes, Grey V5 keeps the maker's values.
#[test]
fn tuning_a_colour_leaves_the_other_colours_alone() {
    let user = tempfile::tempdir().unwrap();
    let libraries = libraries(user.path());
    let resin = MaterialId::new("formlabs-standard-v5").unwrap();
    let printer = PrinterId::new("elegoo-mars-4-goo").unwrap();
    let product = Some("Standard Resin V5");
    let black = tuning(&libraries, &resin, &printer, product, Some("Black")).unwrap();
    assert_eq!(black.values[0], "8", "the panel opens on Black's own exposure");
    assert_eq!(tuning(&libraries, &resin, &printer, product, Some("Grey")).unwrap().values[0], "4");
    let mut values = black.values.clone();
    values[0] = "8.5".into();
    save_tuning(&libraries, &resin, &printer, product, Some("Black"), &values).unwrap();
    assert_eq!(tuning(&libraries, &resin, &printer, product, Some("Black")).unwrap().values[0], "8.5");
    assert_eq!(tuning(&libraries, &resin, &printer, product, Some("Grey")).unwrap().values[0], "4", "Grey is untouched");
    assert_eq!(tuning(&libraries, &resin, &printer, product, Some("White")).unwrap().values[0], "7");
}

/// R341: the colour picked beside the resin dropdown is what slicing loads:
/// Formlabs Black V5 prints at 8 s on the Mars 4, Grey at 4 s.
#[test]
fn the_picked_colour_is_what_a_plate_slices_with() {
    let resin = MaterialId::new("formlabs-standard-v5").unwrap();
    let printer = PrinterId::new("elegoo-mars-4-goo").unwrap();
    let exposure = || {
        let (p, m) = crate::slice_projection::load_chosen_profiles(&printer, &resin).unwrap();
        sc_print_profiles::resolve(&p, &m, &Default::default())
            .unwrap()
            .material_resolved
            .normal_exposure_sec
            .value()
    };
    let pick = |color: &str| {
        crate::resin_colors::set(
            "formlabs-standard-v5",
            Some(crate::resin_colors::Pick { product: "Standard Resin V5".into(), color: color.into() }),
        )
    };
    pick("Grey");
    assert_eq!(exposure(), 4.0);
    pick("Black");
    assert_eq!(exposure(), 8.0);
    crate::resin_colors::set("formlabs-standard-v5", None);
}
