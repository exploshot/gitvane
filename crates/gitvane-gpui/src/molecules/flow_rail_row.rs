use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::pressable;
use crate::theme;

pub struct RailRowView {
    pub selector: SharedString,
    pub label: SharedString,
    pub meta: Option<SharedString>,
    pub detail: Option<SharedString>,
    pub selected: bool,
}

pub fn flow_rail_row(
    view: RailRowView,
    leading: impl IntoElement,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let palette = theme::palette();
    let selector = view.selector.clone();
    let body = div()
        .debug_selector(move || selector.to_string())
        .flex()
        .items_center()
        .gap(px(theme::REF_ROW_GAP_PX))
        .min_h(px(theme::REF_ROW_HEIGHT_PX))
        .when(view.detail.is_some(), |row| row.py_1())
        .mx(px(theme::REF_ROW_INSET_PX))
        .px(px(theme::REF_ROW_PADDING_X_PX))
        .rounded(px(theme::SIDEBAR_ACTION_RADIUS_PX))
        .text_size(px(theme::REF_ROW_TEXT_PX))
        .text_color(rgb(palette.text))
        .when(view.selected, |row| row.bg(palette.accent_bg.rgba()))
        .child(div().flex_none().child(leading))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(div().truncate().child(view.label))
                .children(view.detail.map(|detail| {
                    div()
                        .truncate()
                        .text_size(px(theme::REF_ROW_COUNTER_TEXT_PX))
                        .text_color(rgb(palette.text_muted))
                        .child(detail)
                })),
        )
        .children(view.meta.map(|meta| {
            div()
                .flex_none()
                .text_size(px(theme::REF_ROW_COUNTER_TEXT_PX))
                .text_color(rgb(palette.text_muted))
                .child(meta)
        }));
    pressable(body, view.selector, true, on_click)
}
