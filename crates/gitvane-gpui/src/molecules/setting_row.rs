use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Window, div, px, rgb};
use shared_types::settings_schema::{SettingKind, SettingScope};

use crate::atoms::{
    BadgeTone, badge, muted_text, section_title, stepper, tab_pill, text_action, text_input, toggle,
};
use crate::copy;
use crate::element_ids::{setting_control_id, setting_reset_id, setting_row_selector};
use crate::model::{Origin, SettingChange, SettingEdit, SettingRow, SettingValue, stepped};
use crate::theme;

pub type EditHandler = Rc<dyn Fn(SettingEdit, &mut App)>;
pub type BeginTextHandler = Rc<dyn Fn(&'static str, &mut App)>;

#[derive(Clone)]
pub struct SettingRowHandlers {
    pub edit: EditHandler,
    pub begin_text: BeginTextHandler,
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
    row: &SettingRow,
    options: &'static [&'static str],
    current: &str,
    handlers: &SettingRowHandlers,
) -> Div {
    let key = row.descriptor.key;
    div().flex().flex_wrap().gap_2().children(options.iter().map(|option| {
        let selected = *option == current;
        tab_pill(
            div().id(setting_control_id(key, option)).cursor_pointer().text_sm().child(*option),
            selected,
        )
        .on_click(set_click(
            &handlers.edit,
            key,
            SettingValue::Choice((*option).to_owned()),
        ))
    }))
}

fn text_control(
    row: &SettingRow,
    current: &str,
    editing: Option<&str>,
    handlers: &SettingRowHandlers,
) -> Div {
    let key = row.descriptor.key;
    let begin = Rc::clone(&handlers.begin_text);
    let field = text_input(
        setting_control_id(key, copy::SETTINGS_TEXT_PLACEHOLDER),
        editing.unwrap_or(current),
        copy::SETTINGS_TEXT_PLACEHOLDER,
        editing.is_some(),
        theme::SETTINGS_TEXT_MIN_HEIGHT_PX,
    )
    .cursor_text()
    .on_click(move |_, _, cx| begin(key, cx));
    div().w(px(theme::SETTINGS_CONTROL_WIDTH_PX)).child(field)
}

fn number_control(
    row: &SettingRow,
    value: u64,
    kind: SettingKind,
    handlers: &SettingRowHandlers,
) -> Div {
    let key = row.descriptor.key;
    let SettingKind::Number { min, max, unit, .. } = kind else {
        return unset_control(row, handlers);
    };
    let shown = format!("{value} {unit}");
    stepper(
        key,
        SharedString::from(shown.trim().to_owned()),
        value > min,
        value < max,
        set_click(&handlers.edit, key, SettingValue::Number(stepped(value, kind, false))),
        set_click(&handlers.edit, key, SettingValue::Number(stepped(value, kind, true))),
    )
}

fn unset_control(row: &SettingRow, handlers: &SettingRowHandlers) -> Div {
    let key = row.descriptor.key;
    let enable = matches!(row.descriptor.kind, SettingKind::Toggle).then(|| {
        text_action(
            setting_control_id(key, copy::SETTINGS_ENABLE),
            copy::SETTINGS_ENABLE,
            true,
            set_click(&handlers.edit, key, SettingValue::Toggle(true)),
        )
    });
    div().flex().items_center().gap_2().child(muted_text(copy::SETTINGS_NOT_SET)).children(enable)
}

fn control(row: &SettingRow, editing: Option<&str>, handlers: &SettingRowHandlers) -> Div {
    let key = row.descriptor.key;
    match (&row.value, row.descriptor.kind) {
        (SettingValue::Toggle(on), _) => div().child(toggle(
            setting_control_id(key, copy::SETTINGS_ENABLE),
            *on,
            set_click(&handlers.edit, key, SettingValue::Toggle(!on)),
        )),
        (SettingValue::Choice(current), SettingKind::Choice { options }) => {
            choice_control(row, options, current, handlers)
        }
        (SettingValue::Number(value), kind) => number_control(row, *value, kind, handlers),
        (SettingValue::Text(current), _) => text_control(row, current, editing, handlers),
        (SettingValue::Map(_), _) => muted_text(copy::SETTINGS_MAP_NOTE),
        (SettingValue::Choice(_) | SettingValue::Unset, _) => unset_control(row, handlers),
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
    editing: Option<&str>,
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
        .border_color(rgb(theme::BORDER))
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
                .child(control(row, editing, handlers))
                .children(reset),
        )
}
