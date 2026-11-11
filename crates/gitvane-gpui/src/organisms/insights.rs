use gpui::prelude::*;
use gpui::{Div, Stateful, div, px, rgb};
use shared_types::repository_insights::ActivityGrouping;

use crate::atoms::{action_button, action_click, muted_text, section_title, tab_pill, text_action};
use crate::copy;
use crate::element_ids::{
    INSIGHTS_CALENDAR_SELECTOR, INSIGHTS_CHURN_SELECTOR, INSIGHTS_CLEAR_ID, INSIGHTS_CLOSE_ID,
    INSIGHTS_LARGEST_SELECTOR, INSIGHTS_LOAD_MORE_ID, INSIGHTS_MATCHES_SELECTOR,
    INSIGHTS_NOTICE_SELECTOR, INSIGHTS_OPEN_ID, INSIGHTS_PANEL_SELECTOR, INSIGHTS_PUNCH_SELECTOR,
    INSIGHTS_REFRESH_ID, INSIGHTS_SCROLL_ID, INSIGHTS_SHOW_MORE_ID, INSIGHTS_STATS_SELECTOR,
    INSIGHTS_VOLUME_SELECTOR, insights_group_id, insights_range_id,
};
use crate::model::{
    GROUPINGS, InsightsAction, InsightsBody, InsightsPreset, InsightsReady, PUNCH_HOURS,
    grouping_label, grouping_slug,
};
use crate::molecules::{
    InsightsHandler, bar_chart, churn_segments, commit_lines, empty_state, heat_calendar,
    punch_grid, stat_tile, volume_segments,
};
use crate::theme;

pub fn insights_toolbar(open: bool, enabled: bool, on_action: &InsightsHandler) -> Div {
    let label = if open {
        copy::marked(copy::MARK_DONE, copy::INSIGHTS_OPEN)
    } else {
        copy::INSIGHTS_OPEN.to_owned()
    };
    div().child(action_button(
        INSIGHTS_OPEN_ID,
        label,
        enabled,
        action_click(on_action, InsightsAction::Open),
    ))
}

fn chart_section(title: &'static str, selector: &'static str, chart: Div) -> Div {
    div()
        .debug_selector(move || selector.to_owned())
        .flex()
        .flex_col()
        .gap_1()
        .child(section_title(title))
        .child(chart)
}

fn controls(
    preset: Option<InsightsPreset>,
    grouping: ActivityGrouping,
    fields: (Stateful<Div>, Stateful<Div>),
    on_action: &InsightsHandler,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .children(InsightsPreset::ALL.map(|option| {
            tab_pill(
                div().child(text_action(
                    insights_range_id(&option.slug()),
                    option.label(),
                    true,
                    action_click(on_action, InsightsAction::Preset(option)),
                )),
                preset == Some(option),
            )
        }))
        .child(div().w(px(theme::INSIGHTS_FIELD_WIDTH_PX)).child(fields.0))
        .child(div().w(px(theme::INSIGHTS_FIELD_WIDTH_PX)).child(fields.1))
        .children(GROUPINGS.map(|option| {
            tab_pill(
                div().child(text_action(
                    insights_group_id(grouping_slug(option)),
                    grouping_label(option),
                    true,
                    action_click(on_action, InsightsAction::Group(option)),
                )),
                grouping == option,
            )
        }))
}

fn ready_body(ready: &InsightsReady, on_action: &InsightsHandler) -> Div {
    let largest_more =
        ready.largest_more.then_some((copy::INSIGHTS_SHOW_MORE, InsightsAction::ShowMoreLargest));
    let matches_more =
        ready.matches_more.then_some((copy::INSIGHTS_LOAD_MORE, InsightsAction::LoadMoreMatches));
    div()
        .flex()
        .flex_col()
        .gap_3()
        .children(ready.progress.clone().map(muted_text))
        .child(
            div()
                .debug_selector(|| INSIGHTS_STATS_SELECTOR.to_owned())
                .flex()
                .gap_4()
                .children(ready.stats.iter().map(stat_tile)),
        )
        .child(chart_section(
            copy::INSIGHTS_CALENDAR,
            INSIGHTS_CALENDAR_SELECTOR,
            heat_calendar(&ready.calendar, on_action),
        ))
        .child(chart_section(
            copy::INSIGHTS_PUNCH_CARD,
            INSIGHTS_PUNCH_SELECTOR,
            punch_grid(&ready.punch, PUNCH_HOURS, on_action),
        ))
        .child(chart_section(
            copy::INSIGHTS_VOLUME,
            INSIGHTS_VOLUME_SELECTOR,
            bar_chart(&ready.volume, volume_segments, on_action),
        ))
        .child(chart_section(
            copy::INSIGHTS_CHURN,
            INSIGHTS_CHURN_SELECTOR,
            bar_chart(&ready.volume, churn_segments, on_action),
        ))
        .child(chart_section(
            copy::INSIGHTS_LARGEST,
            INSIGHTS_LARGEST_SELECTOR,
            commit_lines(&ready.largest, largest_more, INSIGHTS_SHOW_MORE_ID, on_action),
        ))
        .children(ready.selection.clone().map(|label| {
            div()
                .debug_selector(|| INSIGHTS_MATCHES_SELECTOR.to_owned())
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(section_title(copy::INSIGHTS_MATCHES))
                        .child(muted_text(label))
                        .child(text_action(
                            INSIGHTS_CLEAR_ID,
                            copy::INSIGHTS_CLEAR_SELECTION,
                            true,
                            action_click(on_action, InsightsAction::ClearPick),
                        )),
                )
                .child(match &ready.matches {
                    Some(lines) if !lines.is_empty() => {
                        commit_lines(lines, matches_more, INSIGHTS_LOAD_MORE_ID, on_action)
                    }
                    _ => div().child(muted_text(copy::INSIGHTS_NO_MATCHES)),
                })
        }))
}

pub fn insights_panel(
    preset: Option<InsightsPreset>,
    grouping: ActivityGrouping,
    body: &InsightsBody,
    fields: (Stateful<Div>, Stateful<Div>),
    on_action: &InsightsHandler,
) -> Div {
    let content = match body {
        InsightsBody::Loading => {
            div().child(empty_state(copy::INSIGHTS_LOADING, None, INSIGHTS_NOTICE_SELECTOR))
        }
        InsightsBody::Notice(line) => {
            div().child(empty_state(line, None, INSIGHTS_NOTICE_SELECTOR))
        }
        InsightsBody::Ready(ready) => ready_body(ready, on_action),
    };
    div()
        .debug_selector(|| INSIGHTS_PANEL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .px(px(theme::PANEL_PADDING_X_PX))
        .py_2()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_title(copy::INSIGHTS_HEADING))
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .child(text_action(
                            INSIGHTS_REFRESH_ID,
                            copy::INSIGHTS_REFRESH,
                            true,
                            action_click(on_action, InsightsAction::Refresh),
                        ))
                        .child(text_action(
                            INSIGHTS_CLOSE_ID,
                            copy::INSIGHTS_CLOSE,
                            true,
                            action_click(on_action, InsightsAction::Close),
                        )),
                ),
        )
        .child(controls(preset, grouping, fields, on_action))
        .child(
            div()
                .id(INSIGHTS_SCROLL_ID)
                .max_h(px(theme::INSIGHTS_PANEL_MAX_HEIGHT_PX))
                .overflow_y_scroll()
                .child(content),
        )
}
