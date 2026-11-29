// Copyright (c) 2026 Sleptic
// SPDX-License-Identifier: LicenseRef-Sleptic-Source-1.0
//! Real MainWindow accessibility actions against a bound scene document.
#[allow(unused_imports)]
use crate::panel_place::Panel;
use super::*;
use crate::build_volume::FALLBACK_VOLUME;
use crate::language::LanguagePreference;
use crate::preferences_bus::{PreferenceHub, UserPreferences};
use i_slint_backend_testing::{ElementHandle, ElementQuery};
use sc_print_primitives::AaLevel;
use slint::ComponentHandle;
use std::collections::BTreeSet;
use std::rc::Rc;

pub(crate) fn preferences() -> UserPreferences {
    UserPreferences {
        theme: ThemePreference::System,
        menu_layout: MenuLayout::Bar,
        language: LanguagePreference::System,
        currency_symbol: "$".to_owned(),
        orient_preset: 0,
        perspective_view: false,
        default_printer: None,
        default_resin: None,
        favourite_printers: BTreeSet::new(),
        favourite_resins: BTreeSet::new(),
        aa_level: AaLevel::Off,
        build_volume: FALLBACK_VOLUME,
        object_list: Panel::ObjectList.start(),
        slice_panel: Panel::SliceControls.start(),
        slice_view: Panel::SliceView.start(),
        last_open_dir: None,
        recent_files: Vec::new(),
        setup_complete: true,
    }
}

fn find(ui: &MainWindow, label: &str) -> ElementHandle {
    ElementHandle::find_by_accessible_label(ui, label)
        .next()
        .unwrap_or_else(|| panic!("Missing control: {label}"))
}

/// A toolbar control, opening "More tools" first when the window is narrow
/// enough that the control lives in that flyout instead (Undo/Redo < 1600 px).
fn find_tool(ui: &MainWindow, label: &str) -> ElementHandle {
    if ElementHandle::find_by_accessible_label(ui, label)
        .next()
        .is_none()
    {
        find(ui, "More tools").invoke_accessible_default_action();
    }
    find(ui, label)
}

/// Toolbar icons the action loop deliberately does not click, each with the
/// reason. Every other IconTool must be in CONTROLS: the coverage guard below
/// fails when a new toolbar button is added without a check.
const NOT_CLICKED: &[(&str, &str)] = &[
    ("Add model", "opens the native file dialog"),
    ("Add plate", "clicked in the one-plate run's plate-tabs step"),
    ("Edit printer profile", "opens the printer editor window"),
    ("Edit resin profile", "opens the material editor window"),
    ("Preferences", "opens a separate window"),
    ("More tools", "exercised by find_tool and the Measure step"),
    (
        "Auto prepare",
        "starts the background support job; its steps are covered by the orient, arrange and support tests",
    ),
    (
        "Auto orient (turns the part; adds no supports)",
        "result depends on the search; covered by orient tests",
    ),
    ("Auto orient options", "opens the options popover"),
    (
        "Auto prepare mode: Functional",
        "More's row under 1,700 px; opens the mode menu, chosen in a_narrow_window_chooses_the_auto_prepare_mode_in_more",
    ),
    (
        "Arrange (A)",
        "no-op for a centred single part; covered by layout tests",
    ),
    (
        "Place on face",
        "toggles a hover/click mode; covered by r52 place-on-face tests",
    ),
    ("Mirror", "opens the mirror axis popover"),
    ("Measure", "exercised after the loop via More tools"),
    ("Hide object panel (Ctrl+L)", "slides the panel away; covered by r109_object_panel_slides_out_and_back"),
    (
        "Delete all",
        "lives in More tools; covered by document tests",
    ),
    (
        "Center",
        "lives in More tools; covered by plate alignment tests",
    ),
    (
        "Cut",
        "opens the model tools panel (same panel as Cut / model tools)",
    ),
    ("Split", "opens the model tools panel"),
    ("Boolean", "opens the model tools panel"),
    ("Label (text)", "opens the model tools panel"),
    ("Simplify", "opens the model tools panel"),
    (
        "Islands & risks check",
        "starts a slice; covered by slice tests",
    ),
    (
        "Stack tiers",
        "opens the Stack tiers panel and works out the stack on a thread; covered by the_tool_stacks_and_unstacks_the_plate",
    ),
];

#[derive(Clone, Copy)]
enum Effect {
    Transform(i32),
    Panel(i32),
    Copy,
    Undo,
    Redo,
    Delete,
    /// The number of top-level objects grows.
    Grows,
    /// The number of top-level objects shrinks by one.
    Shrinks,
    /// The first object-list row's visibility flips.
    Visibility,
    /// The plate tabs viewer hides; the same button shows it again. With
    /// one plate there is no such button: Add plate adds one, shows the
    /// tabs, and the toggle appears over it (R334).
    PlateTabs,
}

struct Control {
    id: &'static str,
    label: &'static str,
    precondition: &'static str,
    effect: Effect,
    undo: &'static str,
}

// Each entry names an observable state effect. No callback counters stand in
// for the real document. Order intentionally exercises history across actions.
const CONTROLS: &[Control] = &[
    Control {
        id: "rotate",
        label: "Rotate (R)",
        precondition: "selected model on unlocked plate",
        effect: Effect::Transform(1),
        undo: "select Move",
    },
    Control {
        id: "scale",
        label: "Scale (S)",
        precondition: "selected model on unlocked plate",
        effect: Effect::Transform(2),
        undo: "select Move",
    },
    Control {
        id: "move",
        label: "Move (T)",
        precondition: "selected model on unlocked plate",
        effect: Effect::Transform(0),
        undo: "select Move",
    },
    Control {
        id: "supports",
        label: "Supports (generate and edit)",
        precondition: "loaded scene",
        effect: Effect::Panel(0),
        undo: "activate again",
    },
    Control {
        id: "hollow",
        label: "Hollow / Drain holes",
        precondition: "selected model on unlocked plate",
        effect: Effect::Panel(1),
        undo: "activate again",
    },
    Control {
        id: "variable-layers",
        label: "Variable layer height",
        precondition: "selected model on unlocked plate",
        effect: Effect::Panel(3),
        undo: "activate again",
    },
    Control {
        id: "model-tools",
        label: "Model tools (cut, split, boolean, label)",
        precondition: "selected model on unlocked plate",
        effect: Effect::Panel(2),
        undo: "activate again",
    },
    Control {
        id: "copy",
        label: "Add copy (Ctrl+D)",
        precondition: "selected model on unlocked plate",
        effect: Effect::Copy,
        undo: "Undo",
    },
    Control {
        id: "undo",
        label: "Undo (Ctrl+Z)",
        precondition: "copy edit in history",
        effect: Effect::Undo,
        undo: "Redo",
    },
    Control {
        id: "redo",
        label: "Redo (Ctrl+Y)",
        precondition: "undone copy edit",
        effect: Effect::Redo,
        undo: "Undo",
    },
    Control {
        id: "delete",
        label: "Delete selection (Del)",
        precondition: "selected copy on unlocked plate",
        effect: Effect::Delete,
        undo: "Undo",
    },
    Control {
        id: "fill",
        label: "Fill plate",
        precondition: "selected model on unlocked plate",
        effect: Effect::Grows,
        undo: "Undo",
    },
    Control {
        id: "remove-copy",
        label: "Remove copy (Delete)",
        precondition: "selected copy on unlocked plate",
        effect: Effect::Shrinks,
        undo: "Undo",
    },
    Control {
        id: "visibility",
        label: "Visibility",
        precondition: "object listed",
        effect: Effect::Visibility,
        undo: "activate again",
    },
    Control {
        id: "row-delete",
        label: "Delete (Del)",
        precondition: "selected copy in the object list",
        effect: Effect::Shrinks,
        undo: "Undo",
    },
    Control {
        // Sleptic: the top-right button toggles the plate tabs viewer (it used
        // to add a plate; the plate's own + tile does that).
        id: "plate-tabs",
        label: "Hide plate tabs",
        precondition: "loaded document",
        effect: Effect::PlateTabs,
        undo: "activate again",
    },
];

