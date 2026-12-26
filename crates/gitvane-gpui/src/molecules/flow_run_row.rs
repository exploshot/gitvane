use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{badge, press, pressable};
use crate::copy;
use crate::element_ids::flow_run_row_id;
use crate::model::ExecutionRow;
use crate::theme::{self, ThemeStyle};

fn fixed(width: f32, content: impl IntoElement) -> Div {
    div().flex_none().w(px(width)).min_w_0().truncate().child(content)
}

fn flexible() -> Div {
    div().flex_1().min_w(px(theme::FLOW_RUN_COLUMN_FLEX_MIN_PX)).truncate()
}

fn text(value: impl Into<SharedString>) -> SharedString {
    value.into()
}

fn frame() -> Div {
    layout::inline(px(theme::SPACE_8_PX))
        .h(px(theme::sized(theme::ROW_H_PX)))
        .px(px(theme::SPACE_12_PX))
        .type_primary()
}

pub fn flow_run_header() -> Div {
    let palette = theme::palette();
    let label = |value: &'static str| div().text_color(rgb(palette.text_muted)).child(value);
    frame()
        .border_b_1()
        .border_color(rgb(palette.border))
        .child(fixed(theme::FLOW_RUN_COLUMN_STATUS_PX, label(copy::FLOW_COLUMN_STATUS)))
        .child(fixed(theme::FLOW_RUN_COLUMN_ID_PX, label(copy::FLOW_COLUMN_RUN)))
        .child(fixed(theme::FLOW_RUN_COLUMN_TIME_PX, label(copy::FLOW_COLUMN_STARTED)))
        .child(fixed(theme::FLOW_RUN_COLUMN_TIME_PX, label(copy::FLOW_COLUMN_DURATION)))
        .child(flexible().child(label(copy::FLOW_COLUMN_STEP)))
        .child(flexible().child(label(copy::FLOW_COLUMN_PACKAGE)))
}

pub fn flow_run_row(
    row: &ExecutionRow,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let palette = theme::palette();
    let id = flow_run_row_id(&row.id);
    let selector = id.clone();
    let package = [row.title.as_str(), row.branch.as_str()].join(copy::DOT_SEPARATOR);
    let body = frame()
        .debug_selector(move || selector.to_string())
        .when(row.selected, |body| body.bg(palette.accent_bg.rgba()))
        .child(fixed(theme::FLOW_RUN_COLUMN_STATUS_PX, badge(row.status, row.tone)))
        .child(fixed(theme::FLOW_RUN_COLUMN_ID_PX, text(row.short_id.clone())))
        .child(fixed(theme::FLOW_RUN_COLUMN_TIME_PX, text(row.started.clone())))
        .child(fixed(theme::FLOW_RUN_COLUMN_TIME_PX, text(row.duration.clone())))
        .child(flexible().children(row.subtitle.clone().map(text)))
        .child(flexible().child(text(package)));
    pressable(body, id, press(on_click))
}
