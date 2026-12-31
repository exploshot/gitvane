use gitvane_gpui::copy;
use gitvane_gpui::element_ids::TERMINAL_KEY_CONTEXT;
use gitvane_gpui::model::ReviewTarget;
use gitvane_gpui::shortcuts::{
    APP_SHELL_CONTEXT, CANCEL_DIALOG_ID, CLOSE_TAB_ID, COMMIT_STAGED_ID, CONFIRM_DIALOG_ID, Chord,
    DIFF_NEXT_HUNK_ID, DIFF_PREVIOUS_HUNK_ID, FOCUS_SEARCH_ID, ISSUE_OPEN_IN_PROVIDER_ID,
    ISSUE_START_WORK_ID, MOVE_COMMIT_DOWN_ID, MOVE_COMMIT_UP_ID, MOVE_TAB_LEFT_ID,
    MOVE_TAB_RIGHT_ID, NEW_TAB_ID, OPEN_COMMAND_PALETTE_ID, OPEN_SETTINGS_ID, OPEN_SHORTCUTS_ID,
    PULL_REQUEST_APPROVE_ID, Platform, REFRESH_REPOSITORY_ID, REVIEW_APPROVE_ID,
    REVIEW_AUTO_MERGE_ID, REVIEW_COMMENT_ID, REVIEW_FIT_ID, REVIEW_MERGE_ID, REVIEW_NEXT_FILE_ID,
    REVIEW_NEXT_PULL_REQUEST_ID, REVIEW_NEXT_STACK_ID, REVIEW_PREVIOUS_FILE_ID,
    REVIEW_PREVIOUS_PULL_REQUEST_ID, REVIEW_PREVIOUS_STACK_ID, REVIEW_REQUEST_CHANGES_ID,
    REVIEW_SHORTCUT_SHEET_ID, REVIEW_SHOW_CONSTELLATION_ID, REVIEW_SHOW_FILES_ID, REVIEW_SUBMIT_ID,
    REVIEW_TOGGLE_NODE_ID, REVIEW_TOGGLE_REVIEWED_ID, REVIEW_TOGGLE_TREE_ID, STAGE_SELECTED_ID,
    ShortcutRegistry, TOGGLE_BLAME_ID, TOGGLE_TERMINAL_ID, TOGGLE_TERMINAL_PANEL_ID,
    UNSTAGE_SELECTED_ID, ZOOM_IN_ID, ZOOM_OUT_ID, ZOOM_RESET_ID, capture_component_bindings,
    rebind_keys,
};
use gpui::{App, KeyContext, Keystroke, OperatingSystem, TestAppContext};
use pull_request_support::pull_request;
use shared_types::durable::KeyboardSettings;

use crate::pull_request_support;

const MINIMUM_SHORTCUT_POPULATION: usize = 30;

fn settings(bindings: &[(&str, &str)]) -> KeyboardSettings {
    KeyboardSettings {
        bindings: bindings
            .iter()
            .map(|(id, chord)| ((*id).to_owned(), (*chord).to_owned()))
            .collect(),
    }
}

#[test]
fn chords_the_backend_rejects_do_not_parse() {
    let rejected = ["", "Hyper+KeyK", "Shift+Mod+KeyK", "Mod+KeyK+", "Mod+F13", "Mod+Keyk", "Mod"];
    let failed = rejected.iter().filter(|text| Chord::parse(text).is_err()).count();
    assert_eq!(failed, rejected.len());
}

#[test]
fn invalid_unknown_duplicate_and_reserved_bindings_fail() {
    let cases = [
        settings(&[(OPEN_SHORTCUTS_ID, "Hyper+KeyK")]),
        settings(&[("not-a-shortcut", "Mod+KeyK")]),
        settings(&[(OPEN_SHORTCUTS_ID, "Mod+KeyK"), (REFRESH_REPOSITORY_ID, "Mod+KeyK")]),
    ];
    let failed = cases
        .iter()
        .filter(|saved| ShortcutRegistry::with_overrides(Platform::Other, saved).is_err())
        .count();
    assert_eq!(failed, cases.len());
}

