use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, Stateful, div, px, rgb};
use shared_types::repository_insights::ActivityGrouping;

use crate::atoms::{
    ButtonKind, IconName, action_click, button, compact_tab, meta_text, pressable, section_title,
    text_action,
};
use crate::copy;
use crate::element_ids::{
    INSIGHTS_BAR_SELECTOR, INSIGHTS_CALENDAR_SELECTOR, INSIGHTS_CHURN_BARS_SELECTOR,
    INSIGHTS_CHURN_SELECTOR, INSIGHTS_CI_SELECTOR, INSIGHTS_CI_SLOW_SELECTOR, INSIGHTS_CLEAR_ID,
    INSIGHTS_CONTROLS_SELECTOR, INSIGHTS_DEPENDENCIES_SELECTOR, INSIGHTS_LARGEST_SELECTOR,
    INSIGHTS_LOAD_MORE_ID, INSIGHTS_MATCHES_SELECTOR, INSIGHTS_NOTICE_SELECTOR,
    INSIGHTS_PANEL_SELECTOR, INSIGHTS_PUNCH_SELECTOR, INSIGHTS_REFRESH_ID, INSIGHTS_SCROLL_ID,
    INSIGHTS_SHOW_MORE_ID, INSIGHTS_STATE_SELECTOR, INSIGHTS_STATS_SELECTOR,
    INSIGHTS_VOLUME_BARS_SELECTOR, INSIGHTS_VOLUME_SELECTOR, insights_group_id, insights_range_id,
};
use crate::model::{
    CiInsightsBody, DependencyRowView, GROUPINGS, InsightsAction, InsightsBody, InsightsPreset,
    InsightsReady, PUNCH_HOURS, grouping_label, grouping_slug,
};
use crate::molecules::{
    BarKind, InsightsHandler, PanelHeader, PanelState, bar_chart, centred_empty_state,
    churn_legend, ci_check_rows, ci_slow_rows, commit_lines, dashboard_panel, dashboard_row,
    heat_calendar, heat_legend, panel, panel_title, punch_grid, stat_panel, tab_track,
};
use crate::organisms::dependency_row;
use crate::theme;

pub struct InsightsDashboard<'a> {
    pub preset: Option<InsightsPreset>,
    pub grouping: ActivityGrouping,
    pub range: String,
    pub body: &'a InsightsBody,
    pub fields: (Stateful<Div>, Stateful<Div>),
    pub stacked: bool,
    pub paired: bool,
    pub updated: Option<String>,
    pub ci: Option<&'a CiInsightsBody>,
    pub dependencies: &'a [DependencyRowView],
    pub dependencies_loading: bool,
}

struct Frame<'a> {
    dependencies_loading: bool,
    range: &'a str,
    stacked: bool,
    paired: bool,
    on_action: &'a InsightsHandler,
}

const STAT_LABELS: [&str; 4] = [
    copy::INSIGHTS_TOTAL_COMMITS,
    copy::INSIGHTS_TOTAL_ADDITIONS,
    copy::INSIGHTS_TOTAL_DELETIONS,
    copy::INSIGHTS_ACTIVE_DAYS,
];

fn segment(
    id: SharedString,
    label: &'static str,
    selected: bool,
    action: InsightsAction,
    on_action: &InsightsHandler,
) -> AnyElement {
    let selector = id.to_string();
    pressable(
        compact_tab(div().debug_selector(move || selector.clone()), selected).child(label),
        id,
        true,
        action_click(on_action, action),
    )
    .into_any_element()
}

fn grouping_tabs(grouping: ActivityGrouping, on_action: &InsightsHandler) -> AnyElement {
    tab_track(
        GROUPINGS
            .into_iter()
            .map(|option| {
                segment(
                    insights_group_id(grouping_slug(option)),
                    grouping_label(option),
                    grouping == option,
                    InsightsAction::Group(option),
                    on_action,
                )
            })
            .collect(),
    )
    .into_any_element()
}