#[test]
fn r25_real_window_action_audit() {
    i_slint_backend_testing::init_no_event_loop();
    for theme in [ThemePreference::Light, ThemePreference::Dark] {
        for (width, height) in [(1280., 800.), (1920., 1080.)] {
            for plates in [1, 3] {
                let ui = MainWindow::new().unwrap();
                ui.window().set_size(slint::LogicalSize::new(width, height));
                ui.set_theme(theme);
                let doc = scene_document::SceneDocument::new();
                let ctrl = Rc::new(viewport::ViewController::new(
                    &ui,
                    doc.clone(),
                    Rc::new(pending_load::WaitingFile::new()),
                    mesh_render::DeviceLoss::default(),
                ));
                ctrl.listen_to_document();
                // The testing renderer has no GPU notification hook. All callback wiring
                // is installed before that optional hook is attempted.
                let _ =
                    wiring::connect_main_window_actions(&ui, ctrl.clone(), PreferenceHub::new(preferences()));
                // The application owns the clipboard; exercise its production
                // capture and placement primitives without an OS clipboard.
                {
                    let ctrl = ctrl.clone();
                    ui.on_duplicate_requested(move || {
                        if let Some(fragment) =
                            clipboard::copy_of_selection(&ctrl.scene_doc())
                        {
                            ctrl.duplicate_clipboard(&clipboard::Clipboard::new(fragment));
                        }
                    });
                }
                let graph = sc_scene_edit::SceneFragment::from_leaf_snapshot(
                    std::sync::Arc::new(sc_mesh_fixtures::unit_cube_mesh()),
                    sc_mesh_core::transform::Transform3D::Identity,
                )
                .into_scene();
                doc.take_mesh_scene(graph, "audit.stl".into());
                ctrl.switch_section(WorkspaceSection::Transform);
                for _ in 1..plates {
                    doc.add_plate();
                }
                doc.set_active_plate(1);
                ctrl.on_select_by_index(0);
                ui.show().unwrap();
                assert_eq!(
                    ElementHandle::find_by_accessible_label(&ui, "Select plate 1").count(),
                    usize::from(plates > 1)
                );
                for control in CONTROLS {
                    // Each control's precondition: a selected copy to delete or
                    // remove, the original selected before Fill plate.
                    match control.effect {
                        Effect::Delete => ctrl.on_select_by_index(1),
                        Effect::Shrinks => {
                            // A fresh copy to remove (Fill plate's are undone).
                            ctrl.on_select_by_index(0);
                            find_tool(&ui, "Add copy (Ctrl+D)").invoke_accessible_default_action();
                            ctrl.on_select_by_index(1);
                        }
                        Effect::Grows => ctrl.on_select_by_index(0),
                        _ => {}
                    }
                    // The first "Delete (Del)" found is row 0's; it acts on its
                    // own row, so that row must be the selected one.
                    if control.id == "row-delete" {
                        ctrl.on_select_by_index(0);
                    }
                    assert!(!control.precondition.is_empty() && !control.undo.is_empty());
                    // R334: with one plate there is no plate tabs button, only
                    // Add plate in its place.
                    let label = if matches!(control.effect, Effect::PlateTabs) && plates == 1 {
                        for tabs in ["Hide plate tabs", "Show plate tabs"] {
                            assert!(ElementHandle::find_by_accessible_label(&ui, tabs).next().is_none(), "{tabs} with one plate");
                        }
                        "Add plate"
                    } else {
                        control.label
                    };
                    let element = find_tool(&ui, label);
                    assert_ne!(
                        element.accessible_enabled(),
                        Some(false),
                        "{}: {}",
                        control.id,
                        control.precondition
                    );
                    let roots = doc.read_scene(|s| s.graph().roots().len()).unwrap();
                    let roots_before_action = roots;
                    let visible = {
                        use slint::Model;
                        ui.get_object_visibility().row_data(0)
                    };
                    element.invoke_accessible_default_action();
                    match control.effect {
                        Effect::Transform(mode) => {
                            assert_eq!(ui.get_active_tool(), mode, "{}", control.id)
                        }
                        Effect::Panel(flag) => {
                            assert!(
                                match flag {
                                    0 => ui.get_supports_tool_active(),
                                    1 => ui.get_hollow_tool_active(),
                                    3 => ui.get_variable_tool_active(),
                                    _ => ui.get_model_tools_active(),
                                },
                                "{}",
                                control.id
                            );
                            find(&ui, control.label).invoke_accessible_default_action();
                        }
                        Effect::Copy | Effect::Redo => assert_eq!(
                            doc.read_scene(|s| s.graph().roots().len()),
                            Some(2),
                            "{}",
                            control.id
                        ),
                        Effect::Undo | Effect::Delete => assert_eq!(
                            doc.read_scene(|s| s.graph().roots().len()),
                            Some(1),
                            "{} ({theme:?}, {width} px, {plates} plates)",
                            control.id
                        ),
                        Effect::Grows => {
                            // Fill plate works its turn out on a worker.
                            for _ in 0..400 {
                                if !ui.get_making_supports() {
                                    break;
                                }
                                std::thread::sleep(std::time::Duration::from_millis(25));
                                i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(10));
                            }
                            assert!(
                                doc.read_scene(|s| s.graph().roots().len()).unwrap() > roots,
                                "{}",
                                control.id
                            );
                            // A 1 mm cube fills the plate with ~1,400 copies; undo
                            // so later steps (and the run time) stay small.
                            doc.step_back().unwrap();
                            assert_eq!(
                                doc.read_scene(|s| s.graph().roots().len()),
                                Some(roots_before_action)
                            );
                        }
                        Effect::Shrinks => assert_eq!(
                            doc.read_scene(|s| s.graph().roots().len()),
                            Some(roots - 1),
                            "{}",
                            control.id
                        ),
                        Effect::Visibility => {
                            use slint::Model;
                            assert_ne!(
                                ui.get_object_visibility().row_data(0),
                                visible,
                                "{}",
                                control.id
                            );
                            find(&ui, control.label).invoke_accessible_default_action();
                        }
                        Effect::PlateTabs if plates == 1 => {
                            use slint::Model;
                            assert_eq!(ui.get_plate_ids().row_count(), 2, "{}: a plate is added", control.id);
                            assert!(ui.get_plate_tabs_visible(), "{}: its tabs show", control.id);
                            // The tabs toggle now takes the top spot; Add
                            // plate moves down under it.
                            let (tabs, add) = (find(&ui, "Hide plate tabs"), find(&ui, "Add plate"));
                            assert!(
                                add.absolute_position().y >= tabs.absolute_position().y + tabs.size().height,
                                "{}: Add plate sits under the tabs toggle",
                                control.id
                            );
                            assert_eq!(add.absolute_position().x, tabs.absolute_position().x);
                            // The toggle hides and shows the tabs, adds none.
                            find(&ui, "Hide plate tabs").invoke_accessible_default_action();
                            assert!(!ui.get_plate_tabs_visible(), "{}", control.id);
                            find(&ui, "Show plate tabs").invoke_accessible_default_action();
                            assert!(ui.get_plate_tabs_visible(), "{}", control.id);
                            assert_eq!(ui.get_plate_ids().row_count(), 2, "{}", control.id);
                            doc.set_active_plate(1);
                            ctrl.on_select_by_index(0);
                        }
                        Effect::PlateTabs => {
                            assert!(!ui.get_plate_tabs_visible(), "{}", control.id);
                            find(&ui, "Show plate tabs").invoke_accessible_default_action();
                            assert!(ui.get_plate_tabs_visible(), "{}", control.id);
                            // Leave a selected model for the transform checks below.
                            doc.set_active_plate(1);
                            ctrl.on_select_by_index(0);
                        }
                    }
                }
                // Clicking the active tool puts it away (no tool), so only
                // pick Move when it is not already the tool.
                if ui.get_active_tool() != 0 {
                    find(&ui, "Move (T)").invoke_accessible_default_action();
                }
                assert_eq!(ui.get_active_tool(), 0);
                let revision = doc.revision();
                let position = find(&ui, "Position X (mm)");
                position.mock_single_click(slint::platform::PointerEventButton::Left);
                position.set_accessible_value("7");
                ui.window()
                    .dispatch_event(slint::platform::WindowEvent::KeyPressed {
                        text: slint::platform::Key::Return.into(),
                    });
                assert_ne!(
                    doc.revision(),
                    revision,
                    "Position field did not commit to the real document"
                );
                let icons = ElementQuery::from_root(&ui)
                    .match_descendants()
                    .match_inherits("IconTool")
                    .find_all();
                assert!(!icons.is_empty());
                let unlisted: BTreeSet<String> = icons
                    .iter()
                    .map(|icon| icon.accessible_label().unwrap_or_default().to_string())
                    .filter(|label| {
                        !CONTROLS.iter().any(|c| c.label == label)
                            && !NOT_CLICKED.iter().any(|(l, _)| l == label)
                    })
                    .collect();
                assert!(
                    unlisted.is_empty(),
                    "icon buttons neither audited nor listed in NOT_CLICKED: {unlisted:?}"
                );
                for icon in &icons {
                    assert!(icon.accessible_label().is_some_and(|s| !s.is_empty()));
                    assert!(
                        icon.size().width >= 24.,
                        "icon shrank: {:?}",
                        icon.accessible_label()
                    );
                }
                // Sleptic: Backspace deletes the selected model, like Delete.
                // A click gives the 3D view keyboard focus (and picks, so
                // select the copy again afterwards).
                ctrl.on_select_by_index(0);
                find_tool(&ui, "Add copy (Ctrl+D)").invoke_accessible_default_action();
                let roots = doc.read_scene(|s| s.graph().roots().len()).unwrap();
                ElementQuery::from_root(&ui)
                    .match_descendants()
                    .match_inherits("MeshViewer")
                    .find_first()
                    .expect("the 3D view")
                    .mock_single_click(slint::platform::PointerEventButton::Left);
                ctrl.on_select_by_index(1);
                ui.window()
                    .dispatch_event(slint::platform::WindowEvent::KeyPressed {
                        text: slint::platform::Key::Backspace.into(),
                    });
                assert_eq!(
                    doc.read_scene(|s| s.graph().roots().len()),
                    Some(roots - 1),
                    "Backspace did not delete the selected model"
                );
                // Sleptic: select, pick Rotate, click off, select again: the
                // last tool reopened. A selection starts with no tool.
                ctrl.on_select_by_index(0);
                find_tool(&ui, "Rotate (R)").invoke_accessible_default_action();
                assert_eq!(ui.get_active_tool(), 1);
                doc.choose(selection::Selection::None);
                ctrl.on_select_by_index(0);
                assert_eq!(ui.get_active_tool(), -1, "reselecting reopened the last tool");
                assert_eq!(ElementHandle::find_by_accessible_label(&ui, "Rotation X").count(), 0);
                find(&ui, "More tools").invoke_accessible_default_action();
                // The overflow menu's rows are held to the same rule as the
                // toolbar icons, and must not repeat a tool the bar shows.
                let rows = ElementQuery::from_root(&ui)
                    .match_descendants()
                    .match_inherits("MenuRow")
                    .find_all();
                assert!(rows.len() >= 9, "More tools menu has {} rows", rows.len());
                for row in &rows {
                    let label = row.accessible_label().unwrap_or_default().to_string();
                    assert!(
                        CONTROLS.iter().any(|c| c.label == label)
                            || NOT_CLICKED.iter().any(|(l, _)| *l == label),
                        "More tools row {label:?} is neither audited nor listed in NOT_CLICKED"
                    );
                    assert!(
                        icons.iter().all(|icon| icon.accessible_label().as_deref() != Some(label.as_str())),
                        "More tools repeats the toolbar's {label:?}"
                    );
                }
                find(&ui, "Measure").invoke_accessible_default_action();
                assert!(ui.get_measure_tool_active());
                ui.set_measure_tool_active(false);
                ctrl.switch_section(WorkspaceSection::Slice);
                ui.set_print_risks(
                    Rc::new(slint::VecModel::from(vec![RiskRow {
                        title: "Layers 2–4 · 1 × 2 mm".into(),
                        group: "Unsupported islands (1)".into(),
                        kind: 0,
                        layer: 2,
                        ..Default::default()
                    }]))
                    .into(),
                );
                assert_eq!(
                    ElementHandle::find_by_accessible_label(&ui, "Layers 2–4 · 1 × 2 mm").count(),
                    0
                );
                find(&ui, "Unsupported islands (1)").invoke_accessible_default_action();
                assert_eq!(ui.get_expanded_risk_kind(), 0);
                find(&ui, "Layers 2–4 · 1 × 2 mm").invoke_accessible_default_action();
                assert_eq!(ui.get_selected_risk(), 0);
                assert_eq!(ui.get_layer_shown(), 2.);
                assert_eq!(find(&ui, "Export").accessible_enabled(), Some(false));
                ui.hide().unwrap();
            }
        }
    }
}

/// Plate tiles are drawings, not touch areas: a drag that starts on one
/// stays a camera drag (a tile TouchArea used to grab the press and stop
/// a right-drag pan), and only a left click that does not move runs it.
#[test]
fn r26_plate_tiles_leave_drags_to_the_viewport() {
    use crate::viewport::ScreenPoint;
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    let doc = scene_document::SceneDocument::new();
    let ctrl = Rc::new(viewport::ViewController::new(
        &ui,
        doc.clone(),
        Rc::new(pending_load::WaitingFile::new()),
        mesh_render::DeviceLoss::default(),
    ));
    let _ = wiring::connect_main_window_actions(&ui, ctrl.clone(), PreferenceHub::new(preferences()));
    doc.take_mesh_scene(sc_scene::Scene::new(), "tiles.3mf".into());
    ctrl.switch_section(WorkspaceSection::Transform);
    // One plate resin tile (slot 6, R337) covering 100..120 px.
    ui.set_plate_overlays(
        Rc::new(slint::VecModel::from(vec![PlateOverlay {
            id: 1,
            index: 1,
            slot: 6,
            x: 100.,
            y: 100.,
            w: 20.,
            h: 20.,
            ..Default::default()
        }]))
        .into(),
    );
    ctrl.set_plate_tile_hits_for_test(vec![
        [(100., 100.), (120., 100.), (120., 120.), (100., 120.)].map(|(x, y)| glam::Vec2::new(x, y)),
    ]);
    // The tile runs when it asks for the resin chooser.
    let opened = Rc::new(std::cell::Cell::new(0));
    let asked = opened.clone();
    ui.on_chooser_open_requested(move |kind| asked.set(kind));
    let plates = || if opened.get() == 2 { 2 } else { 1 };
    let at = |x, y| ScreenPoint::new(x, y);
    let none = PointerModifiers::default;

    ctrl.on_pointer_move(at(110., 110.), none());
    assert_eq!(ui.get_hovered_plate_tile(), 0, "hover over the tile");
    ctrl.on_pointer_move(at(200., 200.), none());
    assert_eq!(ui.get_hovered_plate_tile(), -1, "hover cleared off the tile");

    // A drag that starts on the tile is a camera drag, not a tile click.
    ctrl.on_pointer_down(at(110., 110.), none());
    ctrl.on_pointer_up(at(180., 160.), none());
    assert_eq!(plates(), 1);
    // A right press/release on the tile never reaches the tile.
    ctrl.right_down(110., 110.);
    assert_eq!(plates(), 1);
    // A left click on it runs it.
    ctrl.on_pointer_down(at(110., 110.), none());
    ctrl.on_pointer_up(at(111., 110.), none());
    assert_eq!(plates(), 2);

    let source = include_str!("../ui/main-window.slint");
    let tiles = source
        .split("for tile[ti] in root.plate-overlays")
        .nth(1)
        .unwrap()
        .split("if root.section != WorkspaceSection.Slice || root.preview-3d")
        .next()
        .unwrap();
    assert!(!tiles.contains("TouchArea {"), "a tile TouchArea would grab drags again");
}

/// The Project tab counts each plate's models from per-leaf plate
/// membership (a root-based count put every model on plate 1).
#[test]
fn r27_project_tab_counts_models_on_their_own_plates() {
    use slint::Model as _;
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    let doc = scene_document::SceneDocument::new();
    let ctrl = Rc::new(viewport::ViewController::new(
        &ui,
        doc.clone(),
        Rc::new(pending_load::WaitingFile::new()),
        mesh_render::DeviceLoss::default(),
    ));
    let _ = wiring::connect_main_window_actions(&ui, ctrl.clone(), PreferenceHub::new(preferences()));
    let graph = sc_scene_edit::SceneFragment::from_leaf_snapshot(
        std::sync::Arc::new(sc_mesh_fixtures::unit_cube_mesh()),
        sc_mesh_core::transform::Transform3D::Identity,
    )
    .into_scene();
    doc.take_mesh_scene(graph, "plates.3mf".into());
    doc.add_plate();
    let second = doc.active_plate();
    ctrl.on_select_by_index(0);
    doc.move_selection_to_plate(second);
    ui.set_hub_page(3);
    ui.invoke_hub_page_opened(3);
    let objects: Vec<i32> = ui.get_project_plates().iter().map(|r| r.objects).collect();
    assert_eq!(objects, vec![0, 1]);
    assert_eq!(ui.get_project_name().as_str(), "plates");
}

