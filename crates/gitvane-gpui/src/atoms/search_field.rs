use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{IconName, IconSize, TooltipExt, editable_text, icon, icon_sized, pressable};
use crate::shortcuts::TEXT_FIELD_CONTEXT;
use crate::theme;

pub fn search_field(
    id: impl Into<ElementId>,
    text: &str,
    placeholder: &'static str,
    focused: bool,
) -> Stateful<gpui::Div> {
    let id = id.into();
    let shown = editable_text(&id, text, placeholder, focused);
    field(id, shown, focused)
}

pub struct FilterTrailer {
    pub count: SharedString,
    pub clear_id: &'static str,
    pub clear_tooltip: &'static str,
}

pub fn search_counter(count: SharedString) -> Div {
    div().flex_none().text_color(rgb(theme::palette().text_muted)).child(count)
}

pub fn counted_search_field(
    id: impl Into<ElementId>,
    text: &str,
    placeholder: &'static str,
    focused: bool,
    trailer: FilterTrailer,
    on_clear: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<gpui::Div> {
    let field = search_field(id, text, placeholder, focused);
    if text.is_empty() {
        return field;
    }
    let muted = theme::palette().text_muted;
    let selector = trailer.clear_id;
    field.child(search_counter(trailer.count)).child(
        pressable(
            div()
                .debug_selector(move || selector.to_owned())
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(theme::SEARCH_CLEAR_PX)),
            trailer.clear_id,
            true,
            on_clear,
        )
        .hint(trailer.clear_tooltip)
        .child(icon_sized(IconName::X, IconSize::Tiny, muted)),
    )
}

pub fn placeholder_field(
    id: impl Into<ElementId>,
    placeholder: &'static str,
    focused: bool,
) -> Stateful<gpui::Div> {
    search_field(id, "", placeholder, focused)
}

fn field(id: ElementId, shown: gpui::Div, focused: bool) -> Stateful<gpui::Div> {
    let border = if focused { theme::palette().text_muted } else { theme::palette().border };
    div()
        .id(id)
        .key_context(TEXT_FIELD_CONTEXT)
        .flex()
        .items_center()
        .gap_2()
        .w_full()
        .px_3()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(rgb(border))
        .bg(rgb(theme::palette().surface))
        .text_sm()
        .child(icon(IconName::Search, theme::palette().text_muted))
        .child(shown.flex_1().min_w_0().overflow_hidden().whitespace_nowrap())
}
