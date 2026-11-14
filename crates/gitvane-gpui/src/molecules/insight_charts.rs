use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};

use crate::atoms::{ActionHandler, action_click, muted_text, pressable, text_action, text_tooltip};
use crate::copy;
use crate::element_ids::{
    INSIGHTS_CALENDAR_CELL_SELECTOR, INSIGHTS_CALENDAR_GRID_SELECTOR, insights_bar_selector,
    insights_calendar_column_selector, insights_commit_id, insights_day_id, insights_period_id,
    insights_punch_id,
};
use crate::model::{
    BarCell, CalendarCell, CommitLine, InsightsAction, InsightsPick, PunchCell, StatTile, StatTone,
    day_label, group_thousands,
};
use crate::theme;

pub type InsightsHandler = ActionHandler<InsightsAction>;

pub fn stat_tile(tile: &StatTile) -> Div {
    div().flex_1().min_w_0().flex().flex_col().gap_1().child(muted_text(tile.label)).child(
        div()
            .text_lg()
            .text_color(rgb(match tile.tone {
                StatTone::Neutral => theme::palette().text,
                StatTone::Positive => theme::palette().success,
                StatTone::Negative => theme::palette().danger,
            }))
            .child(SharedString::from(tile.value.clone())),
    )
}

pub fn heat_legend() -> Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(muted_text(copy::INSIGHTS_LESS))
        .children(theme::INSIGHTS_HEAT_OPACITY.iter().map(|opacity| {
            div()
                .size(px(theme::INSIGHTS_PUNCH_MIN_RADIUS_PX * 2.0))
                .rounded_sm()
                .border_1()
                .border_color(rgb(theme::palette().border))
                .child(div().size_full().bg(rgb(theme::palette().success)).opacity(*opacity))
        }))
        .child(muted_text(copy::INSIGHTS_MORE_ACTIVITY))
}

pub fn churn_legend() -> Div {
    let key = |label: &'static str, color: u32| {
        div()
            .text_sm()
            .text_color(rgb(color))
            .child(SharedString::from(format!("{}{label}", copy::INSIGHTS_LEGEND_BULLET)))
    };
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(key(copy::INSIGHTS_ADDITIONS, theme::palette().success))
        .child(key(copy::INSIGHTS_DELETIONS, theme::palette().danger))
}

pub fn heat_calendar(columns: &[Vec<Option<CalendarCell>>], on_action: &InsightsHandler) -> Div {
    div()
        .debug_selector(|| INSIGHTS_CALENDAR_GRID_SELECTOR.to_owned())
        .w_full()
        .flex()
        .gap(px(theme::INSIGHTS_CELL_GAP_PX))
        .children(columns.iter().enumerate().map(|(index, column)| {
            div()
                .debug_selector(move || insights_calendar_column_selector(index))
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(theme::INSIGHTS_CELL_GAP_PX))
                .children(column.iter().map(|cell| {
                    match cell {
                        Some(cell) => pressable(
                            div()
                                .debug_selector(|| INSIGHTS_CALENDAR_CELL_SELECTOR.to_owned())
                                .w_full()
                                .aspect_square()
                                .rounded_sm()
                                .border_1()
                                .border_color(rgb(if cell.selected {
                                    theme::palette().text
                                } else {
                                    theme::palette().border
                                }))
                                .child(
                                    div()
                                        .size_full()
                                        .bg(rgb(theme::palette().success))
                                        .opacity(cell.opacity),
                                ),
                            insights_day_id(cell.day),
                            cell.commits > 0,
                            action_click(
                                on_action,
                                InsightsAction::Pick(InsightsPick::Day(cell.day)),
                            ),
                        )
                        .when_some(day_label(cell.day), |element, label| {
                            element.tooltip(text_tooltip(copy::insights_day_tooltip(
                                &label,
                                &group_thousands(cell.commits),
                            )))
                        })
                        .into_any_element(),
                        None => div().w_full().aspect_square().into_any_element(),
                    }
                }))
        }))
}