#[test]
fn r25_more_tools_capture_mode_is_supported() {
    let options = launch_options::LaunchOptions::parse(
        ["--verify-input", "popup-more"].map(std::ffi::OsString::from),
    )
    .unwrap();
    assert_eq!(options.verify_input.as_deref(), Some("popup-more"));
}

#[test]
fn r25_plate_name_survives_process_edit_and_undo() {
    let doc = scene_document::SceneDocument::new();
    doc.take_mesh_scene(sc_scene::Scene::new(), "plate.3mf".into());
    doc.rename_plate(" Production A ");
    assert_eq!(doc.plate_name().as_deref(), Some("Production A"));
    doc.process_changed();
    assert_eq!(doc.plate_name().as_deref(), Some("Production A"));
    doc.step_back().unwrap();
    assert_eq!(doc.plate_name(), None);
    doc.step_forward().unwrap();
    assert_eq!(doc.plate_name().as_deref(), Some("Production A"));
    doc.add_plate();
    assert_eq!(doc.plate_name(), None);
}

// R30 (M9 audit): Preview layers can be stepped by buttons, the mouse wheel
// over the slider and a typed "Go to" layer, all through one clamped helper.
#[test]
fn r30_preview_layer_stepping_controls() {
    let ui = include_str!("../ui/main-window.slint");
    assert!(ui.contains("function step-layer(delta: int)"));
    assert!(ui.contains("LayerStepButton { x: 6px; y: -58px; up: true; clicked => { root.step-layer(1); } }"));
    assert!(ui.contains("LayerStepButton { x: 6px; y: parent.height + 30px; up: false; clicked => { root.step-layer(-1); } }"));
    assert!(ui.contains("root.step-layer((e.delta-y > 0 ? 1 : -1) * (e.modifiers.shift ? 10 : 1));"));
    assert!(ui.contains("accessible-label: @tr(\"Go to layer\")"));
}

// R32 sweep: opening a mistyped path showed it under "Recently opened" as
// "File not found". Only files that exist are remembered.
#[test]
fn r32_missing_files_are_not_added_to_recent() {
    let bus = Rc::new(PreferenceHub::new(preferences()));
    let missing = std::env::temp_dir().join("sleptic-r32-does-not-exist.3mf");
    wiring::remember_recent_file(&bus, &missing);
    assert!(bus.current_values().recent_files.is_empty());
    let real = std::env::temp_dir().join("sleptic-r32-recent.stl");
    std::fs::write(&real, b"solid x\nendsolid x\n").unwrap();
    wiring::remember_recent_file(&bus, &real);
    assert_eq!(bus.current_values().recent_files, vec![real.clone()]);
    let _ = std::fs::remove_file(real);
}

// R32 sweep: Preview opened on the last layer, a near-empty sliver at the top
// of the model (lit area 0.00 mm²), so the 2D view looked blank.
#[test]
fn r32_preview_opens_on_the_top_layer_with_content() {
    use crate::slice_run::top_layer_with_content;
    assert_eq!(top_layer_with_content(&[0.2, 1.0, 0.4, 0.0], 4), 2);
    assert_eq!(top_layer_with_content(&[0.2, 1.0, 0.4], 3), 2);
    assert_eq!(top_layer_with_content(&[], 5), 4);
    assert_eq!(top_layer_with_content(&[0.0, 0.0], 2), 1);
}

// R34: the wider R28 sidebar pushed the add-plate "+" over the end of the
// toolbar at 1280 px; narrow windows keep the 340 px sidebar.
#[test]
fn r34_sidebar_narrows_on_small_windows() {
    let ui = include_str!("../ui/main-window.slint");
    assert!(ui.contains("in-out property <length> settings-width: root.width < 1500px ? 340px : 372px;"));
}

// R39 (Sleptic): users should not tune auto-orient weights; the popover keeps
// only the supports switch and the action.
#[test]
fn r39_orient_popover_has_no_weight_controls() {
    let ui = include_str!("../ui/main-window.slint");
    for gone in ["Advanced weights", "Zero-support head start", "\"Most per plate\""] {
        assert!(!ui.contains(gone), "{gone}");
    }
    assert!(ui.contains("Plan for automatic supports"));
}

// R40 (Sleptic): the white build-volume lines go (plate only, like Orca / Bambu),
// and the view cube shades its faces and highlights the one under the pointer.
#[test]
fn r40_no_build_volume_cage_and_a_hovering_view_cube() {
    let render = include_str!("mesh_render/mod.rs");
    assert!(!render.contains("pass.draw_indexed(0..24, 0, 0..1);"));
    let ui = include_str!("../ui/main-window.slint");
    // R44: hover draws face / edge / corner patches over the shaded faces.
    assert!(ui.contains("commands: root.cube-highlight; fill: #5b9befa0;"));
    assert!(ui.contains("root.cube-hovered(self.mouse-x / 1px, self.mouse-y / 1px);"));
}

// R42 (Sleptic: match Orca / Bambu): sidebar settings are compact one-line rows
// with the unit inside one value box, no stepper buttons; changed values show
// an accent label and a reset arrow.
#[test]
fn r42_sidebar_rows_are_compact_orca_style_value_boxes() {
    let ui = include_str!("../ui/main-window.slint");
    assert!(ui.contains("component ValueBox inherits Rectangle {"));
    assert!(!ui.contains("chevron-up.svg\"); width: 12px; height: 12px;"), "stepper buttons are gone");
    assert!(ui.contains("color: root.setting.modified ? ShellTheme.accent : ShellTheme.text;"));
    assert!(ui.contains("if e.text == Key.UpArrow { root.step(1); return accept; }"));
}

// R43 (Sleptic's reference image): Fusion-style view cube, axes along its edges,
// a home button (front-top-right view) and a view menu arrow; the separate
// axis tripod and the round view-menu / fit buttons are gone.
#[test]
fn r43_view_cube_has_home_and_menu_only() {
    let ui = include_str!("../ui/main-window.slint");
    assert!(ui.contains("accessible-label: @tr(\"Home view\");"));
    assert!(ui.contains("home-touch := TouchArea { mouse-cursor: pointer; clicked => { root.navigation-view(0); } }"));
    assert!(!ui.contains("Image { source: @image-url(\"icons/view-menu.svg\"); x: 6px; y: 6px;"));
    assert!(!ui.contains("Image { source: @image-url(\"icons/fit.svg\"); x: 6px; y: 6px;"));
    assert!(ui.contains("MenuRow { label: @tr(\"Zoom to fit (F)\");"));
}

// R45 / R46 (Sleptic): the cured layer is the UV light's violet in the 2D and
// 3D views, deeper the longer that layer is exposed (bottom layers darkest).
#[test]
fn r45_cured_layer_is_uv_pink_and_deepens_with_exposure() {
    use crate::slice_cap::cure_shade;
    assert_eq!(cure_shade(2.5, 2.5, 30.0), 0.0);
    assert_eq!(cure_shade(30.0, 2.5, 30.0), 1.0);
    assert!((cure_shade(16.25, 2.5, 30.0) - 0.5).abs() < 1e-6);
    assert_eq!(cure_shade(5.0, 2.5, 2.5), 0.0, "no bottom boost: light pink");
    let ui = include_str!("../ui/main-window.slint");
    assert!(ui.contains("property <color> cure: #4b0082.mix(#a259ff, root.layer-cure-shade);"));
    // R47: glow: LCD-black backdrop, halo strokes, lit edge; 3D halo blends.
    assert!(ui.contains("background: #07060c;"));
    assert!(ui.contains("stroke: #b07bff.with-alpha(halo.a * glow-strength);"));
    // R286: the glow narrows when zoomed out (no blob of small parts) and
    // fades when zoomed in (edges read as plain colour).
    assert!(ui.contains("property <float> glow-width: Math.max(0.4, Math.min(1, root.preview-zoom));"));
    assert!(ui.contains("property <float> glow-strength: Math.max(0.25, Math.min(1, 1.5 / root.preview-zoom));"));
    // Sleptic: no white outline through the part; the glow stays violet.
    assert!(!ui.contains("#e6d6ff"));
    assert!(!include_str!("mesh_render/shaders/cap.wgsl").contains("0.93, 0.85, 1.0"));
    assert!(include_str!("mesh_render/pipelines/cap.rs").contains("blend: Some(wgpu::BlendState::ALPHA_BLENDING),"));
    let shader = include_str!("mesh_render/shaders/cap.wgsl");
    assert!(shader.contains("mix(UV_BRIGHT, UV_DARK, clamp(scene.extra.w, 0.0, 1.0))"));
}

// R48 (Sleptic, Chitubox / Lychee): first launch walks through look, printer and
// resin; Help > Setup Wizard reopens it; Skip still marks setup as done.
#[test]
fn r48_setup_wizard_is_wired_and_reachable_from_help() {
    let ui = include_str!("../ui/main-window.slint");
    assert!(ui.contains("if root.setup-visible: SetupWizard {"));
    assert_eq!(ui.matches("title: @tr(\"MenuBar\" => \"Setup Wizard...\");").count(), 2);
    let wizard = include_str!("../ui/setup-wizard.slint");
    for step in ["Welcome to Sleptic Slicer", "Which printer do you use?", "Which resin are you printing with?", "You're all set"] {
        assert!(wizard.contains(step), "{step}");
    }
    let app = include_str!("app_state.rs");
    // Asked only on launches nobody automates.
    let launch = include_str!("lib.rs");
    let manual = &launch[launch.find("if automated {").expect("the automated branch")..];
    let manual = &manual[manual.find("} else {").expect("the manual branch")..];
    assert!(manual.contains("if app.needs_setup() {"), "setup is asked on manual launches");
    assert!(app.contains("snap.setup_complete = true;"));
}

// Sleptic's screenshot: on a model's top layer the glowing cut face z-fought the
// model's own top face (radial streaks). The cap pipeline is depth-biased
// toward the camera and passes on equal depth.
#[test]
fn r48_cap_wins_over_a_coincident_top_face() {
    let cap = include_str!("mesh_render/pipelines/cap.rs");
    assert!(cap.contains("depth_compare: Some(wgpu::CompareFunction::LessEqual),"));
    assert!(cap.contains("constant: -8,"));
}

/// Sleptic (R56): "do a whole long check to scan for these kind of things".
/// Findings fixed from the dialog scan, kept from coming back.
/// Sleptic: "when selecting things or clicking off or selecting features the
/// screen flashes" (his recorder saw it as a window switch). On Windows
/// Slint rebuilds the native menu bar whenever a property it reads
/// changes, hiding the window for the rebuild (WM_SETREDRAW). The menu
/// bar's bindings must not read state that changes in ordinary use.
#[test]
fn r59_menu_bar_reads_no_state_that_changes_while_editing() {
    let main = include_str!("../ui/main-window.slint");
    let start = main.find("    MenuBar {").expect("menu bar");
    let mut depth = 0;
    let mut end = start;
    for (i, c) in main[start..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    end = start + i;
                    break;
                }
            }
            _ => {}
        }
    }
    let volatile = [
        "chosen-part-row",
        "undo-available",
        "redo-available",
        "root.section",
        "root.slicing",
        "root.saving",
        "making-supports",
        "root.repairing",
        "slice-export-ready",
        "measure-tool-active",
        "unsaved-changes",
        // The menu commands' conditions (R182) change as one edits too.
        "may-undo",
        "may-redo",
        "may-edit-selection",
    ];
    // Handlers run only when an item is picked; the rebuild tracks the
    // bindings (title / enabled / checked / visible) alone.
    for line in main[start..end].lines() {
        let binding = line.split("activated").next().unwrap_or(line);
        for name in volatile {
            assert!(!binding.contains(name), "menu bar binding reads {name}: {line}");
        }
    }
    // Sleptic: deleting all the text in the Rotate / Scale boxes left them
    // disabled for good. A field must never gate itself on its own text.
    assert!(!main.contains("enabled: self.text"));
    assert!(main.contains("enabled: root.object-rotation[i] != \"\""));
    assert!(main.contains("enabled: root.object-scale[i] != \"\""));
}

