use gpui::prelude::*;
use gpui::{AnyElement, Div, Stateful, div, px, rgb};
use shared_types::repository_insights::ActivityGrouping;

use crate::atoms::{action_click, meta_text, muted_text, tab_pill, text_action};
use crate::copy;
use crate::element_ids::{
    INSIGHTS_BAR_SELECTOR, INSIGHTS_CALENDAR_SELECTOR, INSIGHTS_CHURN_BARS_SELECTOR,
    INSIGHTS_CHURN_SELECTOR, INSIGHTS_CI_SELECTOR, INSIGHTS_CI_TOGGLE_ID, INSIGHTS_CLEAR_ID,
    INSIGHTS_CONTROLS_SELECTOR, INSIGHTS_DEPENDENCIES_SELECTOR, INSIGHTS_DEPENDENCIES_TOGGLE_ID,
    INSIGHTS_LARGEST_SELECTOR, INSIGHTS_LOAD_MORE_ID, INSIGHTS_MATCHES_SELECTOR,
    INSIGHTS_NOTICE_SELECTOR, INSIGHTS_PANEL_SELECTOR, INSIGHTS_PUNCH_SELECTOR,
    INSIGHTS_REFRESH_ID, INSIGHTS_SCROLL_ID, INSIGHTS_SHOW_MORE_ID, INSIGHTS_SKELETON_SELECTOR,
    INSIGHTS_STATE_SELECTOR, INSIGHTS_STATS_SELECTOR, INSIGHTS_VOLUME_BARS_SELECTOR,
    INSIGHTS_VOLUME_SELECTOR, insights_group_id, insights_range_id,
};
use crate::model::{
    CiInsightsBody, DependencyRowView, GROUPINGS, InsightsAction, InsightsBody, InsightsPreset,
    InsightsReady, InsightsSection, PUNCH_HOURS, grouping_label, grouping_slug,
};
use crate::molecules::{
    BarKind, InsightsHandler, bar_chart, churn_legend, ci_check_rows, ci_slow_rows, ci_trend_rows,
    collapsible_title, commit_lines, dashboard_row, empty_state, heat_calendar, heat_legend, panel,
    panel_title, punch_grid, quiet_line, skeleton, stat_panel,
};
use crate::organisms::dependency_row;
use crate::theme;

pub struct InsightsSections<'a> {
    pub ci_open: bool,
    pub ci: Option<&'a CiInsightsBody>,
    pub dependencies_open: bool,
    pub dependencies: &'a [DependencyRowView],
}

pub struct InsightsDashboard<'a> {
    pub preset: Option<InsightsPreset>,
    pub grouping: ActivityGrouping,
    pub body: &'a InsightsBody,
    pub fields: (Stateful<Div>, Stateful<Div>),
    pub stacked: bool,
    pub updated: Option<String>,
    pub sections: InsightsSections<'a>,
}

fn grouping_tabs(grouping: ActivityGrouping, on_action: &InsightsHandler) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap_1()
        .children(GROUPINGS.map(|option| {
            tab_pill(
                text_action(
                    insights_group_id(grouping_slug(option)),
                    grouping_label(option),
                    true,
                    action_click(on_action, InsightsAction::Group(option)),
                ),
                grouping == option,
            )
        }))
        .into_any_element()
}

fn dashboard_bar(
    preset: Option<InsightsPreset>,
    fields: (Stateful<Div>, Stateful<Div>),
    updated: Option<String>,
    on_action: &InsightsHandler,
) -> Div {
    div()
        .debug_selector(|| INSIGHTS_BAR_SELECTOR.to_owned())
        .flex_none()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .px(px(theme::INSIGHTS_PANEL_PADDING_PX))
        .py(px(theme::INSIGHTS_DASHBOARD_BAR_PADDING_Y_PX))
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .bg(rgb(theme::palette().surface))
        .child(
            div()
                .debug_selector(|| INSIGHTS_CONTROLS_SELECTOR.to_owned())
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .children(InsightsPreset::ALL.map(|option| {
                    tab_pill(
                        text_action(
                            insights_range_id(&option.slug()),
                            option.label(),
                            true,
                            action_click(on_action, InsightsAction::Preset(option)),
                        ),
                        preset == Some(option),
                    )
                }))
                .child(muted_text(copy::INSIGHTS_CUSTOM_RANGE))
                .child(div().w(px(theme::INSIGHTS_FIELD_WIDTH_PX)).child(fields.0))
                .child(div().w(px(theme::INSIGHTS_FIELD_WIDTH_PX)).child(fields.1)),
        )
        .child(
            div()
                .ml_auto()
                .flex()
                .items_center()
                .gap_3()
                .child(meta_text(match updated {
                    Some(at) => copy::insights_updated(&at),
                    None => copy::INSIGHTS_NOT_UPDATED.to_owned(),
                }))
                .child(text_action(
                    INSIGHTS_REFRESH_ID,
                    copy::INSIGHTS_REFRESH,
                    true,
                    action_click(on_action, InsightsAction::Refresh),
                )),
        )
}

