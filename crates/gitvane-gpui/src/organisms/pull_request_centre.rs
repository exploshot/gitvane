use gitvane_core::dashboard_pull_requests::DashboardPullRequestFilter;
use gpui::prelude::*;
use gpui::{AnyElement, App, Div, Entity, MouseDownEvent, ScrollHandle, Window, div, px, rgb};
use gpui_component::input::InputState;

use crate::atoms::{
    ButtonKind, ClickHandler, button, count_badge, input_field, muted_text, press, press_if,
    secondary_button, section_title,
};
use crate::copy;
use crate::element_ids::{
    PR_EMPTY_SELECTOR, PR_FILTERS_ID, PR_HIDDEN_COUNT_SELECTOR, PR_MULTIPLAN_SCROLL_ID,
    PR_PLAN_STACK_ID, PR_SEARCH_ID, PR_SHOW_ALL_ID, PR_SYNC_ACTION_ID, pull_request_filter_chip_id,
    pull_request_filter_id,
};
use crate::model::{
    FilterChipTarget, PullRequestCardState, PullRequestCardView, PullRequestRowView, filter_label,
};
use crate::molecules::{
    ChipFlags, DropdownAlign, Segment, dropdown_host, empty_state, filter_chip, segmented_control,
};
use crate::organisms::{BrowserGroup, pull_request_browser};
use crate::theme;
use gpui_base::{h_flex, v_flex};

const FILTER_POPOVER_WIDTH_PX: f32 = 520.0;

pub type DismissHandler = Box<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>;

pub struct PullRequestCentreHandlers<'a> {
    pub on_filter: &'a dyn Fn(DashboardPullRequestFilter) -> ClickHandler,
    pub on_sync: ClickHandler,
    pub on_plan_stack: ClickHandler,
    pub on_filters: ClickHandler,
    pub on_dismiss_filters: DismissHandler,
    pub on_chip: &'a dyn Fn(FilterChipTarget) -> ClickHandler,
    pub filters_panel: Option<AnyElement>,
    pub on_row: &'a dyn Fn(&PullRequestRowView) -> ClickHandler,
    pub query: &'a str,
    pub search: &'a Entity<InputState>,
    pub selected: Option<&'a str>,
    pub scroll: &'a ScrollHandle,
    pub multiplan_body: Option<AnyElement>,
}

struct ListInputs<'a> {
    query: &'a str,
    selected: Option<&'a str>,
    scroll: &'a ScrollHandle,
}

fn chips(view: &PullRequestCardView, on_chip: &dyn Fn(FilterChipTarget) -> ClickHandler) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .children(view.chips.iter().enumerate().map(|(index, chip)| {
            let handler = on_chip(chip.target);
            filter_chip(
                pull_request_filter_chip_id(index),
                &chip.label,
                ChipFlags::default(),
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
        return empty_state(copy::REPO_PR_NO_MATCH, None, PR_EMPTY_SELECTOR).into_any_element();
    }
    if view.filter != DashboardPullRequestFilter::All {
        return empty_state(copy::PR_FILTER_EMPTY, None, PR_EMPTY_SELECTOR)
            .child(secondary_button(
                PR_SHOW_ALL_ID,
                copy::PR_SHOW_ALL,
                on_filter(DashboardPullRequestFilter::All),
            ))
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
) -> Div {
    v_flex()
        .flex_1()
        .min_h_0()
        .gap_3()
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
    let trigger = h_flex()
        .gap_1()
        .child(secondary_button(PR_FILTERS_ID, copy::PR_NAV_FILTERS, move |event, window, cx| {
            on_filters(event, window, cx)
        }))
        .children((active > 0).then(|| count_badge(active.to_string())));
    dropdown_host(
        PR_FILTERS_ID,
        trigger,
        panel,
        FILTER_POPOVER_WIDTH_PX,
        DropdownAlign::End,
        on_dismiss,
    )
}

struct Toolbar<'a> {
    title: Div,
    segments: Div,
    search: &'a Entity<InputState>,
    syncing: bool,
    on_sync: ClickHandler,
    on_plan_stack: ClickHandler,
    filters: Div,
}

fn toolbar(inputs: Toolbar<'_>) -> Div {
    let Toolbar { title, segments, search, syncing, on_sync, on_plan_stack, filters } = inputs;
    h_flex()
        .gap_2()
        .child(title)
        .child(div().flex_1())
        .child(segments)
        .child(div().id(PR_SEARCH_ID).w(px(theme::PR_SEARCH_WIDTH_PX)).child(input_field(search)))
        .child(filters)
        .child(button(
            ButtonKind::Secondary,
            PR_PLAN_STACK_ID,
            copy::STACK_ACTION_PLAN,
            press(move |event, window, cx| on_plan_stack(event, window, cx)),
        ))
        .child(button(
            ButtonKind::Secondary,
            PR_SYNC_ACTION_ID,
            if syncing { copy::PR_SYNCING } else { copy::PR_REFRESH },
            press_if(!syncing, move |event, window, cx| on_sync(event, window, cx)),
        ))
}

fn title(view: Option<&PullRequestCardView>) -> Div {
    h_flex()
        .gap_2()
        .child(section_title(copy::PR_CARD_TITLE))
        .children(view.map(|view| count_badge(view.counts.of(view.filter).to_string())))
}

fn state_segments(
    view: Option<&PullRequestCardView>,
    on_filter: &dyn Fn(DashboardPullRequestFilter) -> ClickHandler,
) -> Div {
    segmented_control(
        DashboardPullRequestFilter::ORDERED
            .into_iter()
            .map(|filter| Segment {
                id: pull_request_filter_id(filter),
                label: filter_label(filter).into(),
                active: view.is_some_and(|view| view.filter == filter),
                focus: None,
                on_click: Some(on_filter(filter)),
            })
            .collect(),
    )
}

pub fn pull_request_centre(
    state: &PullRequestCardState,
    syncing: bool,
    handlers: PullRequestCentreHandlers<'_>,
) -> Option<Div> {
    let PullRequestCentreHandlers {
        on_filter,
        on_sync,
        on_plan_stack,
        on_filters,
        on_dismiss_filters,
        on_chip,
        filters_panel,
        on_row,
        query,
        search,
        selected,
        scroll,
        multiplan_body,
    } = handlers;
    let card = match state {
        PullRequestCardState::Ready(view) => Some(view),
        _ => None,
    };
    let (body, active) = match state {
        PullRequestCardState::Hidden => return None,
        PullRequestCardState::Loading | PullRequestCardState::Unavailable => (div(), 0),
        PullRequestCardState::Ready(view) => {
            let inputs = ListInputs { query, selected, scroll };
            (ready(view, &inputs, on_filter, on_chip, on_row), view.chips.len())
        }
    };
    let frame = v_flex()
        .flex_1()
        .min_h_0()
        .gap_2()
        .p_4()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::palette().border))
        .bg(rgb(theme::palette().surface));
    Some(match multiplan_body {
        Some(multiplan) => frame.child(
            div()
                .id(PR_MULTIPLAN_SCROLL_ID)
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(multiplan),
        ),
        None => frame
            .child(toolbar(Toolbar {
                title: title(card),
                segments: state_segments(card, on_filter),
                search,
                syncing,
                on_sync,
                on_plan_stack,
                filters: filters_control(active, on_filters, filters_panel, on_dismiss_filters),
            }))
            .child(body),
    })
}
