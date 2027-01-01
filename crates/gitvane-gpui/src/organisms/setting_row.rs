use crate::molecules::content_layout as layout;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, ClickEvent, Div, MouseButton, Window, div, px};
use shared_types::AgentSettingsStatus;
use shared_types::settings_id::{SettingChoice, SettingId};
use shared_types::settings_schema::{SettingDescriptor, SettingScope};
use workspace_runtime::settings_document::{
    NumberBounds, Origin, SettingChange, SettingDisplay, SettingEdit, SettingRow, SettingValue,
};
use workspace_runtime::signing_rows::SigningRow;

use crate::atoms::{
    ActionHandler, IconButtonKind, IconName, SliderRange, TooltipExt, action_click, color_swatch,
    icon_button, info_hint, muted_text, press, press_if, pressable, slider_state, stepper,
    sync_slider, tab_pill, text_action, text_input, toggle, value_slider,
};
use crate::copy;
use crate::element_ids::{
    SETTING_CONTROL_ENABLE, SETTING_CONTROL_OVERRIDE, SETTING_CONTROL_RULE_ADD,
    SETTING_CONTROL_SLIDER, SETTING_CONTROL_TEXT, info_hint_id, setting_control_id,
    setting_reset_id, setting_row_selector, signing_effective_row_id,
};
use crate::model::{cli_gate, setting_enabled};
use crate::molecules::{
    DropdownAlign, RowHeading, SelectState, SettingRowMeta, ShortcutHandler, SyntaxEditorHandlers,
    SyntaxEditorState, derivation_editor, described_group, ecosystem_editor, explained_group,
    muted_row, select_control, setting_row_frame, settings_row_frame, shortcut_editor,
    syntax_colors_editor,
};
use crate::shortcuts::ShortcutRegistry;
use crate::theme::{self, ThemeStyle};

pub struct SettingRowHost<'a> {
    pub window: &'a mut Window,
    pub cx: &'a mut App,
}

pub type BeginEditHandler = Rc<dyn Fn(&'static str, &mut App)>;
pub type TypedEditHandler = Rc<dyn Fn(&'static str, String, &mut App)>;
pub type HoverPreviewHandler = Rc<dyn Fn(&'static str, &'static str, bool, &mut App)>;

#[derive(Clone)]
pub struct SettingRowHandlers {
    pub edit: ActionHandler<SettingEdit>,
    pub begin: BeginEditHandler,
    pub typed: TypedEditHandler,
    pub hover: HoverPreviewHandler,
    pub commit: ActionHandler<()>,
    pub shortcut: ShortcutHandler,
    pub syntax: SyntaxEditorHandlers,
}

#[derive(Clone, Copy)]
pub struct SettingRowState<'a> {
    pub editing: Option<&'a str>,
    pub recording: Option<&'a str>,
    pub shortcuts: &'a ShortcutRegistry,
    pub agent_status: Option<&'a AgentSettingsStatus>,
    pub syntax: SyntaxEditorState<'a>,
}

fn set_click(
    handler: &ActionHandler<SettingEdit>,
    key: &'static str,
    value: SettingValue,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    action_click(handler, SettingEdit { key, change: SettingChange::Set(value) })
}

fn pending_edit(element: Div) -> Div {
    element.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

fn typed_click(
    handler: &TypedEditHandler,
    key: &'static str,
    text: Option<String>,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let handler = Rc::clone(handler);
    move |_, _, cx| {
        if let Some(text) = &text {
            handler(key, text.clone(), cx);
        }
    }
}

fn hover_preview(
    handler: &HoverPreviewHandler,
    key: &'static str,
    value: &'static str,
) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    let handler = Rc::clone(handler);
    move |hovered, _, cx| handler(key, value, *hovered, cx)
}

fn accent_color(id: Option<SettingId>, option: SettingChoice) -> Option<u32> {
    (id == Some(SettingId::Accent)).then(|| theme::accent_swatch(option.value())).flatten()
}

fn choice_caption(id: Option<SettingId>, choice: SettingChoice) -> &'static str {
    if id == Some(SettingId::Language) && choice == SettingChoice::System {
        copy::SETTINGS_LANGUAGE_SYSTEM.as_str()
    } else {
        copy::choice_label(choice)
    }
}

#[derive(Clone)]
enum DropdownAction {
    Open(bool),
    Choose(SettingChoice),
}

#[derive(IntoElement)]
struct ChoiceDropdown {
    id: SettingId,
    options: &'static [SettingChoice],
    current: SettingChoice,
    edit: ActionHandler<SettingEdit>,
}