fn chart_panel(
    title: &'static str,
    selector: &'static str,
    extras: Vec<AnyElement>,
    body: impl IntoElement,
) -> AnyElement {
    panel(selector, panel_title(title, extras), Some(body.into_any_element())).into_any_element()
}

fn loading_chart(title: &'static str, selector: &'static str, note: &'static str) -> AnyElement {
    chart_panel(
        title,
        selector,
        Vec::new(),
        div()
            .debug_selector(|| INSIGHTS_SKELETON_SELECTOR.to_owned())
            .flex()
            .flex_col()
            .gap_2()
            .child(skeleton())
            .child(meta_text(note)),
    )
}

fn loading_rows(stacked: bool) -> Vec<AnyElement> {
    let stats = (0..theme::INSIGHTS_SKELETON_STATS).map(|_| {
        (
            theme::INSIGHTS_SPAN_STAT,
            panel(INSIGHTS_STATS_SELECTOR, panel_title("", Vec::new()), Some(skeleton()))
                .into_any_element(),
        )
    });
    vec![
        dashboard_row(stacked, stats.collect()).into_any_element(),
        dashboard_row(
            stacked,
            vec![(
                theme::INSIGHTS_SPAN_FULL,
                loading_chart(
                    copy::INSIGHTS_VOLUME,
                    INSIGHTS_VOLUME_SELECTOR,
                    copy::INSIGHTS_COUNTS_BUILDING,
                ),
            )],
        )
        .into_any_element(),
    ]
}

fn matches_panel(ready: &InsightsReady, label: String, on_action: &InsightsHandler) -> AnyElement {
    let more =
        ready.matches_more.then_some((copy::INSIGHTS_LOAD_MORE, InsightsAction::LoadMoreMatches));
    let body = match &ready.matches {
        Some(lines) if !lines.is_empty() => {
            commit_lines(lines, more, INSIGHTS_LOAD_MORE_ID, on_action).into_any_element()
        }
        _ => quiet_line(copy::INSIGHTS_NO_MATCHES),
    };
    chart_panel(
        copy::INSIGHTS_MATCHES,
        INSIGHTS_MATCHES_SELECTOR,
        vec![
            muted_text(label).into_any_element(),
            text_action(
                INSIGHTS_CLEAR_ID,
                copy::INSIGHTS_CLEAR_SELECTION,
                true,
                action_click(on_action, InsightsAction::ClearPick),
            )
            .into_any_element(),
        ],
        body,
    )
}

fn ready_rows(
    ready: &InsightsReady,
    grouping: ActivityGrouping,
    stacked: bool,
    on_action: &InsightsHandler,
) -> Vec<AnyElement> {
    if !ready.counts_complete {
        return loading_rows(stacked);
    }
    let largest_more =
        ready.largest_more.then_some((copy::INSIGHTS_SHOW_MORE, InsightsAction::ShowMoreLargest));
    let stats = ready
        .stats
        .iter()
        .map(|tile| {
            (
                theme::INSIGHTS_SPAN_STAT,
                stat_panel(INSIGHTS_STATS_SELECTOR, tile).into_any_element(),
            )
        })
        .collect();
    let churn = if ready.lines_complete {
        chart_panel(
            copy::INSIGHTS_CHURN,
            INSIGHTS_CHURN_SELECTOR,
            vec![
                muted_text(ready.churn_summary.clone()).into_any_element(),
                churn_legend().into_any_element(),
            ],
            bar_chart(
                &ready.volume,
                &ready.churn_axis,
                BarKind::Churn,
                INSIGHTS_CHURN_BARS_SELECTOR,
                on_action,
            ),
        )
    } else {
        loading_chart(copy::INSIGHTS_CHURN, INSIGHTS_CHURN_SELECTOR, copy::INSIGHTS_LINES_BUILDING)
    };
    let largest = if ready.lines_complete {
        let body = if ready.largest.is_empty() {
            quiet_line(copy::INSIGHTS_NO_MATCHES)
        } else {
            commit_lines(&ready.largest, largest_more, INSIGHTS_SHOW_MORE_ID, on_action)
                .into_any_element()
        };
        chart_panel(copy::INSIGHTS_LARGEST, INSIGHTS_LARGEST_SELECTOR, Vec::new(), body)
    } else {
        loading_chart(
            copy::INSIGHTS_LARGEST,
            INSIGHTS_LARGEST_SELECTOR,
            copy::INSIGHTS_LINES_BUILDING,
        )
    };
    let mut rows = vec![
        dashboard_row(stacked, stats).into_any_element(),
        dashboard_row(
            stacked,
            vec![(
                theme::INSIGHTS_SPAN_FULL,
                chart_panel(
                    copy::INSIGHTS_VOLUME,
                    INSIGHTS_VOLUME_SELECTOR,
                    vec![
                        muted_text(ready.volume_summary.clone()).into_any_element(),
                        grouping_tabs(grouping, on_action),
                    ],
                    bar_chart(
                        &ready.volume,
                        &ready.volume_axis,
                        BarKind::Volume,
                        INSIGHTS_VOLUME_BARS_SELECTOR,
                        on_action,
                    ),
                ),
            )],
        )
        .into_any_element(),
        dashboard_row(
            stacked,
            vec![
                (
                    theme::INSIGHTS_SPAN_WIDE,
                    chart_panel(
                        copy::INSIGHTS_CALENDAR,
                        INSIGHTS_CALENDAR_SELECTOR,
                        vec![heat_legend().into_any_element()],
                        heat_calendar(&ready.calendar, &ready.calendar_months, on_action),
                    ),
                ),
                (
                    theme::INSIGHTS_SPAN_NARROW,
                    chart_panel(
                        copy::INSIGHTS_PUNCH_CARD,
                        INSIGHTS_PUNCH_SELECTOR,
                        Vec::new(),
                        punch_grid(&ready.punch, PUNCH_HOURS, on_action),
                    ),
                ),
            ],
        )
        .into_any_element(),
        dashboard_row(
            stacked,
            vec![(theme::INSIGHTS_SPAN_HALF, churn), (theme::INSIGHTS_SPAN_HALF, largest)],
        )
        .into_any_element(),
    ];
    if let Some(label) = ready.selection.clone() {
        rows.push(
            dashboard_row(
                stacked,
                vec![(theme::INSIGHTS_SPAN_FULL, matches_panel(ready, label, on_action))],
            )
            .into_any_element(),
        );
    }
    rows
}

