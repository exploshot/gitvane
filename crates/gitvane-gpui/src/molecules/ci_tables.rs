use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, relative, rgb};

use crate::atoms::{caps_title, meta_text, mono_text, muted_text, spark_bars};
use crate::copy;
use crate::element_ids::{CI_CHECK_SELECTOR, CI_SLOW_SELECTOR};
use crate::model::{CiCard, CiCheckRow, CiRuns, CiSlowRow};
use crate::theme;
use gpui_base::v_flex;

fn duration_cell(text: impl Into<SharedString>) -> Div {
    div()
        .w(px(theme::CI_COLUMN_WIDTH_PX))
        .flex_none()
        .text_right()
        .child(mono_text(text, theme::palette().text_secondary))
}

fn name_cell(text: impl Into<SharedString>) -> Div {
    div().flex_1().min_w_0().truncate().text_sm().child(text.into())
}

fn runs_cells(runs: &CiRuns) -> Div {
    let palette = theme::palette();
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .w(px(theme::CI_TREND_WIDTH_PX))
                .h(px(theme::CI_SPARK_HEIGHT_PX))
                .flex_none()
                .child(spark_bars(&runs.bars, palette.control_border, palette.accent)),
        )
        .child(duration_cell(runs.latest.clone()))
}

fn check_row(row: &CiCheckRow) -> Div {
    let palette = theme::palette();
    let name = v_flex().flex_1().min_w_0().child(name_cell(row.name.clone())).children(
        row.flaky.clone().map(|flaky| {
            div()
                .text_size(px(theme::INSIGHTS_LEGEND_PX))
                .text_color(rgb(palette.warning))
                .child(flaky)
        }),
    );
    div()
        .debug_selector(|| CI_CHECK_SELECTOR.to_owned())
        .flex()
        .items_center()
        .gap_2()
        .h(px(theme::CI_ROW_HEIGHT_PX))
        .child(name)
        .child(match &row.runs {
            Some(runs) => runs_cells(runs),
            None => meta_text(copy::CI_NO_RUNS),
        })
}

pub fn ci_check_rows(rows: &[CiCheckRow]) -> Div {
    v_flex().children(rows.iter().map(check_row))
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
        .child(bar(row.current, palette.accent));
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
                ),
        )
        .child(track)
        .child(duration_cell(row.duration.clone()))
}

fn axis_row(ticks: &[String]) -> Div {
    let palette = theme::palette();
    div()
        .flex()
        .gap_2()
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
    v_flex()
        .gap_1()
        .children(card.slow.iter().map(slow_row))
        .children((!card.slow.is_empty()).then(|| axis_row(&card.axis)))
        .children(card.slow.is_empty().then(|| muted_text(copy::CI_NO_DURATIONS)))
}

pub fn ci_slow_table(card: &CiCard) -> Div {
    v_flex()
        .gap_1()
        .pt_2()
        .border_t_1()
        .border_color(rgb(theme::palette().panel_border))
        .child(caps_title(copy::CI_SLOWEST_JOBS))
        .child(ci_slow_rows(card))
}
