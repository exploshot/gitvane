use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, relative, rgb};

use crate::atoms::{caps_title, meta_text, mono_text, muted_text, status_dot};
use crate::copy;
use crate::element_ids::{CI_CHECK_SELECTOR, CI_SLOW_SELECTOR};
use crate::model::{CiCard, CiCheckRow, CiRunPoint, CiSlowRow};
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

fn duration_cell(text: impl Into<SharedString>) -> Div {
    div()
        .w(px(theme::CI_COLUMN_WIDTH_PX))
        .flex_none()
        .text_right()
        .font_features(theme::tabular_figures())
        .child(mono_text(text, theme::palette().text_secondary))
}

fn name_cell(text: impl Into<SharedString>) -> Div {
    layout::flexible().truncate().type_primary().child(text.into())
}

fn run_row(run: &CiRunPoint) -> Div {
    layout::inline(layout::NORMAL)
        .child(status_dot(run.tone.color()).flex_none())
        .child(layout::flexible().child(meta_text(run.completed.clone())))
        .child(duration_cell(run.duration.clone()))
}

fn check_row(row: &CiCheckRow, run_limit: usize) -> Div {
    let palette = theme::palette();
    let runs = if row.runs.is_empty() {
        div().whitespace_nowrap().child(muted_text(copy::CI_NO_RUNS))
    } else {
        v_flex()
            .children(row.runs.iter().skip(row.runs.len().saturating_sub(run_limit)).map(run_row))
    };
    v_flex()
        .debug_selector(|| CI_CHECK_SELECTOR.to_owned())
        .gap_1()
        .pb_2()
        .child(name_cell(row.name.clone()))
        .children(row.flaky.clone().map(|flaky| {
            div()
                .text_size(px(theme::INSIGHTS_LEGEND_PX))
                .text_color(rgb(palette.warning))
                .child(flaky)
        }))
        .child(runs)
}

pub fn ci_check_rows(rows: &[CiCheckRow], run_limit: usize) -> Div {
    v_flex().children(rows.iter().map(|row| check_row(row, run_limit)))
}

fn bar(fraction: f32, color: u32) -> Div {
    div().absolute().top_0().left_0().h_full().w(relative(fraction)).rounded_full().bg(rgb(color))
}

fn slow_row(row: &CiSlowRow) -> Div {
    let palette = theme::palette();
    let track = div()
        .relative()
        .flex_1()
        .min_w_0()
        .h(px(theme::CI_BAR_HEIGHT_PX))
        .rounded_full()
        .bg(rgb(palette.surface_sunken))
        .children(row.previous.map(|previous| bar(previous, palette.control_border)))
        .children(row.current.map(|current| bar(current, palette.accent)));
    div()
        .debug_selector(|| CI_SLOW_SELECTOR.to_owned())
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .w(px(theme::CI_NAME_WIDTH_PX))
                .flex_none()
                .flex()
                .items_center()
                .gap_1()
                .child(name_cell(row.label.clone()))
                .child(
                    div().flex_none().child(mono_text(row.short_oid.clone(), palette.text_faint)),
                )
                .children(
                    row.attempt.clone().map(|attempt| div().flex_none().child(meta_text(attempt))),
                ),
        )
        .child(track)
        .child(duration_cell(row.duration.clone()))
}

fn axis_row(ticks: &[String]) -> Div {
    let palette = theme::palette();
    layout::row(layout::NORMAL)
        .child(div().w(px(theme::CI_NAME_WIDTH_PX)).flex_none())
        .child(
            div()
                .flex_1()
                .flex()
                .justify_between()
                .children(ticks.iter().map(|tick| mono_text(tick.clone(), palette.text_faint))),
        )
        .child(div().w(px(theme::CI_COLUMN_WIDTH_PX)).flex_none())
}

pub fn ci_slow_rows(card: &CiCard) -> Div {
    if card.slow.is_empty() {
        v_flex().child(muted_text(copy::CI_NO_DURATIONS))
    } else {
        layout::column(layout::COMPACT)
            .children(card.slow.iter().map(slow_row))
            .child(axis_row(&card.axis))
    }
}

pub fn ci_slow_table(card: &CiCard) -> Div {
    layout::column(layout::COMPACT)
        .pt_2()
        .border_t_1()
        .border_color(rgb(theme::palette().panel_border))
        .child(caps_title(copy::CI_SLOWEST_JOBS))
        .child(ci_slow_rows(card))
}
