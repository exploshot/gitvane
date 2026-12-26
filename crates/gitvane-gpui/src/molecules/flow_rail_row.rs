use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{press, pressable};
use crate::theme;
use gpui_base::v_flex;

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
    flow_rail_row_with_footer(view, leading, None::<Div>, on_click)
}

pub fn flow_rail_row_with_footer(
    view: RailRowView,
    leading: impl IntoElement,
    footer: Option<impl IntoElement>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let palette = theme::palette();
    let selector = view.selector.clone();
    let body = layout::inline(px(theme::SPACE_6_PX))
        .debug_selector(move || selector.to_string())
        .min_h(px(theme::sized(theme::ROW_H_PX)))
        .when(view.detail.is_some(), |row| row.py_1())
        .mx(px(theme::REF_ROW_INSET_PX))
        .px(px(theme::SPACE_8_PX))
        .rounded(px(theme::RADIUS_SM_PX))
        .text_size(px(theme::sized(theme::TYPE_ROW_SECONDARY_PX)))
        .text_color(rgb(palette.text))
        .when(view.selected, |row| row.bg(palette.accent_bg.rgba()))
        .child(div().flex_none().child(leading))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().truncate().child(view.label))
                .children(view.detail.map(|detail| {
                    div()
                        .truncate()
                        .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
                        .text_color(rgb(palette.text_muted))
                        .child(detail)
                }))
                .children(footer),
        )
        .children(view.meta.map(|meta| {
            div()
                .flex_none()
                .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
                .text_color(rgb(palette.text_muted))
                .child(meta)
        }));
    pressable(body, view.selector, press(on_click))
}
