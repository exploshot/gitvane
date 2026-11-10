use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, div};

use crate::atoms::{muted_text, section_title, text_action};
use crate::copy;
use crate::element_ids::setting_control_id;
use crate::shortcuts::{Platform, ShortcutEntry, ShortcutRegistry};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutAction {
    Record(&'static str),
    Reset(&'static str),
    Clear(&'static str),
}

pub type ShortcutHandler = Rc<dyn Fn(ShortcutAction, &mut App)>;

fn action(
    entry: &ShortcutEntry,
    label: &'static str,
    make: fn(&'static str) -> ShortcutAction,
    handler: &ShortcutHandler,
) -> impl IntoElement {
    let handler = Rc::clone(handler);
    let id = entry.id;
    text_action(setting_control_id(id, label), label, true, move |_, _, cx| handler(make(id), cx))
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
    div().flex().items_center().justify_between().gap_3().child(section_title(entry.label)).child(
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(muted_text(chord_label(entry, recording == Some(entry.id), platform)))
            .child(action(entry, copy::SETTINGS_SHORTCUT_RECORD, ShortcutAction::Record, handler))
            .child(action(entry, copy::SETTINGS_SHORTCUT_DEFAULT, ShortcutAction::Reset, handler))
            .child(action(entry, copy::SETTINGS_SHORTCUT_CLEAR, ShortcutAction::Clear, handler)),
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