fn range_tabs(preset: Option<InsightsPreset>, on_action: &InsightsHandler) -> Div {
    tab_track(
        InsightsPreset::ALL
            .into_iter()
            .map(|option| {
                segment(
                    insights_range_id(&option.slug()),
                    option.label(),
                    preset == Some(option),
                    InsightsAction::Preset(option),
                    on_action,
                )
            })
            .collect(),
    )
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
        .child(section_title(copy::INSIGHTS_HEADING))
        .child(
            div()
                .debug_selector(|| INSIGHTS_CONTROLS_SELECTOR.to_owned())
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(range_tabs(preset, on_action))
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
                .child(button(
                    ButtonKind::Secondary,
                    INSIGHTS_REFRESH_ID,
                    copy::INSIGHTS_REFRESH,
                    true,
                    action_click(on_action, InsightsAction::Refresh),
                )),
        )
}

fn header(frame: &Frame, title: &'static str, extras: Vec<AnyElement>) -> PanelHeader {
    PanelHeader { title, range: Some(frame.range.to_owned()), extras }
}

fn counted(ready: Option<&InsightsReady>) -> Option<&InsightsReady> {
    ready.filter(|ready| ready.counts_complete)
}

fn lined(ready: Option<&InsightsReady>) -> Option<&InsightsReady> {
    counted(ready).filter(|ready| ready.lines_complete)
}

fn gated(
    source: Option<&InsightsReady>,
    build: impl FnOnce(&InsightsReady) -> AnyElement,
) -> PanelState {
    source.map_or(PanelState::Loading, |ready| PanelState::Ready(build(ready)))
}

fn cell(span: f32, panel: Div) -> (f32, AnyElement) {
    (span, panel.into_any_element())
}

fn tiles(frame: &Frame, ready: Option<&InsightsReady>) -> Vec<AnyElement> {
    let (span, per_row) = if frame.paired {
        (theme::INSIGHTS_SPAN_HALF, theme::INSIGHTS_TILES_PER_PAIRED_ROW)
    } else {
        (theme::INSIGHTS_SPAN_STAT, STAT_LABELS.len())
    };
    let mut panels = STAT_LABELS
        .into_iter()
        .map(|label| {
            let tile = counted(ready)
                .and_then(|ready| ready.stats.iter().find(|tile| tile.label == label));
            cell(span, stat_panel(INSIGHTS_STATS_SELECTOR, label, tile, frame.range))
        })
        .peekable();
    let mut rows = Vec::new();
    while panels.peek().is_some() {
        rows.push(dashboard_row(false, panels.by_ref().take(per_row).collect()).into_any_element());
    }
    rows
}

fn volume_panel(frame: &Frame, ready: Option<&InsightsReady>, grouping: ActivityGrouping) -> Div {
    let extras = counted(ready).map_or_else(Vec::new, |ready| {
        vec![
            meta_text(ready.volume_summary.clone()).into_any_element(),
            grouping_tabs(grouping, frame.on_action),
        ]
    });
    dashboard_panel(
        INSIGHTS_VOLUME_SELECTOR,
        header(frame, copy::INSIGHTS_VOLUME, extras),
        gated(counted(ready), |ready| {
            bar_chart(
                &ready.volume,
                &ready.volume_axis,
                BarKind::Volume,
                INSIGHTS_VOLUME_BARS_SELECTOR,
                frame.on_action,
            )
            .into_any_element()
        }),
    )
}

fn churn_panel(frame: &Frame, ready: Option<&InsightsReady>) -> Div {
    let extras = lined(ready).map_or_else(Vec::new, |ready| {
        vec![
            meta_text(ready.churn_summary.clone()).into_any_element(),
            churn_legend().into_any_element(),
        ]
    });
    dashboard_panel(
        INSIGHTS_CHURN_SELECTOR,
        header(frame, copy::INSIGHTS_CHURN, extras),
        gated(lined(ready), |ready| {
            bar_chart(
                &ready.volume,
                &ready.churn_axis,
                BarKind::Churn,
                INSIGHTS_CHURN_BARS_SELECTOR,
                frame.on_action,
            )
            .into_any_element()
        }),
    )
}

