use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    FOOTER_SHORTCUTS_SELECTOR, PALETTE_SELECTOR, SHORTCUTS_BODY_SELECTOR, SHORTCUTS_MODAL_SELECTOR,
    palette_row_selector,
};
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{
    AgentsMode, CommandPalette, PaletteEntry, PaletteSources, PaletteStep, PaletteTarget,
    RefRowKind, RefRowView, RowView, palette_entries,
};
use gitvane_gpui::shortcuts::{
    FETCH_REPOSITORY_ID, OPEN_COMMAND_PALETTE_ID, OPEN_SETTINGS_ID, Platform,
    REFRESH_REPOSITORY_ID, ShortcutRegistry, UnstageSelected,
};
use gitvane_gpui::views::AppShell;
use gpui::{
    Entity, Keystroke, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, px, size,
};
use tokio::runtime::Runtime;

use crate::click_support;
use crate::idle_support;
use crate::shell_support;
use crate::support;

const DASHBOARD_ROW_KEY: &str = "action-dashboard";
const MINUS: &str = "-";
const SHORT_WINDOW_WIDTH_PX: f32 = 900.0;
const SHORT_WINDOW_HEIGHT_PX: f32 = 300.0;
const WHEEL_STEP_PX: f32 = 200.0;
const PALETTE_SCROLL_TO_END_PX: f32 = 100000.0;

#[test]
fn commands_list_every_entry_except_the_palette_itself() {
    let registry = ShortcutRegistry::defaults(Platform::Other);
    let commands = registry.commands("");
    assert!(registry.entries().iter().any(|entry| entry.id == OPEN_COMMAND_PALETTE_ID));
    assert!(!commands.is_empty());
    assert_eq!(commands.len(), registry.entries().len() - 1);
    assert!(commands.iter().all(|entry| entry.id != OPEN_COMMAND_PALETTE_ID));
}

#[test]
fn commands_filter_by_label_and_group_ignoring_case() {
    let registry = ShortcutRegistry::defaults(Platform::Other);
    let by_label = registry.commands("  FETCH ");
    assert_eq!(by_label.len(), 1);
    assert!(by_label.iter().all(|entry| entry.id == FETCH_REPOSITORY_ID));
    let by_group = registry.commands("repo actions");
    assert!(by_group.iter().any(|entry| entry.id == REFRESH_REPOSITORY_ID));
    assert!(!by_group.is_empty());
    assert!(registry.commands("no such command").is_empty());
}

#[test]
fn the_palette_chords_are_bound_to_its_action() {
    let bound = ShortcutRegistry::defaults(Platform::Mac).keystrokes();
    let chords = bound
        .iter()
        .filter(|(id, _)| *id == OPEN_COMMAND_PALETTE_ID)
        .map(|(_, keystroke)| keystroke.as_str())
        .collect::<Vec<_>>();
    assert_eq!(chords, ["cmd-shift-p", "cmd-k", "cmd-p"]);
}

#[test]
fn stepping_wraps_in_both_directions() {
    let mut palette = CommandPalette::default();
    assert_eq!(palette.active(3), Some(0));
    palette.step(PaletteStep::Previous, 3);
    assert_eq!(palette.active(3), Some(2));
    palette.step(PaletteStep::Next, 3);
    assert_eq!(palette.active(3), Some(0));
    palette.step(PaletteStep::Next, 3);
    assert_eq!(palette.active(3), Some(1));
}

#[test]
fn an_empty_list_has_no_active_row_and_ignores_steps() {
    let mut palette = CommandPalette::default();
    palette.step(PaletteStep::Next, 0);
    assert_eq!(palette.active(0), None);
    palette.step(PaletteStep::Next, 2);
    palette.step(PaletteStep::Next, 2);
    assert_eq!(palette.active(2), Some(0));
}

#[test]
fn a_stale_active_row_is_clamped_to_a_shorter_list() {
    let mut palette = CommandPalette::default();
    palette.step(PaletteStep::Previous, 5);
    assert_eq!(palette.active(5), Some(4));
    assert_eq!(palette.active(2), Some(1));
}

#[test]
fn editing_the_query_resets_the_active_row_and_clear_empties_it() {
    let mut palette = CommandPalette::default();
    palette.step(PaletteStep::Next, 4);
    assert_eq!(palette.active(4), Some(1));
    palette.set_query("fetch".to_owned());
    assert_eq!(palette.query(), "fetch");
    assert_eq!(palette.active(4), Some(0));
    palette.clear();
    assert_eq!(palette.query(), "");
}

struct Mounted<'a> {
    shell: Entity<AppShell>,
    messages: Entity<MessageCentre>,
    cx: &'a mut VisualTestContext,
    chords: Vec<String>,
}

