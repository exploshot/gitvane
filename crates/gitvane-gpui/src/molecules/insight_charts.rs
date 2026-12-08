use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, px, rgb};

use crate::atoms::{
    ActionHandler, TooltipExt, action_click, meta_text, muted_text, press, press_if, pressable,
    text_action,
};
use crate::copy;
use crate::element_ids::{
    INSIGHTS_CALENDAR_CELL_SELECTOR, INSIGHTS_CALENDAR_GRID_SELECTOR, insights_bar_selector,
    insights_calendar_column_selector, insights_commit_id, insights_day_id, insights_period_id,
    insights_punch_id,
};
use crate::model::{
    Axis, BarCell, CalendarCell, CommitLine, InsightsAction, InsightsPick, PunchCell, day_label,
    group_thousands,
};
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

pub type InsightsHandler = ActionHandler<InsightsAction>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarKind {
    Volume,
    Churn,
}

fn swatch(color: u32, opacity: f32) -> Div {
    div()
        .size(px(theme::INSIGHTS_LEGEND_PX))
        .radius_sm()
        .border_1()
        .border_color(rgb(theme::palette().border))
        .child(div().size_full().bg(rgb(color)).opacity(opacity))
}

pub fn heat_legend() -> Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(meta_text(copy::INSIGHTS_LESS))
        .children(
            theme::INSIGHTS_HEAT_OPACITY
                .iter()
                .map(|opacity| swatch(theme::palette().success, *opacity)),
        )
        .child(meta_text(copy::INSIGHTS_MORE_ACTIVITY))
}

pub fn churn_legend() -> Div {
    let key = |label: &'static str, color: u32| {
        div()
            .type_secondary()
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

fn slot_labels(
    count: usize,
    label: impl Fn(usize) -> Option<SharedString>,
    left_gutter_px: f32,
    gap_px: f32,
) -> Div {
    div()
        .flex()
        .w_full()
        .h(px(theme::INSIGHTS_X_LABEL_HEIGHT_PX))
        .child(div().w(px(left_gutter_px)).flex_none())
        .child(div().flex_1().min_w_0().flex().gap(px(gap_px)).children((0..count).map(
            move |index| {
                div().flex_1().min_w_0().relative().children(label(index).map(|text| {
                    div()
                        .absolute()
                        .left_0()
                        .whitespace_nowrap()
                        .type_secondary()
                        .text_color(rgb(theme::palette().text_muted))
                        .child(text)
                }))
            },
        )))
}

fn weekday_gutter(row_labels: impl Fn(usize) -> Option<&'static str>) -> Div {
    div()
        .w(px(theme::INSIGHTS_WEEKDAY_GUTTER_PX))
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(theme::SPACE_HAIRLINE_PX))
        .children(copy::INSIGHTS_WEEKDAYS.iter().enumerate().map(move |(row, _)| {
            div()
                .h(px(theme::INSIGHTS_HEAT_ROW_PX))
                .type_secondary()
                .text_color(rgb(theme::palette().text_muted))
                .children(row_labels(row).map(SharedString::from))
        }))
}

fn heat_fill(selected: bool, opacity: f32, color: u32) -> Div {
    div()
        .w_full()
        .h(px(theme::INSIGHTS_HEAT_ROW_PX))
        .radius_sm()
        .border_1()
        .border_color(rgb(if selected { theme::palette().text } else { theme::palette().border }))
        .child(div().size_full().bg(rgb(color)).opacity(opacity))
}

