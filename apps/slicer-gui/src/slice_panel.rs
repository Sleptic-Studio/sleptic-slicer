// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! The sidebar's Printer and Resin blocks for one window: what their dropdowns
//! list (the catalog, starred profiles and the default first, the scene's own
//! choice selected), and what a pick does (it goes into the document, which
//! then needs saving). They are rebuilt when a scene opens or closes and when
//! Preferences changes the stars or the defaults.

use std::cell::RefCell;
use std::rc::Rc;

use sc_print_primitives::{MaterialId, PrinterId};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::MainWindow;
use crate::preferences_bus::{PreferenceHub, PreferenceEdit, PreferenceWatch};
use crate::profile_catalog::InstalledProfiles;
use crate::scene_document::{SceneDocument, DocumentEvent, Watch};
use crate::slice_selection::{FirstLayerEdit, first_layer_text, read_first_layer_edit};
use crate::slice_selection::{DropdownRows, dropdown_rows, printer_choices, resin_choices};
use crate::slice_selection::{
    ChooserItem, ChooserLine, chooser_brands, chooser_group_lines, chooser_groups, chooser_lines, printer_items,
    resin_items,
};

pub(crate) struct SliceProfileControls {
    profile_catalog_handle: Rc<RefCell<Rc<InstalledProfiles>>>,
    profile_preferences_bus: Rc<PreferenceHub>,
    slice_profile_document: Rc<SceneDocument>,
    slice_profile_window: slint::Weak<MainWindow>,
    // Profile ids in dropdown row order: a picked row number maps back
    // through these.
    printer_picker_profile_ids: RefCell<Vec<PrinterId>>,
    resin_picker_profile_ids: RefCell<Vec<MaterialId>>,
    // The rows behind the full-catalog chooser (R101), in display order;
    // none for a heading.
    chooser_printers: RefCell<Vec<Option<PrinterId>>>,
    chooser_resins: RefCell<Vec<Option<ResinChoice>>>,
    // The brands the chooser filters by, in its order ("Yours" and "All"
    // are not ones).
    chooser_brands: RefCell<Vec<String>>,
    // The brand's group (series or resin kind) open in the chooser (R293);
    // none shows the brand's groups as cards.
    chooser_group: RefCell<Option<String>>,
    // Per chooser row: the group a series card opens.
    chooser_group_rows: RefCell<Vec<Option<String>>>,
    // The resin whose support angle the Supports panel last took, so a
    // refresh does not overwrite the user's own edit of it.
    support_angle_resin: RefCell<Option<MaterialId>>,
    // The resin open in the tuning panel (R338), with the texts as typed.
    tuning: RefCell<Option<crate::resin_tuning::ResinTuning>>,
    // Held for as long as the window lives; dropping these controls ends
    // both subscriptions.
    profile_document_subscription: RefCell<Option<Watch>>,
    profile_preferences_subscription: RefCell<Option<PreferenceWatch>>,
}

impl SliceProfileControls {
    /// Connects the window's printer/resin controls to `document` and the
    /// preferences, fills them once, and returns the controls; the window keeps
    /// them, since they hold the document and preferences subscriptions.
    pub(crate) fn attach_slice_profile_controls(
        window: &MainWindow,
        catalog_cell: Rc<RefCell<Rc<InstalledProfiles>>>,
        prefs: Rc<PreferenceHub>,
        doc: Rc<SceneDocument>,
    ) -> Rc<Self> {
        let ui = window;
        ui.on_settings_match(|label, search| label.to_lowercase().contains(&search.to_lowercase()));
        let controls = Rc::new(Self {
            profile_catalog_handle: catalog_cell,
            profile_preferences_bus: prefs,
            slice_profile_document: doc,
            slice_profile_window: ui.as_weak(),
            printer_picker_profile_ids: RefCell::new(Vec::new()),
            resin_picker_profile_ids: RefCell::new(Vec::new()),
            chooser_printers: RefCell::new(Vec::new()),
            chooser_resins: RefCell::new(Vec::new()),
            chooser_brands: RefCell::new(Vec::new()),
            chooser_group: RefCell::new(None),
            chooser_group_rows: RefCell::new(Vec::new()),
            support_angle_resin: RefCell::new(None),
            tuning: RefCell::new(None),
            profile_document_subscription: RefCell::new(None),
            profile_preferences_subscription: RefCell::new(None),
        });

        {
            let controls = Rc::clone(&controls);
            ui.on_printer_picked(move |index| controls.accept_slice_printer_choice(index));
        }
        {
            let controls = Rc::clone(&controls);
            ui.on_resin_picked(move |index| controls.accept_slice_resin_choice(index));
        }
        {
            let controls = Rc::clone(&controls);
            ui.on_resin_color_picked(move |index| controls.on_resin_color_picked(index));
        }
        {
            let controls = Rc::clone(&controls);
            ui.on_chooser_search_edited(move |_| controls.fill_chooser());
        }
        {
            let controls = Rc::clone(&controls);
            ui.on_chooser_picked(move |index| controls.on_chooser_picked(index));
        }
        {
            let controls = Rc::clone(&controls);
            ui.on_chooser_group_back(move || {
                controls.chooser_group.replace(None);
                controls.fill_chooser();
            });
        }
        {
            let controls = Rc::clone(&controls);
            ui.on_chooser_star(move |index| controls.on_chooser_star(index));
        }
        {
            let controls = Rc::clone(&controls);
            ui.on_chooser_open_requested(move |kind| controls.open_chooser(kind));
        }
        {
            let controls = Rc::clone(&controls);
            ui.on_chooser_tune(move |index| controls.on_chooser_tune(index));
        }
        {
            let controls = Rc::clone(&controls);
            ui.on_chooser_reset(move |index| controls.on_chooser_reset(index));
        }
        {
            let controls = Rc::clone(&controls);
            ui.on_tune_edited(move |index, text| {
                if let Some(tuning) = controls.tuning.borrow_mut().as_mut()
                    && let Some(value) = usize::try_from(index).ok().and_then(|i| tuning.values.get_mut(i))
                {
                    *value = text.to_string();
                }
            });
        }
        {
            let controls = Rc::clone(&controls);
            ui.on_tune_save(move || controls.on_tune_save());
        }
        {
            let controls = Rc::clone(&controls);
            ui.on_tune_reset(move || controls.on_tune_reset());
        }
        {
            let controls = Rc::clone(&controls);
            ui.on_chooser_brand_picked(move |index| controls.on_chooser_brand(index));
        }
        {
            let controls = Rc::clone(&controls);
            ui.on_first_layer_edited(move |text| {
                controls.accept_first_layer_override_text(&text)
            });
        }

        {
            let controls = Rc::clone(&controls);
            ui.on_process_setting_edited(move |id, text| {
                let changed = controls
                    .slice_profile_document
                    .chosen_printer()
                    .zip(controls.slice_profile_document.chosen_resin())
                    .and_then(|(p, m)| crate::slice_projection::load_chosen_profiles(&p, &m).ok())
                    .is_some_and(|(printer, _)| {
                        crate::process_settings::edit_constrained(
                            &mut controls.slice_profile_document.process_overrides.borrow_mut(),
                            &printer.constraints,
                            id,
                            &text,
                        )
                    });
                if changed {
                    controls.slice_profile_document.process_changed();
                }
                controls.rebuild_slice_profile_options();
            });
        }
        {
            let controls = Rc::clone(&controls);
            ui.on_process_aa_picked(move |index| {
                let next = crate::aa_level::scene_aa_from_combo_index(index);
                if controls.slice_profile_document.scene_aa.replace(next) != next {
                    controls.slice_profile_document.process_changed();
                }
                controls.rebuild_slice_profile_options();
            });
        }
        // A scene opening (its saved choice is preselected), emptying or
        // changing its settings refills the dropdowns.
        {
            let weak = Rc::downgrade(&controls);
            let sub = controls.slice_profile_document.watch(move |event| {
                if matches!(
                    event,
                    DocumentEvent::Opened
                        | DocumentEvent::Emptied
                        | DocumentEvent::SettingsChanged
                        | DocumentEvent::ChoiceChanged
                        | DocumentEvent::Regrouped
                ) && let Some(controls) = weak.upgrade()
                {
                    controls.rebuild_slice_profile_options();
                }
            });
            *controls.profile_document_subscription.borrow_mut() = Some(sub);
        }

        // So do Preferences changes to stars, defaults or profiles.
        {
            let weak = Rc::downgrade(&controls);
            let sub = controls.profile_preferences_bus.watch_preferences(move |_snap, change| {
                use PreferenceEdit as Pc;
                let shown_here =
                    matches!(change, Pc::AaLevel | Pc::Favourites | Pc::DefaultPrinter | Pc::DefaultResin | Pc::Profiles);
                if shown_here && let Some(controls) = weak.upgrade() {
                    if matches!(change, PreferenceEdit::Profiles) {
                        *controls.profile_catalog_handle.borrow_mut() = Rc::new(InstalledProfiles::scan_libraries(
                            &sc_print_profiles::ProfileLibraries::platform_default(),
                        ));
                    }
                    if matches!(change, PreferenceEdit::AaLevel) {
                        controls.slice_profile_document.process_changed();
                    }
                    controls.rebuild_slice_profile_options();
                }
            });
            *controls.profile_preferences_subscription.borrow_mut() = Some(sub);
        }

        controls.rebuild_slice_profile_options();
        controls
    }

