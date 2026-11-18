use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, ClickEvent, Div, ElementId, Hsla, SharedString, Window, div, px, rgb};

use super::menu_row::menu_row;
use super::popover::{DropdownAlign, dropdown_host, open_on_arrows};
use crate::atoms::{
    ActionHandler, BadgeTone, IconName, IconSize, action_click, badge, chevron_action, muted_text,
    section_title, text_action, text_input, text_input_flagged,
};
use crate::element_ids::{choice_id, select_trigger_selector};
use crate::theme;

pub fn settings_row_frame(
    selector: String,
    details: impl IntoIterator<Item = AnyElement>,
    controls: impl IntoIterator<Item = AnyElement>,
) -> Div {
    div()
        .debug_selector(move || selector.clone())
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .py_3()
        .child(div().flex().flex_col().gap_1().min_w_0().children(details))
        .child(div().flex().items_center().gap_3().children(controls))
}

pub struct SettingRowMeta {
    pub label: SharedString,
    pub help: SharedString,
    pub tag: Option<&'static str>,
    pub modified: bool,
    pub stacked: bool,
}

pub fn setting_row_frame(
    selector: String,
    meta: SettingRowMeta,
    control: AnyElement,
    reset: Option<AnyElement>,
) -> Div {
    let title = div()
        .flex()
        .items_center()
        .gap_2()
        .child(section_title(meta.label))
        .children(meta.tag.map(|tag| badge(tag, BadgeTone::Neutral)));
    let column = div().flex().items_center().gap_2().child(control).children(reset);
    let column = if meta.stacked {
        column.w_full().justify_start()
    } else {
        column.flex_shrink_0().justify_end().w(px(theme::SETTINGS_CONTROL_WIDTH_PX))
    };
    let bar: Hsla =
        if meta.modified { rgb(theme::palette().accent).into() } else { gpui::transparent_black() };
    let frame = settings_row_frame(
        selector,
        [title.into_any_element(), muted_text(meta.help).into_any_element()],
        [column.into_any_element()],
    );
    let frame =
        if meta.stacked { frame.flex_col().items_stretch().justify_start().gap_2() } else { frame };
    frame.border_l_2().border_color(bar).pl_3()
}

pub fn label_actions_row(
    label: impl Into<SharedString>,
    actions: impl IntoIterator<Item = AnyElement>,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .child(section_title(label))
        .child(div().flex().items_center().gap_3().children(actions))
}

pub fn cycle_row(
    selector: &'static str,
    label: &'static str,
    value: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    settings_row_frame(
        selector.to_owned(),
        [section_title(label).into_any_element()],
        [text_action(selector, value, true, on_click).into_any_element()],
    )
}

#[derive(Clone, Copy)]
pub struct SelectState {
    pub open: bool,
    pub enabled: bool,
}

pub fn select_row<A: Clone + 'static>(
    selector: &'static str,
    label: &'static str,
    value: impl Into<SharedString>,
    state: SelectState,
    set_open: impl Fn(bool) -> A,
    choices: Vec<(impl Into<SharedString>, A)>,
    on_action: &ActionHandler<A>,
) -> Div {
    let SelectState { open, enabled } = state;
    let panel = (open && enabled).then(|| {
        div()
            .flex()
            .flex_col()
            .children(choices.into_iter().enumerate().map(|(index, (text, action))| {
                menu_row(
                    choice_id(selector, index),
                    text,
                    true,
                    false,
                    action_click(on_action, action),
                )
            }))
            .into_any_element()
    });
    let dismiss = Rc::clone(on_action);
    let close = set_open(false);
    let trigger_selector = select_trigger_selector(selector);
    let trigger = chevron_action(
        selector,
        value,
        (IconName::ChevronDown, IconSize::Chip, false),
        enabled,
        action_click(on_action, set_open(!open)),
    )
    .debug_selector(move || trigger_selector);
    let trigger = if enabled {
        let opener = Rc::clone(on_action);
        let (opened, closed) = (set_open(true), set_open(false));
        open_on_arrows(trigger, open, move |next, cx| {
            opener(if next { opened.clone() } else { closed.clone() }, cx)
        })
    } else {
        trigger
    };
    settings_row_frame(
        selector.to_owned(),
        [section_title(label).into_any_element()],
        [dropdown_host(
            trigger,
            panel,
            theme::MENU_WIDTH_PX,
            DropdownAlign::End,
            move |_, _, cx| dismiss(close.clone(), cx),
        )
        .into_any_element()],
    )
}

pub fn field_row(
    id: SharedString,
    label: &'static str,
    text: &str,
    placeholder: &'static str,
    focused: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    field_row_flagged(id, label, text, placeholder, focused, false, on_click)
}

pub fn field_row_flagged(
    id: SharedString,
    label: &'static str,
    text: &str,
    placeholder: &'static str,
    focused: bool,
    invalid: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let selector = id.to_string();
    div().debug_selector(move || selector).min_w_0().child(
        div().flex().flex_col().gap_1().child(section_title(label)).child(
            text_input_flagged(id, text, placeholder, focused, theme::FIELD_MIN_HEIGHT_PX, invalid)
                .cursor_text()
                .on_click(on_click),
        ),
    )
}

pub fn labeled_input(
    id: impl Into<ElementId>,
    label: &'static str,
    text: &str,
    placeholder: &'static str,
    focused: bool,
    min_height_px: f32,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    div().flex().flex_col().gap_1().child(section_title(label)).child(
        text_input(id, text, placeholder, focused, min_height_px).cursor_text().on_click(on_click),
    )
}