#[test]
fn r56_dialog_scan_findings_stay_fixed() {
    for (name, source) in [
        ("error", include_str!("../ui/error-dialog.slint")),
        ("info", include_str!("../ui/info-dialog.slint")),
    ] {
        // The triangle glyphs rendered as a missing-character box. The
        // details disclosure is shared from dialog-parts.slint (R112),
        // through the message body both dialogs use (R179).
        assert!(!source.contains("\"▸ \"") && !source.contains("\"▾ \""), "{name}");
        assert!(source.contains("MessageBody"), "{name}");
        // Extra window space no longer spreads the rows apart.
        assert!(source.contains("max-height: body.preferred-height;"), "{name}");
    }
    let body = include_str!("../ui/message-body.slint");
    assert!(body.contains("DetailsBox") && !body.contains("\"▸ \""));
    assert!(include_str!("../ui/dialog-parts.slint").contains("icons/chevron-right.svg"));
    let about = include_str!("../ui/about-window.slint");
    assert!(!about.contains("Licensed under AGPL-3.0-only"), "license stated once");
    for (name, source) in [
        ("shortcuts", include_str!("../ui/shortcuts-dialog.slint")),
        ("profile", include_str!("../ui/profile-view-dialog.slint")),
    ] {
        assert!(source.contains("padding-right: 16px;"), "{name}: clear of the scrollbar");
    }
    let main = include_str!("../ui/main-window.slint");
    let plate_menu = &main[main.find("plate-menu := PopupWindow").unwrap()..];
    let plate_menu = &plate_menu[..plate_menu.find("plate-menu-layout").unwrap() + 2000];
    assert!(plate_menu.contains("MenuRow") && plate_menu.contains("MenuSeparator"));
    assert!(!plate_menu.contains("Button { text: @tr(\"Add plate\")"));
    let editor = include_str!("../ui/printer-editor.slint");
    for section in ["Display (LCD)", "Build volume", "Motion", "Start G-code"] {
        assert!(editor.contains(section), "printer editor section {section}");
    }
}

// R95: the supports panel names the next step. Supports stay a toolbar tool,
// not a tab of their own (the maintainer tried a Supports tab and did not
// want it).
#[test]
fn r95_supports_panel_names_the_next_step_and_is_no_tab() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1440., 900.));
    ui.show().unwrap();
    let tabs: Vec<String> = ElementQuery::from_root(&ui)
        .match_descendants()
        .match_inherits("WorkTab")
        .find_all()
        .iter()
        .filter_map(|t| t.accessible_label().map(|l| l.to_string()))
        .collect();
    assert!(tabs.iter().any(|t| t == "Prepare"), "{tabs:?}");
    assert!(!tabs.iter().any(|t| t == "Supports"), "{tabs:?}");
    assert!(ElementHandle::find_by_accessible_label(&ui, "Next: slice and preview").count() == 0);
    ui.set_supports_tool_active(true);
    assert!(ElementHandle::find_by_accessible_label(&ui, "Next: slice and preview").count() > 0);
}

// R95: Simple mode shows only the everyday tools; Fill plate, copies, model
// tools and Measure wait in More.
#[test]
fn r95_simple_mode_toolbar_moves_the_rest_into_more() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1920., 1080.));
    ui.show().unwrap();
    let hidden = ["Fill plate", "Add copy (Ctrl+D)", "Measure", "Model tools (cut, split, boolean, label)"];
    let count = |label: &str| ElementHandle::find_by_accessible_label(&ui, label).count();
    for label in hidden {
        assert_eq!(count(label), 1, "{label} on the Advanced toolbar");
    }
    ui.set_settings_level(0);
    for label in hidden {
        assert_eq!(count(label), 0, "{label} still on the Simple toolbar");
    }
    assert!(count("Auto prepare") > 0);
    find(&ui, "More tools").invoke_accessible_default_action();
    for label in ["Fill plate", "Add copy (Ctrl+D)", "Measure"] {
        assert!(count(label) > 0, "{label} missing from More in Simple mode");
    }
}

// R95: Preview opens on the 3D view of the sliced plate; the top layer alone
// often looked nearly empty, as if slicing had failed.
#[test]
fn r95_preview_opens_in_the_3d_view() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    assert!(ui.get_preview_3d());
}

// R97/R98: the settings sidebar is laid out like Orca's: printer and resin
// pickers, then Process with one tab per kind of setting; support settings
// have their own tab, with more fields at Advanced than at Simple.
#[test]
fn r98_settings_sidebar_has_orca_style_tabs() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1440., 1400.));
    ui.show().unwrap();
    let count = |label: &str| ElementHandle::find_by_accessible_label(&ui, label).count();
    let tabs = ElementQuery::from_root(&ui)
        .match_descendants()
        .match_accessible_role(i_slint_backend_testing::AccessibleRole::Tab)
        .find_all();
    // The testing backend reports a tab's inner items with its role too: keep
    // the first element of each label, in order.
    let mut labels: Vec<String> = Vec::new();
    let mut tabs_by_label = Vec::new();
    for tab in &tabs {
        let label = tab.accessible_label().map(|l| l.to_string()).unwrap_or_default();
        if !labels.contains(&label) {
            labels.push(label);
            tabs_by_label.push(tab.clone());
        }
    }
    let tabs = tabs_by_label;
    assert_eq!(labels, ["Quality", "Exposure", "Lift", "Supports", "Hollow", "Others"]);
    assert!(count("Printer") > 0 && count("Resin") > 0, "printer and resin pickers");
    // R99: the material block reads "Resin" and both pickers have a picture.
    assert_eq!(count("Material"), 0);
    assert_eq!(
        ElementQuery::from_root(&ui)
            .match_descendants()
            .match_inherits("PictureTile")
            .find_all()
            .len()
            .min(2),
        2
    );
    assert_eq!(ui.get_settings_tab(), 0);
    assert_eq!(count("Support preset"), 0, "Supports is not the open tab");
    tabs[3].invoke_accessible_default_action();
    assert_eq!(ui.get_settings_tab(), 3);
    assert!(count("Support preset") > 0);
    assert!(count("Support spacing") > 0);
    assert!(count("Tip length") > 0, "Advanced shows the tip fields");
    ui.set_settings_level(0);
    assert!(count("Support spacing") > 0);
    assert_eq!(count("Tip length"), 0, "Simple hides the tip fields");
    // R293: Hollow has the hollow and drain settings, at every level.
    tabs[4].invoke_accessible_default_action();
    assert_eq!(count("Support spacing"), 0);
    assert!(count("Wall thickness") > 0 && count("Drain diameter") > 0, "Hollow holds its settings");
    tabs[5].invoke_accessible_default_action();
    assert!(count("Arrange gap") > 0, "Others holds the arrange gap, at every level");
}

// R101: each dropdown ends with "More printers..." / "More resins...", which
// opens a chooser over the whole catalog (with pictures and search); a click
// uses the printer and keeps it in the dropdown, the star only adds/removes.
#[test]
fn r101_more_rows_open_the_full_catalog_chooser() {
    use slint::Model;
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1440., 900.));
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/profiles");
    let catalog = Rc::new(std::cell::RefCell::new(Rc::new(
        profile_catalog::InstalledProfiles::scan_libraries(
            &sc_print_profiles::ProfileLibraries::new(None, vec![root]),
        ),
    )));
    let printers = catalog.borrow().printers().len();
    let bus = PreferenceHub::new(preferences());
    let doc = scene_document::SceneDocument::new();
    let _bridge =
        slice_panel::SliceProfileControls::attach_slice_profile_controls(&ui, catalog, bus.clone(), doc.clone());
    ui.show().unwrap();

    let options = ui.get_printer_choices();
    let more = options.row_count() - 1;
    assert_eq!(options.row_data(more).unwrap(), "More printers...");
    let before = ui.get_printer_choice();
    ui.invoke_printer_picked(more as i32);
    assert_eq!(ui.get_chooser_kind(), 1);
    let choices = |ui: &MainWindow| ui.get_chooser_rows().iter().filter(|row| row.heading.is_empty()).count();
    let first_choice = |ui: &MainWindow| ui.get_chooser_rows().iter().position(|row| row.heading.is_empty()).unwrap();
    let in_use = doc.chosen_printer();
    if in_use.is_some() {
        assert!(ui.get_chooser_brand() > 1, "it opens on the brand of the printer in use");
    }
    // R293: "Your printers", "All", then each maker.
    let brands: Vec<String> = ui.get_chooser_brands().iter().map(|b| b.to_string()).collect();
    assert_eq!(&brands[..2], ["Your printers", "All"]);
    ui.invoke_chooser_brand_picked(1);
    assert_eq!(choices(&ui), printers, "every printer is listed under All");
    assert!(ui.get_chooser_rows().row_data(0).unwrap().heading.contains("Anycubic"), "grouped under brand headings");
    assert_eq!(ui.get_printer_choice(), before, "the More row is not a choice");

    // A brand shows its series as cards; a card opens only that series.
    let elegoo = brands.iter().position(|b| b.eq_ignore_ascii_case("Elegoo")).expect("Elegoo is a brand");
    ui.invoke_chooser_brand_picked(elegoo as i32);
    let cards: Vec<String> =
        ui.get_chooser_rows().iter().filter(|r| r.group).map(|r| r.label.to_string()).collect();
    assert!(cards.contains(&"Mars".to_owned()) && cards.contains(&"Saturn".to_owned()), "{cards:?}");
    assert!(ui.get_chooser_rows().iter().all(|r| r.group), "only series cards");
    let mars = cards.iter().position(|c| c == "Mars").unwrap();
    ui.invoke_chooser_picked(mars as i32);
    assert_eq!(ui.get_chooser_kind(), 1, "a series card opens the series, it does not choose");
    assert!(ui.get_chooser_group_name().contains("Mars"));
    let rows: Vec<String> = ui.get_chooser_rows().iter().map(|r| r.label.to_string()).collect();
    assert!(!rows.is_empty() && rows.iter().all(|l| l.contains("Mars")), "{rows:?}");
    ui.invoke_chooser_group_back();
    assert!(ui.get_chooser_rows().iter().all(|r| r.group), "back to the series");
    ui.invoke_chooser_brand_picked(1);

    ui.set_chooser_search("saturn 4".into());
    ui.invoke_chooser_search_edited("saturn 4".into());
    let rows = ui.get_chooser_rows();
    assert!(choices(&ui) >= 2);
    for row in rows.iter().filter(|row| row.heading.is_empty()) {
        assert!(row.label.to_lowercase().contains("saturn 4"), "{} matched", row.label);
    }
    let at = first_choice(&ui);
    let first = rows.row_data(at).unwrap();
    assert!(first.picture.size().width > 0, "rows show the product picture");
    ui.invoke_chooser_picked(at as i32);
    assert_eq!(ui.get_chooser_kind(), 0, "picking closes the chooser");
    let picked = doc.chosen_printer().expect("a printer is selected");
    assert!(bus.current_values().favourite_printers.contains(&picked), "kept in the dropdown");
    let labels: Vec<String> = ui.get_printer_choices().iter().map(|s| s.to_string()).collect();
    assert!(labels.iter().any(|l| l.ends_with(first.label.as_str())), "{labels:?}");

    let more = ui.get_resin_choices().row_count() - 1;
    ui.invoke_resin_picked(more as i32);
    assert_eq!(ui.get_chooser_kind(), 2);
    ui.invoke_chooser_brand_picked(1);
    let at = first_choice(&ui);
    assert!(at > 0, "resins are grouped too");
    assert!(!ui.get_chooser_rows().row_data(at).unwrap().in_list);
    ui.invoke_chooser_star(at as i32);
    assert!(ui.get_chooser_rows().row_data(at).unwrap().in_list, "the star adds it");
    assert_eq!(bus.current_values().favourite_resins.len(), 1);
    // R293: "Your resins" lists what you chose, to take one out at once.
    ui.invoke_chooser_brand_picked(0);
    assert_eq!(ui.get_chooser_rows().row_count(), 1);
    ui.invoke_chooser_star(0);
    assert!(bus.current_values().favourite_resins.is_empty(), "and removes it again");
    assert_eq!(ui.get_chooser_rows().row_count(), 0);
}

// R102: Home leads with the printer and resin the app is set up for (with
// "Change...") and the four steps to a print, not a sign-in that does not
// exist; Device leads with sending the print ("Slice now" when nothing is
// sliced) and folds the hardware specs and the advanced export options.
#[test]
fn r102_home_and_device_lead_with_what_a_newcomer_needs() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1440., 900.));
    ui.show().unwrap();
    let count = |label: &str| ElementHandle::find_by_accessible_label(&ui, label).count();

    ui.set_hub_page(1);
    assert_eq!(count("Sign in"), 0, "no sign-in for an account service that does not exist");
    assert!(count("Change Printer") > 0 && count("Change Resin") > 0);
    assert!(count("Getting started") > 0 && count("Auto prepare") > 0);
    let opened = Rc::new(std::cell::Cell::new(0));
    ui.on_chooser_open_requested({
        let opened = opened.clone();
        move |kind| opened.set(kind)
    });
    find(&ui, "Change Resin").invoke_accessible_default_action();
    assert_eq!(opened.get(), 2, "Change... opens the resin chooser");

    ui.set_hub_page(2);
    ui.set_scene_present(true);
    assert!(count("Slice now") > 0, "nothing sliced: the next step is offered");
    let sliced = Rc::new(std::cell::Cell::new(false));
    ui.on_start_slice({
        let sliced = sliced.clone();
        move || sliced.set(true)
    });
    find(&ui, "Slice now").invoke_accessible_default_action();
    assert!(sliced.get());
    assert_eq!(count("Build volume"), 0, "hardware details start folded");
    assert_eq!(count("After-export command"), 0, "advanced options start folded");
    find(&ui, "Hardware details").invoke_accessible_default_action();
    assert!(count("Build volume") > 0);
    find(&ui, "File format and automation").invoke_accessible_default_action();
    assert!(count("After-export command") > 0);
}