pub fn heat_calendar(
    columns: &[Vec<Option<CalendarCell>>],
    months: &[Option<&'static str>],
    on_action: &InsightsHandler,
) -> Div {
    let grid = div()
        .debug_selector(|| INSIGHTS_CALENDAR_GRID_SELECTOR.to_owned())
        .flex_1()
        .min_w_0()
        .flex()
        .gap(px(theme::SPACE_HAIRLINE_PX))
        .children(columns.iter().enumerate().map(|(index, column)| {
            div()
                .debug_selector(move || insights_calendar_column_selector(index))
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(theme::SPACE_HAIRLINE_PX))
                .children(column.iter().map(|cell| {
                    match cell {
                        Some(cell) => pressable(
                            heat_fill(cell.selected, cell.opacity, theme::palette().success)
                                .debug_selector(|| INSIGHTS_CALENDAR_CELL_SELECTOR.to_owned()),
                            insights_day_id(cell.day),
                            press_if(
                                cell.commits > 0,
                                action_click(
                                    on_action,
                                    InsightsAction::Pick(InsightsPick::Day(cell.day)),
                                ),
                            ),
                        )
                        .when_some(day_label(cell.day), |element, label| {
                            element.hint(copy::insights_day_tooltip(
                                &label,
                                &group_thousands(cell.commits),
                            ))
                        })
                        .into_any_element(),
                        None => {
                            div().w_full().h(px(theme::INSIGHTS_HEAT_ROW_PX)).into_any_element()
                        }
                    }
                }))
        }));
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_1()
        .child(slot_labels(
            months.len(),
            |index| months.get(index).copied().flatten().map(SharedString::from),
            theme::INSIGHTS_WEEKDAY_GUTTER_PX,
            theme::SPACE_HAIRLINE_PX,
        ))
        .child(
            div()
                .flex()
                .w_full()
                .child(weekday_gutter(|row| {
                    (row % theme::INSIGHTS_WEEKDAY_LABEL_STRIDE == 0)
                        .then(|| copy::INSIGHTS_WEEKDAYS[row])
                }))
                .child(grid),
        )
}

pub fn punch_grid(cells: &[PunchCell], hours: usize, on_action: &InsightsHandler) -> Div {
    let grid =
        div().flex_1().min_w_0().flex().flex_col().gap(px(theme::SPACE_HAIRLINE_PX)).children(
            cells.chunks(hours).map(|row| {
                div().w_full().flex().gap(px(theme::SPACE_HAIRLINE_PX)).children(row.iter().map(
                    |cell| {
                        div().flex_1().min_w_0().child(
                            pressable(
                                heat_fill(cell.selected, cell.opacity, theme::palette().accent),
                                insights_punch_id(cell.weekday, cell.hour),
                                press_if(
                                    cell.commits > 0,
                                    action_click(
                                        on_action,
                                        InsightsAction::Pick(InsightsPick::Punch {
                                            weekday: cell.weekday,
                                            hour: cell.hour,
                                        }),
                                    ),
                                ),
                            )
                            .hint(copy::insights_slot_tooltip(
                                copy::INSIGHTS_WEEKDAYS
                                    [usize::from(cell.weekday) % copy::INSIGHTS_WEEKDAYS.len()],
                                cell.hour,
                                &group_thousands(cell.commits),
                            )),
                        )
                    },
                ))
            }),
        );
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .w_full()
                .child(weekday_gutter(|row| Some(copy::INSIGHTS_WEEKDAYS[row])))
                .child(grid),
        )
        .child(slot_labels(
            hours,
            |hour| {
                (hour % theme::INSIGHTS_HOUR_LABEL_STRIDE == 0)
                    .then(|| SharedString::from(format!("{hour:02}")))
            },
            theme::INSIGHTS_WEEKDAY_GUTTER_PX,
            theme::SPACE_HAIRLINE_PX,
        ))
}

fn axis_gutter(axis: &Axis) -> f32 {
    let widest = axis.ticks.iter().map(|tick| tick.label.chars().count()).fold(0, usize::max);
    widest as f32 * theme::INSIGHTS_AXIS_CHAR_PX + theme::SPACE_8_PX
}

fn y_axis(axis: &Axis) -> Div {
    div().w(px(axis_gutter(axis))).flex_none().flex().flex_col().justify_between().pr_1().children(
        axis.ticks.iter().rev().map(|tick| {
            div()
                .h(px(theme::INSIGHTS_AXIS_LABEL_HALF_PX * 2.0))
                .type_secondary()
                .text_right()
                .text_color(rgb(theme::palette().text_muted))
                .child(SharedString::from(tick.label.clone()))
        }),
    )
}

fn gridlines(axis: &Axis) -> Div {
    div()
        .absolute()
        .top(px(theme::INSIGHTS_AXIS_LABEL_HALF_PX))
        .bottom(px(theme::INSIGHTS_AXIS_LABEL_HALF_PX))
        .left_0()
        .right_0()
        .flex()
        .flex_col()
        .justify_between()
        .children(
            axis.ticks.iter().map(|_| div().w_full().h(px(1.0)).bg(rgb(theme::palette().border))),
        )
}

