use gitvane_gpui::copy;
use gitvane_gpui::model::ReviewTarget;
use gitvane_gpui::shortcuts::{
    CANCEL_DIALOG_ID, COMMIT_STAGED_ID, CONFIRM_DIALOG_ID, Chord, DIFF_NEXT_HUNK_ID,
    DIFF_PREVIOUS_HUNK_ID, FOCUS_SEARCH_ID, ISSUE_OPEN_IN_PROVIDER_ID, ISSUE_START_WORK_ID,
    MOVE_COMMIT_DOWN_ID, MOVE_COMMIT_UP_ID, MOVE_TAB_LEFT_ID, MOVE_TAB_RIGHT_ID, OPEN_SHORTCUTS_ID,
    PULL_REQUEST_APPROVE_ID, Platform, REFRESH_REPOSITORY_ID, REVIEW_APPROVE_ID,
    REVIEW_AUTO_MERGE_ID, REVIEW_COMMENT_ID, REVIEW_FIT_ID, REVIEW_MERGE_ID, REVIEW_NEXT_FILE_ID,
    REVIEW_NEXT_PULL_REQUEST_ID, REVIEW_NEXT_STACK_ID, REVIEW_PREVIOUS_FILE_ID,
    REVIEW_PREVIOUS_PULL_REQUEST_ID, REVIEW_PREVIOUS_STACK_ID, REVIEW_REQUEST_CHANGES_ID,
    REVIEW_SHORTCUT_SHEET_ID, REVIEW_SHOW_CONSTELLATION_ID, REVIEW_SHOW_FILES_ID, REVIEW_SUBMIT_ID,
    REVIEW_TOGGLE_NODE_ID, REVIEW_TOGGLE_REVIEWED_ID, REVIEW_TOGGLE_TREE_ID, STAGE_SELECTED_ID,
    ShortcutRegistry, TOGGLE_BLAME_ID, UNSTAGE_SELECTED_ID, capture_component_bindings,
    rebind_keys,
};
use gpui::{App, KeyContext, Keystroke, TestAppContext};
use pull_request_support::pull_request;
use shared_types::durable::KeyboardSettings;

use crate::pull_request_support;

fn settings(bindings: &[(&str, &str)]) -> KeyboardSettings {
    KeyboardSettings {
        bindings: bindings
            .iter()
            .map(|(id, chord)| ((*id).to_owned(), (*chord).to_owned()))
            .collect(),
    }
}

fn chord(text: &str) -> Chord {
    let parsed = Chord::parse(text);
    assert!(parsed.is_ok(), "{text} should parse");
    parsed.expect("parsed above")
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
    assert_eq!(listed, [REVIEW_NEXT_PULL_REQUEST_ID, REVIEW_PREVIOUS_PULL_REQUEST_ID]);
    for (label, id) in [
        (copy::REVIEW_LIST_NEXT_HINT, REVIEW_NEXT_PULL_REQUEST_ID),
        (copy::REVIEW_LIST_PREVIOUS_HINT, REVIEW_PREVIOUS_PULL_REQUEST_ID),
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
        UNSTAGE_SELECTED_ID,
        MOVE_COMMIT_UP_ID,
        MOVE_COMMIT_DOWN_ID,
        MOVE_TAB_LEFT_ID,
        MOVE_TAB_RIGHT_ID,
        REVIEW_NEXT_FILE_ID,
        REVIEW_PREVIOUS_FILE_ID,
        REVIEW_SHOW_FILES_ID,
        REVIEW_SHOW_CONSTELLATION_ID,
        REVIEW_SHORTCUT_SHEET_ID,
        DIFF_PREVIOUS_HUNK_ID,
        DIFF_NEXT_HUNK_ID,
        TOGGLE_BLAME_ID,
        PULL_REQUEST_APPROVE_ID,
        ISSUE_START_WORK_ID,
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