    /// Recomputes both dropdowns (catalog, stars, defaults, the scene's
    /// choice) and the panel's other fields, and writes them to the window.
    fn rebuild_slice_profile_options(&self) {
        let Some(ui) = self.slice_profile_window.upgrade() else {
            return;
        };
        let snapshot = self.profile_preferences_bus.current_values();
        ui.set_process_aa_index(crate::aa_level::aa_row_of(
            self.slice_profile_document.scene_aa.get().unwrap_or(snapshot.aa_level),
        ));
        ui.set_process_aa_modified(self.slice_profile_document.scene_aa.get().is_some());
        let catalog = self.profile_catalog_handle.borrow().clone();

        // Materialize soft defaults so rendering, slicing, saving and dumps agree.
        // Not user edits: they leave the document clean.
        if self.slice_profile_document.chosen_printer().is_none() {
            self.slice_profile_document.fill_default_printer(
                catalog.printer_in_effect(snapshot.default_printer.as_ref()),
            );
        }
        if self.slice_profile_document.chosen_resin().is_none() {
            let effective = catalog
                .usual_resin_for(self.slice_profile_document.chosen_printer().as_ref())
                .or_else(|| snapshot.default_resin.clone());
            self.slice_profile_document.fill_default_resin(effective);
        }
        // R314: a built-in resin in use (a default from before, or the
        // fallback) gives way to a real one.
        if let Some(instead) = self
            .slice_profile_document
            .chosen_resin()
            .and_then(|id| catalog.resin_instead_of_builtin(&id, &snapshot.favourite_resins))
        {
            self.slice_profile_document.choose_resin(Some(instead));
        }

        let doc = &self.slice_profile_document;
        let (printers, mut resins) = (printer_choices(catalog.printers()), resin_choices(catalog.resin_list()));
        // R323: "Anycubic ABS-Like Resin Pro 2", the product in use, where
        // one resin profile covers several products.
        for (id, caption) in &mut resins {
            let product = crate::resin_colors::chosen_product_label(id.as_str());
            if let Some(entry) = catalog.resin_list().iter().find(|r| &r.id == id).filter(|_| !product.is_empty()) {
                *caption = format!("{} {}", entry.brand.trim(), product);
            }
        }
        let stars = (&snapshot.favourite_printers, &snapshot.favourite_resins);
        let defaults = (snapshot.default_printer.as_ref(), snapshot.default_resin.as_ref());
        let printer = dropdown_rows(&printers, stars.0, defaults.0, doc.chosen_printer().as_ref());
        let resin = dropdown_rows(&resins, stars.1, defaults.1, doc.chosen_resin().as_ref());

        // Rows first, then the selected row: the selection is bound both
        // ways, and new rows may clamp it.
        ui.set_printer_choices(labels_model(&printer, crate::i18n::tr!("More printers...").to_string()));
        ui.set_printer_choice(printer.selected_row);
        ui.set_resin_choices(labels_model(&resin, crate::i18n::tr!("More resins...").to_string()));
        ui.set_resin_choice(resin.selected_row);
        if let Some(option) = usize::try_from(resin.selected_row)
            .ok()
            .and_then(|i| resin.rows.get(i))
        {
            // The models are drawn in this colour too (R121); the list is the
            // products this resin is sold as and their colours (R305).
            let id = option.id.as_str();
            ui.set_resin_color(crate::resin_colors::body_color(id, &option.caption));
            ui.set_resin_color_label(crate::resin_colors::chosen_product_label(id).into());
            ui.set_resin_clear(crate::resin_colors::chosen(id).is_some_and(|(_, c)| c.clear));
            ui.set_resin_color_rows(ModelRc::new(VecModel::from(resin_color_rows(id))));
        }
        // Each profile's own picture (R100); none leaves the drawn one.
        use crate::product_pictures::{Kind, picture};
        ui.set_printer_picture(
            usize::try_from(printer.selected_row)
                .ok()
                .and_then(|i| printer.rows.get(i))
                .and_then(|o| picture(Kind::Printer, o.id.as_str()))
                .unwrap_or_default(),
        );
        ui.set_resin_picture(
            usize::try_from(resin.selected_row)
                .ok()
                .and_then(|i| resin.rows.get(i))
                .and_then(|o| picture(Kind::Resin, o.id.as_str()))
                .unwrap_or_default(),
        );
        ui.set_first_layer_text(
            first_layer_text(self.slice_profile_document.chosen_first_layer()).into(),
        );

        if let (Some(printer), Some(resin)) = (
            self.slice_profile_document
                .chosen_printer()
                .or(snapshot.default_printer),
            self.slice_profile_document.chosen_resin().or(snapshot.default_resin),
        ) && let Ok((printer, material)) =
            crate::slice_projection::load_chosen_profiles(&printer, &resin)
        {
            // The resin decides which overhangs need supports (R78): a
            // flexible resin sags where a rigid one holds.
            let angle = material.defaults().support_overhang_angle();
            ui.set_resin_support_summary(
                crate::i18n::tr!(
                    "Supports overhangs under {}° ({} resin)",
                    angle.round(),
                    material.identity().family.as_str()
                )
                .into(),
            );
            if self.support_angle_resin.borrow().as_ref() != Some(&resin) {
                ui.set_support_overhang_angle_deg(angle.to_string().into());
                *self.support_angle_resin.borrow_mut() = Some(resin.clone());
            }
            let h = &printer.hardware;
            let v = h.build_volume();
            let pixels = h.pixel_resolution();
            let pitch = h.pixel_size_microns();
            // Rounded (R94: "16.80003004807692 x 24.703125 um" read as noise).
            ui.set_printer_summary(crate::i18n::tr!(
                "{} x {} mm plate, {} mm tall · {} x {} px, {} µm pixels",
                short_number(v.x_mm()),
                short_number(v.y_mm()),
                short_number(v.z_mm()),
                pixels.x(),
                pixels.y(),
                if (pitch.x.value() - pitch.y.value()).abs() < 0.05 {
                    short_number(pitch.x.value())
                } else {
                    format!(
                        "{} x {}",
                        short_number(pitch.x.value()),
                        short_number(pitch.y.value())
                    )
                }
            ));
            // Only worth a line when the printer actually mirrors the image.
            let m = h.mirror();
            ui.set_mirror_summary(match (m.x, m.y) {
                (false, false) => "".into(),
                (true, false) => crate::i18n::tr!("Output image mirrored in X"),
                (false, true) => crate::i18n::tr!("Output image mirrored in Y"),
                (true, true) => crate::i18n::tr!("Output image mirrored in X and Y"),
            });
            if let Ok(config) = sc_print_profiles::resolve(
                &printer,
                &material,
                &self.slice_profile_document.process_overrides.borrow(),
            ) {
                ui.set_process_settings(crate::process_settings::rows(
                    &config,
                    &self.slice_profile_document.process_overrides.borrow(),
                ));
                let m = &config.material_resolved;
                ui.set_process_summary(crate::i18n::tr!(
                    "Transition layers: {} | Light-off: {} s",
                    m.transition_layers,
                    m.light_off_delay_s
                ));
            }
        }
        *self.printer_picker_profile_ids.borrow_mut() = printer.rows.into_iter().map(|o| o.id).collect();
        *self.resin_picker_profile_ids.borrow_mut() = resin.rows.into_iter().map(|o| o.id).collect();
    }

