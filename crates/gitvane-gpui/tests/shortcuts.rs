use gitvane_gpui::copy;
use gitvane_gpui::model::ReviewTarget;
use gitvane_gpui::shortcuts::{
    CANCEL_DIALOG_ID, CLOSE_TAB_ID, COMMIT_STAGED_ID, CONFIRM_DIALOG_ID, Chord, DIFF_NEXT_HUNK_ID,
    DIFF_PREVIOUS_HUNK_ID, FETCH_REPOSITORY_ID, FOCUS_SEARCH_ID, ISSUE_OPEN_IN_PROVIDER_ID,
    ISSUE_START_WORK_ID, MOVE_COMMIT_DOWN_ID, MOVE_COMMIT_UP_ID, MOVE_TAB_LEFT_ID,
    MOVE_TAB_RIGHT_ID, NEW_TAB_ID, OPEN_SETTINGS_ID, OPEN_SHORTCUTS_ID, PULL_REPOSITORY_ID,
    PULL_REQUEST_APPROVE_ID, PUSH_REPOSITORY_ID, Platform, REFRESH_REPOSITORY_ID,
    REVIEW_APPROVE_ID, REVIEW_AUTO_MERGE_ID, REVIEW_COMMENT_ID, REVIEW_FIT_ID, REVIEW_MERGE_ID,
    REVIEW_NEXT_FILE_ID, REVIEW_NEXT_PULL_REQUEST_ID, REVIEW_NEXT_STACK_ID,
    REVIEW_PREVIOUS_FILE_ID, REVIEW_PREVIOUS_PULL_REQUEST_ID, REVIEW_PREVIOUS_STACK_ID,
    REVIEW_REQUEST_CHANGES_ID, REVIEW_SHORTCUT_SHEET_ID, REVIEW_SHOW_CONSTELLATION_ID,
    REVIEW_SHOW_FILES_ID, REVIEW_SUBMIT_ID, REVIEW_TOGGLE_NODE_ID, REVIEW_TOGGLE_REVIEWED_ID,
    REVIEW_TOGGLE_TREE_ID, SHOW_AGENTS_ID, SHOW_PULL_REQUESTS_ID, SHOW_REPOSITORY_ID,
    STAGE_SELECTED_ID, ShortcutRegistry, TOGGLE_BLAME_ID, UNSTAGE_SELECTED_ID, ZOOM_IN_ID,
    ZOOM_OUT_ID, ZOOM_RESET_ID, capture_component_bindings, rebind_keys,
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
fn footer_label_joins_the_tokens_by_platform() {
    let defaults = ShortcutRegistry::defaults(Platform::Mac);
    assert_eq!(defaults.chord_label(OPEN_SHORTCUTS_ID).as_deref(), Some("⌘/"));
    let other = ShortcutRegistry::defaults(Platform::Other);
    assert_eq!(other.chord_label(OPEN_SHORTCUTS_ID).as_deref(), Some("Ctrl+/"));
}

#[test]
fn mac_labels_follow_the_modifier_order_of_the_chord() {
    let fetch = chord("Mod+Shift+KeyF");
    assert_eq!(fetch.label(Platform::Mac).as_ref(), "⌘⇧F");
    assert_eq!(fetch.label(Platform::Other).as_ref(), "Ctrl+Shift+F");
    let push = chord("Mod+Alt+KeyP");
    assert_eq!(push.label(Platform::Mac).as_ref(), "⌘⌥P");
    assert_eq!(fetch.keystroke(Platform::Mac), "cmd-shift-f");
    assert_eq!(fetch.keystroke(Platform::Other), "ctrl-shift-f");
}

#[test]
fn key_caps_use_arrow_glyphs_and_capitalised_names() {
    let arrows = [("ArrowUp", "↑"), ("ArrowDown", "↓"), ("ArrowLeft", "←"), ("ArrowRight", "→")];
    for (code, glyph) in arrows {
        let tokens = chord(&format!("Alt+{code}")).tokens(Platform::Other);
        let texts = tokens.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(texts, ["Alt", glyph]);
    }
    let enter = chord("Mod+Enter").tokens(Platform::Mac);
    assert_eq!(enter.last().map(ToString::to_string).as_deref(), Some("Enter"));
}

#[test]
fn every_key_the_backend_accepts_parses() {
    let accepted = [
        "Mod+Add",
        "Mod+Subtract",
        "Mod+F5",
        "Mod+F12",
        "Mod+Digit3",
        "Mod+KeyA",
        "Alt+BracketLeft",
        "Shift+Delete",
    ];
    let parsed = accepted.iter().filter(|text| Chord::parse(text).is_ok()).count();
    assert_eq!(parsed, accepted.len());
    assert_eq!(chord("Mod+Add").key.as_ref(), "+");
}

#[test]
fn chords_the_backend_rejects_do_not_parse() {
    let rejected = ["", "Hyper+KeyK", "Shift+Mod+KeyK", "Mod+KeyK+", "Mod+F13", "Mod+Keyk", "Mod"];
    let failed = rejected.iter().filter(|text| Chord::parse(text).is_err()).count();
    assert_eq!(failed, rejected.len());
}

#[test]
fn an_override_replaces_the_default_chord() {
    let saved = settings(&[(OPEN_SHORTCUTS_ID, "Mod+KeyK")]);
    let registry = ShortcutRegistry::with_overrides(Platform::Other, &saved);
    assert!(registry.is_ok());
    if let Ok(registry) = registry {
        assert_eq!(registry.chord_label(OPEN_SHORTCUTS_ID).as_deref(), Some("Ctrl+K"));
        assert!(registry.entries().iter().all(|entry| entry.chord.is_some()));
    }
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
fn sections_group_filter_and_drop_empty_groups() {
    let registry = ShortcutRegistry::defaults(Platform::Other);
    let everything = registry.sections("");
    let rows = everything.iter().map(|(_, rows)| rows.len()).sum::<usize>();
    assert_eq!(rows, registry.entries().len());
    assert!(everything.len() >= 2);
    let by_label = registry.sections("  REFRESH ");
    assert_eq!(by_label.len(), 1);
    assert!(
        by_label.iter().all(|(_, rows)| rows.iter().all(|row| row.id == REFRESH_REPOSITORY_ID))
    );
    let by_group = registry.sections("workspace");
    assert!(by_group.iter().any(|(_, rows)| rows.iter().any(|row| row.id == OPEN_SHORTCUTS_ID)));
    assert!(registry.sections("no such shortcut").is_empty());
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
fn repository_actions_carry_the_vue_default_chords() {
    let expected = [
        (FETCH_REPOSITORY_ID, "⌘⇧F"),
        (PULL_REPOSITORY_ID, "⌘⇧L"),
        (PUSH_REPOSITORY_ID, "⌘⌥P"),
        (COMMIT_STAGED_ID, "⌘Enter"),
        (STAGE_SELECTED_ID, "+"),
        (UNSTAGE_SELECTED_ID, "-"),
        (MOVE_COMMIT_UP_ID, "⌥↑"),
        (MOVE_COMMIT_DOWN_ID, "⌥↓"),
        (REFRESH_REPOSITORY_ID, "⌘R"),
    ];
    let registry = ShortcutRegistry::defaults(Platform::Mac);
    let repo_actions =
        registry.entries().iter().filter(|entry| entry.group == "Repo actions").count();
    assert_eq!(repo_actions, expected.len());
    for (id, label) in expected {
        let entry = registry.entries().iter().find(|entry| entry.id == id);
        let shown =
            entry.and_then(|entry| entry.chord.as_ref()).map(|chord| chord.label(Platform::Mac));
        assert_eq!(shown.as_deref(), Some(label), "{id}");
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

#[test]
fn zoom_actions_are_workspace_chords_without_a_context() {
    let expected =
        [(ZOOM_IN_ID, "⌘="), (ZOOM_OUT_ID, "⌘-"), (ZOOM_RESET_ID, "⌘0"), (OPEN_SETTINGS_ID, "⌘,")];
    let registry = ShortcutRegistry::defaults(Platform::Mac);
    let workspace = registry
        .entries()
        .iter()
        .filter(|entry| {
            entry.group == "Workspace"
                && ![OPEN_SHORTCUTS_ID, CONFIRM_DIALOG_ID, CANCEL_DIALOG_ID].contains(&entry.id)
        })
        .count();
    assert_eq!(workspace, expected.len());
    for (id, label) in expected {
        let entry = registry.entries().iter().find(|entry| entry.id == id);
        assert!(entry.is_some_and(|entry| entry.context.is_none()), "{id}");
        let shown =
            entry.and_then(|entry| entry.chord.as_ref()).map(|chord| chord.label(Platform::Mac));
        assert_eq!(shown.as_deref(), Some(label), "{id}");
    }
}

const VUE_CHORDS: [(&str, &str); 14] = [
    (OPEN_SHORTCUTS_ID, "cmd-/"),
    (ZOOM_IN_ID, "cmd-="),
    (ZOOM_IN_ID, "cmd-+"),
    (ZOOM_IN_ID, "cmd-shift-="),
    (ZOOM_IN_ID, "cmd-shift-+"),
    (ZOOM_OUT_ID, "cmd--"),
    (ZOOM_RESET_ID, "cmd-0"),
    (STAGE_SELECTED_ID, "+"),
    (STAGE_SELECTED_ID, "="),
    (UNSTAGE_SELECTED_ID, "-"),
    (COMMIT_STAGED_ID, "cmd-enter"),
    (FETCH_REPOSITORY_ID, "cmd-shift-f"),
    (PULL_REPOSITORY_ID, "cmd-shift-l"),
    (PUSH_REPOSITORY_ID, "cmd-alt-p"),
];

#[test]
fn every_vue_chord_is_bound_to_its_action() {
    let bound = ShortcutRegistry::defaults(Platform::Mac).keystrokes();
    assert!(bound.len() >= VUE_CHORDS.len());
    for (id, keystroke) in VUE_CHORDS {
        assert!(
            bound.iter().any(|(bound_id, bound_keystroke)| {
                *bound_id == id && bound_keystroke == keystroke
            }),
            "{id} should bind {keystroke}"
        );
    }
}

#[test]
fn a_rebound_action_drops_its_alias_chords() {
    let saved = settings(&[(ZOOM_IN_ID, "Mod+KeyJ")]);
    let registry = ShortcutRegistry::with_overrides(Platform::Mac, &saved).expect("registry");
    let zoom_in = registry
        .keystrokes()
        .into_iter()
        .filter(|(id, _)| *id == ZOOM_IN_ID)
        .map(|(_, keystroke)| keystroke)
        .collect::<Vec<_>>();
    assert_eq!(zoom_in, ["cmd-j"]);
}

#[test]
fn numpad_add_and_subtract_zoom_the_workspace() {
    let expected = [
        (Platform::Mac, ZOOM_IN_ID, "cmd-add"),
        (Platform::Mac, ZOOM_OUT_ID, "cmd-subtract"),
        (Platform::Other, ZOOM_IN_ID, "ctrl-add"),
        (Platform::Other, ZOOM_OUT_ID, "ctrl-subtract"),
    ];
    for (platform, id, keystroke) in expected {
        let bound = ShortcutRegistry::defaults(platform).keystrokes();
        assert!(
            bound.iter().any(|(bound_id, bound_keystroke)| {
                *bound_id == id && bound_keystroke == keystroke
            }),
            "{id} should bind {keystroke}"
        );
    }
}

#[test]
fn tab_actions_are_navigation_chords() {
    let expected = [
        (NEW_TAB_ID, "⌘T"),
        (CLOSE_TAB_ID, "⌘W"),
        (MOVE_TAB_LEFT_ID, "⌥←"),
        (MOVE_TAB_RIGHT_ID, "⌥→"),
    ];
    let registry = ShortcutRegistry::defaults(Platform::Mac);
    for (id, label) in expected {
        let entry = registry.entries().iter().find(|entry| entry.id == id);
        assert!(entry.is_some_and(|entry| entry.group == "Navigation"), "{id}");
        let shown =
            entry.and_then(|entry| entry.chord.as_ref()).map(|chord| chord.label(Platform::Mac));
        assert_eq!(shown.as_deref(), Some(label), "{id}");
    }
}

#[test]
fn navigation_review_and_issue_actions_carry_the_vue_default_chords() {
    let expected = [
        (SHOW_REPOSITORY_ID, "Navigation", "⌥2"),
        (SHOW_PULL_REQUESTS_ID, "Navigation", "⌥3"),
        (SHOW_AGENTS_ID, "Navigation", "⌥4"),
        (REVIEW_NEXT_FILE_ID, "Review", "]"),
        (REVIEW_PREVIOUS_FILE_ID, "Review", "["),
        (DIFF_PREVIOUS_HUNK_ID, "Diff", "⌥["),
        (DIFF_NEXT_HUNK_ID, "Diff", "⌥]"),
        (ISSUE_START_WORK_ID, "Issues", "S"),
        (ISSUE_OPEN_IN_PROVIDER_ID, "Issues", "O"),
    ];
    let registry = ShortcutRegistry::defaults(Platform::Mac);
    for (id, group, label) in expected {
        let entry = registry.entries().iter().find(|entry| entry.id == id);
        assert!(entry.is_some_and(|entry| entry.group == group), "{id}");
        let shown =
            entry.and_then(|entry| entry.chord.as_ref()).map(|chord| chord.label(Platform::Mac));
        assert_eq!(shown.as_deref(), Some(label), "{id}");
    }
    let listed = registry
        .sections("")
        .iter()
        .flat_map(|(_, rows)| rows.iter().map(|row| row.id))
        .collect::<Vec<_>>();
    assert_eq!(listed.len(), registry.entries().len());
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
fn rebinding_before_the_component_bindings_are_captured_is_a_typed_error() {
    let cx = TestAppContext::single();
    cx.update(|cx| {
        let bindings =
            ShortcutRegistry::defaults(Platform::Other).bindings(cx).expect("registry bindings");
        let refused = rebind_keys(bindings, cx);
        assert!(matches!(refused, Err(shared_errors::Error::Validation { .. })), "{refused:?}");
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
