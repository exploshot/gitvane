use gitvane_gpui::model::{CommandPalette, PaletteStep};
use gitvane_gpui::shortcuts::{
    FETCH_REPOSITORY_ID, OPEN_COMMAND_PALETTE_ID, Platform, REFRESH_REPOSITORY_ID, ShortcutRegistry,
};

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
    assert_eq!(chords, ["cmd-shift-p", "cmd-k"]);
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