impl RenderOnce for ChoiceDropdown {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id;
        let key = id.key();
        let state = window.use_keyed_state(key, cx, |_, _| false);
        let open = *state.read(cx);
        let on_action: ActionHandler<DropdownAction> = Rc::new(move |action, cx| match action {
            DropdownAction::Open(open) => state.write(cx, open),
            DropdownAction::Choose(choice) => {
                state.write(cx, false);
                (self.edit)(
                    SettingEdit { key, change: SettingChange::Set(SettingValue::Choice(choice)) },
                    cx,
                );
            }
        });
        select_control(
            key,
            choice_caption(Some(id), self.current),
            SelectState { open, enabled: true },
            DropdownAction::Open,
            self.options
                .iter()
                .map(|&choice| (choice_caption(Some(id), choice), DropdownAction::Choose(choice)))
                .collect(),
            DropdownAlign::End,
            &on_action,
        )
    }
}

fn choice_control(
    id: Option<SettingId>,
    key: &'static str,
    options: &'static [SettingChoice],
    current: SettingChoice,
    state: SettingRowState,
    handlers: &SettingRowHandlers,
) -> Div {
    if let Some(id @ (SettingId::AutomaticFetchScope | SettingId::Language)) = id {
        return div().child(ChoiceDropdown {
            id,
            options,
            current,
            edit: Rc::clone(&handlers.edit),
        });
    }
    let enabled = setting_enabled(id, state.agent_status);
    let shown = match state.editing {
        Some(buffer) => buffer,
        None => current.value(),
    };
    let choices =
        div().flex().whitespace_nowrap().gap_2().children(options.iter().copied().map(|option| {
            let label = copy::choice_label(option);
            let gate = cli_gate(id, option, state.agent_status);
            let selected = option.value() == shown;
            let control_id = setting_control_id(key, option.value());
            match accent_color(id, option) {
                Some(color) => pressable(
                    color_swatch(color, selected),
                    control_id,
                    press_if(enabled, set_click(&handlers.edit, key, SettingValue::Choice(option))),
                )
                .when(enabled, |swatch| {
                    swatch.on_hover(hover_preview(&handlers.hover, key, option.value()))
                })
                .hint(label)
                .into_any_element(),
                None => pressable(
                    tab_pill(
                        div().type_primary().child(copy::agent_cli_option(label, gate.status)),
                        selected,
                    ),
                    control_id,
                    press_if(
                        gate.enabled && enabled,
                        set_click(&handlers.edit, key, SettingValue::Choice(option)),
                    ),
                )
                .into_any_element(),
            }
        }));
    choices.when(id == Some(SettingId::Accent), pending_edit)
}

fn editable_field(
    key: &'static str,
    current: &str,
    editing: Option<&str>,
    enabled: bool,
    handlers: &SettingRowHandlers,
) -> Div {
    let typed = Rc::clone(&handlers.typed);
    let shown = match editing {
        Some(buffer) => buffer,
        None => current,
    };
    let field = text_input(
        setting_control_id(key, SETTING_CONTROL_TEXT),
        shown,
        copy::SETTINGS_TEXT_PLACEHOLDER,
        move |text, _, cx| {
            if enabled {
                typed(key, text, cx);
            }
        },
    )
    .on_enter_action(&handlers.commit, ());
    div()
        .debug_selector(move || setting_control_id(key, SETTING_CONTROL_TEXT).to_string())
        .w_full()
        .child(field)
}