// R103: the Home action cards are at least as wide as their text (the
// "Open a file" subtitle ran past the card's right edge).
#[test]
fn r103_home_action_card_text_stays_inside_the_card() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1440., 900.));
    ui.show().unwrap();
    ui.set_hub_page(1);
    for (card, line) in [
        ("Open a file", "A model (STL, OBJ) or a project (3MF)"),
        ("New project", "Start with an empty plate"),
    ] {
        let card = ElementHandle::find_by_accessible_label(&ui, card)
            .find(|e| e.size().width > 200.)
            .expect("action card");
        let text = find(&ui, line);
        let card_right = card.absolute_position().x + card.size().width;
        let text_right = text.absolute_position().x + text.size().width;
        assert!(text_right <= card_right - 8., "{line}: text ends at {text_right}, card at {card_right}");
    }
}

// R105: the raft is one choice (none, solid, lattice, skate), not three
// checkboxes that could contradict each other; it stays in step with the
// settings both ways.
#[test]
fn r105_raft_type_is_one_choice() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    // `changed` handlers run on the next event-loop pass, as in the app.
    let state = |ui: &MainWindow| {
        slint::platform::update_timers_and_animations();
        (ui.get_support_raft(), ui.get_support_lattice_raft(), ui.get_support_skate_raft())
    };
    let kind = |ui: &MainWindow| {
        slint::platform::update_timers_and_animations();
        ui.get_support_raft_kind()
    };
    ui.set_support_raft_kind(2);
    assert_eq!(state(&ui), (true, true, false), "lattice");
    ui.set_support_raft_kind(3);
    assert_eq!(state(&ui), (true, false, true), "skate turns lattice off");
    ui.set_support_raft_kind(0);
    assert_eq!(state(&ui), (false, false, false), "no raft");
    ui.set_support_raft_kind(1);
    assert_eq!(state(&ui), (true, false, false), "solid");
    // A preset or saved settings change the flags: the choice follows.
    ui.set_support_lattice_raft(true);
    assert_eq!(kind(&ui), 2);
    ui.set_support_raft(false);
    assert_eq!(kind(&ui), 0);
    assert_eq!(
        ElementHandle::find_by_accessible_label(&ui, "Lattice raft").count(),
        0,
        "no separate lattice checkbox"
    );
}

// Auto prepare's mode: the button names the mode in use, its arrow opens the
// three modes, picking one ticks it and renames the button, and Auto prepare
// orients and supports for it (docs/AUTO_PREPARE_MODES.md).
#[test]
fn auto_prepare_picks_its_mode_from_the_button() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1920., 1080.));
    ui.show().unwrap();
    assert_eq!(ui.get_prepare_mode(), 0);
    let chooser = find(&ui, "Auto prepare mode");
    assert_eq!(chooser.accessible_description().unwrap_or_default(), "Functional");
    assert!(find(&ui, "Auto prepare").accessible_label().is_some());
    ui.set_scene_present(true);
    chooser.invoke_accessible_default_action();
    for (title, index) in [("Artistic", 2), ("Hybrid", 1), ("Functional", 0)] {
        let row = find(&ui, title);
        assert!(row.accessible_description().is_some_and(|d| !d.is_empty()), "{title} says what it is for");
        row.invoke_accessible_default_action();
        assert_eq!(ui.get_prepare_mode(), index, "{title}");
        assert_eq!(
            layout_tools::prepare_mode_of(ui.get_prepare_mode()),
            [
                sc_print_profiles::orient::PrepareMode::Functional,
                sc_print_profiles::orient::PrepareMode::Hybrid,
                sc_print_profiles::orient::PrepareMode::Artistic
            ][index as usize]
        );
        assert_eq!(find(&ui, "Auto prepare mode").accessible_description().unwrap_or_default(), title);
        find(&ui, "Auto prepare mode").invoke_accessible_default_action();
    }
    // Auto prepare hands the mode to both orient and the supports.
    let source = include_str!("viewport/controller.rs");
    let compact: String = source.split_whitespace().collect();
    assert!(compact.contains("context.mode=crate::layout_tools::prepare_mode(ui);"));
    assert!(compact.contains("choose_supports_for_parts_mode(&parts,plate,&user,mode)"));
}

/// Below 1700 px Auto prepare has no room for its mode part: the mode is
/// chosen from More instead, which names the mode in use.
#[test]
fn a_narrow_window_chooses_the_auto_prepare_mode_in_more() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1600., 900.));
    ui.show().unwrap();
    assert!(ElementHandle::find_by_accessible_label(&ui, "Auto prepare mode").next().is_none());
    find(&ui, "More tools").invoke_accessible_default_action();
    find(&ui, "Auto prepare mode: Functional").invoke_accessible_default_action();
    find(&ui, "Artistic").invoke_accessible_default_action();
    assert_eq!(ui.get_prepare_mode(), 2);
    find(&ui, "More tools").invoke_accessible_default_action();
    assert!(ElementHandle::find_by_accessible_label(&ui, "Auto prepare mode: Artistic").next().is_some());
}

/// The toolbar fits between the settings sidebar and the objects panel at
/// every width from the smallest window (1100 px): tools without room move
/// into More. (Auto prepare's mode part, shown at every width, covered the
/// objects panel's title at 1280, 1400 and 1600 px; under 1280 px the
/// toolbar ran under the panel until six tools moved into More, R347.)
#[test]
fn the_toolbar_fits_between_the_panels() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    ui.show().unwrap();
    for width in [1100., 1180., 1279., 1280., 1399., 1400., 1499., 1500., 1599., 1600., 1699., 1700., 1920.] {
        ui.window().set_size(slint::LogicalSize::new(width, 900.));
        let (add, more) = (find(&ui, "Add model"), find(&ui, "More tools"));
        let left = add.absolute_position().x;
        let right = more.absolute_position().x + more.size().width;
        let (from, to) = (ui.get_settings_width(), width - ui.get_right_panel_space());
        assert!(left >= from && right <= to, "{width} px: tools {left}..{right}, room {from}..{to}");
    }
}

/// R347: in the smallest window (1100 px) the tools the toolbar has no room
/// for are all still there, in More.
#[test]
fn a_small_window_keeps_every_tool_in_more() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1100., 800.));
    ui.show().unwrap();
    let moved = ["Fill plate", "Place on face", "Hollow / Drain holes", "Variable layer height", "Measure"];
    for label in moved {
        assert!(ElementHandle::find_by_accessible_label(&ui, label).next().is_none(), "{label} still on the toolbar");
    }
    find(&ui, "More tools").invoke_accessible_default_action();
    for label in moved.into_iter().chain(["Cut", "Split", "Boolean"]) {
        assert!(ElementHandle::find_by_accessible_label(&ui, label).next().is_some(), "{label} missing from More");
    }
}

// R106: Auto prepare's tuned support settings live inside the app: the
// user's settings are never written, and the tuned set is used once.
#[test]
fn r106_auto_prepare_tuning_never_touches_user_settings() {
    let source = include_str!("viewport/controller.rs");
    let start = source.find("fn pick_support_settings").unwrap();
    let body = &source[start..start + source[start..].find("\n    }\n").unwrap()];
    for setter in ["set_support_", "invoke_support_preset_selected"] {
        assert!(!body.contains(setter), "Auto prepare writes a user setting: {setter}");
    }
    // Compared without whitespace, so formatting that wraps the call
    // across lines does not fail it.
    let compact: String = body.split_whitespace().collect();
    assert!(compact.contains("auto_support_settings.replace"));
    let run = include_str!("auto_support_run.rs");
    assert!(run.contains("auto_support_settings.borrow_mut().take()"), "used once, then the user's again");
}

// R109: the right-hand panel slides away and comes back, and the 3D view
// takes its place.
#[test]
fn r109_object_panel_slides_out_and_back() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1440., 900.));
    ui.show().unwrap();
    let count = |label: &str| ElementHandle::find_by_accessible_label(&ui, label).count();
    assert!(count("Hide object panel (Ctrl+L)") > 0);
    assert_eq!(count("Show object panel (Ctrl+L)"), 0);
    find(&ui, "Hide object panel (Ctrl+L)").invoke_accessible_default_action();
    assert!(!ui.get_parts_panel_shown());
    assert!(count("Show object panel (Ctrl+L)") > 0, "a tab brings it back");
    find(&ui, "Show object panel (Ctrl+L)").invoke_accessible_default_action();
    assert!(ui.get_parts_panel_shown());
    // The view follows the panel's width rather than a fixed 284 px.
    let source = include_str!("../ui/main-window.slint");
    assert!(!source.contains("root.settings-width - 284px"));
}

// R110: the 2D layer view pans with the right (or middle) button, as the 3D
// view does; the left button no longer pans it.
#[test]
fn r110_layer_view_pans_like_the_3d_view() {
    let ui = include_str!("../ui/main-window.slint");
    let start = ui.find("preview-touch := TouchArea {").unwrap();
    let body = &ui[start..start + 1600];
    assert!(body.contains("e.button == PointerEventButton.right || e.button == PointerEventButton.middle"));
    assert!(!body.contains("if self.pressed"), "left-drag panning is gone");
    let viewer = include_str!("../ui/mesh-viewer.slint");
    assert!(viewer.contains("Right-drag pans"));
}

// R112 (the maintainer: the error pop-ups and the Preferences window looked
// unprofessional). Errors carry a red cross, information a blue "i"; the
// buttons sit in a footer band; technical details open in a box with a Copy
// button. Preferences has a headed, icon navigation and pages of cards whose
// rows explain each setting.
#[test]
fn r112_dialogs_and_preferences_look_finished() {
    let error = include_str!("../ui/error-dialog.slint");
    let info = include_str!("../ui/info-dialog.slint");
    assert!(error.contains("kind: 0;") && info.contains("kind: 2;"));
    // The badge sits in the message body both dialogs share (R179).
    let body = include_str!("../ui/message-body.slint");
    assert!(body.contains("DialogBadge") && body.contains("kind: root.badge-kind;"));
    for source in [error, info] {
        assert!(source.contains("DialogFooter") && source.contains("MessageBody"));
        assert!(source.contains("details-inline"));
        assert!(!source.contains("ShellTheme.warning"), "an error is not a warning");
    }
    let parts = include_str!("../ui/dialog-parts.slint");
    assert!(parts.contains("details-text.copy()") && parts.contains("read-only: true"));
    let window = include_str!("../ui/preferences/preferences-window.slint");
    assert!(window.contains("icons:") && window.contains("heading:"));
    let sidebar = include_str!("../ui/sidebar.slint");
    assert!(sidebar.contains("ShellTheme.accent") && !sidebar.contains("Palette.background.darker"));
    for page in [
        include_str!("../ui/preferences/appearance.slint"),
        include_str!("../ui/preferences/slicing.slint"),
    ] {
        assert!(page.contains("SettingsCard") && page.contains("description:"));
    }
    for page in [
        include_str!("../ui/preferences/printer.slint"),
        include_str!("../ui/preferences/resin.slint"),
        include_str!("../ui/preferences/appearance.slint"),
        include_str!("../ui/preferences/slicing.slint"),
    ] {
        assert!(page.contains("subtitle:"));
    }
}