#[test]
fn a_saved_chord_unbinds_the_default_it_collides_with() {
    let saved = settings(&[(OPEN_SHORTCUTS_ID, "Mod+KeyR")]);
    let registry = ShortcutRegistry::with_overrides(Platform::Other, &saved);
    assert!(registry.is_ok());
    if let Ok(registry) = registry {
        let refresh = registry.entries().iter().find(|entry| entry.id == REFRESH_REPOSITORY_ID);
        assert!(refresh.is_some_and(|entry| entry.chord.is_none()));
        assert_eq!(registry.chord_label(OPEN_SHORTCUTS_ID).as_deref(), Some("Ctrl+R"));
    }
    let foreign = settings(&[("workspace-zoom-in", "Mod+Slash")]);
    let registry = ShortcutRegistry::with_overrides(Platform::Other, &foreign);
    assert!(registry.is_ok());
    if let Ok(registry) = registry {
        assert_eq!(registry.chord_label(OPEN_SHORTCUTS_ID), None);
    }
}

#[test]
fn pull_request_list_neighbours_stop_at_the_ends_and_are_advertised() {
    let rows =
        pull_request_support::listed_rows(vec![pull_request(7, false), pull_request(8, false)]);
    let first = ReviewTarget::from_row(&rows[0]).in_list(&rows);
    let last = first.list_neighbour(1).expect("second pull request");
    assert!(last.list_neighbour(1).is_none());
    assert!(first.list_neighbour(-1).is_none());
    let registry = ShortcutRegistry::defaults(Platform::Other);
    let listed = registry
        .sections("pull request in the list")
        .into_iter()
        .flat_map(|(_, rows)| rows.into_iter().map(|row| row.id))
        .collect::<Vec<_>>();
    assert!(!listed.is_empty());
    assert!(listed.contains(&REVIEW_NEXT_PULL_REQUEST_ID));
    assert!(listed.contains(&REVIEW_PREVIOUS_PULL_REQUEST_ID));
    for (label, id) in [
        (copy::REVIEW_LIST_NEXT_HINT.as_str(), REVIEW_NEXT_PULL_REQUEST_ID),
        (copy::REVIEW_LIST_PREVIOUS_HINT.as_str(), REVIEW_PREVIOUS_PULL_REQUEST_ID),
    ] {
        let chord = registry.chord_label(id).expect("chord");
        assert!(registry.hint(label, id).contains(&*chord));
    }
}