fn bar_tooltip(kind: BarKind, bar: &BarCell) -> String {
    match kind {
        BarKind::Volume => {
            copy::insights_period_commits_tooltip(&bar.date, &group_thousands(bar.commits))
        }
        BarKind::Churn => copy::insights_period_churn_tooltip(
            &bar.date,
            &group_thousands(bar.additions),
            &group_thousands(bar.deletions),
        ),
    }
}

fn bar_segments(kind: BarKind, bar: &BarCell) -> Vec<(f32, u32)> {
    match kind {
        BarKind::Volume => vec![(bar.commits_fraction, theme::palette().accent)],
        BarKind::Churn => vec![
            (bar.deletions_fraction, theme::palette().danger),
            (bar.additions_fraction, theme::palette().success),
        ],
    }
}

fn bar_column(
    kind: BarKind,
    bar: &BarCell,
    index: usize,
    selector: &'static str,
    on_action: &InsightsHandler,
) -> Div {
    let stack = bar_segments(kind, bar);
    let filled: f32 = stack.iter().map(|(fraction, _)| fraction).sum();
    div().flex_1().min_w_0().flex().justify_center().child(
        pressable(
            div()
                .debug_selector(move || insights_bar_selector(selector, index))
                .w_full()
                .max_w(px(theme::INSIGHTS_BAR_MAX_WIDTH_PX))
                .px(px(theme::INSIGHTS_BAR_INSET_PX))
                .flex()
                .flex_col()
                .child(div().flex_basis(px(0.0)).flex_grow((1.0 - filled).max(0.0)))
                .children(stack.into_iter().map(|(fraction, color)| {
                    div().w_full().flex_basis(px(0.0)).flex_grow(fraction).bg(rgb(color))
                }))
                .border_b_1()
                .border_color(rgb(if bar.selected {
                    theme::palette().text
                } else {
                    theme::palette().border
                })),
            insights_period_id(bar.start_day),
            press(action_click(
                on_action,
                InsightsAction::Pick(InsightsPick::Period(bar.start_day)),
            )),
        )
        .hint(bar_tooltip(kind, bar)),
    )
}

pub fn bar_chart(
    bars: &[BarCell],
    axis: &Axis,
    kind: BarKind,
    selector: &'static str,
    on_action: &InsightsHandler,
) -> Div {
    let stride = bars.len().div_ceil(theme::INSIGHTS_BAR_X_LABELS).max(1);
    let plot = div()
        .relative()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .py(px(theme::INSIGHTS_AXIS_LABEL_HALF_PX))
        .child(gridlines(axis))
        .child(
            div().debug_selector(move || selector.to_owned()).flex_1().w_full().flex().children(
                bars.iter()
                    .enumerate()
                    .map(|(index, bar)| bar_column(kind, bar, index, selector, on_action)),
            ),
        );
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .w_full()
                .h(px(theme::INSIGHTS_BAR_HEIGHT_PX))
                .child(y_axis(axis))
                .child(plot),
        )
        .child(slot_labels(
            bars.len(),
            |index| {
                (index % stride == 0)
                    .then(|| bars.get(index).map(|bar| SharedString::from(bar.axis_label.clone())))
                    .flatten()
            },
            axis_gutter(axis),
            0.0,
        ))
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
            .type_primary()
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
                group_thousands(line.additions)
            )))
            .child(div().text_color(rgb(theme::palette().danger)).child(format!(
                "{}{}",
                copy::INSIGHTS_LINES_DELETED_SIGN,
                group_thousands(line.deletions)
            ))),
        insights_commit_id(section, &line.oid),
        press(action_click(on_action, InsightsAction::OpenCommit(line.oid.clone()))),
    )
}

pub fn commit_lines(
    lines: &[CommitLine],
    more: Option<(&'static str, InsightsAction)>,
    more_id: &'static str,
    on_action: &InsightsHandler,
) -> Div {
    v_flex()
        .gap_1()
        .children(lines.iter().map(|line| commit_row(line, more_id, on_action)))
        .children(more.map(|(label, action)| {
            text_action(more_id, label, press(action_click(on_action, action)))
        }))
}
