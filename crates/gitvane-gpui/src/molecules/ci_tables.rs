use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, relative, rgb};

use crate::atoms::{muted_text, section_title};
use crate::copy;
use crate::element_ids::{CI_CHECK_SELECTOR, CI_SLOW_SELECTOR};
use crate::model::{CiCheckRow, CiSlowRow, CiTrendPoint};
use crate::theme;

fn cell(text: impl Into<SharedString>) -> Div {
    div().w(px(theme::CI_COLUMN_WIDTH_PX)).flex_none().text_right().child(text.into())
}

fn name_cell(text: impl Into<SharedString>) -> Div {
    div().flex_1().min_w_0().truncate().child(text.into())
}

fn header(labels: &[&'static str]) -> Div {
    div().flex().gap_2().pb_1().border_b_1().border_color(rgb(theme::palette().border)).children(
        labels.iter().enumerate().map(|(index, label)| {
            let column = if index == 0 { name_cell(*label) } else { cell(*label) };
            column.text_xs().text_color(rgb(theme::palette().text_muted))
        }),
    )
}

fn peak_seconds(seconds: impl Iterator<Item = u64>) -> u64 {
    seconds.fold(1, u64::max)
}

fn trend_bars(trend: &[CiTrendPoint]) -> Div {
    let peak = peak_seconds(trend.iter().map(|point| point.seconds));
    div()
        .w(px(theme::CI_TREND_WIDTH_PX))
        .h(px(theme::INSIGHTS_SPARK_HEIGHT_PX))
        .flex_none()
        .flex()
        .items_end()
        .gap(px(theme::INSIGHTS_SPARK_GAP_PX))
        .children(trend.iter().map(|point| {
            div()
                .flex_1()
                .min_w_0()
                .h(relative(point.seconds as f32 / peak as f32))
                .min_h(px(theme::INSIGHTS_SPARK_MIN_PX))
                .rounded_sm()
                .bg(rgb(theme::palette().accent))
        }))
}

fn latest(row: &CiCheckRow) -> String {
    row.trend.last().map_or(copy::CI_NO_DURATION_CELL.to_owned(), |point| point.duration.clone())
}

pub fn ci_check_rows(rows: &[CiCheckRow]) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(header(&[
            copy::CI_CHECK,
            copy::CI_FLAKE_RATE,
            copy::CI_OBSERVED_HEADS,
            copy::CI_DURATION_TREND,
            copy::CI_LATEST,
        ]))
        .children(rows.iter().map(|row| {
            div()
                .debug_selector(|| CI_CHECK_SELECTOR.to_owned())
                .flex()
                .items_center()
                .gap_2()
                .text_sm()
                .child(name_cell(row.name.clone()))
                .child(cell(row.flake_rate.clone()))
                .child(cell(row.observed_heads.clone()))
                .child(
                    div()
                        .w(px(theme::CI_COLUMN_WIDTH_PX))
                        .flex_none()
                        .flex()
                        .justify_end()
                        .child(trend_bars(&row.trend)),
                )
                .child(cell(latest(row)))
        }))
}

pub fn ci_slow_rows(rows: &[CiSlowRow]) -> Div {
    let peak = peak_seconds(rows.iter().map(|row| row.seconds));
    div()
        .flex()
        .flex_col()
        .gap_1()
        .children(rows.iter().map(|row| {
            div()
                .debug_selector(|| CI_SLOW_SELECTOR.to_owned())
                .flex()
                .items_center()
                .gap_2()
                .text_sm()
                .child(name_cell(row.name.clone()).max_w(px(theme::CI_NAME_WIDTH_PX)))
                .child(
                    div().flex_1().min_w_0().child(
                        div()
                            .h(px(theme::CI_BAR_HEIGHT_PX))
                            .w(relative(row.seconds as f32 / peak as f32))
                            .rounded_sm()
                            .bg(rgb(theme::palette().accent)),
                    ),
                )
                .child(cell(row.duration.clone()))
        }))
        .children(rows.is_empty().then(|| muted_text(copy::CI_NO_DURATIONS)))
}

fn titled(title: &'static str, rows: Div) -> Div {
    div().flex().flex_col().gap_1().child(section_title(title)).child(rows)
}

pub fn ci_check_table(rows: &[CiCheckRow]) -> Div {
    titled(copy::CI_FLAKY_CHECKS, ci_check_rows(rows))
}

pub fn ci_slow_table(rows: &[CiSlowRow]) -> Div {
    titled(copy::CI_SLOWEST_JOBS, ci_slow_rows(rows))
}
