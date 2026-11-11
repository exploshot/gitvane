use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::{ActionHandler, action_click, muted_text, pressable, text_action};
use crate::copy;
use crate::element_ids::{insights_day_id, insights_period_id, insights_punch_id};
use crate::model::{
    BarCell, CalendarCell, CommitLine, InsightsAction, InsightsPick, PunchCell, StatTile,
};
use crate::theme;

pub type InsightsHandler = ActionHandler<InsightsAction>;

pub fn stat_tile(tile: &StatTile) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(muted_text(tile.label))
        .child(div().text_lg().child(SharedString::from(tile.value.clone())))
}

pub fn heat_calendar(columns: &[Vec<Option<CalendarCell>>], on_action: &InsightsHandler) -> Div {
    div().flex().gap(px(theme::INSIGHTS_CELL_GAP_PX)).children(columns.iter().map(|column| {
        div().flex().flex_col().gap(px(theme::INSIGHTS_CELL_GAP_PX)).children(column.iter().map(
            |cell| {
                match cell {
                    Some(cell) => pressable(
                        div()
                            .size(px(theme::INSIGHTS_CELL_PX))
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
                        action_click(on_action, InsightsAction::Pick(InsightsPick::Day(cell.day))),
                    )
                    .into_any_element(),
                    None => div().size(px(theme::INSIGHTS_CELL_PX)).into_any_element(),
                }
            },
        ))
    }))
}

pub fn punch_grid(cells: &[PunchCell], hours: usize, on_action: &InsightsHandler) -> Div {
    div().flex().flex_col().children(cells.chunks(hours).map(|row| {
        div().flex().children(row.iter().map(|cell| {
            pressable(
                div()
                    .size(px(theme::INSIGHTS_PUNCH_CELL_PX))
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
    on_action: &InsightsHandler,
) -> Div {
    div()
        .flex()
        .items_end()
        .gap(px(theme::INSIGHTS_BAR_GAP_PX))
        .h(px(theme::INSIGHTS_BAR_AREA_HEIGHT_PX))
        .children(bars.iter().map(|bar| {
            pressable(
                div()
                    .w(px(theme::INSIGHTS_BAR_WIDTH_PX))
                    .h_full()
                    .flex()
                    .flex_col()
                    .justify_end()
                    .border_b_1()
                    .border_color(rgb(if bar.selected {
                        theme::palette().text
                    } else {
                        theme::palette().border
                    }))
                    .children(segments(bar).into_iter().map(|(fraction, color)| {
                        div()
                            .w_full()
                            .h(px(theme::INSIGHTS_BAR_AREA_HEIGHT_PX * fraction))
                            .bg(rgb(color))
                    })),
                insights_period_id(bar.start_day),
                true,
                action_click(on_action, InsightsAction::Pick(InsightsPick::Period(bar.start_day))),
            )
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

fn commit_row(line: &CommitLine) -> Div {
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
        .child(div().flex_1().min_w_0().truncate().child(SharedString::from(line.summary.clone())))
        .child(muted_text(format!(
            "{}{}{}",
            line.author,
            copy::INSIGHTS_AUTHOR_SEPARATOR,
            line.date
        )))
        .child(div().text_color(rgb(theme::palette().success)).child(format!(
            "{}{}",
            copy::INSIGHTS_LINES_ADDED_SIGN,
            line.additions
        )))
        .child(div().text_color(rgb(theme::palette().danger)).child(format!(
            "{}{}",
            copy::INSIGHTS_LINES_DELETED_SIGN,
            line.deletions
        )))
}

pub fn commit_lines(
    lines: &[CommitLine],
    more: Option<(&'static str, InsightsAction)>,
    more_id: &'static str,
    on_action: &InsightsHandler,
) -> Div {
    div().flex().flex_col().gap_1().children(lines.iter().map(commit_row)).children(
        more.map(|(label, action)| {
            text_action(more_id, label, true, action_click(on_action, action))
        }),
    )
}