/// R112: a reason in plain words is shown under the message; a dump of
/// technical output stays behind "Show technical details".
#[test]
fn r112_plain_details_show_and_technical_details_fold() {
    use crate::error_dialog::inline_details;
    assert!(inline_details("The selected folder is read-only."));
    assert!(inline_details("Benchy (2)
Bracket
Lid"));
    assert!(!inline_details(""));
    assert!(!inline_details("Io(Os { code: 32, kind: Uncategorized })"));
    assert!(!inline_details(r"could not open C:\Models\a.stl"));
    assert!(!inline_details("thread 'main' panicked at src/lib.rs:3"));
    assert!(!inline_details(&"word ".repeat(100)));
}

// R113 (the maintainer: the show-panel tab overlapped the plate tabs
// button; the delete tile should be dark red and obvious; selection turning a
// light model whiter was confusing; the plate should look professional).
#[test]
fn r113_plate_selection_and_corner_buttons() {
    let mesh = include_str!("mesh_render/shaders/mesh_render.wgsl");
    // R311: a selected part keeps its resin's colour; only the outline
    // shows the selection (no tint, sand or otherwise).
    assert!(!mesh.contains("SELECTION_TINT") && !mesh.contains("v.state.x"));
    assert!(mesh.contains("var colour = own;"));
    let outline = include_str!("mesh_render/shaders/outline.wgsl");
    // R313: a thin blue line outside the part only, never over it.
    assert!(outline.contains("const RADIUS_SQ: i32 = 4;"), "about a 2 px line");
    assert!(outline.contains("vec4<f32>(0.184, 0.506, 0.969, 1.0)"), "selection blue");
    assert!(outline.contains("if (mark_at(here, last) != 0u) {\n        discard;"), "never over the part");
    let plate = include_str!("mesh_render/shaders/plate.wgsl");
    assert!(plate.contains("case TILE_DANGER: { return opaque(DELETE_RED); }") && plate.contains("BOLD_PITCH_MM: f32 = 50.0"));
    let main = include_str!("../ui/main-window.slint");
    // Both right-edge buttons share one column, one above the other.
    assert!(main.contains("x: root.width - 44px; y: 134px; width: 32px; height: 32px;"));
    assert!(main.contains("y: root.parts-panel-shown ? 134px : 174px;"));
    assert!(!main.contains("x: root.width - 30px; y: 76px"));
}

// R113: hiding the object panel flashed the 3D view (its size followed the
// panel's slide, so the GPU surface was resized every frame), and the plate
// list rail lay over the right-edge buttons.
#[test]
fn r113_panel_slide_does_not_resize_the_view_and_rail_clears_buttons() {
    let main = include_str!("../ui/main-window.slint");
    // Only the panel itself follows the animated width.
    assert_eq!(main.matches("root.right-panel-w").count(), 2);
    assert!(main.contains("root.right-panel-space + 140px); y: 134px;"));
}

// R115 (the maintainer: the grid lines should not change when zooming): the
// plate's grid lines have a fixed width in millimetres, with no screen-pixel
// widths and no zoom-dependent fade.
#[test]
fn r115_grid_lines_keep_their_size_on_the_plate() {
    let plate = include_str!("mesh_render/shaders/plate.wgsl");
    assert!(plate.contains("const FINE_WIDTH_MM: f32 = 0.3;"));
    assert!(plate.contains("const BOLD_WIDTH_MM: f32 = 0.6;"));
    assert!(!plate.contains("GRID_LINE_PX") && !plate.contains("let crowd"));
}

// R118 (the maintainer filmed the flash on hiding the object panel: the
// whole window black, the menu bar drawn at several heights). The View menu's
// toggle titles flipped with the state, and any change to a menu title
// rebuilds the native Windows menu. Only the menu-bar item may still flip
// (hiding the bar changes the window frame anyway).
#[test]
fn r118_menu_titles_do_not_follow_toggles() {
    let main = include_str!("../ui/main-window.slint");
    let start = main.find("    MenuBar {").unwrap();
    let menu = &main[start..start + main[start..].find("\n    }\n").unwrap()];
    let flipping: Vec<&str> = menu
        .lines()
        .filter(|l| l.contains("title: root.") && !l.contains("root.menu-style"))
        .collect();
    assert!(flipping.is_empty(), "{flipping:?}");
    assert!(!menu.contains("root.parts-panel-shown\n                    ?"));
}

/// Slint fits a stroked path into its size less the stroke width, moved in
/// by half of it (i-slint-core items/path.rs). A path drawn in plate or
/// screen units that keeps the plain size therefore shrinks towards the
/// centre: the 2D layer's glow sat off its part, more the farther the part
/// stood from the plate's centre. Every such path must be one stroke larger,
/// starting half a stroke before its parent.
#[test]
fn stroked_paths_in_plate_or_screen_units_are_one_stroke_larger() {
    let source = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/ui/main-window.slint")).unwrap();
    let mut bad = Vec::new();
    for (at, block) in source.match_indices("Path {").map(|(i, _)| (i, &source[i..(i + 900).min(source.len())])) {
        let body = &block[..block.find("\n        }").unwrap_or(block.len())];
        let scaled = body.contains("viewbox-width: root.") || body.contains("viewbox-width: parent.width")
            || body.contains("viewbox-width: self.width");
        let stroke = body
            .split("stroke-width:")
            .nth(1)
            .map(|rest| rest.trim_start().split("px").next().unwrap_or("0").trim().to_string());
        let stroked = stroke.as_deref().is_some_and(|w| w.parse::<f64>().is_ok_and(|w| w > 0.0) || w.contains('.'));
        let stroked = stroked || body.contains("stroke-width: halo.w");
        if scaled && stroked && !body.contains("x: -") {
            bad.push(source[..at].lines().count() + 1);
        }
    }
    assert!(bad.is_empty(), "stroked paths keeping their parent's size at lines {bad:?}");
}

/// R291, R355: the Variable layer height tool works as Orca's: opening it
/// shows the model's graph, Adaptive saves the model's own curve, a stroke
/// on the graph is one undoable edit, Smooth blurs the curve and Reset
/// turns the model off again.
#[test]
fn variable_layer_panel_works_like_orcas() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1600., 1000.));
    let doc = scene_document::SceneDocument::new();
    let ctrl = Rc::new(viewport::ViewController::new(
        &ui,
        doc.clone(),
        Rc::new(pending_load::WaitingFile::new()),
        mesh_render::DeviceLoss::default(),
    ));
    ctrl.listen_to_document();
    let bus = PreferenceHub::new(preferences());
    let _ = wiring::connect_main_window_actions(&ui, ctrl.clone(), bus.clone());
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/profiles");
    let catalog = Rc::new(std::cell::RefCell::new(Rc::new(profile_catalog::InstalledProfiles::scan_libraries(
        &sc_print_profiles::ProfileLibraries::new(None, vec![root]),
    ))));
    let _settings = slice_panel::SliceProfileControls::attach_slice_profile_controls(&ui, catalog, bus, doc.clone());
    let graph = sc_scene_edit::SceneFragment::from_leaf_snapshot(
        std::sync::Arc::new(sc_mesh_fixtures::unit_cube_mesh()),
        sc_mesh_core::transform::Transform3D::Identity,
    )
    .into_scene();
    doc.take_mesh_scene(graph, "vlh.stl".into());
    doc.choose_printer(Some("elegoo-mars-4-goo".parse().unwrap()));
    doc.choose_resin(Some("elegoo-standard".parse().unwrap()));
    ctrl.switch_section(WorkspaceSection::Transform);
    ctrl.on_select_by_index(0);
    ui.show().unwrap();
    find_tool(&ui, "Variable layer height").invoke_accessible_default_action();
    assert!(ui.get_variable_tool_active());
    let marked = || {
        let id = doc.main_chosen_node().unwrap();
        doc.read_scene(|s| variable_layers_tool::is_on(s.graph(), id)).unwrap()
    };
    let curve = || {
        let id = doc.main_chosen_node().unwrap();
        doc.read_scene(|s| sc_print_glue::layer_profile::profile_of(s.graph(), id)).unwrap()
    };
    assert!(!marked());
    // R355: opening the tool shows the model's graph (flat at the print's
    // height: nothing drawn yet) and the plate's layer count.
    let rows: Vec<f32> = slint::Model::iter(&ui.get_vlh_rows()).collect();
    assert!(!rows.is_empty() && rows.iter().all(|&r| r == 1.0), "{rows:?}");
    assert!(!ui.get_vlh_has_curve());
    assert!(ui.get_vlh_layers_text().contains("layers on this plate"), "{}", ui.get_vlh_layers_text());
    find(&ui, "Adaptive").invoke_accessible_default_action();
    assert!(marked(), "Adaptive turns the model on");
    assert!(curve().is_some(), "Adaptive saves the model's own curve");
    assert!(ui.get_vlh_has_curve());
    // A stroke on the graph: right drag thins the middle, saved as one
    // edit when the button is let go; undo takes the whole stroke back.
    let before = curve().unwrap();
    ui.invoke_vlh_paint(0.5, 1);
    ui.invoke_vlh_paint(0.52, 1);
    assert_eq!(curve().unwrap(), before, "nothing saved mid-stroke");
    ui.invoke_vlh_paint_end();
    let painted = curve().unwrap();
    assert!(painted.height_at(0.5) < before.height_at(0.5), "{} vs {}", painted.height_at(0.5), before.height_at(0.5));
    ctrl.undo();
    assert_eq!(curve().unwrap(), before, "undo takes the stroke back");
    ctrl.redo();
    ui.set_vlh_radius(7);
    ui.set_vlh_keep_min(true);
    find(&ui, "Smooth").invoke_accessible_default_action();
    let smoothed = curve().unwrap();
    assert!(smoothed.heights_mm.iter().zip(&painted.heights_mm).all(|(a, b)| a <= b), "keep min");
    assert_ne!(smoothed, painted);
    // The tool never touches the plate-wide settings.
    assert_eq!(doc.process_overrides.borrow().variable_layer_smooth_radius, None);
    find(&ui, "Reset").invoke_accessible_default_action();
    assert!(!marked(), "Reset turns the model off");
    assert_eq!(curve(), None);
    find(&ui, "Done").invoke_accessible_default_action();
    assert!(!ui.get_variable_tool_active());
}

/// R293: supports are drawn in the chosen resin's colour (they print in
/// it), only a little lighter; they were always near-white.
#[test]
fn supports_are_drawn_in_the_resin_colour() {
    let shader = include_str!("mesh_render/shaders/mesh_render.wgsl");
    assert!(shader.contains("own = mix(scene.resin.rgb, vec3<f32>(1.0), SUPPORT_LIGHTEN);"));
    assert!(!shader.contains("SUPPORT_WHITE"));
}

/// R293: the main window's check boxes and sliders follow the workspace's
/// accent (the std ones stay Slint's blue in yellow Preview and red Device).
#[test]
fn check_boxes_and_sliders_follow_the_area_colour() {
    let ui = include_str!("../ui/main-window.slint");
    let std_import = ui.lines().find(|l| l.contains("from \"std-widgets.slint\"")).unwrap();
    assert!(!std_import.contains("CheckBox") && !std_import.contains("Slider"), "{std_import}");
    assert!(ui.contains("import { CheckBox, Slider } from \"accent-widgets.slint\";"));
    let widgets = include_str!("../ui/accent-widgets.slint");
    assert!(widgets.contains("background: root.checked ? ShellTheme.accent : transparent;"));
}

/// R300: section headings and the Preferences gear are neutral; blue stays
/// for navigation and selection only, so the sand theme is not blue again.
#[test]
fn r300_section_icons_and_gear_are_neutral() {
    let ui = include_str!("../ui/main-window.slint");
    let section_icons = ui
        .lines()
        .filter(|l| l.contains("Image { source: root.icon; width: 1") && l.contains("height: 1"))
        .collect::<Vec<_>>();
    assert!(section_icons.len() >= 2, "section icon lines not found");
    for line in section_icons {
        assert!(!line.contains("icon-tint(0)"), "section icon still blue: {line}");
    }
    let gear = ui.lines().find(|l| l.contains("icons/gear.svg") && l.contains("Preferences")).unwrap();
    assert!(gear.contains("tint: -1"), "gear still blue: {gear}");
}

/// R302: Home's two action cards wear the sand accent, not blue.
#[test]
fn r302_home_action_cards_are_sand() {
    let hub = include_str!("../ui/hub-pages.slint");
    let cards: Vec<&str> = hub.lines().filter(|l| l.contains("ActionCard { tint:")).collect();
    assert_eq!(cards.len(), 2);
    assert!(cards.iter().all(|l| l.contains("tint: 3;")), "{cards:?}");
    assert!(include_str!("../ui/theme.slint").contains("if tint == 3 { return accent; }"));
}

/// R304: the Home tab is sand (the castle's colour), not blue, and its
/// icon is centred: an icon-only tab has no empty text taking spacing.
#[test]
fn r304_home_tab_is_sand_and_centred() {
    let ui = include_str!("../ui/main-window.slint");
    let home = ui.lines().find(|l| l.contains("WorkTab { icon: @image-url(\"icons/home.svg\")")).unwrap();
    assert!(home.contains("tint: ShellTheme.accent;"), "{home}");
    assert!(ui.contains("property <int> accent-area: root.hub-page == 1 ? 4"));
    assert!(include_str!("../ui/theme.slint").contains("area == 4 ? accent"));
    assert!(ui.contains("if root.caption != \"\": Text {\n            text: root.caption;"));
}

