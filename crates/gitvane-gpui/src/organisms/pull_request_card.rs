use gitvane_core::dashboard_pull_requests::{
    DashboardPullRequestCounts, DashboardPullRequestFilter,
};
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, MouseDownEvent, ScrollHandle, Window, div, px, rgb};

use crate::atoms::{
    ClickHandler, action_button, count_badge, muted_text, search_field, section_title,
};
use crate::copy;
use crate::element_ids::{
    MULTIPLAN_TAB_ID, PR_EMPTY_SELECTOR, PR_FILTERS_ID, PR_HIDDEN_COUNT_SELECTOR,
    PR_MULTIPLAN_SCROLL_ID, PR_SEARCH_ID, PR_SHOW_ALL_ID, PR_SYNC_ACTION_ID,
    pull_request_filter_chip_id, pull_request_filter_id, pull_request_filter_selector,
};
use crate::model::{
    FilterChipTarget, PullRequestCardState, PullRequestCardView, PullRequestRowView, filter_label,
};
use crate::molecules::{DropdownAlign, dropdown_host, empty_state};
use crate::organisms::{BrowserGroup, pull_request_browser};
use crate::theme;

const FILTER_POPOVER_WIDTH_PX: f32 = 520.0;

pub type DismissHandler = Box<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>;

pub struct MultiplanSlot {
    pub on_select: ClickHandler,
    pub selected: bool,
    pub body: Option<AnyElement>,
}

pub struct PullRequestCardHandlers<'a> {
    pub on_filter: &'a dyn Fn(DashboardPullRequestFilter) -> ClickHandler,
    pub on_sync: ClickHandler,
    pub on_filters: ClickHandler,
    pub on_dismiss_filters: DismissHandler,
    pub on_chip: &'a dyn Fn(FilterChipTarget) -> ClickHandler,
    pub filters_panel: Option<AnyElement>,
    pub on_row: &'a dyn Fn(&PullRequestRowView) -> ClickHandler,
    pub on_search: ClickHandler,
    pub query: &'a str,
    pub search_focused: bool,
    pub selected: Option<&'a str>,
    pub scroll: &'a ScrollHandle,
    pub multiplan: MultiplanSlot,
}

struct ListInputs<'a> {
    query: &'a str,
    selected: Option<&'a str>,
    scroll: &'a ScrollHandle,
}

fn filter_tabs(
    active: Option<DashboardPullRequestFilter>,
    counts: DashboardPullRequestCounts,
    on_filter: &dyn Fn(DashboardPullRequestFilter) -> ClickHandler,
    on_multiplan: ClickHandler,
    multiplan_selected: bool,
) -> Div {
    div()
        .flex()
        .gap_2()
        .children(DashboardPullRequestFilter::ORDERED.into_iter().map(|filter| {
            let selector = pull_request_filter_selector(filter);
            let handler = on_filter(filter);
            div()
                .debug_selector(move || selector)
                .flex()
                .items_center()
                .gap_1()
                .child(action_button(
                    pull_request_filter_id(filter),
                    filter_label(filter),
                    Some(filter) != active,
                    move |event, window, cx| handler(event, window, cx),
                ))
                .child(count_badge(counts.of(filter).to_string()))
        }))
        .child(action_button(
            MULTIPLAN_TAB_ID,
            copy::MULTIPLAN_TAB,
            !multiplan_selected,
            move |event, window, cx| on_multiplan(event, window, cx),
        ))
}

fn chips(view: &PullRequestCardView, on_chip: &dyn Fn(FilterChipTarget) -> ClickHandler) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .children(view.chips.iter().enumerate().map(|(index, chip)| {
            let handler = on_chip(chip.target);
            action_button(
                pull_request_filter_chip_id(index),
                copy::pr_filter_chip(&chip.label),
                true,
                move |event, window, cx| handler(event, window, cx),
            )
        }))
        .children(view.hidden.filter(|count| *count > 0).map(|count| {
            div()
                .debug_selector(|| PR_HIDDEN_COUNT_SELECTOR.to_owned())
                .child(muted_text(copy::pr_hidden_by_filter(count)))
        }))
}