fn ci_panel(
    frame: &Frame,
    ci: Option<&CiInsightsBody>,
    selector: &'static str,
    title: &'static str,
    table: impl FnOnce(&crate::model::CiReadyView) -> Option<AnyElement>,
) -> Div {
    let (extras, state) = match ci {
        Some(CiInsightsBody::Ready(view)) => (
            vec![meta_text(view.sample.clone()).into_any_element()],
            table(view).map_or(PanelState::Empty(copy::INSIGHTS_CI_EMPTY), PanelState::Ready),
        ),
        Some(CiInsightsBody::Loading) => (Vec::new(), PanelState::Loading),
        Some(CiInsightsBody::Unavailable) | None => {
            (Vec::new(), PanelState::Empty(copy::INSIGHTS_CI_EMPTY))
        }
    };
    dashboard_panel(selector, header(frame, title, extras), state)
}

fn ci_checks_panel(frame: &Frame, ci: Option<&CiInsightsBody>) -> Div {
    ci_panel(frame, ci, INSIGHTS_CI_SELECTOR, copy::INSIGHTS_CI_CHECKS, |view| {
        (!view.checks.is_empty()).then(|| ci_check_rows(&view.checks).into_any_element())
    })
}

fn ci_compact_panel() -> Div {
    panel(
        INSIGHTS_CI_SELECTOR,
        panel_title(
            copy::INSIGHTS_CI_CHECKS,
            vec![meta_text(copy::INSIGHTS_CI_EMPTY).into_any_element()],
        ),
        None,
    )
}

fn ci_slowest_panel(frame: &Frame, ci: Option<&CiInsightsBody>) -> Div {
    ci_panel(frame, ci, INSIGHTS_CI_SLOW_SELECTOR, copy::INSIGHTS_CI_SLOWEST, |view| {
        (!view.slowest.is_empty()).then(|| ci_slow_rows(&view.slowest).into_any_element())
    })
}

fn calendar_panel(frame: &Frame, ready: Option<&InsightsReady>) -> Div {
    dashboard_panel(
        INSIGHTS_CALENDAR_SELECTOR,
        header(frame, copy::INSIGHTS_CALENDAR, vec![heat_legend().into_any_element()]),
        gated(counted(ready), |ready| {
            heat_calendar(&ready.calendar, &ready.calendar_months, frame.on_action)
                .into_any_element()
        }),
    )
}

fn punch_panel(frame: &Frame, ready: Option<&InsightsReady>) -> Div {
    dashboard_panel(
        INSIGHTS_PUNCH_SELECTOR,
        header(frame, copy::INSIGHTS_PUNCH_CARD, Vec::new()),
        gated(counted(ready), |ready| {
            punch_grid(&ready.punch, PUNCH_HOURS, frame.on_action).into_any_element()
        }),
    )
}

fn largest_panel(frame: &Frame, ready: Option<&InsightsReady>) -> Div {
    dashboard_panel(
        INSIGHTS_LARGEST_SELECTOR,
        header(frame, copy::INSIGHTS_LARGEST, Vec::new()),
        match lined(ready) {
            Some(ready) if ready.largest.is_empty() => PanelState::Empty(copy::INSIGHTS_NO_MATCHES),
            source => gated(source, |ready| {
                let more = ready
                    .largest_more
                    .then_some((copy::INSIGHTS_SHOW_MORE, InsightsAction::ShowMoreLargest));
                commit_lines(&ready.largest, more, INSIGHTS_SHOW_MORE_ID, frame.on_action)
                    .into_any_element()
            }),
        },
    )
}

fn dependencies_panel(frame: &Frame, rows: &[DependencyRowView]) -> Div {
    let extras = vec![meta_text(rows.len().to_string()).into_any_element()];
    let state = if rows.is_empty() && frame.dependencies_loading {
        PanelState::Loading
    } else if rows.is_empty() {
        PanelState::Empty(copy::INSIGHTS_DEPENDENCIES_EMPTY)
    } else {
        PanelState::Ready(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .children(rows.iter().take(theme::INSIGHTS_DEPENDENCY_ROWS).map(dependency_row))
                .children((rows.len() > theme::INSIGHTS_DEPENDENCY_ROWS).then(|| {
                    meta_text(copy::insights_more_rows(
                        rows.len() - theme::INSIGHTS_DEPENDENCY_ROWS,
                    ))
                }))
                .into_any_element(),
        )
    };
    dashboard_panel(
        INSIGHTS_DEPENDENCIES_SELECTOR,
        header(frame, copy::INSIGHTS_DEPENDENCIES_SECTION, extras),
        state,
    )
}