#[test]
fn plain_key_actions_are_scoped_outside_text_fields() {
    let registry = ShortcutRegistry::defaults(Platform::Other);
    let scoped: Vec<&str> = registry
        .entries()
        .iter()
        .filter(|entry| entry.context.is_some())
        .map(|entry| entry.id)
        .collect();
    let mut expected = [
        STAGE_SELECTED_ID,
        gitvane_gpui::shortcuts::UNDO_REPOSITORY_ID,
        gitvane_gpui::shortcuts::REDO_REPOSITORY_ID,
        UNSTAGE_SELECTED_ID,
        MOVE_COMMIT_UP_ID,
        MOVE_COMMIT_DOWN_ID,
        MOVE_TAB_LEFT_ID,
        MOVE_TAB_RIGHT_ID,
        REVIEW_NEXT_FILE_ID,
        REVIEW_PREVIOUS_FILE_ID,
        REVIEW_SHOW_FILES_ID,
        gitvane_gpui::shortcuts::REVIEW_NEXT_COMMIT_ID,
        gitvane_gpui::shortcuts::REVIEW_PREVIOUS_COMMIT_ID,
        gitvane_gpui::shortcuts::REVIEW_ALL_CHANGES_ID,
        REVIEW_SHOW_CONSTELLATION_ID,
        gitvane_gpui::shortcuts::REVIEW_SHOW_FIT_ID,
        REVIEW_SHORTCUT_SHEET_ID,
        DIFF_PREVIOUS_HUNK_ID,
        DIFF_NEXT_HUNK_ID,
        TOGGLE_BLAME_ID,
        PULL_REQUEST_APPROVE_ID,
        ISSUE_START_WORK_ID,
        gitvane_gpui::shortcuts::ISSUE_GIVE_TO_AGENT_ID,
        ISSUE_OPEN_IN_PROVIDER_ID,
        FOCUS_SEARCH_ID,
        REVIEW_FIT_ID,
        REVIEW_NEXT_PULL_REQUEST_ID,
        REVIEW_PREVIOUS_PULL_REQUEST_ID,
        REVIEW_TOGGLE_TREE_ID,
        REVIEW_NEXT_STACK_ID,
        REVIEW_PREVIOUS_STACK_ID,
        REVIEW_TOGGLE_NODE_ID,
        REVIEW_TOGGLE_REVIEWED_ID,
        COMMIT_STAGED_ID,
        CONFIRM_DIALOG_ID,
        CANCEL_DIALOG_ID,
        REVIEW_APPROVE_ID,
        REVIEW_REQUEST_CHANGES_ID,
        REVIEW_COMMENT_ID,
        REVIEW_SUBMIT_ID,
        REVIEW_MERGE_ID,
        REVIEW_AUTO_MERGE_ID,
    ];
    expected.sort_unstable();
    let mut scoped = scoped;
    scoped.sort_unstable();
    assert_eq!(scoped, expected);
    assert!(registry.entries().iter().filter(|entry| entry.context.is_none()).count() >= 5);
}

const BACKSPACE_KEYSTROKE: &str = "backspace";
const BACKSPACE_ACTION_SUFFIX: &str = "Backspace";
const INPUT_KEY_CONTEXT: &str = "Input";

fn input_backspace_is_bound(cx: &App) -> bool {
    let stack = [KeyContext::parse(INPUT_KEY_CONTEXT).expect("input context")];
    let (bindings, _) = cx
        .key_bindings()
        .borrow()
        .bindings_for_input(&[Keystroke::parse(BACKSPACE_KEYSTROKE).expect("keystroke")], &stack);
    bindings.iter().any(|binding| binding.action().name().ends_with(BACKSPACE_ACTION_SUFFIX))
}

#[test]
fn rebinding_shortcuts_keeps_the_input_backspace_binding() {
    let cx = TestAppContext::single();
    cx.update(|cx| {
        gpui_component::init(cx);
        capture_component_bindings(cx);
        assert!(input_backspace_is_bound(cx), "the component should bind backspace before rebind");
        let bindings =
            ShortcutRegistry::defaults(Platform::Other).bindings(cx).expect("registry bindings");
        assert!(!bindings.is_empty());
        rebind_keys(bindings, cx).expect("rebound");
        assert!(input_backspace_is_bound(cx), "rebinding shortcuts dropped the input backspace");
    });
}

#[test]
fn every_registry_id_is_accepted_by_durable_validation() {
    let registry = ShortcutRegistry::defaults(Platform::Other);
    let entries = registry.entries();
    assert!(entries.len() >= shared_types::shortcut_ids::SHORTCUT_IDS.len());
    for entry in entries {
        let bindings = std::iter::once((entry.id.to_owned(), String::new())).collect();
        let checked = shared_types::durable::check_keyboard_bindings(&bindings);
        assert!(checked.is_ok(), "{} {checked:?}", entry.id);
    }
}