    fn accept_slice_printer_choice(&self, index: i32) {
        // The last row, "More printers...", opens the full chooser.
        if usize::try_from(index).ok() == Some(self.printer_picker_profile_ids.borrow().len()) {
            self.open_chooser(1);
            return;
        }
        let Some(id) = profile_id_at_picker_position(&self.printer_picker_profile_ids.borrow(), index) else {
            return;
        };
        if self.slice_profile_document.choose_printer(Some(id)) {
            self.rebuild_slice_profile_options();
        }
    }

    fn accept_slice_resin_choice(&self, index: i32) {
        if usize::try_from(index).ok() == Some(self.resin_picker_profile_ids.borrow().len()) {
            self.open_chooser(2);
            return;
        }
        let Some(id) = profile_id_at_picker_position(&self.resin_picker_profile_ids.borrow(), index) else {
            return;
        };
        if self.slice_profile_document.choose_resin(Some(id)) {
            self.rebuild_slice_profile_options();
        }
    }

    /// A colour in the sidebar's list (R305): the product and colour of the
    /// selected resin the user has.
    fn on_resin_color_picked(&self, index: i32) {
        let Some(id) = self.slice_profile_document.chosen_resin() else {
            return;
        };
        if let Some(pick) = usize::try_from(index).ok().and_then(|i| colour_pick_at(id.as_str(), i)) {
            crate::resin_colors::set(id.as_str(), Some(pick));
            // R341: a colour can print with its own settings.
            self.slice_profile_document.resin_profile_changed();
        }
        self.rebuild_slice_profile_options();
    }

    /// Opens the full-catalog chooser: 1 printers, 2 resins. The dropdown
    /// goes back to the current choice (its "More..." row is not a choice).
    pub(crate) fn open_chooser(&self, kind: i32) {
        let Some(ui) = self.slice_profile_window.upgrade() else {
            return;
        };
        ui.set_chooser_search("".into());
        ui.set_chooser_kind(kind);
        // Open on the brand of what is in use, so its series are in view.
        let catalog = self.profile_catalog_handle.borrow().clone();
        // Open on the brand and series (or resin kind) of what is in use.
        let (current_brand, current_group) = if kind == 1 {
            let current = self.slice_profile_document.chosen_printer();
            printer_items(catalog.printers())
                .into_iter()
                .find(|p| Some(&p.id) == current.as_ref())
                .map(|p| (p.brand, p.group))
                .unzip()
        } else {
            let current = self.slice_profile_document.chosen_resin();
            resin_items(catalog.resin_list())
                .into_iter()
                .find(|r| Some(&r.id) == current.as_ref())
                .map(|r| (r.brand, r.group))
                .unzip()
        };
        self.chooser_group.replace(current_group);
        let brands = if kind == 1 {
            chooser_brands(&printer_items(catalog.printers()))
        } else {
            chooser_brands(&resin_items(catalog.resin_list()))
        };
        // 0 is "Yours", 1 "All", then the brands.
        let shown = current_brand
            .and_then(|brand| brands.iter().position(|b| b.eq_ignore_ascii_case(brand.trim())))
            .map_or(1, |at| at + 2);
        ui.set_chooser_brand(i32::try_from(shown).unwrap_or(0));
        self.fill_chooser();
        self.rebuild_slice_profile_options();
    }