fn list(
    view: &PullRequestCardView,
    inputs: &ListInputs<'_>,
    on_filter: &dyn Fn(DashboardPullRequestFilter) -> ClickHandler,
    on_row: &dyn Fn(&PullRequestRowView) -> ClickHandler,
) -> AnyElement {
    let groups: Vec<BrowserGroup<'_>> = view
        .groups
        .iter()
        .map(|group| BrowserGroup {
            caption: Some(group.heading),
            rows: group.rows.iter().filter(|row| row.matches(inputs.query)).collect(),
        })
        .filter(|group| !group.rows.is_empty())
        .collect();
    if !groups.is_empty() {
        return pull_request_browser(&groups, inputs.selected, true, inputs.scroll, on_row)
            .into_any_element();
    }
    if !inputs.query.is_empty() {
        return empty_state(copy::PR_SEARCH_EMPTY, None, PR_EMPTY_SELECTOR).into_any_element();
    }
    if view.filter != DashboardPullRequestFilter::All {
        return action_button(
            PR_SHOW_ALL_ID,
            copy::PR_SHOW_ALL,
            true,
            on_filter(DashboardPullRequestFilter::All),
        )
        .into_any_element();
    }
    empty_state(copy::PR_VIEW_EMPTY, Some(copy::PR_VIEW_EMPTY_DETAIL), PR_EMPTY_SELECTOR)
        .into_any_element()
}

fn ready(
    view: &PullRequestCardView,
    inputs: &ListInputs<'_>,
    on_filter: &dyn Fn(DashboardPullRequestFilter) -> ClickHandler,
    on_chip: &dyn Fn(FilterChipTarget) -> ClickHandler,
    on_row: &dyn Fn(&PullRequestRowView) -> ClickHandler,
    slot: MultiplanSlot,
) -> Div {
    let tabs = filter_tabs(
        (!slot.selected).then_some(view.filter),
        view.counts,
        on_filter,
        slot.on_select,
        slot.selected,
    );
    let frame = div().flex().flex_col().flex_1().min_h_0().gap_3().child(tabs);
    if let Some(body) = slot.body {
        return frame.child(
            div().id(PR_MULTIPLAN_SCROLL_ID).flex_1().min_h_0().overflow_y_scroll().child(body),
        );
    }
    frame
        .children((!view.chips.is_empty()).then(|| chips(view, on_chip)))
        .children(view.team_lines.iter().map(muted_text))
        .child(list(view, inputs, on_filter, on_row))
}

fn filters_control(
    active: usize,
    on_filters: ClickHandler,
    panel: Option<AnyElement>,
    on_dismiss: DismissHandler,
) -> Div {
    let trigger = div()
        .flex()
        .items_center()
        .gap_1()
        .child(action_button(PR_FILTERS_ID, copy::PR_FILTERS, true, move |event, window, cx| {
            on_filters(event, window, cx)
        }))
        .children((active > 0).then(|| count_badge(active.to_string())));
    dropdown_host(trigger, panel, FILTER_POPOVER_WIDTH_PX, DropdownAlign::End, on_dismiss)
}

pub fn pull_request_card(
    state: &PullRequestCardState,
    syncing: bool,
    handlers: PullRequestCardHandlers<'_>,
) -> Option<Div> {
    let slot = handlers.multiplan;
    let body = match state {
        PullRequestCardState::Hidden => return None,
        PullRequestCardState::Loading | PullRequestCardState::Unavailable => div(),
        PullRequestCardState::Ready(view) => {
            let inputs = ListInputs {
                query: handlers.query,
                selected: handlers.selected,
                scroll: handlers.scroll,
            };
            ready(view, &inputs, handlers.on_filter, handlers.on_chip, handlers.on_row, slot)
        }
    };
    let active = match state {
        PullRequestCardState::Ready(view) => view.chips.len(),
        _ => 0,
    };
    let on_sync = handlers.on_sync;
    Some(
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_2()
            .p_4()
            .rounded_md()
            .border_1()
            .border_color(rgb(theme::palette().border))
            .bg(rgb(theme::palette().surface))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section_title(copy::PR_CARD_TITLE))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                search_field(
                                    PR_SEARCH_ID,
                                    handlers.query,
                                    copy::PR_SEARCH_PLACEHOLDER,
                                    handlers.search_focused,
                                )
                                .w(px(theme::PR_SEARCH_WIDTH_PX))
                                .on_click(handlers.on_search),
                            )
                            .child(filters_control(
                                active,
                                handlers.on_filters,
                                handlers.filters_panel,
                                handlers.on_dismiss_filters,
                            ))
                            .child(action_button(
                                PR_SYNC_ACTION_ID,
                                if syncing { copy::PR_SYNCING } else { copy::PR_REFRESH },
                                !syncing,
                                move |event, window, cx| on_sync(event, window, cx),
                            )),
                    ),
            )
            .child(body),
    )
}
