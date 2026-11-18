use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, rgb};

use crate::atoms::{badge, control_chrome, meta_text, pressable};
use crate::element_ids::flow_run_row_id;
use crate::model::ExecutionRow;
use crate::theme;

pub fn flow_execution_row(
    row: &ExecutionRow,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let palette = theme::palette();
    let id = flow_run_row_id(&row.id);
    let selector = id.clone();
    let body = div()
        .debug_selector(move || selector.to_string())
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(rgb(palette.border))
        .text_sm()
        .when(row.selected, |body| body.bg(palette.accent_bg.rgba()))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(badge(row.status, row.tone))
                .child(div().min_w_0().truncate().child(SharedString::from(row.title.clone()))),
        )
        .children(row.subtitle.clone().map(meta_text))
        .child(meta_text(row.meta.clone()));
    control_chrome(pressable(body, id, true, on_click), !row.selected)
}