    /// A brand in the chooser's list (0 "Yours", 1 all of them).
    fn on_chooser_brand(&self, index: i32) {
        let Some(ui) = self.slice_profile_window.upgrade() else {
            return;
        };
        ui.set_chooser_brand(index);
        self.chooser_group.replace(None);
        self.fill_chooser();
    }

    /// Rebuilds the chooser rows for its kind and search text.
    fn fill_chooser(&self) {
        use crate::product_pictures::{Kind, picture};
        let Some(ui) = self.slice_profile_window.upgrade() else {
            return;
        };
        let search = ui.get_chooser_search().to_lowercase();
        let snapshot = self.profile_preferences_bus.current_values();
        let catalog = self.profile_catalog_handle.borrow().clone();
        // Every typed word starts a word of the name: "saturn 4" finds the
        // Saturn 4 models, not the Saturn 2 14K.
        let matches = |label: &str| {
            let label = label.to_lowercase();
            let words: Vec<&str> = label
                .split(|c: char| !c.is_alphanumeric())
                .filter(|w| !w.is_empty())
                .collect();
            search
                .split(|c: char| !c.is_alphanumeric())
                .filter(|w| !w.is_empty())
                .all(|typed| words.iter().any(|w| w.starts_with(typed)))
        };
        let kind = ui.get_chooser_kind();
        let printers = printer_items(catalog.printers());
        // R305: the resins as the products they are sold as (Anycubic's
        // ABS-like kind lists ABS-Like Resin 2.0, 3.0 and Pro 2, as a printer
        // series lists its models); "Your resins" lists the profiles.
        let resins = resin_product_items(catalog.resin_list());
        let profiles = resin_profile_items(catalog.resin_list());
        let brands = if kind == 1 { chooser_brands(&printers) } else { chooser_brands(&resins) };
        let mut brand_labels: Vec<SharedString> = vec![
            if kind == 1 { crate::i18n::tr!("Your printers") } else { crate::i18n::tr!("Your resins") }.to_string().into(),
            crate::i18n::tr!("All").to_string().into(),
        ];
        brand_labels.extend(brands.iter().map(|b| SharedString::from(b.as_str())));
        ui.set_chooser_brands(ModelRc::new(VecModel::from(brand_labels)));
        let searching = !search.trim().is_empty();
        if searching {
            ui.set_chooser_brand(1);
        }
        let at = usize::try_from(ui.get_chooser_brand()).unwrap_or(1);
        // What the list shows (R293): your own choices, everything, a brand's
        // groups as cards, or one group's items.
        let view = match (searching, at) {
            (true, _) | (false, 1) => ChooserView::Lines(None),
            (false, 0) => ChooserView::Yours,
            (false, n) => match brands.get(n - 2) {
                None => ChooserView::Lines(None),
                Some(brand) => {
                    let groups =
                        if kind == 1 { chooser_groups(&printers, brand).len() } else { chooser_groups(&resins, brand).len() };
                    match self.chooser_group.borrow().clone() {
                        Some(group) => ChooserView::Group(brand.clone(), group),
                        // One group (or none named): its items at once.
                        None if groups <= 1 => ChooserView::Lines(Some(brand.clone())),
                        None => ChooserView::Groups(brand.clone()),
                    }
                }
            },
        };
        ui.set_chooser_group_name(match &view {
            ChooserView::Group(brand, group) if !group.is_empty() => format!("{brand} \u{b7} {group}").into(),
            ChooserView::Group(brand, _) => brand.as_str().into(),
            _ => SharedString::default(),
        });
        let snapshot_printers = &snapshot.favourite_printers;
        let snapshot_resins = &snapshot.favourite_resins;
        let mut group_rows = Vec::new();
        let rows = if kind == 1 {
            let current = self.slice_profile_document.chosen_printer();
            let (rows, ids) = chooser_view_rows(
                &printers,
                &view,
                &matches,
                |id| snapshot_printers.contains(id),
                |id| current.as_ref() == Some(id),
                |id| picture(Kind::Printer, id.as_str()).unwrap_or_default(),
                &mut group_rows,
                crate::i18n::tr!("{} printers"),
            );
            *self.chooser_printers.borrow_mut() = ids;
            rows
        } else {
            let current = self.slice_profile_document.chosen_resin();
            let have = current.as_ref().and_then(|id| crate::resin_colors::chosen(id.as_str())).map(|(p, _)| p.name.clone());
            let (rows, ids) = chooser_view_rows(
                if matches!(view, ChooserView::Yours) { &profiles } else { &resins },
                &view,
                &matches,
                |choice| snapshot_resins.contains(&choice.id) && is_product_in_use(choice),
                |choice| {
                    current.as_ref() == Some(&choice.id)
                        && (choice.product.is_empty() || have.as_deref() == Some(choice.product.as_str()))
                },
                |choice| picture(Kind::Resin, choice.id.as_str()).unwrap_or_default(),
                &mut group_rows,
                crate::i18n::tr!("{} resins"),
            );
            // R338: say which resins the user tuned.
            let libraries = sc_print_profiles::ProfileLibraries::platform_default();
            let mut rows = rows;
            for (row, id) in rows.iter_mut().zip(&ids) {
                row.tuned = id.as_ref().is_some_and(|c| crate::resin_tuning::is_tuned(&libraries, &c.id));
            }
            *self.chooser_resins.borrow_mut() = ids;
            rows
        };
        *self.chooser_group_rows.borrow_mut() = group_rows;
        *self.chooser_brands.borrow_mut() = brands;
        ui.set_chooser_rows(ModelRc::new(VecModel::from(rows)));
    }