fn matches_panel(frame: &Frame, ready: &InsightsReady, label: String) -> Div {
    let more =
        ready.matches_more.then_some((copy::INSIGHTS_LOAD_MORE, InsightsAction::LoadMoreMatches));
    let state = match &ready.matches {
        Some(lines) if !lines.is_empty() => PanelState::Ready(
            commit_lines(lines, more, INSIGHTS_LOAD_MORE_ID, frame.on_action).into_any_element(),
        ),
        _ => PanelState::Empty(copy::INSIGHTS_NO_MATCHES),
    };
    dashboard_panel(
        INSIGHTS_MATCHES_SELECTOR,
        PanelHeader {
            title: copy::INSIGHTS_MATCHES,
            range: Some(label),
            extras: vec![
                text_action(
                    INSIGHTS_CLEAR_ID,
                    copy::INSIGHTS_CLEAR_SELECTION,
                    true,
                    action_click(frame.on_action, InsightsAction::ClearPick),
                )
                .into_any_element(),
            ],
        },
        state,
    )
}

fn grid_rows(
    frame: &Frame,
    ready: Option<&InsightsReady>,
    grouping: ActivityGrouping,
    ci: Option<&CiInsightsBody>,
    dependencies: &[DependencyRowView],
) -> Vec<AnyElement> {
    let half = theme::INSIGHTS_SPAN_HALF;
    let row = |items| dashboard_row(frame.stacked, items).into_any_element();
    let mut rows = tiles(frame, ready);
    rows.push(row(vec![
        cell(half, volume_panel(frame, ready, grouping)),
        cell(half, churn_panel(frame, ready)),
    ]));
    if let Some((ready, label)) =
        ready.and_then(|ready| ready.selection.clone().map(|l| (ready, l)))
    {
        rows.push(row(vec![cell(theme::INSIGHTS_SPAN_FULL, matches_panel(frame, ready, label))]));
    }
    rows.push(row(match ci {
        Some(CiInsightsBody::Ready(_) | CiInsightsBody::Loading) => {
            vec![cell(half, ci_checks_panel(frame, ci)), cell(half, ci_slowest_panel(frame, ci))]
        }
        Some(CiInsightsBody::Unavailable) | None => {
            vec![cell(theme::INSIGHTS_SPAN_FULL, ci_compact_panel())]
        }
    }));
    rows.push(row(vec![
        cell(theme::INSIGHTS_SPAN_WIDE, calendar_panel(frame, ready)),
        cell(theme::INSIGHTS_SPAN_NARROW, punch_panel(frame, ready)),
    ]));
    rows.push(row(vec![
        cell(half, largest_panel(frame, ready)),
        cell(half, dependencies_panel(frame, dependencies)),
    ]));
    rows
}

fn notice(name: IconName, title: &'static str, detail: &'static str) -> Vec<AnyElement> {
    vec![
        div()
            .debug_selector(|| INSIGHTS_NOTICE_SELECTOR.to_owned())
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .child(centred_empty_state(name, title, detail, INSIGHTS_STATE_SELECTOR))
            .into_any_element(),
    ]
}

pub fn insights_panel(props: InsightsDashboard, on_action: &InsightsHandler) -> Div {
    let InsightsDashboard {
        preset,
        grouping,
        range,
        body,
        fields,
        stacked,
        paired,
        updated,
        ci,
        dependencies,
        dependencies_loading,
    } = props;
    let frame = Frame { dependencies_loading, range: &range, stacked, paired, on_action };
    let rows = match body {
        InsightsBody::Loading => grid_rows(&frame, None, grouping, ci, dependencies),
        InsightsBody::Unavailable => notice(
            IconName::Info,
            copy::INSIGHTS_UNAVAILABLE_PANEL,
            copy::INSIGHTS_UNAVAILABLE_DETAIL,
        ),
        InsightsBody::Empty => {
            notice(IconName::ScanSearch, copy::INSIGHTS_EMPTY, copy::INSIGHTS_EMPTY_DETAIL)
        }
        InsightsBody::Ready(ready) => {
            grid_rows(&frame, Some(ready.as_ref()), grouping, ci, dependencies)
        }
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
                .children(rows),
        )
}
