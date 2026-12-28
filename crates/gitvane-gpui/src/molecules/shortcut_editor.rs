use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div};

use crate::atoms::{
    ActionHandler, IconButtonKind, IconName, action_press, action_press_if, chord_badges,
    icon_button, muted_text, text_action,
};
use crate::copy;
use crate::element_ids::{
    SETTING_CONTROL_SHORTCUT_CLEAR, SETTING_CONTROL_SHORTCUT_RECORD,
    SETTING_CONTROL_SHORTCUT_RESET, SETTING_CONTROL_SHORTCUT_RESET_ALL, setting_control_id,
    setting_entry_row_id,
};
use crate::molecules::label_actions_row;
use crate::shortcuts::{Platform, Rebinding, ShortcutEntry, ShortcutRegistry};

const SHORTCUT_RESET_ALL_SCOPE: &str = "shortcuts";

#[derive(Debug, Clone)]
pub enum ShortcutCommand {
    Record(&'static str),
    Rebind(&'static str, Rebinding),
    ResetAll,
}

pub type ShortcutHandler = ActionHandler<ShortcutCommand>;

fn binding(entry: &ShortcutEntry, recording: bool, platform: Platform) -> AnyElement {
    match (&entry.chord, recording) {
        (_, true) => muted_text(copy::SETTINGS_SHORTCUT_RECORDING).into_any_element(),
        (Some(chord), false) => chord_badges(chord.tokens(platform)).into_any_element(),
        (None, false) => muted_text(copy::SETTINGS_SHORTCUT_UNBOUND).into_any_element(),
    }
}

fn shortcut_row(
    entry: &ShortcutEntry,
    recording: Option<&str>,
    platform: Platform,
    handler: &ShortcutHandler,
) -> Div {
    let actions = [
        (
            SETTING_CONTROL_SHORTCUT_RECORD,
            IconName::Keyboard,
            copy::SETTINGS_SHORTCUT_RECORD,
            ShortcutCommand::Record(entry.id),
        ),
        (
            SETTING_CONTROL_SHORTCUT_RESET,
            IconName::Undo2,
            copy::SETTINGS_DEFAULT,
            ShortcutCommand::Rebind(entry.id, Rebinding::Reset),
        ),
        (
            SETTING_CONTROL_SHORTCUT_CLEAR,
            IconName::X,
            copy::SETTINGS_SHORTCUT_CLEAR,
            ShortcutCommand::Rebind(entry.id, Rebinding::Clear),
        ),
    ]
    .map(|(slug, glyph, label, command)| {
        icon_button(
            setting_control_id(entry.id, slug),
            glyph,
            label,
            IconButtonKind::Compact,
            action_press(handler, command),
        )
        .into_any_element()
    });
    let changed =
        entry.changed.then(|| muted_text(copy::SETTINGS_SHORTCUT_CHANGED).into_any_element());
    label_actions_row(
        setting_entry_row_id(entry.id),
        entry.label,
        &copy::ABOUT_SHORTCUT,
        changed
            .into_iter()
            .chain([binding(entry, recording == Some(entry.id), platform)])
            .chain(actions),
    )
}

pub fn shortcut_editor(
    registry: &ShortcutRegistry,
    recording: Option<&str>,
    handler: &ShortcutHandler,
) -> Div {
    let any_changed = registry.entries().iter().any(|entry| entry.changed);
    layout::column(layout::NORMAL)
        .children(
            registry
                .entries()
                .iter()
                .map(|entry| shortcut_row(entry, recording, registry.platform(), handler)),
        )
        .child(text_action(
            setting_control_id(SHORTCUT_RESET_ALL_SCOPE, SETTING_CONTROL_SHORTCUT_RESET_ALL),
            copy::SETTINGS_SHORTCUT_RESET_ALL,
            action_press_if(any_changed, handler, ShortcutCommand::ResetAll),
        ))
}