    /// A chooser row was clicked: use it, keep it in the dropdown, close.
    fn on_chooser_picked(&self, index: i32) {
        let Some(ui) = self.slice_profile_window.upgrade() else {
            return;
        };
        // A series card opens its series; a heading is not a choice.
        if let Some(group) = usize::try_from(index)
            .ok()
            .and_then(|i| self.chooser_group_rows.borrow().get(i).cloned().flatten())
        {
            self.chooser_group.replace(Some(group));
            self.fill_chooser();
            return;
        }
        if ui.get_chooser_kind() == 1 {
            let Some(id) = profile_id_at_picker_position(&self.chooser_printers.borrow(), index).flatten() else {
                return;
            };
            self.set_favourite_printer(&id, true);
            self.slice_profile_document.choose_printer(Some(id));
        } else {
            let Some(choice) = profile_id_at_picker_position(&self.chooser_resins.borrow(), index).flatten() else {
                return;
            };
            // A product is the one the user has (R306); the colour is picked
            // beside the dropdown (R310), kept when this product is sold in
            // it, else the product's first.
            use_product(&choice);
            self.set_favourite_resin(&choice.id, true);
            if !self.slice_profile_document.choose_resin(Some(choice.id)) {
                // The same resin in another product (R341: it can print
                // with its own settings).
                self.slice_profile_document.resin_profile_changed();
            }
        }
        ui.set_chooser_kind(0);
        self.rebuild_slice_profile_options();
    }

    /// A chooser row's star: add it to or remove it from the dropdown.
    fn on_chooser_star(&self, index: i32) {
        let Some(ui) = self.slice_profile_window.upgrade() else {
            return;
        };
        let snapshot = self.profile_preferences_bus.current_values();
        if ui.get_chooser_kind() == 1 {
            if let Some(id) = profile_id_at_picker_position(&self.chooser_printers.borrow(), index).flatten() {
                let keep = !snapshot.favourite_printers.contains(&id);
                self.set_favourite_printer(&id, keep);
            }
        } else if let Some(choice) = profile_id_at_picker_position(&self.chooser_resins.borrow(), index).flatten() {
            // R323: a star belongs to one product. Starring another product of
            // a starred resin moves the star to it (it becomes the product in
            // use), it does not unstar the resin.
            let starred = snapshot.favourite_resins.contains(&choice.id) && is_product_in_use(&choice);
            if !starred {
                use_product(&choice);
            }
            self.set_favourite_resin(&choice.id, !starred);
            self.rebuild_slice_profile_options();
        }
        self.fill_chooser();
    }

    /// The resin behind chooser row `index`, if it is one.
    fn chooser_resin_at(&self, index: i32) -> Option<MaterialId> {
        profile_id_at_picker_position(&self.chooser_resins.borrow(), index)
            .flatten()
            .map(|choice| choice.id)
    }

    /// A resin's "..." menu, Tune settings (R338): opens the tuning panel
    /// with what it prints with on the printer in use.
    fn on_chooser_tune(&self, index: i32) {
        if let Some(resin) = self.chooser_resin_at(index) {
            self.open_tuning(&resin);
        }
    }

    pub(crate) fn open_tuning(&self, resin: &MaterialId) {
        let Some(ui) = self.slice_profile_window.upgrade() else {
            return;
        };
        let printer = self
            .slice_profile_document
            .chosen_printer()
            .or_else(|| self.profile_preferences_bus.current_values().default_printer);
        let Some(printer) = printer else {
            ui.set_tune_title(crate::i18n::tr!("Tune resin"));
            ui.set_tune_subtitle(SharedString::default());
            ui.set_tune_rows(ModelRc::default());
            ui.set_tune_message(crate::i18n::tr!("Choose a printer first: settings are tuned for one printer."));
            ui.set_tune_can_reset(false);
            self.tuning.replace(None);
            ui.set_tune_open(true);
            return;
        };
        let libraries = sc_print_profiles::ProfileLibraries::platform_default();
        let (product, color) = crate::resin_colors::chosen_names(resin.as_str());
        match crate::resin_tuning::tuning(&libraries, resin, &printer, product.as_deref(), color.as_deref()) {
            Ok(tuning) => {
                self.show_tuning(&ui, &tuning);
                self.tuning.replace(Some(tuning));
                ui.set_tune_open(true);
            }
            Err(error) => {
                ui.set_tune_message(error.into());
                ui.set_tune_open(true);
            }
        }
    }

    fn show_tuning(&self, ui: &MainWindow, tuning: &crate::resin_tuning::ResinTuning) {
        let catalog = self.profile_catalog_handle.borrow().clone();
        let printer_name = printer_items(catalog.printers())
            .into_iter()
            .find(|p| p.id == tuning.printer)
            .map(|p| if p.brand.is_empty() { p.label } else { format!("{} {}", p.brand, p.label) })
            .unwrap_or_else(|| tuning.printer.to_string());
        let named = match (&tuning.product, &tuning.color) {
            (Some(product), Some(color)) if crate::resin_colors::products(tuning.resin.as_str()).len() > 1 => {
                format!("{} ({product}, {color})", tuning.name)
            }
            (_, Some(color)) => format!("{} ({color})", tuning.name),
            _ => tuning.name.clone(),
        };
        ui.set_tune_title(crate::i18n::tr!("Tune {}", named));
        let subtitle = if tuning.custom {
            crate::i18n::tr!("On the {}. This is your own resin, so these are its settings.", printer_name)
        } else if tuning.manufacturer.is_some() {
            crate::i18n::tr!(
                "On the {}. You tuned this resin; the manufacturer's values are under each field.",
                printer_name
            )
        } else {
            crate::i18n::tr!(
                "On the {}. These are the manufacturer's settings; change any to tune it. Every plate on this resin uses them.",
                printer_name
            )
        };
        ui.set_tune_subtitle(subtitle);
        let rows: Vec<crate::TuneRow> = crate::resin_tuning::FIELDS
            .iter()
            .enumerate()
            .map(|(i, field)| {
                let (label, unit) = field.label();
                let value = tuning.values.get(i).cloned().unwrap_or_default();
                let original = tuning
                    .manufacturer
                    .as_ref()
                    .and_then(|m| m.get(i).cloned())
                    .filter(|o| *o != value)
                    .unwrap_or_default();
                crate::TuneRow { label: label.into(), unit: unit.into(), value: value.into(), original: original.into() }
            })
            .collect();
        ui.set_tune_rows(ModelRc::new(VecModel::from(rows)));
        ui.set_tune_message(SharedString::default());
        ui.set_tune_can_reset(tuning.manufacturer.is_some());
    }

    /// The tuning panel's Save: the resin's settings for this printer are
    /// the typed ones from now on, on every plate that uses it.
    fn on_tune_save(&self) {
        let Some(ui) = self.slice_profile_window.upgrade() else {
            return;
        };
        let Some(tuning) = self.tuning.borrow().clone() else {
            ui.set_tune_open(false);
            return;
        };
        let libraries = sc_print_profiles::ProfileLibraries::platform_default();
        match crate::resin_tuning::save_tuning(
            &libraries,
            &tuning.resin,
            &tuning.printer,
            tuning.product.as_deref(),
            tuning.color.as_deref(),
            &tuning.values,
        ) {
            Ok(()) => {
                ui.set_tune_open(false);
                self.tuning.replace(None);
                self.resin_settings_changed();
            }
            Err(error) => ui.set_tune_message(error.into()),
        }
    }

