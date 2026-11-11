use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::{muted_text, section_title};
use crate::copy;
use crate::element_ids::{CI_CHECK_SELECTOR, CI_SLOW_SELECTOR};
use crate::model::{CiCheckRow, CiSlowRow, CiTrendBar};
use crate::theme;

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

fn trend(bars: &[CiTrendBar]) -> Div {
    div()
        .w(px(theme::CI_COLUMN_WIDTH_PX))
        .h(px(theme::CI_TREND_BAR_HEIGHT_PX))
        .flex_none()
        .flex()
        .items_end()
        .gap(px(theme::CI_TREND_BAR_GAP_PX))
        .children(bars.iter().map(|bar| {
            div()
                .w(px(theme::CI_TREND_BAR_WIDTH_PX))
                .h(px(theme::CI_TREND_BAR_HEIGHT_PX * bar.fraction))
                .bg(rgb(theme::palette().accent))
        }))
}

pub fn ci_check_table(rows: &[CiCheckRow]) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(section_title(copy::CI_FLAKY_CHECKS))
        .child(header(&[
            copy::CI_CHECK,
            copy::CI_FLAKE_RATE,
            copy::CI_OBSERVED_HEADS,
            copy::CI_DURATION_TREND,
        ]))
        .children(rows.iter().map(|row| {
            div()
                .debug_selector(|| CI_CHECK_SELECTOR.to_owned())
                .flex()
                .items_center()
                .gap_2()
                .child(name_cell(row.name.clone()))
                .child(cell(row.flake_rate.clone()))
                .child(cell(row.observed_heads.clone()))
                .child(trend(&row.trend))
        }))
}

pub fn ci_slow_table(rows: &[CiSlowRow]) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(section_title(copy::CI_SLOWEST_JOBS))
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
