use gitvane_core::dashboard_pull_requests::{
    DashboardPullRequestCounts, DashboardPullRequestFilter,
};
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, MouseDownEvent, Window, div, rgb};

use crate::atoms::ClickHandler;
use crate::atoms::{action_button, count_badge, muted_text, section_title};
use crate::copy;
use crate::element_ids::{
    MULTIPLAN_TAB_ID, PR_CARD_SELECTOR, PR_FILTERS_ID, PR_HIDDEN_COUNT_SELECTOR, PR_SHOW_ALL_ID,
    PR_SYNC_ACTION_ID, pull_request_filter_chip_id, pull_request_filter_id,
    pull_request_filter_selector,
};
use crate::model::{
    FilterChipTarget, PullRequestCardState, PullRequestCardView, PullRequestGroupView,
    PullRequestRowView, filter_label,
};
use crate::molecules::{DropdownAlign, dropdown_host, pull_request_row};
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
    pub multiplan: MultiplanSlot,
}

fn group(
    group: &PullRequestGroupView,
    on_row: &dyn Fn(&PullRequestRowView) -> ClickHandler,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(section_title(group.heading))
        .children(group.shows_empty_line.then(|| muted_text(copy::PR_GROUP_EMPTY)))
        .children(group.rows.iter().map(|row| {
            let handler = on_row(row);
            pull_request_row(row, true, row.web_url.is_some(), false, move |event, window, cx| {
                handler(event, window, cx)
            })
        }))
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

fn ready(
    view: &PullRequestCardView,
    on_filter: &dyn Fn(DashboardPullRequestFilter) -> ClickHandler,
    on_chip: &dyn Fn(FilterChipTarget) -> ClickHandler,
    on_row: &dyn Fn(&PullRequestRowView) -> ClickHandler,
    slot: MultiplanSlot,
) -> Div {
    let filtered_empty = view.filter != DashboardPullRequestFilter::All
        && view.groups.iter().all(|group| group.rows.is_empty());
    let tabs = filter_tabs(
        (!slot.selected).then_some(view.filter),
        view.counts,
        on_filter,
        slot.on_select,
        slot.selected,
    );
    let frame = div().flex().flex_col().gap_3().child(tabs);
    if let Some(body) = slot.body {
        return frame.child(body);
    }
    frame
        .children((!view.chips.is_empty()).then(|| chips(view, on_chip)))
        .children(view.team_lines.iter().map(muted_text))
        .children(view.groups.iter().map(|view| group(view, on_row)))
        .children(filtered_empty.then(|| {
            action_button(
                PR_SHOW_ALL_ID,
                copy::PR_SHOW_ALL,
                true,
                on_filter(DashboardPullRequestFilter::All),
            )
        }))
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
            ready(view, handlers.on_filter, handlers.on_chip, handlers.on_row, slot)
        }
    };
    let active = match state {
        PullRequestCardState::Ready(view) => view.chips.len(),
        _ => 0,
    };
    let on_sync = handlers.on_sync;
    Some(
        div()
            .debug_selector(|| PR_CARD_SELECTOR.to_owned())
            .flex()
            .flex_col()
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
