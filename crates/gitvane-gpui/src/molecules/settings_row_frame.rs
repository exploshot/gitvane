use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, MouseDownEvent, SharedString, Window, div, rgb,
};

use super::popover::{DropdownAlign, dropdown_host};
use crate::atoms::{section_title, text_action, text_input};
use crate::theme;

pub const FIELD_MIN_HEIGHT_PX: f32 = 28.0;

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
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(div().flex().flex_col().gap_1().min_w_0().children(details))
        .child(div().flex().items_center().gap_3().children(controls))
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

pub fn select_row(
    selector: &'static str,
    label: &'static str,
    value: &'static str,
    panel: Option<AnyElement>,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Div {
    settings_row_frame(
        selector.to_owned(),
        [section_title(label).into_any_element()],
        [dropdown_host(
            text_action(selector, value, true, on_toggle),
            panel,
            theme::MENU_WIDTH_PX,
            DropdownAlign::End,
            on_dismiss,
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
    let selector = id.to_string();
    div().debug_selector(move || selector).min_w_0().child(labeled_input(
        id,
        label,
        text,
        placeholder,
        focused,
        FIELD_MIN_HEIGHT_PX,
        on_click,
    ))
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
