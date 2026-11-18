use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::{muted_text, section_title};
use crate::copy;
use crate::element_ids::{CI_CHECK_SELECTOR, CI_SLOW_SELECTOR, CI_TREND_SELECTOR};
use crate::model::{CiCheckRow, CiSlowRow, CiTrendPoint};
use crate::theme;

fn ci_trend_line(point: &CiTrendPoint) -> String {
    format!("{}{}{}", point.completed_at, copy::CI_FIELD_SEPARATOR, point.duration)
}

fn cell(text: impl Into<SharedString>) -> Div {
    div().w(px(theme::CI_COLUMN_WIDTH_PX)).flex_none().child(text.into())
}

fn name_cell(text: impl Into<SharedString>) -> Div {
    div().w(px(theme::CI_NAME_WIDTH_PX)).flex_none().child(text.into())
}

fn header(labels: &[&'static str]) -> Div {
    div().flex().gap_2().children(labels.iter().enumerate().map(|(index, label)| {
        let column = if index == 0 { name_cell(*label) } else { cell(*label) };
        column.text_sm().text_color(rgb(theme::palette().text_muted))
    }))
}

pub fn ci_check_rows(rows: &[CiCheckRow]) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(header(&[copy::CI_CHECK, copy::CI_FLAKE_RATE, copy::CI_OBSERVED_HEADS]))
        .children(rows.iter().map(|row| {
            div()
                .debug_selector(|| CI_CHECK_SELECTOR.to_owned())
                .flex()
                .items_center()
                .gap_2()
                .child(name_cell(row.name.clone()))
                .child(cell(row.flake_rate.clone()))
                .child(cell(row.observed_heads.clone()))
        }))
}

pub fn ci_trend_rows(rows: &[CiCheckRow]) -> Div {
    div().flex().flex_col().gap_1().children(rows.iter().map(|row| {
        div()
            .debug_selector(|| CI_TREND_SELECTOR.to_owned())
            .flex()
            .gap_2()
            .child(name_cell(row.name.clone()))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .children(
                        row.trend
                            .iter()
                            .map(|point| muted_text(SharedString::from(ci_trend_line(point)))),
                    )
                    .children(row.trend.is_empty().then(|| muted_text(copy::CI_NO_DURATIONS))),
            )
    }))
}

pub fn ci_slow_rows(rows: &[CiSlowRow]) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(header(&[copy::CI_CHECK, copy::CI_DURATION]))
        .children(rows.iter().map(|row| {
            div()
                .debug_selector(|| CI_SLOW_SELECTOR.to_owned())
                .flex()
                .gap_2()
                .child(name_cell(row.name.clone()))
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

pub fn ci_trend_table(rows: &[CiCheckRow]) -> Div {
    titled(copy::CI_DURATION_TREND, ci_trend_rows(rows))
}

pub fn ci_slow_table(rows: &[CiSlowRow]) -> Div {
    titled(copy::CI_SLOWEST_JOBS, ci_slow_rows(rows))
}