fn mount<'a>(cx: &'a mut TestAppContext, tokio: &Runtime) -> Mounted<'a> {
    let parts = shell_support::mount_shell(
        cx,
        idle_support::idle_runtime(tokio),
        std::rc::Rc::new(|_| {}),
        None,
    );
    let registry = ShortcutRegistry::defaults(Platform::current());
    let chords = registry
        .keystrokes()
        .into_iter()
        .filter(|(id, _)| *id == OPEN_COMMAND_PALETTE_ID)
        .map(|(_, keystroke)| keystroke)
        .collect();
    parts.cx.update(|_, cx| registry.bind(cx).expect("bind defaults"));
    drop(parts.dashboard);
    let mounted = Mounted { shell: parts.shell, messages: parts.messages, cx: parts.cx, chords };
    support::redraw(mounted.cx);
    mounted
}

impl Mounted<'_> {
    fn redraw(&mut self) {
        support::redraw(self.cx);
    }

    fn palette_open(&mut self) -> bool {
        support::bounds(self.cx, PALETTE_SELECTOR.to_owned()).is_some()
    }

    fn row_present(&mut self, key: &str) -> bool {
        support::bounds(self.cx, palette_row_selector(key)).is_some()
    }

    fn press(&mut self, keystrokes: &str) {
        self.cx.simulate_keystrokes(keystrokes);
        self.redraw();
    }

    fn entries(&mut self) -> Vec<PaletteEntry> {
        self.shell.read_with(&*self.cx, |shell, cx| shell.palette_entries(cx))
    }

    fn active(&mut self) -> Option<usize> {
        self.shell.read_with(&*self.cx, |shell, cx| shell.palette_active(cx))
    }

    fn message_count(&mut self) -> usize {
        self.messages.read_with(&*self.cx, |messages, _| messages.entries().len())
    }
}

fn shortcuts_open(mounted: &mut Mounted<'_>) -> bool {
    support::bounds(mounted.cx, SHORTCUTS_MODAL_SELECTOR.to_owned()).is_some()
}

#[test]
fn every_palette_chord_opens_and_escape_closes_it() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio);
    assert_eq!(mounted.chords.len(), 3);
    for chord in mounted.chords.clone() {
        assert!(!mounted.palette_open());
        mounted.press(&chord);
        assert!(mounted.palette_open(), "{chord} did not open the palette");
        mounted.press("escape");
        assert!(!mounted.palette_open(), "escape did not close the palette after {chord}");
    }
}

#[test]
fn down_and_up_move_the_selection_and_wrap() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio);
    let chord = mounted.chords[0].clone();
    mounted.press(&chord);
    let count = mounted.entries().len();
    assert!(count >= 3);
    assert_eq!(mounted.active(), Some(0));
    mounted.press("down");
    assert_eq!(mounted.active(), Some(1));
    mounted.press("up");
    assert_eq!(mounted.active(), Some(0));
    mounted.press("up");
    assert_eq!(mounted.active(), Some(count - 1));
}

#[test]
fn enter_dispatches_the_active_entry_and_closes_the_palette() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio);
    let chord = mounted.chords[0].clone();
    mounted.press(&chord);
    mounted.cx.simulate_input(copy::PALETTE_ACTION_SETTINGS);
    mounted.redraw();
    let entries = mounted.entries();
    let commands = entries.iter().filter(|entry| entry.key == OPEN_SETTINGS_ID).collect::<Vec<_>>();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].target, PaletteTarget::Command(OPEN_SETTINGS_ID));
    let labels = entries.iter().filter(|entry| entry.label == copy::PALETTE_ACTION_SETTINGS);
    assert_eq!(labels.count(), 1);
    mounted.press("enter");
    assert!(!mounted.palette_open());
    assert_eq!(mounted.message_count(), 1);
}

#[test]
fn clicking_a_row_picks_it_and_closes_the_palette() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio);
    let chord = mounted.chords[1].clone();
    mounted.press(&chord);
    let palette = support::bounds(mounted.cx, PALETTE_SELECTOR.to_owned()).expect("palette");
    mounted.cx.simulate_event(ScrollEvent {
        position: palette.center(),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-PALETTE_SCROLL_TO_END_PX))),
        ..Default::default()
    });
    mounted.redraw();
    assert!(mounted.row_present(DASHBOARD_ROW_KEY));
    click_support::click(mounted.cx, palette_row_selector(DASHBOARD_ROW_KEY));
    mounted.redraw();
    assert!(!mounted.palette_open());
}

