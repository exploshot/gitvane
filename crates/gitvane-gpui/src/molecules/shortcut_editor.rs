use gpui::prelude::*;
use gpui::{AnyElement, Div, div};

use crate::atoms::{ActionHandler, action_click, muted_text, text_action};
use crate::copy;
use crate::element_ids::setting_control_id;
use crate::molecules::label_actions_row;
use crate::shortcuts::{Platform, Rebinding, ShortcutEntry, ShortcutRegistry};

pub type ShortcutHandler = ActionHandler<(&'static str, Option<Rebinding>)>;

fn action(
    entry: &ShortcutEntry,
    label: &'static str,
    rebinding: Option<Rebinding>,
    handler: &ShortcutHandler,
) -> AnyElement {
    let id = entry.id;
    text_action(setting_control_id(id, label), label, true, action_click(handler, (id, rebinding)))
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
            muted_text(chord_label(entry, recording == Some(entry.id), platform))
                .into_any_element(),
            action(entry, copy::SETTINGS_SHORTCUT_RECORD, None, handler),
            action(entry, copy::SETTINGS_SHORTCUT_DEFAULT, Some(Rebinding::Reset), handler),
            action(entry, copy::SETTINGS_SHORTCUT_CLEAR, Some(Rebinding::Clear), handler),
        ],
    )
}

pub fn shortcut_editor(
    registry: &ShortcutRegistry,
    recording: Option<&str>,
    handler: &ShortcutHandler,
) -> Div {
    div().flex().flex_col().gap_2().children(
        registry
            .entries()
            .iter()
            .map(|entry| shortcut_row(entry, recording, registry.platform(), handler)),
    )
}
