use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div};

use crate::atoms::{
    ActionHandler, IconButtonKind, IconName, action_click, chord_badges, icon_button, muted_text,
    press, press_if, text_action,
};
use crate::copy;
use crate::element_ids::{
    SETTING_CONTROL_SHORTCUT_CLEAR, SETTING_CONTROL_SHORTCUT_RECORD,
    SETTING_CONTROL_SHORTCUT_RESET, SETTING_CONTROL_SHORTCUT_RESET_ALL, setting_control_id,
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

fn action(
    entry: &ShortcutEntry,
    slug: &str,
    glyph: IconName,
    label: &'static str,
    command: ShortcutCommand,
    handler: &ShortcutHandler,
) -> AnyElement {
    icon_button(
        setting_control_id(entry.id, slug),
        glyph,
        label,
        IconButtonKind::Compact,
        press(action_click(handler, command)),
    )
    .into_any_element()
}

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
    label_actions_row(
        entry.label,
        [
            entry.changed.then(|| muted_text(copy::SETTINGS_SHORTCUT_CHANGED).into_any_element()),
            Some(binding(entry, recording == Some(entry.id), platform)),
            Some(action(
                entry,
                SETTING_CONTROL_SHORTCUT_RECORD,
                IconName::Keyboard,
                copy::SETTINGS_SHORTCUT_RECORD,
                ShortcutCommand::Record(entry.id),
                handler,
            )),
            Some(action(
                entry,
                SETTING_CONTROL_SHORTCUT_RESET,
                IconName::Undo2,
                copy::SETTINGS_DEFAULT,
                ShortcutCommand::Rebind(entry.id, Rebinding::Reset),
                handler,
            )),
            Some(action(
                entry,
                SETTING_CONTROL_SHORTCUT_CLEAR,
                IconName::X,
                copy::SETTINGS_SHORTCUT_CLEAR,
                ShortcutCommand::Rebind(entry.id, Rebinding::Clear),
                handler,
            )),
        ]
        .into_iter()
        .flatten(),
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
            press_if(any_changed, action_click(handler, ShortcutCommand::ResetAll)),
        ))
}