fn number_control(
    key: &'static str,
    value: u64,
    bounds: NumberBounds,
    editing: Option<&str>,
    enabled: bool,
    handlers: &SettingRowHandlers,
    host: SettingRowHost,
) -> Div {
    let shown = match editing {
        Some(buffer) => copy::parse_number(bounds, buffer).ok(),
        None => Some(value),
    };
    let widest = [bounds.min, bounds.max, value]
        .into_iter()
        .map(|candidate| copy::number_value(bounds.unit, candidate).chars().count())
        .fold(0, usize::max);
    let field_width = (widest as f32 * theme::SETTINGS_NUMBER_CHAR_PX + theme::SPACE_32_PX)
        .clamp(theme::SETTINGS_NUMBER_FIELD_MIN_WIDTH_PX, theme::SETTINGS_CONTROL_WIDTH_PX);
    let step_click = |up| {
        let text = shown.map(|from| copy::number_value(bounds.unit, bounds.stepped(from, up)));
        typed_click(&handlers.typed, key, text)
    };
    let slider = shown.filter(|_| enabled).map(|current| {
        let typed = Rc::clone(&handlers.typed);
        let unit = bounds.unit;
        let state = slider_state(
            setting_control_id(key, SETTING_CONTROL_SLIDER),
            SliderRange {
                min: bounds.min as f32,
                max: bounds.max as f32,
                step: bounds.step as f32,
            },
            current as f32,
            Some(Rc::new(move |chosen, cx| {
                typed(key, copy::number_value(unit, chosen as u64), cx)
            })),
            host.window,
            host.cx,
        );
        sync_slider(&state, current as f32, host.window, host.cx);
        div().w(px(theme::SETTINGS_SLIDER_WIDTH_PX)).child(value_slider(
            &state,
            copy::SETTINGS_SLIDER,
            host.cx,
        ))
    });
    pending_edit(
        layout::inline(layout::LOOSE)
            .flex_wrap()
            .child(stepper(
                key,
                div().w(px(field_width)).whitespace_nowrap().overflow_hidden().child(
                    editable_field(
                        key,
                        &copy::number_value(bounds.unit, value),
                        editing,
                        enabled,
                        handlers,
                    ),
                ),
                None,
                (
                    press_if(
                        enabled && shown.is_some_and(|from| from > bounds.min),
                        step_click(false),
                    ),
                    press_if(
                        enabled && shown.is_some_and(|from| from < bounds.max),
                        step_click(true),
                    ),
                ),
            ))
            .children(slider)
            .child(muted_text(copy::number_range(&bounds))),
    )
}

fn unset_toggle_control(
    id: Option<SettingId>,
    key: &'static str,
    handlers: &SettingRowHandlers,
) -> Div {
    let (value, label, slug, on) = match id.and_then(SettingDescriptor::repository_toggle_default) {
        Some(on) => {
            (copy::default_toggle(on), copy::SETTINGS_OVERRIDE, SETTING_CONTROL_OVERRIDE, on)
        }
        None => {
            (copy::COMMON_NOT_SET.to_owned(), copy::ACTION_ENABLE, SETTING_CONTROL_ENABLE, true)
        }
    };
    layout::inline(layout::NORMAL).child(muted_text(value)).child(text_action(
        setting_control_id(key, slug),
        label,
        press(set_click(&handlers.edit, key, SettingValue::Toggle(on))),
    ))
}

fn add_rule_button(key: &'static str, handlers: &SettingRowHandlers) -> AnyElement {
    let begin = Rc::clone(&handlers.begin);
    text_action(
        setting_control_id(key, SETTING_CONTROL_RULE_ADD),
        copy::COMMON_ADD_RULE,
        press(move |_, _, cx| begin(key, cx)),
    )
    .into_any_element()
}

fn control(
    id: Option<SettingId>,
    key: &'static str,
    display: &SettingDisplay,
    state: SettingRowState,
    handlers: &SettingRowHandlers,
    host: SettingRowHost,
) -> Div {
    let editing = state.editing;
    match display {
        SettingDisplay::Toggle(on) => div().child(toggle(
            setting_control_id(key, SETTING_CONTROL_ENABLE),
            *on,
            press(set_click(&handlers.edit, key, SettingValue::Toggle(!on))),
        )),
        SettingDisplay::UnsetToggle => unset_toggle_control(id, key, handlers),
        SettingDisplay::Choice { options: [only], current } if only == current => {
            div().child(muted_text(copy::choice_label(*only)))
        }
        SettingDisplay::Choice { options, current } => {
            choice_control(id, key, options, *current, state, handlers)
        }
        SettingDisplay::Number { value, bounds } => number_control(
            key,
            *value,
            *bounds,
            editing,
            setting_enabled(id, state.agent_status),
            handlers,
            host,
        ),
        SettingDisplay::Text(current) => editable_field(key, current, editing, true, handlers),
        SettingDisplay::UnsetText => {
            editable_field(key, "", editing, true, handlers).child(muted_text(copy::COMMON_NOT_SET))
        }
        SettingDisplay::SyntaxColors(colors) => {
            syntax_colors_editor(key, colors, state.syntax, &handlers.syntax, &handlers.edit)
        }
        SettingDisplay::Bindings(_) | SettingDisplay::Ecosystems(_) => div(),
        SettingDisplay::Derivations(rules) => derivation_editor(
            key,
            rules,
            editable_field(key, "", editing, true, handlers),
            add_rule_button(key, handlers),
            &handlers.edit,
        ),
    }
}

fn origin_tag(row: &SettingRow, scope: SettingScope) -> Option<::texts::Text> {
    match (scope, row.origin) {
        (SettingScope::Repository, Origin::Overridden) => Some(copy::SETTINGS_OVERRIDDEN),
        (SettingScope::Repository, Origin::Inherited) => Some(copy::SETTINGS_INHERITED),
        _ => None,
    }
}