/// R305, R306, R310: the chooser lists the products sold under each resin
/// kind and a click uses one at once; the round swatch beside the dropdown
/// then offers only the colours that product is sold in, and the model is
/// drawn in the one picked.
#[test]
fn r310_a_resins_colours_are_its_products_only() {
    use slint::Model;
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1440., 900.));
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/profiles");
    let catalog = Rc::new(std::cell::RefCell::new(Rc::new(profile_catalog::InstalledProfiles::scan_libraries(
        &sc_print_profiles::ProfileLibraries::new(None, vec![root]),
    ))));
    let bus = PreferenceHub::new(preferences());
    let doc = scene_document::SceneDocument::new();
    let _bridge = slice_panel::SliceProfileControls::attach_slice_profile_controls(&ui, catalog, bus, doc.clone());
    ui.show().unwrap();
    let rgb = |c: slint::Color| [c.red(), c.green(), c.blue()];
    let swatch_names = |ui: &MainWindow| -> Vec<String> {
        ui.get_resin_color_rows().iter().map(|r| r.name.to_string()).collect()
    };
    let open_abs_like = |ui: &MainWindow| -> Vec<ChooserRow> {
        ui.invoke_resin_picked(ui.get_resin_choices().row_count() as i32 - 1);
        let brands: Vec<String> = ui.get_chooser_brands().iter().map(|b| b.to_string()).collect();
        let anycubic = brands.iter().position(|b| b == "Anycubic").unwrap();
        ui.invoke_chooser_brand_picked(anycubic as i32);
        let rows: Vec<ChooserRow> = ui.get_chooser_rows().iter().collect();
        let card = rows.iter().position(|r| r.group && r.label == "ABS-like").expect("an ABS-like card");
        ui.invoke_chooser_picked(card as i32);
        ui.get_chooser_rows().iter().collect()
    };

    // More resins... > Anycubic > ABS-like: the products, as a printer
    // series lists its models.
    let rows = open_abs_like(&ui);
    let products: Vec<&str> = rows.iter().filter(|r| r.heading.is_empty()).map(|r| r.label.as_str()).collect();
    assert_eq!(products, ["ABS-Like Resin 2.0", "ABS-Like Resin 3.0", "ABS-Like Resin Pro 2"]);
    assert!(rows.iter().all(|r| r.picture.size().width > 0 || !r.heading.is_empty()), "each shows the bottle");
    let pro2 = rows.iter().position(|r| r.label == "ABS-Like Resin Pro 2").unwrap();
    ui.invoke_chooser_picked(pro2 as i32);
    assert_eq!(ui.get_chooser_kind(), 0, "a product is used at once");
    assert_eq!(doc.chosen_resin().unwrap().as_str(), "anycubic-abs-like");
    assert_eq!(ui.get_resin_color_label(), "ABS-Like Resin Pro 2");

    // The swatch's list: Pro 2's twelve colours and nothing else.
    let names = swatch_names(&ui);
    assert_eq!(names.len(), 12, "{names:?}");
    assert!(names.contains(&"Purple".to_owned()) && names.contains(&"Blue".to_owned()));
    let purple = names.iter().position(|n| n == "Purple").unwrap();
    ui.invoke_resin_color_picked(purple as i32);
    assert_eq!(rgb(ui.get_resin_color()), [0x8a, 0x7c, 0xb8], "the model is drawn in Pro 2 Purple");
    let rows: Vec<ResinColorRow> = ui.get_resin_color_rows().iter().collect();
    assert_eq!(rows.iter().filter(|r| r.current).map(|r| r.name.as_str()).collect::<Vec<_>>(), ["Purple"]);
    // R313: no "back to the usual colour" row; picking Gray is the way back.
    let gray = names.iter().position(|n| n == "Gray").unwrap();
    ui.invoke_resin_color_picked(gray as i32);
    assert_eq!(rgb(ui.get_resin_color()), [0x7e, 0x93, 0xa7]);
    assert_eq!(ui.get_resin_color_label(), "ABS-Like Resin Pro 2");
    assert!(!include_str!("../ui/main-window.slint").contains("usual colour"));

    // Another product: its own colours; a colour it is not sold in falls
    // back to its first.
    ui.invoke_resin_color_picked(purple as i32);
    let rows = open_abs_like(&ui);
    let v2 = rows.iter().position(|r| r.label == "ABS-Like Resin 2.0").unwrap();
    ui.invoke_chooser_picked(v2 as i32);
    assert_eq!(ui.get_resin_color_label(), "ABS-Like Resin 2.0");
    assert!(!swatch_names(&ui).contains(&"Purple".to_owned()), "2.0 is not sold in Purple");
    assert_eq!(rgb(ui.get_resin_color()), [0x7e, 0x93, 0xa7]);
    resin_colors::set("anycubic-abs-like", None);
    // R310: the round swatch, not a list of every product's colours.
    let ui_text = include_str!("../ui/main-window.slint");
    assert!(ui_text.contains("resin-swatch := Rectangle") && !ui_text.contains("colour-button := Rectangle"));
    assert!(!ui_text.contains("chooser-colour-step"));
}

/// R312: the window tells the 3D view when the resin's colour (or its
/// translucency) changes, so the models are redrawn in it at once.
#[test]
fn r312_a_new_resin_colour_asks_the_view_for_a_frame() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    let asked = Rc::new(std::cell::Cell::new(0));
    let count = asked.clone();
    ui.on_viewport_look_changed(move || count.set(count.get() + 1));
    ui.set_resin_color(slint::Color::from_rgb_u8(0x82, 0x5d, 0xc7));
    ui.set_resin_clear(true);
    slint::platform::update_timers_and_animations();
    assert_eq!(asked.get(), 2);
    assert!(include_str!("wiring.rs").contains("on_viewport_look_changed || ctrl.look_changed();"));
}

/// R314: Sleptic's built-in "Default" resins are offered nowhere: not in
/// the dropdown, not in the chooser (no "Default" brand), and a built-in
/// resin in use gives way to a real one of the same kind.
#[test]
fn r314_the_builtin_resins_are_not_offered() {
    use slint::Model;
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1440., 900.));
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/profiles");
    let catalog = Rc::new(std::cell::RefCell::new(Rc::new(profile_catalog::InstalledProfiles::scan_libraries(
        &sc_print_profiles::ProfileLibraries::new(None, vec![root]),
    ))));
    let bus = PreferenceHub::new(preferences());
    let doc = scene_document::SceneDocument::new();
    doc.choose_resin(Some(sc_print_primitives::MaterialId::new("abs-like-405").unwrap()));
    let _bridge = slice_panel::SliceProfileControls::attach_slice_profile_controls(&ui, catalog, bus, doc.clone());
    ui.show().unwrap();
    let chosen = doc.chosen_resin().unwrap();
    assert_ne!(chosen.as_str(), "abs-like-405", "a real resin instead");
    assert!(chosen.as_str().contains("abs-like"), "of the same kind: {chosen:?}");
    let labels: Vec<String> = ui.get_resin_choices().iter().map(|s| s.to_string()).collect();
    assert!(labels.iter().all(|l| !l.starts_with("Default")), "{labels:?}");
    ui.invoke_resin_picked(ui.get_resin_choices().row_count() as i32 - 1);
    let brands: Vec<String> = ui.get_chooser_brands().iter().map(|b| b.to_string()).collect();
    assert!(!brands.iter().any(|b| b == "Default"), "{brands:?}");
    ui.invoke_chooser_brand_picked(1);
    assert!(ui.get_chooser_rows().iter().all(|r| !r.label.contains("405nm") && !r.heading.contains("Default")));
}

/// R323: starring one product of a resin stars that product only. The
/// products of one resin (Anycubic ABS-Like 2.0, 3.0, Pro 2) share a
/// profile, so starring one used to show its siblings starred too; now
/// starring another moves the star to it, and the dropdown names it.
#[test]
fn r323_a_star_marks_one_product_not_its_siblings() {
    use slint::Model;
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1440., 900.));
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/profiles");
    let catalog = Rc::new(std::cell::RefCell::new(Rc::new(profile_catalog::InstalledProfiles::scan_libraries(
        &sc_print_profiles::ProfileLibraries::new(None, vec![root]),
    ))));
    let bus = PreferenceHub::new(preferences());
    let doc = scene_document::SceneDocument::new();
    let _bridge = slice_panel::SliceProfileControls::attach_slice_profile_controls(&ui, catalog, bus.clone(), doc);
    ui.show().unwrap();
    let open_abs_like = |ui: &MainWindow| -> Vec<ChooserRow> {
        ui.invoke_resin_picked(ui.get_resin_choices().row_count() as i32 - 1);
        let brands: Vec<String> = ui.get_chooser_brands().iter().map(|b| b.to_string()).collect();
        ui.invoke_chooser_brand_picked(brands.iter().position(|b| b == "Anycubic").unwrap() as i32);
        let rows: Vec<ChooserRow> = ui.get_chooser_rows().iter().collect();
        ui.invoke_chooser_picked(rows.iter().position(|r| r.group && r.label == "ABS-like").unwrap() as i32);
        ui.get_chooser_rows().iter().collect()
    };
    let starred = |ui: &MainWindow| -> Vec<String> {
        ui.get_chooser_rows().iter().filter(|r| r.in_list).map(|r| r.label.to_string()).collect()
    };
    let rows = open_abs_like(&ui);
    let pro2 = rows.iter().position(|r| r.label == "ABS-Like Resin Pro 2").unwrap();
    ui.invoke_chooser_star(pro2 as i32);
    assert_eq!(starred(&ui), ["ABS-Like Resin Pro 2"], "only the product starred");
    let v3 = rows.iter().position(|r| r.label == "ABS-Like Resin 3.0").unwrap();
    ui.invoke_chooser_star(v3 as i32);
    assert_eq!(starred(&ui), ["ABS-Like Resin 3.0"], "the star moves to the other product");
    ui.invoke_chooser_star(v3 as i32);
    assert!(starred(&ui).is_empty(), "and comes off again");
    assert!(bus.current_values().favourite_resins.is_empty());
    ui.invoke_chooser_star(v3 as i32);
    let labels: Vec<String> = ui.get_resin_choices().iter().map(|s| s.to_string()).collect();
    assert!(labels.contains(&"Anycubic ABS-Like Resin 3.0".to_owned()), "{labels:?}");
    resin_colors::set("anycubic-abs-like", None);
}

/// R336: the plate tabs' previews draw the parts in the selected resin's
/// colour, not one sand for every resin, and are drawn again when the resin
/// colour changes (Home's recent-file card takes the same colour on save).
#[test]
fn plate_previews_take_the_resin_colour() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    let doc = scene_document::SceneDocument::new();
    let ctrl = Rc::new(viewport::ViewController::new(
        &ui,
        doc.clone(),
        Rc::new(pending_load::WaitingFile::new()),
        mesh_render::DeviceLoss::default(),
    ));
    let _ = wiring::connect_main_window_actions(&ui, ctrl.clone(), PreferenceHub::new(preferences()));
    for rgb in [[180u8, 30, 40], [30, 120, 200]] {
        ui.set_resin_color(slint::Color::from_rgb_u8(rgb[0], rgb[1], rgb[2]));
        slint::platform::update_timers_and_animations();
        assert_eq!(ctrl.resin_rgb(), rgb);
        assert_eq!(ctrl.plate_thumbnail_rgb(), Some(rgb), "previews redrawn in the new resin colour");
    }
}

/// R337: with plates on different resins the sidebar names the plate whose
/// resin it shows, each plate tab gets its resin's colour dot, and "Use for
/// all plates" puts this plate's resin on every plate.
#[test]
fn plates_on_different_resins_show_it_and_can_be_made_alike() {
    use slint::Model;
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    let doc = scene_document::SceneDocument::new();
    let ctrl = Rc::new(viewport::ViewController::new(
        &ui,
        doc.clone(),
        Rc::new(pending_load::WaitingFile::new()),
        mesh_render::DeviceLoss::default(),
    ));
    ctrl.listen_to_document();
    let _ = wiring::connect_main_window_actions(&ui, ctrl.clone(), PreferenceHub::new(preferences()));
    doc.take_mesh_scene(sc_scene::Scene::new(), "plates.3mf".into());
    let resin = |s: &str| Some(sc_print_primitives::MaterialId::new(s).unwrap());
    doc.choose_resin(resin("elegoo-standard"));
    assert_eq!(ui.get_resin_plate_label(), "", "one plate: plain \"Resin\"");
    doc.add_plate();
    assert_eq!(ui.get_resin_plate_label(), "Plate 2");
    assert!(!ui.get_plate_resins_differ());
    doc.choose_resin(resin("phrozen-aqua-grey-4k"));
    assert!(ui.get_plate_resins_differ());
    let colours = ui.get_plate_resin_colors();
    assert_eq!(colours.row_count(), 2);
    assert_ne!(colours.row_data(0), colours.row_data(1), "each tab's dot in its plate's resin colour");
    ElementHandle::find_by_accessible_label(&ui, "Use this resin for all plates")
        .next()
        .expect("Use for all plates offered")
        .invoke_accessible_default_action();
    assert!(!ui.get_plate_resins_differ());
    assert_eq!(doc.plate_resins(), vec![resin("phrozen-aqua-grey-4k"); 2]);
}