    /// The tuning panel's Reset: back to the manufacturer's settings.
    fn on_tune_reset(&self) {
        let Some(ui) = self.slice_profile_window.upgrade() else {
            return;
        };
        let Some(tuning) = self.tuning.borrow().clone() else {
            return;
        };
        let libraries = sc_print_profiles::ProfileLibraries::platform_default();
        match crate::resin_tuning::reset_tuning(&libraries, &tuning.resin) {
            Ok(()) => {
                ui.set_tune_open(false);
                self.tuning.replace(None);
                self.resin_settings_changed();
            }
            Err(error) => ui.set_tune_message(error.into()),
        }
    }

    /// A resin's "..." menu, Reset to manufacturer settings.
    fn on_chooser_reset(&self, index: i32) {
        let Some(resin) = self.chooser_resin_at(index) else {
            return;
        };
        let libraries = sc_print_profiles::ProfileLibraries::platform_default();
        if crate::resin_tuning::reset_tuning(&libraries, &resin).is_ok() {
            self.resin_settings_changed();
        }
    }

    /// A resin profile changed on disk: the catalog is read again, the held
    /// slice is out of date, and the sidebar shows the new values.
    fn resin_settings_changed(&self) {
        self.profile_preferences_bus.edit_preferences(|_| PreferenceEdit::Profiles);
        self.slice_profile_document.resin_profile_changed();
        self.rebuild_slice_profile_options();
        if self.slice_profile_window.upgrade().is_some_and(|ui| ui.get_chooser_kind() == 2) {
            self.fill_chooser();
        }
    }

    fn set_favourite_printer(&self, id: &PrinterId, keep: bool) {
        if self.profile_preferences_bus.current_values().favourite_printers.contains(id) == keep {
            return;
        }
        let id = id.clone();
        self.profile_preferences_bus.edit_preferences(move |snap| {
            if keep {
                snap.favourite_printers.insert(id);
            } else {
                snap.favourite_printers.remove(&id);
            }
            PreferenceEdit::Favourites
        });
    }

    fn set_favourite_resin(&self, id: &MaterialId, keep: bool) {
        if self.profile_preferences_bus.current_values().favourite_resins.contains(id) == keep {
            return;
        }
        let id = id.clone();
        self.profile_preferences_bus.edit_preferences(move |snap| {
            if keep {
                snap.favourite_resins.insert(id);
            } else {
                snap.favourite_resins.remove(&id);
            }
            PreferenceEdit::Favourites
        });
    }

    /// The first-layer field was typed in: blank drops this print's own
    /// first layer height, a number in mm sets it, and anything else (a
    /// number half typed) changes nothing. The field is not rewritten here,
    /// which would move the text under the user's cursor.
    fn accept_first_layer_override_text(&self, text: &str) {
        let height = match read_first_layer_edit(text) {
            FirstLayerEdit::Ignored => return,
            FirstLayerEdit::Unset => None,
            FirstLayerEdit::Height(mm) => Some(mm),
        };
        let doc = &self.slice_profile_document;
        if doc.choose_first_layer(height) {
            doc.process_changed();
        }
    }
}

/// The id on dropdown row `index`; none for -1 (nothing picked) or a row
/// past the list (the trailing "More..." row).
fn profile_id_at_picker_position<Id: Clone>(ids: &[Id], index: i32) -> Option<Id> {
    let row = usize::try_from(index).ok()?;
    ids.get(row).cloned()
}

/// The dropdown's rows: every option's label, then `more`, the row that
/// opens the full-catalog chooser (R101).
fn labels_model<Id>(model: &DropdownRows<Id>, more: String) -> ModelRc<SharedString> {
    let mut rows: Vec<SharedString> = Vec::with_capacity(model.rows.len() + 1);
    rows.extend(model.rows.iter().map(|o| SharedString::from(o.caption.as_str())));
    rows.push(more.into());
    ModelRc::new(VecModel::from(rows))
}

/// A length or size for display: at most one decimal, none when whole
/// (223.642 -> "223.6", 230.0 -> "230").
pub(crate) fn short_number(value: f64) -> String {
    let text = format!("{value:.1}");
    text.strip_suffix(".0").map(str::to_owned).unwrap_or(text)
}

#[cfg(test)]
mod short_number_tests {
    /// R94: printer sizes and pixel pitches read rounded.
    #[test]
    fn sizes_read_with_at_most_one_decimal() {
        assert_eq!(super::short_number(223.642), "223.6");
        assert_eq!(super::short_number(230.0), "230");
        assert_eq!(super::short_number(16.80003004807692), "16.8");
        assert_eq!(super::short_number(24.703125), "24.7");
    }
}

/// The colour of a resin for its bottle picture, from the colour named in its
/// profile name (R99): profiles have no colour field. Grey otherwise, like
/// most standard resins.
pub(crate) fn resin_color(name: &str) -> slint::Color {
    let name = name.to_lowercase();
    const COLOURS: &[(&[&str], [u8; 3])] = &[
        (&["black"], [0x4a, 0x4a, 0x4e]),
        (&["white", "ivory"], [0xf2, 0xf2, 0xee]),
        (&["red"], [0xd9, 0x44, 0x3b]),
        (&["blue", "cyan"], [0x3d, 0x7e, 0xe0]),
        (&["glow"], [0xc8, 0xf0, 0xb4]),
        (&["green"], [0x3f, 0xa3, 0x5b]),
        (&["yellow"], [0xf2, 0xc2, 0x30]),
        (&["orange"], [0xf0, 0x8a, 0x2c]),
        (&["pink"], [0xec, 0x7f, 0xb0]),
        (&["purple", "violet"], [0x8a, 0x5c, 0xd6]),
        (&["beige", "skin", "tan", "sand"], [0xe3, 0xca, 0xa5]),
        (&["clear", "transparent", "translucent"], [0xcf, 0xe8, 0xf5]),
        (&["grey", "gray"], [0x8c, 0x91, 0x96]),
    ];
    let words: Vec<&str> = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let [r, g, b] = COLOURS
        .iter()
        .find(|(keys, _)| keys.iter().any(|k| words.contains(k)))
        .map_or([0x9a, 0xa0, 0xa6], |(_, rgb)| *rgb);
    slint::Color::from_rgb_u8(r, g, b)
}

