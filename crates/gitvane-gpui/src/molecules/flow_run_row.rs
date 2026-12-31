use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{StatusKind, meta_text, press, pressable, status_icon};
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
    let label = |value: SharedString| div().text_color(rgb(palette.text_muted)).child(value);
    frame()
        .border_b_1()
        .border_color(rgb(palette.border))
        .child(fixed(theme::FLOW_RUN_COLUMN_STATUS_PX, div()))
        .child(flexible().child(label(copy::FLOW_COLUMN_TASK.into())))
        .child(flexible().child(label(copy::FLOW_COLUMN_STEP.into())))
        .child(fixed(theme::FLOW_RUN_COLUMN_BRANCH_PX, label(copy::FLOW_COLUMN_BRANCH.into())))
        .child(fixed(theme::FLOW_RUN_COLUMN_TIME_PX, label(copy::FLOW_COLUMN_STARTED.into())))
        .child(fixed(theme::FLOW_RUN_COLUMN_TIME_PX, label(copy::FLOW_COLUMN_DURATION.into())))
}

pub fn flow_run_row(
    row: &ExecutionRow,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let id = flow_run_row_id(&row.id);
    let selector = id.clone();
    let task = layout::inline(px(theme::SPACE_8_PX))
        .child(div().min_w_0().truncate().child(text(row.title.clone())))
        .child(meta_text(row.status));
    let body = frame()
        .debug_selector(move || selector.to_string())
        .child(fixed(
            theme::FLOW_RUN_COLUMN_STATUS_PX,
            status_icon(StatusKind::of_tone(row.tone), row.tone.color()),
        ))
        .child(flexible().child(task))
        .child(flexible().children(row.step.clone().map(text)))
        .child(fixed(theme::FLOW_RUN_COLUMN_BRANCH_PX, text(row.branch.clone())))
        .child(fixed(theme::FLOW_RUN_COLUMN_TIME_PX, text(row.started.clone())))
        .child(fixed(theme::FLOW_RUN_COLUMN_TIME_PX, text(row.duration.clone())));
    pressable(body, id, press(on_click))
}