#[test]
fn discard_initially_focuses_cancel_and_keeps_escape_cancellation() {
    use gitvane_gpui::{element_ids::DISCARD_CONFIRMATION, organisms::discard_confirmation};
    use gpui::prelude::*;
    use gpui::{Context, FocusHandle, KeyUpEvent, Render, Window, div};
    use std::{cell::Cell, rc::Rc};

    struct Dialog(Rc<Cell<usize>>, FocusHandle);
    impl Render for Dialog {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let cancelled = Rc::clone(&self.0);
            div().track_focus(&self.1).child(discard_confirmation(
                DISCARD_CONFIRMATION,
                "Discard changes",
                "tracked.txt",
                "Changes will be lost",
                "Discard",
                Box::new(|_, _, _| panic!("confirm must not receive initial focus")),
                Box::new(move |_, _, _| cancelled.set(cancelled.get() + 1)),
            ))
        }
    }

    let cancelled = Rc::new(Cell::new(0));
    let observed = Rc::clone(&cancelled);
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    crate::support::install_shortcuts(&mut cx);
    let (_, window) = cx.add_window_view(move |_, cx| Dialog(cancelled, cx.focus_handle()));
    crate::support::redraw(window);
    assert!(crate::support::bounds(window, DISCARD_CONFIRMATION.cancel_id.into()).is_some());
    window.simulate_keystrokes("space");
    window.simulate_event(KeyUpEvent { keystroke: Keystroke::parse("space").expect("space") });
    assert_eq!(observed.get(), 1);
    window.simulate_keystrokes("escape");
    assert_eq!(observed.get(), 2);
    let panel = crate::support::bounds(window, DISCARD_CONFIRMATION.selector.into())
        .expect("confirmation panel");
    window.simulate_click(
        panel.origin + gpui::point(gpui::px(1.0), gpui::px(1.0)),
        gpui::Modifiers::none(),
    );
    crate::support::redraw(window);
    window.simulate_keystrokes("escape");
    assert_eq!(observed.get(), 3);
}

fn bound_in_context(cx: &App, keystroke: &str, stack: &[KeyContext]) -> bool {
    let parsed = Keystroke::parse_with_os(keystroke, OperatingSystem::Linux).expect("keystroke");
    let (bindings, _) = cx.key_bindings().borrow().bindings_for_input(&[parsed], stack);
    !bindings.is_empty()
}

const OTHER_TERMINAL_EXEMPT_IDS: &[&str] =
    &[TOGGLE_TERMINAL_ID, TOGGLE_TERMINAL_PANEL_ID, OPEN_COMMAND_PALETTE_ID];

const MAC_TERMINAL_EXEMPT_IDS: &[&str] = &[
    TOGGLE_TERMINAL_ID,
    TOGGLE_TERMINAL_PANEL_ID,
    OPEN_COMMAND_PALETTE_ID,
    OPEN_SETTINGS_ID,
    OPEN_SHORTCUTS_ID,
    ZOOM_IN_ID,
    ZOOM_OUT_ID,
    ZOOM_RESET_ID,
    CONFIRM_DIALOG_ID,
];

fn hand_written_exempt_ids(platform: Platform) -> &'static [&'static str] {
    match platform {
        Platform::Other => OTHER_TERMINAL_EXEMPT_IDS,
        Platform::Mac => MAC_TERMINAL_EXEMPT_IDS,
    }
}

fn assert_every_binding_matches_terminal_exemption(platform: Platform) -> usize {
    let cx = TestAppContext::single();
    let mut checked = 0;
    let exempt_ids = hand_written_exempt_ids(platform);
    cx.update(|cx| {
        gpui_component::init(cx);
        capture_component_bindings(cx);
        let registry = ShortcutRegistry::defaults(platform);
        let bindings = registry.bindings(cx).expect("registry bindings");
        rebind_keys(bindings, cx).expect("bound");

        let terminal_stack = [KeyContext::parse(TERMINAL_KEY_CONTEXT).expect("terminal context")];

        for entry in registry.entries() {
            let Some(chord) = entry.chord.clone() else { continue };
            checked += 1;
            let keystroke = chord.keystroke(platform);
            let exempt = exempt_ids.contains(&entry.id);
            let bound = bound_in_context(cx, &keystroke, &terminal_stack);
            assert!(
                !bound || exempt,
                "{} is bound inside the terminal but is not on the hand-written exempt list",
                entry.id
            );
            if exempt && entry.context.is_none() {
                assert!(
                    bound,
                    "{} is on the hand-written exempt list but was not bound inside the terminal",
                    entry.id
                );
            }
        }
    });
    checked
}