#[cfg(test)]
mod resin_color_tests {
    /// R317: every resin on the maintainer's list is in the catalog, as a
    /// profile or as a product under one (brand, product as shown).
    #[test]
    fn the_maintainers_resin_list_is_in_the_catalog() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/profiles");
        let catalog = crate::profile_catalog::InstalledProfiles::scan_libraries(
            &sc_print_profiles::ProfileLibraries::new(None, vec![root]),
        );
        let shown: Vec<(String, String)> = super::resin_product_items(catalog.resin_list())
            .into_iter()
            .map(|i| (i.brand.to_lowercase(), i.label))
            .collect();
        let wanted: &[(&str, &[&str])] = &[
            ("anycubic", &["Standard Resin", "Standard Resin V2", "Standard Resin+", "ABS-Like Resin 2.0", "ABS-Like Resin 3.0",
                "ABS-Like Resin Pro 2", "Water-Wash Resin 2.0", "Water-Wash ABS-Like Resin 3.0", "Water-Wash ABS-Like Resin V2",
                "Plant-Based UV Resin 2.0", "High Speed Resin 2.0", "Tough Resin 2.0", "Tough Resin Ultra", "High Clear Resin",
                "DLP Craftsman Resin", "14K Texture Resin", "Rigid 100 Resin", "Bio Resin"]),
            ("elegoo", &["Standard Resin", "Standard Resin V2.0", "8K Standard Resin", "ABS-Like Resin V2.0", "ABS-Like Resin V3.0",
                "8K ABS-Like Resin V3.0", "Water-Washable Resin V2.0", "8K Water-Washable Resin V2.0", "Water-Washable ABS-Like Resin",
                "8K Water-Washable ABS-Like Resin", "Standard Plant-Based Resin"]),
            ("sunlu", &["Standard Resin", "Standard Plus Resin", "14K Standard Resin", "ABS-Like Resin", "14K ABS-Like Resin",
                "Water-Wash Standard Resin", "Water-Wash ABS-Like Resin", "Nylon-Like Resin"]),
            ("siraya tech", &["Fast ABS-Like", "Fast Tough", "Fast Mecha", "Blu", "Blu Lava", "Blu Easy", "Tenacious",
                "Tenacious Easy", "Sculpt", "Build", "Cast"]),
            ("phrozen", &["Aqua 4K", "Aqua 8K", "Aqua Hyperfine", "Aqua Clear Plus", "ABS-Like Resin", "Water-Washable Resin",
                "Speed Resin", "Speed Plus Resin", "ONYX Impact Plus", "ONYX Rigid Pro 410", "Nylon Green", "Rock-Black Stiff",
                "TR300 Ultra-High Temp"]),
            ("formlabs", &["Standard Resin V5", "Clear Resin V5", "Tough 1000 Resin", "Tough 1500 Resin", "Tough 2000 Resin",
                "Rigid 4000 Resin", "Rigid 10K Resin", "High Temp Resin", "Flexible 80A Resin", "Elastic 50A Resin",
                "Silicone 40A Resin", "Castable Wax Resin", "Draft Resin", "Flame Retardant Resin", "Precision Model Resin"]),
            ("liqcreate", &["Premium Tough", "Premium Model", "Strong-X", "Clear Impact", "Deep Blue", "Tough-X", "Flexible-X",
                "Premium Flex", "Wax Castable", "Dental Model Pro", "Gingiva Mask", "Composite-X"]),
            ("resione", &["TH72", "F69", "F80", "M58", "G217", "M70", "K+"]),
            ("esun", &["Water Washable Resin", "PW100 PLA Water-Washable", "PH100 eResin-PLA Pro", "Hard-Tough Resin",
                "S300 Standard Resin"]),
        ];
        let mut missing = Vec::new();
        for (brand, products) in wanted {
            for product in *products {
                if !shown.iter().any(|(b, l)| b == brand && l == product) {
                    missing.push(format!("{brand}: {product}"));
                }
            }
        }
        assert!(missing.is_empty(), "missing: {missing:?}");
    }

    /// R306, R307: the chooser lists each product by the maker's name: the
    /// ABS-like profile as its three products, a one-product profile by its
    /// product's name.
    #[test]
    fn the_chooser_lists_products_by_their_names() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/profiles");
        let catalog = crate::profile_catalog::InstalledProfiles::scan_libraries(
            &sc_print_profiles::ProfileLibraries::new(None, vec![root]),
        );
        let items = super::resin_product_items(catalog.resin_list());
        let labels = |id: &str| -> Vec<String> {
            items.iter().filter(|i| i.id.id.as_str() == id).map(|i| i.label.clone()).collect()
        };
        assert_eq!(labels("anycubic-abs-like"), ["ABS-Like Resin 2.0", "ABS-Like Resin 3.0", "ABS-Like Resin Pro 2"]);
        assert_eq!(labels("anycubic-plant-based"), ["Plant-Based UV Resin 2.0"]);
        assert_eq!(labels("anycubic-tough"), ["Tough Resin Ultra", "Tough Resin 2.0"]);
        assert!(items.iter().all(|i| !i.id.product.is_empty()), "every resin names its products");
    }

    /// R99: the bottle takes the colour in the resin's name, grey otherwise.
    #[test]
    fn colour_comes_from_the_name() {
        let rgb = |n: &str| {
            let c = super::resin_color(n);
            [c.red(), c.green(), c.blue()]
        };
        assert_eq!(rgb("Elegoo Standard Black"), [0x4a, 0x4a, 0x4e]);
        assert_eq!(rgb("Siraya Tech Blu (Clear)"), [0xcf, 0xe8, 0xf5]);
        assert_eq!(rgb("Anycubic Craftsman Resin"), [0x9a, 0xa0, 0xa6]);
        // Whole words only: "Tough" holds no "ug", "Bread" no "red".
        assert_eq!(rgb("Bread Tough Resin"), [0x9a, 0xa0, 0xa6]);
        assert_eq!(rgb("ABS-Like Grey"), [0x8c, 0x91, 0x96]);
    }
}

/// What the chooser lists (R293).
enum ChooserView {
    /// The favourites: what the dropdown offers, to remove one quickly.
    Yours,
    /// Every item (of one brand), with group headings: "All", a search, or
    /// a brand with a single group.
    Lines(Option<String>),
    /// A brand's groups as cards.
    Groups(String),
    /// One group of a brand.
    Group(String, String),
}

/// A resin in the chooser (R305): a profile and one product sold under it
/// (empty: the profile as a whole).
#[derive(Clone, Debug, PartialEq)]
struct ResinChoice {
    id: MaterialId,
    product: String,
}

