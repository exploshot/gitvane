use gpui::prelude::*;
use gpui::{AnyElement, Div, div};

use crate::atoms::{ActionHandler, action_click, muted_text, text_action};
use crate::copy;
use crate::element_ids::setting_control_id;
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
    label: &'static str,
    command: ShortcutCommand,
    handler: &ShortcutHandler,
) -> AnyElement {
    text_action(setting_control_id(entry.id, label), label, true, action_click(handler, command))
        .into_any_element()
}

fn chord_label(entry: &ShortcutEntry, recording: bool, platform: Platform) -> String {
    match (&entry.chord, recording) {
        (_, true) => copy::SETTINGS_SHORTCUT_RECORDING.to_owned(),
        (Some(chord), false) => chord.label(platform).to_string(),
        (None, false) => copy::SETTINGS_SHORTCUT_UNBOUND.to_owned(),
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
            Some(
                muted_text(chord_label(entry, recording == Some(entry.id), platform))
                    .into_any_element(),
            ),
            Some(action(
                entry,
                copy::SETTINGS_SHORTCUT_RECORD,
                ShortcutCommand::Record(entry.id),
                handler,
            )),
            Some(action(
                entry,
                copy::SETTINGS_SHORTCUT_DEFAULT,
                ShortcutCommand::Rebind(entry.id, Rebinding::Reset),
                handler,
            )),
            Some(action(
                entry,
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
    div()
        .flex()
        .flex_col()
        .gap_2()
        .children(
            registry
                .entries()
                .iter()
                .map(|entry| shortcut_row(entry, recording, registry.platform(), handler)),
        )
        .child(text_action(
            setting_control_id(SHORTCUT_RESET_ALL_SCOPE, copy::SETTINGS_SHORTCUT_RESET_ALL),
            copy::SETTINGS_SHORTCUT_RESET_ALL,
            any_changed,
            action_click(handler, ShortcutCommand::ResetAll),
        ))
        .child(muted_text(copy::SETTINGS_SHORTCUT_HINT))
}