#[test]
fn terminal_focus_suppresses_an_ordinary_shortcut_but_not_its_own_toggle() {
    let cx = TestAppContext::single();
    cx.update(|cx| {
        gpui_component::init(cx);
        capture_component_bindings(cx);
        let registry = ShortcutRegistry::defaults(Platform::Other);
        let bindings = registry.bindings(cx).expect("registry bindings");
        rebind_keys(bindings, cx).expect("bound");

        let toggle_keystroke = registry
            .entries()
            .iter()
            .find(|entry| entry.id == TOGGLE_TERMINAL_ID)
            .and_then(|entry| entry.chord.clone())
            .expect("toggle terminal is bound")
            .keystroke(Platform::Other);
        let refresh_keystroke = registry
            .entries()
            .iter()
            .find(|entry| entry.id == REFRESH_REPOSITORY_ID)
            .and_then(|entry| entry.chord.clone())
            .expect("refresh repository is bound")
            .keystroke(Platform::Other);

        let terminal_stack = [KeyContext::parse(TERMINAL_KEY_CONTEXT).expect("terminal context")];
        let outside_terminal_stack =
            [KeyContext::parse(APP_SHELL_CONTEXT).expect("app shell context")];

        assert!(bound_in_context(cx, &toggle_keystroke, &terminal_stack));
        assert!(bound_in_context(cx, &refresh_keystroke, &outside_terminal_stack));
        assert!(!bound_in_context(cx, &refresh_keystroke, &terminal_stack));
    });
    let checked = assert_every_binding_matches_terminal_exemption(Platform::Other);
    assert!(
        checked >= MINIMUM_SHORTCUT_POPULATION,
        "only checked {checked} bindings, below the floor of {MINIMUM_SHORTCUT_POPULATION}"
    );
}

#[test]
fn terminal_focus_claims_macos_close_new_tab_and_find() {
    let cx = TestAppContext::single();
    cx.update(|cx| {
        gpui_component::init(cx);
        capture_component_bindings(cx);
        let registry = ShortcutRegistry::defaults(Platform::Mac);
        let bindings = registry.bindings(cx).expect("registry bindings");
        rebind_keys(bindings, cx).expect("bound");

        let terminal_stack = [KeyContext::parse(TERMINAL_KEY_CONTEXT).expect("terminal context")];
        let outside_terminal_stack =
            [KeyContext::parse(APP_SHELL_CONTEXT).expect("app shell context")];
        let claimed = [CLOSE_TAB_ID, NEW_TAB_ID, FOCUS_SEARCH_ID];
        let mut claimed_checked = 0;
        for id in claimed {
            claimed_checked += 1;
            let keystroke = registry
                .entries()
                .iter()
                .find(|entry| entry.id == id)
                .and_then(|entry| entry.chord.clone())
                .unwrap_or_else(|| panic!("{id} is bound"))
                .keystroke(Platform::Mac);
            assert!(
                bound_in_context(cx, &keystroke, &outside_terminal_stack),
                "{id} should bind outside the terminal"
            );
            assert!(
                !bound_in_context(cx, &keystroke, &terminal_stack),
                "{id} must leave Cmd+W/T/F to the terminal's own listener"
            );
        }
        assert_eq!(claimed_checked, claimed.len());
    });
    let checked = assert_every_binding_matches_terminal_exemption(Platform::Mac);
    assert!(
        checked >= MINIMUM_SHORTCUT_POPULATION,
        "only checked {checked} bindings, below the floor of {MINIMUM_SHORTCUT_POPULATION}"
    );
}
