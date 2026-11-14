use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, ClickEvent, Div, Window, div, px};
use shared_types::AgentSettingsStatus;
use shared_types::settings_schema::SettingScope;
use workspace_runtime::settings_document::{
    NumberBounds, Origin, SettingChange, SettingDisplay, SettingEdit, SettingRow, SettingValue,
};
use workspace_runtime::signing_rows::SigningRow;

use crate::atoms::{
    ActionHandler, BadgeTone, IconButtonKind, IconName, action_click, badge, icon_button,
    meta_text, muted_text, pressable, section_title, status_dot, stepper, tab_pill, text_action,
    text_input, toggle,
};
use crate::copy;
use crate::element_ids::{
    setting_control_id, setting_default_id, setting_reset_id, setting_row_selector,
};
use crate::model::{ACCENT_KEY, cli_gate, setting_enabled};
use crate::molecules::{
    ShortcutHandler, derivation_editor, ecosystem_editor, settings_row_frame, shortcut_editor,
};
use crate::shortcuts::ShortcutRegistry;
use crate::theme;

pub type BeginEditHandler = Rc<dyn Fn(&'static str, &mut App)>;

#[derive(Clone)]
pub struct SettingRowHandlers {
    pub edit: ActionHandler<SettingEdit>,
    pub begin: BeginEditHandler,
    pub shortcut: ShortcutHandler,
}

#[derive(Clone, Copy)]
pub struct SettingRowState<'a> {
    pub editing: Option<&'a str>,
    pub recording: Option<&'a str>,
    pub shortcuts: &'a ShortcutRegistry,
    pub agent_status: Option<&'a AgentSettingsStatus>,
}

fn set_click(
    handler: &ActionHandler<SettingEdit>,
    key: &'static str,
    value: SettingValue,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    action_click(handler, SettingEdit { key, change: SettingChange::Set(value) })
}

fn accent_swatch(key: &'static str, option: &str) -> Option<AnyElement> {
    (key == ACCENT_KEY)
        .then(|| theme::accent_swatch(option))
        .flatten()
        .map(|color| status_dot(color).into_any_element())
}

fn choice_control(
    key: &'static str,
    options: &'static [&'static str],
    current: &str,
    status: Option<&AgentSettingsStatus>,
    enabled: bool,
    handlers: &SettingRowHandlers,
) -> Div {
    div().flex().flex_wrap().gap_2().children(options.iter().map(|option| {
        let gate = cli_gate(key, option, status);
        pressable(
            tab_pill(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .children(accent_swatch(key, option))
                    .child(div().text_sm().child(copy::agent_cli_option(option, gate.status))),
                *option == current,
            ),
            setting_control_id(key, option),
            gate.enabled && enabled,
            set_click(&handlers.edit, key, SettingValue::Choice((*option).to_owned())),
        )
    }))
}

fn editable_field(
    key: &'static str,
    current: &str,
    editing: Option<&str>,
    enabled: bool,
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
    .on_click(move |_, _, cx| {
        if enabled {
            begin(key, cx);
        }
    });
    div()
        .debug_selector(move || {
            setting_control_id(key, copy::SETTINGS_TEXT_PLACEHOLDER).to_string()
        })
        .w(px(theme::SETTINGS_CONTROL_WIDTH_PX))
        .child(field)
}

fn number_control(
    key: &'static str,
    value: u64,
    bounds: NumberBounds,
    editing: Option<&str>,
    enabled: bool,
    handlers: &SettingRowHandlers,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .child(stepper(
            key,
            editable_field(key, &bounds.unit.format(value), editing, enabled, handlers),
            enabled && value > bounds.min,
            enabled && value < bounds.max,
            set_click(&handlers.edit, key, SettingValue::Number(bounds.stepped(value, false))),
            set_click(&handlers.edit, key, SettingValue::Number(bounds.stepped(value, true))),
        ))
        .child(meta_text(bounds.range_label()))
        .children((value != bounds.default).then(|| {
            icon_button(
                setting_default_id(key),
                IconName::Undo2,
                copy::SETTINGS_NUMBER_DEFAULT,
                IconButtonKind::Compact { enabled },
                set_click(&handlers.edit, key, SettingValue::Number(bounds.default)),
            )
        }))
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

fn control(
    key: &'static str,
    display: &SettingDisplay,
    state: SettingRowState,
    handlers: &SettingRowHandlers,
) -> Div {
    let editing = state.editing;
    let enabled = setting_enabled(key, state.agent_status);
    match display {
        SettingDisplay::Toggle(on) => div().child(toggle(
            setting_control_id(key, copy::SETTINGS_ENABLE),
            *on,
            true,
            set_click(&handlers.edit, key, SettingValue::Toggle(!on)),
        )),
        SettingDisplay::UnsetToggle => unset_toggle_control(key, handlers),
        SettingDisplay::Choice { options, current } => {
            choice_control(key, options, current, state.agent_status, enabled, handlers)
        }
        SettingDisplay::Number { value, bounds } => {
            number_control(key, *value, *bounds, editing, enabled, handlers)
        }
        SettingDisplay::Text(current) => editable_field(key, current, editing, true, handlers),
        SettingDisplay::UnsetText => editable_field(key, "", editing, true, handlers)
            .child(muted_text(copy::SETTINGS_NOT_SET)),
        SettingDisplay::Bindings(_) => {
            shortcut_editor(state.shortcuts, state.recording, &handlers.shortcut)
        }
        SettingDisplay::Ecosystems(enabled) => ecosystem_editor(key, enabled, &handlers.edit),
        SettingDisplay::Derivations(rules) => derivation_editor(
            key,
            rules,
            editable_field(key, "", editing, true, handlers)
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
                action_click(&handlers.edit, SettingEdit { key, change: SettingChange::Reset }),
            )
        });
    let title = div()
        .flex()
        .items_center()
        .gap_2()
        .child(section_title(row.descriptor.label))
        .children(origin_badge(row, scope));
    settings_row_frame(
        setting_row_selector(key),
        [title.into_any_element(), muted_text(row.descriptor.description).into_any_element()],
        [control(key, &row.display, state, handlers).into_any_element()]
            .into_iter()
            .chain(reset.map(IntoElement::into_any_element)),
    )
}

pub fn signing_row(row: &SigningRow, state: SettingRowState, handlers: &SettingRowHandlers) -> Div {
    let key = row.key.config_key();
    settings_row_frame(
        setting_row_selector(key),
        [
            section_title(copy::signing_label(row.key)).into_any_element(),
            muted_text(copy::signing_description(row.key)).into_any_element(),
        ],
        [control(key, &row.display, state, handlers).into_any_element()],
    )
}

pub fn signing_effective_group(rows: &[&SigningRow], has_repository: bool) -> Div {
    let lines: Vec<Div> = if has_repository {
        rows.iter()
            .map(|row| {
                muted_text(match &row.effective {
                    Some(effective) => copy::signing_effective(row.key, effective),
                    None => copy::signing_label(row.key).to_owned(),
                })
            })
            .collect()
    } else {
        vec![muted_text(copy::SIGNING_NO_REPOSITORY)]
    };
    div()
        .flex()
        .flex_col()
        .gap_1()
        .py_3()
        .child(section_title(copy::SIGNING_EFFECTIVE_GROUP))
        .children(lines)
}