// R338: every resin in the chooser has a "..." button beside its star whose
// menu tunes the resin's settings for the printer in use. The panel lists
// the seven settings with the values it prints with now; a field that is
// not a number is refused with its name, and nothing is saved.
#[test]
fn r338_a_resins_menu_opens_its_tuning_panel() {
    use i_slint_backend_testing::ElementHandle;
    use slint::Model;
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1440., 900.));
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/profiles");
    let catalog = Rc::new(std::cell::RefCell::new(Rc::new(
        profile_catalog::InstalledProfiles::scan_libraries(
            &sc_print_profiles::ProfileLibraries::new(None, vec![root]),
        ),
    )));
    let bus = PreferenceHub::new(preferences());
    let doc = scene_document::SceneDocument::new();
    let bridge =
        slice_panel::SliceProfileControls::attach_slice_profile_controls(&ui, catalog, bus.clone(), doc.clone());
    ui.show().unwrap();
    doc.choose_printer(Some("anycubic-photon-mono-m7-pro-pwsz".parse().unwrap()));

    bridge.open_chooser(2);
    ui.invoke_chooser_brand_picked(1);
    ui.set_chooser_search("craftsman".into());
    ui.invoke_chooser_search_edited("craftsman".into());
    let rows = ui.get_chooser_rows();
    let at = rows.iter().position(|r| r.heading.is_empty() && r.label.contains("Craftsman")).expect("listed");
    let label = rows.row_data(at).unwrap().label.to_string();
    assert_eq!(
        ElementHandle::find_by_accessible_label(&ui, &format!("Settings for {label}")).count(),
        1,
        "the resin has its ... button"
    );
    ui.invoke_chooser_tune(at as i32);
    assert!(ui.get_tune_open());
    assert!(ui.get_tune_title().contains("Craftsman"), "{}", ui.get_tune_title());
    assert!(ui.get_tune_subtitle().contains("M7 Pro"), "{}", ui.get_tune_subtitle());
    let fields: Vec<String> = ui.get_tune_rows().iter().map(|r| r.label.to_string()).collect();
    assert_eq!(
        fields,
        ["Exposure", "Bottom exposure", "Bottom layers", "Light-off delay", "Lift distance", "Lift speed", "Retract speed"]
    );
    assert!(ui.get_tune_rows().iter().all(|r| !r.value.is_empty()), "every field shows its value");
    ui.invoke_tune_edited(0, "fast".into());
    ui.invoke_tune_save();
    assert!(ui.get_tune_open(), "a bad field keeps the panel open");
    assert!(ui.get_tune_message().contains("Exposure"), "{}", ui.get_tune_message());

    // Printers have no such menu.
    ui.set_tune_open(false);
    bridge.open_chooser(1);
    ui.invoke_chooser_brand_picked(1);
    let printer = ui.get_chooser_rows().iter().find(|r| r.heading.is_empty()).unwrap().label.to_string();
    assert_eq!(ElementHandle::find_by_accessible_label(&ui, &format!("Settings for {printer}")).count(), 0);
}

/// R344: the plate's fifth tile adds a plate (it opened the plate's
/// settings, which stay in the plate's right-click menu), as the Add plate
/// button beside the view does, and says so on hover.
#[test]
fn r344_the_plate_tile_adds_a_plate() {
    use crate::viewport::ScreenPoint;
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    let doc = scene_document::SceneDocument::new();
    let ctrl = Rc::new(viewport::ViewController::new(
        &ui,
        doc.clone(),
        Rc::new(pending_load::WaitingFile::new()),
        mesh_render::DeviceLoss::default(),
    ));
    let _ = wiring::connect_main_window_actions(&ui, ctrl.clone(), PreferenceHub::new(preferences()));
    doc.take_mesh_scene(sc_scene::Scene::new(), "tiles.3mf".into());
    ctrl.switch_section(WorkspaceSection::Transform);
    ui.set_plate_overlays(
        Rc::new(slint::VecModel::from(vec![PlateOverlay {
            id: 1,
            index: 1,
            slot: 5,
            x: 100.,
            y: 100.,
            w: 20.,
            h: 20.,
            ..Default::default()
        }]))
        .into(),
    );
    ctrl.set_plate_tile_hits_for_test(vec![
        [(100., 100.), (120., 100.), (120., 120.), (100., 120.)].map(|(x, y)| glam::Vec2::new(x, y)),
    ]);
    let plates = || doc.read_scene(|s| s.graph().plates().order.len()).unwrap_or(0);
    assert_eq!(plates(), 1);
    let at = |x, y| ScreenPoint::new(x, y);
    ctrl.on_pointer_down(at(110., 110.), PointerModifiers::default());
    ctrl.on_pointer_up(at(111., 110.), PointerModifiers::default());
    assert_eq!(plates(), 2, "the tile adds a plate");
    assert!(ui.get_plate_tabs_visible(), "the new plate's tab is in view");
    let source = include_str!("../ui/main-window.slint");
    assert!(source.contains(r#"tile.slot == 5 ? @tr("Add plate")"#));
    assert!(!source.contains(r#"@tr("Plate {} settings", tile.index)"#));
}

/// R356: adding a plate, or deleting one, leaves the camera where the user
/// put it; the view used to jump home every time the plate count changed.
#[test]
fn adding_or_deleting_a_plate_keeps_the_view() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    let doc = scene_document::SceneDocument::new();
    let ctrl = Rc::new(viewport::ViewController::new(
        &ui,
        doc.clone(),
        Rc::new(pending_load::WaitingFile::new()),
        mesh_render::DeviceLoss::default(),
    ));
    ctrl.listen_to_document();
    let graph = sc_scene_edit::SceneFragment::from_leaf_snapshot(
        std::sync::Arc::new(sc_mesh_fixtures::unit_cube_mesh()),
        sc_mesh_core::transform::Transform3D::Identity,
    )
    .into_scene();
    doc.take_mesh_scene(graph, "plates.stl".into());
    ctrl.put_viewport_for_test(800.0, 600.0);
    // A view the user zoomed into, off the plate's middle.
    ctrl.set_camera_for_test(glam::Vec3::new(30.0, -20.0, 5.0), 40.0);
    let view = ctrl.camera_for_test();
    assert!(view.is_some());
    doc.add_plate();
    assert_eq!(slint::Model::row_count(&ui.get_plate_ids()), 2);
    assert_eq!(ctrl.camera_for_test(), view, "adding a plate");
    ctrl.remove_active_plate(false);
    assert_eq!(slint::Model::row_count(&ui.get_plate_ids()), 1);
    assert_eq!(ctrl.camera_for_test(), view, "deleting a plate");
}

/// R357: the 2D layer view has no Fit button; a Home icon where Prepare's
/// sits (bottom left) puts the layer back unzoomed and centred.
#[test]
fn the_2d_layer_view_homes_from_the_bottom_left() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1600., 1000.));
    ui.set_section(WorkspaceSection::Slice);
    ui.set_preview_3d(false);
    ui.set_preview_sim(false);
    ui.show().unwrap();
    assert!(
        ElementHandle::find_by_accessible_label(&ui, "Fit").next().is_none(),
        "the Fit button is gone"
    );
    let homes: Vec<_> = ElementHandle::find_by_accessible_label(&ui, "Home view").collect();
    assert_eq!(homes.len(), 1, "only the 2D view's Home (the 3D cube is hidden)");
    let (at, size) = (homes[0].absolute_position(), homes[0].size());
    assert!(at.x < ui.get_settings_width() + 60.0 && at.y > 700.0, "bottom left: {at:?}");
    assert_eq!((size.width, size.height), (28.0, 28.0));
    ui.set_preview_zoom(3.0);
    ui.set_preview_pan_x(40.0);
    ui.set_preview_pan_y(-25.0);
    homes[0].invoke_accessible_default_action();
    assert_eq!((ui.get_preview_zoom(), ui.get_preview_pan_x(), ui.get_preview_pan_y()), (1.0, 0.0, 0.0));
}

/// R358: hiding the object panel in Prepare hid Preview's print statistics
/// too, while Preview's layer slider stayed laid out beside that panel.
/// Preview's panel now always shows; Prepare's still hides.
#[test]
fn hiding_the_object_list_leaves_previews_panel() {
    i_slint_backend_testing::init_no_event_loop();
    let ui = MainWindow::new().unwrap();
    ui.window().set_size(slint::LogicalSize::new(1600., 1000.));
    ui.set_scene_present(true);
    ui.show().unwrap();
    ui.set_section(WorkspaceSection::Prepare);
    ui.set_parts_panel_shown(false);
    assert_eq!(ui.get_right_panel_space(), 0.0, "Prepare's list hides");
    assert!(ElementHandle::find_by_accessible_label(&ui, "Show object panel (Ctrl+L)").next().is_some());
    ui.set_section(WorkspaceSection::Slice);
    assert_eq!(ui.get_right_panel_space(), 284.0, "Preview keeps its panel");
    assert!(ElementHandle::find_by_accessible_label(&ui, "Show object panel (Ctrl+L)").next().is_none());
    // Back in Prepare, the list is still hidden as the user left it.
    ui.set_section(WorkspaceSection::Prepare);
    assert_eq!(ui.get_right_panel_space(), 0.0);
    assert!(!ui.get_parts_panel_shown());
}

/// The maintainer: "get rid of everything called Drop to plate"; parts
/// settle on the plate by themselves, so the button did nothing. It is in
/// no menu, panel or context menu.
#[test]
fn there_is_no_drop_to_plate() {
    for source in [
        include_str!("../ui/main-window.slint"),
        include_str!("../ui/mesh-viewer.slint"),
        include_str!("../ui/transform-panel.slint"),
    ] {
        assert!(!source.contains("Drop to plate") && !source.contains("drop-to-plate"));
    }
}

/// A repaint builds only the cut image on screen (`shown_cut`), so a button
/// that switches the preview to the 3D view or the simulation must ask for
/// the layer again: otherwise the view comes up with the image of whatever
/// layer it last showed.
#[test]
fn every_preview_view_button_asks_for_the_layer_again() {
    let ui = include_str!("../ui/main-window.slint");
    let switches: Vec<&str> = ui
        .lines()
        .filter(|l| l.contains("clicked =>") && (l.contains("root.preview-3d = ") || l.contains("root.preview-sim = true")))
        .collect();
    assert!(switches.len() >= 6, "the view buttons were found: {switches:#?}");
    for line in switches {
        assert!(line.contains("root.layer-picked()"), "a view switch that does not repaint the layer: {line}");
    }
}

/// The 2D layer path is simplified for the zoom shown, so a zoom change must
/// reach Rust (through `layer-picked`) or zooming in would show the coarse
/// path made for the fitted view.
#[test]
fn a_zoom_change_asks_for_the_layer_again() {
    let ui = include_str!("../ui/main-window.slint");
    assert!(ui.contains("changed preview-zoom => { root.layer-picked(); }"));
}

/// A uniform scale is one edit (one undo step), not one per axis.
#[test]
fn a_uniform_scale_commits_once() {
    let ui = include_str!("../ui/main-window.slint");
    assert_eq!(ui.matches("root.object-transform-committed(true, 3, t);").count(), 2, "both transform panels");
    assert!(!ui.contains("root.object-transform-committed(true, 1, t);"), "no per-axis uniform commits");
}

/// The executable asks Windows for the segment heap: with the default heap,
/// freeing a large slice took 27 s and an Auto prepare beside it 28 s
/// instead of 2.5 (the app grew slower over a session until restarted).
#[test]
fn the_app_runs_on_the_segment_heap() {
    let build = include_str!("../build.rs");
    assert!(build.contains("<heapType xmlns=\"http://schemas.microsoft.com/SMI/2020/WindowsSettings\">SegmentHeap</heapType>"));
    assert!(build.contains("res.set_manifest(SEGMENT_HEAP_MANIFEST);"));
}

/// The app allocates through mimalloc (measured faster than the Windows
/// heaps, see main.rs), and its licence is one the notices allow.
#[test]
fn the_app_allocates_through_mimalloc() {
    let main = include_str!("main.rs");
    assert!(main.contains("#[global_allocator]\nstatic GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;"));
    let deny = include_str!("../../../deny.toml");
    assert!(deny.contains("\"MIT\""), "mimalloc is MIT");
}
