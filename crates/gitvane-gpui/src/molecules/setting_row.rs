use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, Window, div, px, rgb};
use shared_types::settings_schema::SettingScope;
use workspace_runtime::settings_document::{
    NumberBounds, Origin, SettingChange, SettingDisplay, SettingEdit, SettingRow, SettingValue,
};

use crate::atoms::{
    BadgeTone, badge, muted_text, section_title, stepper, tab_pill, text_action, text_input, toggle,
};
use crate::copy;
use crate::element_ids::{setting_control_id, setting_reset_id, setting_row_selector};
use crate::molecules::derivation_editor::derivation_editor;
use crate::molecules::ecosystem_editor::ecosystem_editor;
use crate::molecules::shortcut_editor::{ShortcutHandler, shortcut_editor};
use crate::shortcuts::ShortcutRegistry;
use crate::theme;

pub type EditHandler = Rc<dyn Fn(SettingEdit, &mut App)>;
pub type BeginEditHandler = Rc<dyn Fn(&'static str, &mut App)>;

#[derive(Clone)]
pub struct SettingRowHandlers {
    pub edit: EditHandler,
    pub begin: BeginEditHandler,
    pub shortcut: ShortcutHandler,
}

#[derive(Clone, Copy)]
pub struct SettingRowState<'a> {
    pub editing: Option<&'a str>,
    pub recording: Option<&'a str>,
    pub shortcuts: &'a ShortcutRegistry,
}

fn edit_click(
    handler: &EditHandler,
    key: &'static str,
    change: SettingChange,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let handler = Rc::clone(handler);
    move |_, _, cx| handler(SettingEdit { key, change: change.clone() }, cx)
}

fn set_click(
    handler: &EditHandler,
    key: &'static str,
    value: SettingValue,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    edit_click(handler, key, SettingChange::Set(value))
}

fn choice_control(
    key: &'static str,
    options: &'static [&'static str],
    current: &str,
    handlers: &SettingRowHandlers,
) -> Div {
    div().flex().flex_wrap().gap_2().children(options.iter().map(|option| {
        tab_pill(
            div().id(setting_control_id(key, option)).cursor_pointer().text_sm().child(*option),
            *option == current,
        )
        .on_click(set_click(
            &handlers.edit,
            key,
            SettingValue::Choice((*option).to_owned()),
        ))
    }))
}

fn editable_field(
    key: &'static str,
    current: &str,
    editing: Option<&str>,
    handlers: &SettingRowHandlers,
) -> Div {
    let begin = Rc::clone(&handlers.begin);
    let shown = match editing {
        Some(buffer) => buffer,
        None => current,
    };
    let field = text_input(
        setting_control_id(key, copy::SETTINGS_TEXT_PLACEHOLDER),
        shown,
        copy::SETTINGS_TEXT_PLACEHOLDER,
        editing.is_some(),
        theme::SETTINGS_TEXT_MIN_HEIGHT_PX,
    )
    .cursor_text()
    .on_click(move |_, _, cx| begin(key, cx));
    div().w(px(theme::SETTINGS_CONTROL_WIDTH_PX)).child(field)
}

fn number_control(
    key: &'static str,
    value: u64,
    bounds: NumberBounds,
    editing: Option<&str>,
    handlers: &SettingRowHandlers,
) -> Div {
    stepper(
        key,
        editable_field(key, &bounds.unit.format(value), editing, handlers),
        value > bounds.min,
        value < bounds.max,
        set_click(&handlers.edit, key, SettingValue::Number(bounds.stepped(value, false))),
        set_click(&handlers.edit, key, SettingValue::Number(bounds.stepped(value, true))),
    )
}

fn unset_toggle_control(key: &'static str, handlers: &SettingRowHandlers) -> Div {
    div().flex().items_center().gap_2().child(muted_text(copy::SETTINGS_NOT_SET)).child(
        text_action(
            setting_control_id(key, copy::SETTINGS_ENABLE),
            copy::SETTINGS_ENABLE,
            true,
            set_click(&handlers.edit, key, SettingValue::Toggle(true)),
        ),
    )
}

fn control(row: &SettingRow, state: SettingRowState, handlers: &SettingRowHandlers) -> Div {
    let key = row.descriptor.key;
    let editing = state.editing;
    match &row.display {
        SettingDisplay::Toggle(on) => div().child(toggle(
            setting_control_id(key, copy::SETTINGS_ENABLE),
            *on,
            set_click(&handlers.edit, key, SettingValue::Toggle(!on)),
        )),
        SettingDisplay::UnsetToggle => unset_toggle_control(key, handlers),
        SettingDisplay::Choice { options, current } => {
            choice_control(key, options, current, handlers)
        }
        SettingDisplay::Number { value, bounds } => {
            number_control(key, *value, *bounds, editing, handlers)
        }
        SettingDisplay::Text(current) => editable_field(key, current, editing, handlers),
        SettingDisplay::Bindings(_) => {
            shortcut_editor(state.shortcuts, state.recording, &handlers.shortcut)
        }
        SettingDisplay::Ecosystems(enabled) => ecosystem_editor(key, enabled, &handlers.edit),
        SettingDisplay::Derivations(rules) => derivation_editor(
            key,
            rules,
            editable_field(key, "", editing, handlers)
                .child(muted_text(copy::SETTINGS_RULE_PLACEHOLDER)),
            &handlers.edit,
        ),
    }
}

fn origin_badge(row: &SettingRow, scope: SettingScope) -> Option<Div> {
    match (scope, row.origin) {
        (SettingScope::Repository, Origin::Overridden) => {
            Some(badge(copy::SETTINGS_OVERRIDDEN, BadgeTone::Accent))
        }
        (SettingScope::Repository, Origin::Inherited) => {
            Some(badge(copy::SETTINGS_INHERITED, BadgeTone::Neutral))
        }
        _ => None,
    }
}

pub fn setting_row(
    row: &SettingRow,
    scope: SettingScope,
    state: SettingRowState,
    handlers: &SettingRowHandlers,
) -> Div {
    let key = row.descriptor.key;
    let reset =
        (scope == SettingScope::Repository && row.origin == Origin::Overridden).then(|| {
            text_action(
                setting_reset_id(key),
                copy::SETTINGS_RESET,
                true,
                edit_click(&handlers.edit, key, SettingChange::Reset),
            )
        });
    let selector = setting_row_selector(key);
    div()
        .debug_selector(move || selector.clone())
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .py_3()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(section_title(row.descriptor.label))
                        .children(origin_badge(row, scope)),
                )
                .child(muted_text(row.descriptor.description))
                .child(muted_text(key)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(control(row, state, handlers))
                .children(reset),
        )
}