fn ci_section(sections: &InsightsSections, on_action: &InsightsHandler) -> AnyElement {
    let body = sections.ci_open.then(|| match sections.ci {
        Some(CiInsightsBody::Ready(view)) => div()
            .flex()
            .flex_col()
            .gap_3()
            .child(muted_text(view.sample.clone()))
            .child(ci_check_rows(&view.checks))
            .child(ci_trend_rows(&view.checks))
            .child(ci_slow_rows(&view.slowest))
            .into_any_element(),
        Some(CiInsightsBody::Loading) => skeleton(),
        Some(CiInsightsBody::Unavailable) | None => quiet_line(copy::INSIGHTS_CI_EMPTY),
    });
    panel(
        INSIGHTS_CI_SELECTOR,
        collapsible_title(
            INSIGHTS_CI_TOGGLE_ID,
            copy::INSIGHTS_CI_SECTION,
            sections.ci_open,
            action_click(on_action, InsightsAction::ToggleSection(InsightsSection::Ci)),
        ),
        body,
    )
    .into_any_element()
}

fn dependencies_section(sections: &InsightsSections, on_action: &InsightsHandler) -> AnyElement {
    let body = sections.dependencies_open.then(|| {
        if sections.dependencies.is_empty() {
            quiet_line(copy::INSIGHTS_DEPENDENCIES_EMPTY)
        } else {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .children(sections.dependencies.iter().map(dependency_row))
                .into_any_element()
        }
    });
    panel(
        INSIGHTS_DEPENDENCIES_SELECTOR,
        collapsible_title(
            INSIGHTS_DEPENDENCIES_TOGGLE_ID,
            copy::INSIGHTS_DEPENDENCIES_SECTION,
            sections.dependencies_open,
            action_click(on_action, InsightsAction::ToggleSection(InsightsSection::Dependencies)),
        ),
        body,
    )
    .into_any_element()
}

pub fn insights_panel(props: InsightsDashboard, on_action: &InsightsHandler) -> Div {
    let InsightsDashboard { preset, grouping, body, fields, stacked, updated, sections } = props;
    let rows = match body {
        InsightsBody::Loading => loading_rows(stacked),
        InsightsBody::Unavailable => vec![
            div()
                .debug_selector(|| INSIGHTS_NOTICE_SELECTOR.to_owned())
                .child(chart_panel(
                    copy::INSIGHTS_HEADING,
                    INSIGHTS_STATE_SELECTOR,
                    Vec::new(),
                    quiet_line(copy::INSIGHTS_UNAVAILABLE_PANEL),
                ))
                .into_any_element(),
        ],
        InsightsBody::Empty => vec![chart_panel(
            copy::INSIGHTS_ACTIVITY,
            INSIGHTS_STATE_SELECTOR,
            Vec::new(),
            empty_state(copy::INSIGHTS_EMPTY, None, INSIGHTS_NOTICE_SELECTOR),
        )],
        InsightsBody::Ready(ready) => ready_rows(ready, grouping, stacked, on_action),
    };
    div()
        .debug_selector(|| INSIGHTS_PANEL_SELECTOR.to_owned())
        .w_full()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(dashboard_bar(preset, fields, updated, on_action))
        .child(
            div()
                .id(INSIGHTS_SCROLL_ID)
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p(px(theme::INSIGHTS_PANEL_PADDING_PX))
                .flex()
                .flex_col()
                .gap(px(theme::INSIGHTS_GRID_GAP_PX))
                .children(rows)
                .child(ci_section(&sections, on_action))
                .child(dependencies_section(&sections, on_action)),
        )
}