/// The chooser's resin items: each profile once per product it is sold as,
/// named as the maker names the product.
fn resin_product_items(catalog: &[crate::profile_catalog::CatalogResin]) -> Vec<ChooserItem<ResinChoice>> {
    resin_items(catalog)
        .into_iter()
        .flat_map(|item| {
            let products = crate::resin_colors::products(item.id.as_str());
            let named: Vec<String> =
                products.iter().filter(|p| !p.name.is_empty()).map(|p| p.name.clone()).collect();
            // Each product by the maker's name for it (R307: a profile with
            // one product shows that product's name, "Plant-Based UV Resin
            // 2.0", not the profile's).
            let choices: Vec<(String, String)> = if named.is_empty() {
                vec![(item.label.clone(), String::new())]
            } else {
                named.into_iter().map(|p| (p.clone(), p)).collect()
            };
            choices.into_iter().map(move |(label, product)| ChooserItem {
                id: ResinChoice { id: item.id.clone(), product },
                brand: item.brand.clone(),
                group: item.group.clone(),
                label,
            })
        })
        .collect()
}

/// The resin profiles themselves, as "Your resins" lists them.
fn resin_profile_items(catalog: &[crate::profile_catalog::CatalogResin]) -> Vec<ChooserItem<ResinChoice>> {
    resin_items(catalog)
        .into_iter()
        .map(|item| ChooserItem {
            id: ResinChoice { id: item.id, product: String::new() },
            brand: item.brand,
            group: item.group,
            label: item.label,
        })
        .collect()
}

/// Whether `choice` is the product of its resin the user has (a whole
/// profile, with no product named, always is).
fn is_product_in_use(choice: &ResinChoice) -> bool {
    choice.product.is_empty()
        || crate::resin_colors::chosen(choice.id.as_str()).is_some_and(|(p, _)| p.name == choice.product)
}

/// Makes `choice`'s product the one of its resin the user has, keeping the
/// colour when that product is sold in it, else its first.
fn use_product(choice: &ResinChoice) {
    if choice.product.is_empty() {
        return;
    }
    let id = choice.id.as_str();
    let kept = crate::resin_colors::chosen(id).map(|(_, c)| c.name.clone());
    let colours = crate::resin_colors::products(id)
        .iter()
        .find(|p| p.name == choice.product)
        .map(|p| p.colors.as_slice())
        .unwrap_or_default();
    let colour = colours
        .iter()
        .find(|c| Some(&c.name) == kept.as_ref())
        .or_else(|| colours.first())
        .map(|c| c.name.clone());
    if let Some(color) = colour {
        crate::resin_colors::set(id, Some(crate::resin_colors::Pick { product: choice.product.clone(), color }));
    }
}

/// A chooser row with nothing set.
fn blank_chooser_row() -> crate::ChooserRow {
    crate::ChooserRow {
        heading: SharedString::default(),
        label: SharedString::default(),
        picture: slint::Image::default(),
        in_list: false,
        current: false,
        group: false,
        detail: SharedString::default(),
        tuned: false,
    }
}

/// The swatch's colour list for resin `id` (R310): only the colours the
/// product the user has is sold in, theirs marked.
fn resin_color_rows(id: &str) -> Vec<crate::ResinColorRow> {
    let Some((product, have)) = crate::resin_colors::chosen(id) else {
        return Vec::new();
    };
    product
        .colors
        .iter()
        .map(|color| crate::ResinColorRow {
            name: color.name.as_str().into(),
            swatch: slint::Color::from_rgb_u8(color.rgb[0], color.rgb[1], color.rgb[2]),
            clear: color.clear,
            current: color.name == have.name,
        })
        .collect()
}

/// The pick behind row `index` of resin `id`'s colour list: that colour of
/// the product the user has.
fn colour_pick_at(id: &str, index: usize) -> Option<crate::resin_colors::Pick> {
    let (product, _) = crate::resin_colors::chosen(id)?;
    let color = product.colors.get(index)?;
    Some(crate::resin_colors::Pick { product: product.name.clone(), color: color.name.clone() })
}

/// The chooser rows of `view` over `items`, and the profile id behind each
/// row (none for a heading or a card); `group_rows` gets the group each
/// card opens. `count` words a card's item count ("{} printers").
#[allow(clippy::too_many_arguments)]
fn chooser_view_rows<Id: Clone>(
    items: &[ChooserItem<Id>],
    view: &ChooserView,
    matches: &dyn Fn(&str) -> bool,
    in_list: impl Fn(&Id) -> bool,
    current: impl Fn(&Id) -> bool,
    picture: impl Fn(&Id) -> slint::Image,
    group_rows: &mut Vec<Option<String>>,
    count: SharedString,
) -> (Vec<crate::ChooserRow>, Vec<Option<Id>>) {
    let blank = blank_chooser_row();
    let choice = |id: &Id, label: String| crate::ChooserRow {
        label: label.into(),
        picture: picture(id),
        in_list: in_list(id),
        current: current(id),
        ..blank.clone()
    };
    let (mut rows, mut ids) = (Vec::new(), Vec::new());
    let lines = match view {
        ChooserView::Groups(brand) => {
            for (group, n, first) in chooser_groups(items, brand) {
                rows.push(crate::ChooserRow {
                    label: if group.is_empty() { brand.as_str().into() } else { group.as_str().into() },
                    picture: picture(&first),
                    group: true,
                    detail: count.replace("{}", &n.to_string()).into(),
                    ..blank.clone()
                });
                ids.push(None);
                group_rows.push(Some(group));
            }
            return (rows, ids);
        }
        ChooserView::Yours => items
            .iter()
            .filter(|item| in_list(&item.id))
            .map(|item| {
                let label = if item.brand.is_empty() { item.label.clone() } else { format!("{} {}", item.brand, item.label) };
                ChooserLine::Choice { id: item.id.clone(), label }
            })
            .collect(),
        ChooserView::Group(brand, group) => chooser_group_lines(items, brand, group),
        ChooserView::Lines(brand) => chooser_lines(items, brand.as_deref(), |item| {
            matches(&format!("{} {} {}", item.brand, item.group, item.label))
        }),
    };
    for line in lines {
        match line {
            ChooserLine::Heading(text) => {
                rows.push(crate::ChooserRow { heading: text.into(), ..blank.clone() });
                ids.push(None);
            }
            ChooserLine::Choice { id, label } => {
                rows.push(choice(&id, label));
                ids.push(Some(id));
            }
        }
        group_rows.push(None);
    }
    (rows, ids)
}
