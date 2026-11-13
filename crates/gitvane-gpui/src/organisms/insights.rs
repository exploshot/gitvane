use gpui::prelude::*;
use gpui::{Div, Stateful, div, px};
use shared_types::repository_insights::ActivityGrouping;

use crate::atoms::{action_click, muted_text, section_title, tab_pill, text_action};
use crate::copy;
use crate::element_ids::{
    INSIGHTS_CALENDAR_SELECTOR, INSIGHTS_CHURN_BARS_SELECTOR, INSIGHTS_CHURN_SELECTOR,
    INSIGHTS_CLEAR_ID, INSIGHTS_CONTROLS_SELECTOR, INSIGHTS_LARGEST_SELECTOR,
    INSIGHTS_LOAD_MORE_ID, INSIGHTS_MATCHES_SELECTOR, INSIGHTS_NOTICE_SELECTOR,
    INSIGHTS_PANEL_SELECTOR, INSIGHTS_PROGRESS_SELECTOR, INSIGHTS_PUNCH_SELECTOR,
    INSIGHTS_REFRESH_ID, INSIGHTS_SHOW_MORE_ID, INSIGHTS_STATS_SELECTOR,
    INSIGHTS_VOLUME_BARS_SELECTOR, INSIGHTS_VOLUME_SELECTOR, insights_group_id,
    insights_group_selector, insights_range_id, insights_range_selector,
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

fn chart_section(title: &'static str, selector: &'static str, chart: Div) -> Div {
    div()
        .debug_selector(move || selector.to_owned())
        .w_full()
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
        .debug_selector(|| INSIGHTS_CONTROLS_SELECTOR.to_owned())
        .flex()
        .items_center()
        .gap_2()
        .children(InsightsPreset::ALL.map(|option| {
            let selector = insights_range_selector(&option.slug());
            tab_pill(
                div().debug_selector(move || selector.clone()).child(text_action(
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
            let selector = insights_group_selector(grouping_slug(option));
            tab_pill(
                div().debug_selector(move || selector.clone()).child(text_action(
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
        .w_full()
        .flex_1()
        .flex()
        .flex_col()
        .gap_3()
        .children(ready.progress.clone().map(|progress| {
            muted_text(progress).debug_selector(|| INSIGHTS_PROGRESS_SELECTOR.to_owned())
        }))
        .child(
            div()
                .debug_selector(|| INSIGHTS_STATS_SELECTOR.to_owned())
                .w_full()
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
        .child(
            chart_section(
                copy::INSIGHTS_VOLUME,
                INSIGHTS_VOLUME_SELECTOR,
                bar_chart(&ready.volume, volume_segments, INSIGHTS_VOLUME_BARS_SELECTOR, on_action),
            )
            .flex_1(),
        )
        .child(
            chart_section(
                copy::INSIGHTS_CHURN,
                INSIGHTS_CHURN_SELECTOR,
                bar_chart(&ready.volume, churn_segments, INSIGHTS_CHURN_BARS_SELECTOR, on_action),
            )
            .flex_1(),
        )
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
        .w_full()
        .flex_1()
        .flex()
        .flex_col()
        .gap_2()
        .px(px(theme::PANEL_PADDING_X_PX))
        .py(px(theme::INSIGHTS_PANEL_PADDING_Y_PX))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_title(copy::INSIGHTS_HEADING))
                .child(text_action(
                    INSIGHTS_REFRESH_ID,
                    copy::INSIGHTS_REFRESH,
                    true,
                    action_click(on_action, InsightsAction::Refresh),
                )),
        )
        .child(controls(preset, grouping, fields, on_action))
        .child(content)
}