pub fn punch_grid(cells: &[PunchCell], hours: usize, on_action: &InsightsHandler) -> Div {
    div().w_full().flex().flex_col().children(cells.chunks(hours).map(|row| {
        div().w_full().flex().children(row.iter().map(|cell| {
            pressable(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(theme::INSIGHTS_PUNCH_CELL_PX))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .size(px(cell.radius_px * 2.0))
                            .rounded_full()
                            .bg(rgb(if cell.selected {
                                theme::palette().text
                            } else {
                                theme::palette().accent
                            }))
                            .opacity(cell.opacity),
                    ),
                insights_punch_id(cell.weekday, cell.hour),
                cell.commits > 0,
                action_click(
                    on_action,
                    InsightsAction::Pick(InsightsPick::Punch {
                        weekday: cell.weekday,
                        hour: cell.hour,
                    }),
                ),
            )
        }))
    }))
}

pub fn bar_chart(
    bars: &[BarCell],
    segments: fn(&BarCell) -> Vec<(f32, u32)>,
    selector: &'static str,
    on_action: &InsightsHandler,
) -> Div {
    div()
        .debug_selector(move || selector.to_owned())
        .w_full()
        .flex_1()
        .min_h(px(theme::INSIGHTS_BAR_MIN_HEIGHT_PX))
        .flex()
        .children(bars.iter().enumerate().map(|(index, bar)| {
            let stack = segments(bar);
            let filled: f32 = stack.iter().map(|(fraction, _)| fraction).sum();
            div().flex_1().min_w_0().flex().justify_center().child(pressable(
                div()
                    .debug_selector(move || insights_bar_selector(selector, index))
                    .w_full()
                    .max_w(px(theme::INSIGHTS_BAR_MAX_WIDTH_PX))
                    .px(px(theme::INSIGHTS_BAR_INSET_PX))
                    .flex()
                    .flex_col()
                    .border_b_1()
                    .border_color(rgb(if bar.selected {
                        theme::palette().text
                    } else {
                        theme::palette().border
                    }))
                    .child(div().flex_basis(px(0.0)).flex_grow((1.0 - filled).max(0.0)))
                    .children(stack.into_iter().map(|(fraction, color)| {
                        div().w_full().flex_basis(px(0.0)).flex_grow(fraction).bg(rgb(color))
                    })),
                insights_period_id(bar.start_day),
                true,
                action_click(on_action, InsightsAction::Pick(InsightsPick::Period(bar.start_day))),
            ))
        }))
}

pub fn volume_segments(bar: &BarCell) -> Vec<(f32, u32)> {
    vec![(bar.commits_fraction, theme::palette().accent)]
}

pub fn churn_segments(bar: &BarCell) -> Vec<(f32, u32)> {
    vec![
        (bar.deletions_fraction, theme::palette().danger),
        (bar.additions_fraction, theme::palette().success),
    ]
}

fn commit_row(
    line: &CommitLine,
    section: &'static str,
    on_action: &InsightsHandler,
) -> Stateful<Div> {
    pressable(
        div()
            .flex()
            .items_center()
            .gap_2()
            .text_sm()
            .child(
                div()
                    .font_family(theme::MONO_FONT_FAMILY)
                    .text_color(rgb(theme::palette().teal))
                    .child(SharedString::from(line.sha.clone())),
            )
            .child(
                div().flex_1().min_w_0().truncate().child(SharedString::from(line.summary.clone())),
            )
            .child(muted_text(line.byline.clone()))
            .child(div().text_color(rgb(theme::palette().success)).child(format!(
                "{}{}",
                copy::INSIGHTS_LINES_ADDED_SIGN,
                line.additions
            )))
            .child(div().text_color(rgb(theme::palette().danger)).child(format!(
                "{}{}",
                copy::INSIGHTS_LINES_DELETED_SIGN,
                line.deletions
            ))),
        insights_commit_id(section, &line.oid),
        true,
        action_click(on_action, InsightsAction::OpenCommit(line.oid.clone())),
    )
}

pub fn commit_lines(
    lines: &[CommitLine],
    more: Option<(&'static str, InsightsAction)>,
    more_id: &'static str,
    on_action: &InsightsHandler,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .children(lines.iter().map(|line| commit_row(line, more_id, on_action)))
        .children(more.map(|(label, action)| {
            text_action(more_id, label, true, action_click(on_action, action))
        }))
}
