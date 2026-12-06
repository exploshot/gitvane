use gitvane_core::dashboard_pull_requests::DashboardPullRequestFilter;
use gpui::prelude::*;
use gpui::{AnyElement, Div, Entity, ScrollHandle, SharedString, div, rgb};
use gpui_component::input::InputState;

use crate::atoms::{
    ButtonKind, ClickHandler, button, input_field, muted_text, press_if, secondary_button,
};
use crate::copy;
use crate::element_ids::{
    PR_EMPTY_SELECTOR, PR_FILTERS_ID, PR_HEADER_SCOPE_ID, PR_HIDDEN_COUNT_SELECTOR,
    PR_MULTIPLAN_SCROLL_ID, PR_PLAN_STACK_ID, PR_SEARCH_ID, PR_SHOW_ALL_ID, PR_SYNC_ACTION_ID,
    pull_request_filter_chip_id, pull_request_filter_id,
};
use crate::model::{
    FilterChipTarget, PullRequestCardState, PullRequestCardView, PullRequestHeaderMenu,
    PullRequestRowView, filter_label,
};
use crate::molecules::{
    ChipFlags, DropdownAlign, OverflowItem, SwitcherChoice, SwitcherPanel, choice_row, empty_state,
    filter_chip, switcher_panel,
};
use crate::organisms::{
    BrowserGroup, DismissHandler, HeaderDropdown, HeaderOverflow, PullRequestHeader,
    pull_request_browser, pull_request_header,
};
use crate::theme;
use gpui_base::v_flex;

pub struct PullRequestCentreHandlers<'a> {
    pub on_filter: &'a dyn Fn(DashboardPullRequestFilter) -> ClickHandler,
    pub on_sync: ClickHandler,
    pub on_plan_stack: ClickHandler,
    pub on_filters: ClickHandler,
    pub on_dismiss_filters: DismissHandler,
    pub on_menu: &'a dyn Fn(PullRequestHeaderMenu) -> ClickHandler,
    pub on_dismiss_menu: &'a dyn Fn() -> DismissHandler,
    pub menu: Option<PullRequestHeaderMenu>,
    pub on_chip: &'a dyn Fn(FilterChipTarget) -> ClickHandler,
    pub filters_panel: Option<AnyElement>,
    pub on_row: &'a dyn Fn(&PullRequestRowView) -> ClickHandler,
    pub query: &'a str,
    pub search: &'a Entity<InputState>,
    pub selected: Option<&'a str>,
    pub scroll: &'a ScrollHandle,
    pub multiplan_body: Option<AnyElement>,
}

struct HeaderParts<'a> {
    on_filter: &'a dyn Fn(DashboardPullRequestFilter) -> ClickHandler,
    on_sync: ClickHandler,
    on_plan_stack: ClickHandler,
    on_filters: ClickHandler,
    on_dismiss_filters: DismissHandler,
    filters_panel: Option<AnyElement>,
    on_menu: &'a dyn Fn(PullRequestHeaderMenu) -> ClickHandler,
    on_dismiss_menu: &'a dyn Fn() -> DismissHandler,
    menu: Option<PullRequestHeaderMenu>,
    search: &'a Entity<InputState>,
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

fn scope_panel(
    view: Option<&PullRequestCardView>,
    on_filter: &dyn Fn(DashboardPullRequestFilter) -> ClickHandler,
) -> SwitcherPanel {
    SwitcherPanel {
        title: copy::PR_HEADER_SCOPE_TITLE,
        search: None,
        rows: DashboardPullRequestFilter::ORDERED
            .into_iter()
            .map(|filter| {
                let label = SharedString::from(filter_label(filter));
                choice_row(SwitcherChoice {
                    id: pull_request_filter_id(filter),
                    leading: None,
                    title: label.clone(),
                    detail: None,
                    tooltip: label,
                    meta: view.map(|view| SharedString::from(view.counts.of(filter).to_string())),
                    highlighted: view.is_some_and(|view| view.filter == filter),
                    on_click: on_filter(filter),
                })
            })
            .collect(),
        empty: copy::PR_FACET_EMPTY,
        footer: Vec::new(),
    }
}

fn header(
    card: Option<&PullRequestCardView>,
    syncing: bool,
    active: usize,
    parts: HeaderParts<'_>,
) -> Div {
    let HeaderParts {
        on_filter,
        on_sync,
        on_plan_stack,
        on_filters,
        on_dismiss_filters,
        filters_panel,
        on_menu,
        on_dismiss_menu,
        menu,
        search,
    } = parts;
    pull_request_header(PullRequestHeader {
        title: copy::PR_CARD_TITLE,
        count: card.map(|view| view.counts.of(view.filter)),
        search: div().id(PR_SEARCH_ID).child(input_field(search)).into_any_element(),
        sync: button(
            ButtonKind::Secondary,
            PR_SYNC_ACTION_ID,
            if syncing { copy::PR_SYNCING } else { copy::PR_REFRESH },
            press_if(!syncing, move |event, window, cx| on_sync(event, window, cx)),
        )
        .into_any_element(),
        overflow: HeaderOverflow {
            items: vec![OverflowItem {
                id: SharedString::from(PR_PLAN_STACK_ID),
                label: SharedString::from(copy::STACK_ACTION_PLAN),
                selected: None,
                on_click: on_plan_stack,
            }],
            open: menu == Some(PullRequestHeaderMenu::Overflow),
            on_toggle: on_menu(PullRequestHeaderMenu::Overflow),
            on_dismiss: on_dismiss_menu(),
        },
        scope: HeaderDropdown {
            id: PR_HEADER_SCOPE_ID,
            label: SharedString::from(
                card.map_or(copy::PR_CARD_TITLE, |view| filter_label(view.filter)),
            ),
            badge: None,
            align: DropdownAlign::Start,
            width_px: theme::MENU_WIDTH_PX,
            panel: (menu == Some(PullRequestHeaderMenu::Scope))
                .then(|| scope_panel(card, on_filter)),
            on_toggle: on_menu(PullRequestHeaderMenu::Scope),
            on_dismiss: on_dismiss_menu(),
        },
        states: None,
        filters: HeaderDropdown {
            id: PR_FILTERS_ID,
            label: SharedString::from(copy::PR_NAV_FILTERS),
            badge: Some(active),
            align: DropdownAlign::Start,
            width_px: theme::PR_FILTER_POPOVER_WIDTH_PX,
            panel: filters_panel,
            on_toggle: on_filters,
            on_dismiss: on_dismiss_filters,
        },
        sort: None,
    })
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
        on_menu,
        on_dismiss_menu,
        menu,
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
            .child(header(
                card,
                syncing,
                active,
                HeaderParts {
                    on_filter,
                    on_sync,
                    on_plan_stack,
                    on_filters,
                    on_dismiss_filters,
                    filters_panel,
                    on_menu,
                    on_dismiss_menu,
                    menu,
                    search,
                },
            ))
            .child(body),
    })
}