fn is_wide(display: &SettingDisplay) -> bool {
    !matches!(
        display,
        SettingDisplay::Toggle(_) | SettingDisplay::UnsetToggle | SettingDisplay::Choice { .. }
    )
}

pub struct SettingBlock {
    about: Option<AnyElement>,
    action: Option<AnyElement>,
    rows: Vec<AnyElement>,
}

pub fn setting_block(
    row: &SettingRow,
    scope: SettingScope,
    state: SettingRowState,
    handlers: &SettingRowHandlers,
    host: SettingRowHost,
) -> SettingBlock {
    let key = row.descriptor.id.key();
    let id = row.descriptor.id;
    let text = copy::setting_copy(id);
    let reset = row.modified.then(|| {
        icon_button(
            setting_reset_id(key),
            IconName::Undo2,
            copy::reset_label(scope),
            IconButtonKind::Compact,
            press(action_click(&handlers.edit, SettingEdit { key, change: SettingChange::Reset })),
        )
        .into_any_element()
    });
    let (rows, action) = match &row.display {
        SettingDisplay::Ecosystems(enabled) => {
            (ecosystem_editor(key, enabled, &handlers.edit), reset)
        }
        SettingDisplay::Bindings(_) => {
            let (rows, reset_all) =
                shortcut_editor(state.shortcuts, state.recording, &handlers.shortcut);
            (rows, Some(reset_all))
        }
        _ => {
            let frame = setting_row_frame(
                setting_row_selector(key),
                SettingRowMeta {
                    label: text.label.into(),
                    about: copy::setting_about(id),
                    tag: origin_tag(row, scope).map(Into::into),
                    modified: row.modified,
                    stacked: is_wide(&row.display),
                },
                control(Some(id), key, &row.display, state, handlers, host).into_any_element(),
                reset,
            );
            return SettingBlock {
                about: None,
                action: None,
                rows: vec![frame.into_any_element()],
            };
        }
    };
    let about = info_hint(info_hint_id(key), text.label, copy::setting_about(id));
    SettingBlock { about: Some(about.into_any_element()), action, rows }
}

pub fn setting_sections(
    rows: &[&SettingRow],
    searching: bool,
    mut render: impl FnMut(&SettingRow) -> SettingBlock,
) -> Vec<AnyElement> {
    let caption = |row: &SettingRow| {
        let descriptor = row.descriptor;
        let section = copy::setting_copy(descriptor.id).section;
        if searching {
            copy::search_caption(descriptor.category, &section)
        } else {
            section.to_owned()
        }
    };
    let mut captions: Vec<String> = Vec::new();
    for row in rows {
        let caption = caption(row);
        if !captions.contains(&caption) {
            captions.push(caption);
        }
    }
    captions
        .into_iter()
        .map(|title| {
            let mut section = SettingBlock { about: None, action: None, rows: Vec::new() };
            for block in rows.iter().filter(|row| caption(row) == title).map(|row| render(row)) {
                section.about = section.about.or(block.about);
                section.action = section.action.or(block.action);
                section.rows.extend(block.rows);
            }
            explained_group(title, section.about, section.action, section.rows).into_any_element()
        })
        .collect()
}

pub fn signing_row(
    row: &SigningRow,
    state: SettingRowState,
    handlers: &SettingRowHandlers,
    host: SettingRowHost,
) -> Div {
    let key = row.key.config_key();
    setting_row_frame(
        setting_row_selector(key),
        SettingRowMeta {
            label: copy::signing_label(row.key).into(),
            about: copy::signing_about(row.key),
            tag: None,
            modified: false,
            stacked: is_wide(&row.display),
        },
        control(None, key, &row.display, state, handlers, host).into_any_element(),
        None,
    )
}

fn signing_effective_row(row: &SigningRow) -> AnyElement {
    let value = row.effective.as_ref().map(copy::signing_effective);
    settings_row_frame(
        signing_effective_row_id(row.key.config_key()).to_string(),
        RowHeading::new(copy::signing_label(row.key), copy::signing_about(row.key)),
        None,
        value.map(|value| muted_text(value).into_any_element()),
    )
    .into_any_element()
}

pub fn signing_effective_group(rows: &[&SigningRow], has_repository: bool) -> Div {
    let lines: Vec<AnyElement> = if has_repository {
        rows.iter().map(|row| signing_effective_row(row)).collect()
    } else {
        vec![muted_row(copy::COMMON_NO_REPOSITORY_OPEN).into_any_element()]
    };
    described_group(copy::SIGNING_EFFECTIVE_GROUP, &copy::ABOUT_GROUP_SIGNING, None, lines)
}