#[test]
fn typing_minus_in_the_palette_does_not_reach_unstage_selected() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio);
    let reaches_unstage = |mounted: &mut Mounted<'_>| {
        mounted.cx.update(|window, cx| {
            let (bindings, _) = cx.key_bindings().borrow().bindings_for_input(
                &[Keystroke::parse(MINUS).expect("keystroke")],
                &window.context_stack(),
            );
            bindings.iter().any(|binding| binding.action().as_any().is::<UnstageSelected>())
        })
    };
    assert!(reaches_unstage(&mut mounted));
    let chord = mounted.chords[0].clone();
    mounted.press(&chord);
    assert!(mounted.palette_open());
    assert!(!reaches_unstage(&mut mounted));
    mounted.press(MINUS);
    assert!(mounted.palette_open());
    assert!(mounted.entries().iter().all(|entry| entry.label.contains(MINUS)
        || entry.tokens.iter().any(|token| token.contains(MINUS))));
}

#[test]
fn the_palette_and_the_shortcuts_overlay_are_mutually_exclusive() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio);
    let chord = mounted.chords[0].clone();
    mounted.press(&chord);
    mounted.cx.dispatch_action(gitvane_gpui::shortcuts::OpenShortcuts);
    mounted.redraw();
    assert!(shortcuts_open(&mut mounted));
    assert!(!mounted.palette_open());
    mounted.press(&chord);
    assert!(mounted.palette_open());
    assert!(!shortcuts_open(&mut mounted));
    assert!(support::bounds(mounted.cx, FOOTER_SHORTCUTS_SELECTOR.to_owned()).is_some());
}

#[test]
fn the_shortcuts_body_scrolls_when_the_modal_is_shorter_than_its_content() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio);
    mounted.cx.simulate_resize(size(px(SHORT_WINDOW_WIDTH_PX), px(SHORT_WINDOW_HEIGHT_PX)));
    mounted.cx.dispatch_action(gitvane_gpui::shortcuts::OpenShortcuts);
    mounted.redraw();
    let modal = support::bounds(mounted.cx, SHORTCUTS_MODAL_SELECTOR.to_owned()).expect("modal");
    let before = support::bounds(mounted.cx, SHORTCUTS_BODY_SELECTOR.to_owned()).expect("body");
    assert!(before.size.height > modal.size.height, "the body should outgrow the modal");
    mounted.cx.simulate_event(ScrollEvent {
        position: modal.center(),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-WHEEL_STEP_PX))),
        ..Default::default()
    });
    mounted.redraw();
    let after = support::bounds(mounted.cx, SHORTCUTS_BODY_SELECTOR.to_owned()).expect("body");
    assert!(after.origin.y < before.origin.y, "the wheel should scroll the shortcuts body");
}

fn ref_row(id: &str, label: &str) -> RefRowView {
    RefRowView {
        id: id.to_owned(),
        kind: RefRowKind::LocalBranch,
        label: label.to_owned(),
        current: false,
        ahead: 0,
        behind: 0,
        readout: None,
        tooltip: None,
        meta: None,
    }
}

#[test]
fn entity_search_matches_refs_and_caps_each_section() {
    let registry = ShortcutRegistry::defaults(Platform::Other);
    let refs = (0..12)
        .map(|index| ref_row(&format!("refs/heads/topic-{index}"), &format!("topic-{index}")))
        .chain([ref_row("refs/heads/main", "main")])
        .collect::<Vec<_>>();
    let sources = PaletteSources {
        registry: &registry,
        repositories: &[] as &[RowView],
        refs: &refs,
        pull_requests: &[],
        repository_open: true,
    };
    let topics = palette_entries(&sources, "TOPIC");
    let matched =
        topics.iter().filter(|entry| matches!(entry.target, PaletteTarget::Ref(_))).count();
    assert_eq!(matched, gitvane_gpui::model::PALETTE_RESULT_LIMIT);
    let main = palette_entries(&sources, "main");
    assert_eq!(
        main.iter().filter(|entry| matches!(entry.target, PaletteTarget::Ref(_))).count(),
        1
    );
    assert!(palette_entries(&sources, "zzz-no-such-thing").is_empty());
}

#[test]
fn repository_actions_stay_listed_but_disabled_without_an_open_repository() {
    let registry = ShortcutRegistry::defaults(Platform::Other);
    let sources = |repository_open| PaletteSources {
        registry: &registry,
        repositories: &[],
        refs: &[],
        pull_requests: &[],
        repository_open,
    };
    let actions = |open| {
        palette_entries(&sources(open), "")
            .into_iter()
            .filter(|entry| matches!(entry.target, PaletteTarget::Action(_)))
            .collect::<Vec<_>>()
    };
    let closed = actions(false);
    let opened = actions(true);
    assert_eq!(closed.len(), opened.len());
    assert!(opened.iter().all(|entry| entry.disabled_reason.is_none()));
    assert_eq!(
        closed.iter().filter(|entry| entry.disabled_reason.is_none()).count(),
        1 + AgentsMode::EVERY.len()
    );
    assert!(closed.iter().any(|entry| entry.disabled_reason.is_some()));
}
