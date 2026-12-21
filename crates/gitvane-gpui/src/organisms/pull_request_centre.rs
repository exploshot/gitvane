use gitvane_core::dashboard_pull_requests::DashboardPullRequestFilter;
use gpui::prelude::*;
use gpui::{AnyElement, Div, Entity, ScrollHandle, SharedString, div, rgb};
use gpui_component::input::InputState;

use crate::atoms::{
    ButtonKind, ClickHandler, action_click, button, input_field, muted_text, press_if,
    scrollbar_frame, secondary_button,
};
use crate::copy;
use crate::element_ids::{
    PR_DEFERRED_TOGGLE_ID, PR_EMPTY_SELECTOR, PR_FILTERS_ID, PR_HEADER_SAVE_VIEW_ID,
    PR_HEADER_SORT_ID, PR_HIDDEN_COUNT_SELECTOR, PR_MULTIPLAN_CONTENT_ID, PR_MULTIPLAN_SCROLL_ID,
    PR_PLAN_STACK_ID, PR_SEARCH_ID, PR_SHOW_ALL_ID, PR_SYNC_ACTION_ID, pull_request_filter_chip_id,
    pull_request_filter_id, pull_request_sort_option_id,
};
use crate::model::{
    PrFacet, PrListQuery, PrListSort, PullRequestCardState, PullRequestCardView,
    PullRequestRowView, PullRequestStateFilter, RepositoryOfflineMarks, SavedAction, filter_label,
};
use crate::molecules::{
    DropdownAlign, FacetOptionItem, OverflowItem, SwitcherPanel, empty_state, facet_option_row,
    filter_chip, switcher_panel,
};
use crate::organisms::repository_pull_request_header::states;
use crate::organisms::{
    BrowserGroup, HeaderDropdown, HeaderOverflow, HeaderScope, MenuActions, PullRequestHeader,
    SavedHandler, ScopeRow, pull_request_browser, pull_request_header,
};
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

pub struct PullRequestCentreHandlers<'a> {
    pub on_action: &'a SavedHandler,
    pub on_sync: ClickHandler,
    pub on_plan_stack: ClickHandler,
    pub menu: Option<PrFacet>,
    pub sort: PrListSort,
    pub filters_panel: Option<AnyElement>,
    pub on_row: &'a dyn Fn(&PullRequestRowView) -> ClickHandler,
    pub query: &'a str,
    pub search: &'a Entity<InputState>,
    pub selected: Option<&'a str>,
    pub scroll: &'a ScrollHandle,
    pub programme_scroll: &'a ScrollHandle,
    pub multiplan_body: Option<AnyElement>,
    pub offline: &'a RepositoryOfflineMarks,
    pub now_seconds: i64,
}

struct ListInputs<'a> {
    offline: &'a RepositoryOfflineMarks,
    now_seconds: i64,
    query: &'a str,
    selected: Option<&'a str>,
    scroll: &'a ScrollHandle,
}

fn chips(view: &PullRequestCardView, on_action: &SavedHandler) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .children(view.chips.iter().enumerate().map(|(index, chip)| {
            filter_chip(
                pull_request_filter_chip_id(index),
                &chip.label,
                action_click(on_action, SavedAction::RemoveChip(chip.target)),
            )
        }))
        .children(view.hidden.filter(|count| *count > 0).map(|count| {
            div()
                .debug_selector(|| PR_HIDDEN_COUNT_SELECTOR.to_owned())
                .child(muted_text(copy::pr_hidden_by_filter(count)))
        }))
        .children((view.deferred > 0).then(|| {
            let label = if view.deferred_shown {
                copy::pr_deferred_hide(view.deferred)
            } else {
                copy::pr_deferred_show(view.deferred)
            };
            secondary_button(
                PR_DEFERRED_TOGGLE_ID,
                label,
                action_click(on_action, SavedAction::ToggleDeferred),
            )
        }))
}

fn list(
    view: &PullRequestCardView,
    inputs: &ListInputs<'_>,
    on_action: &SavedHandler,
    on_row: &dyn Fn(&PullRequestRowView) -> ClickHandler,
) -> AnyElement {
    let query = PrListQuery::parse(inputs.query);
    let groups: Vec<BrowserGroup<'_>> = view
        .groups
        .iter()
        .map(|group| BrowserGroup {
            caption: Some(group.heading),
            rows: group.rows.iter().filter(|row| query.admits(row)).collect(),
        })
        .filter(|group| !group.rows.is_empty())
        .collect();
    if !groups.is_empty() {
        return pull_request_browser(
            &groups,
            inputs.selected,
            true,
            inputs.offline,
            inputs.now_seconds,
            inputs.scroll,
            on_row,
        )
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
                action_click(on_action, SavedAction::SetScope(DashboardPullRequestFilter::All)),
            ))
            .into_any_element();
    }
    empty_state(copy::PR_VIEW_EMPTY, Some(copy::PR_VIEW_EMPTY_DETAIL), PR_EMPTY_SELECTOR)
        .into_any_element()
}

fn ready(
    view: &PullRequestCardView,
    inputs: &ListInputs<'_>,
    on_action: &SavedHandler,
    on_row: &dyn Fn(&PullRequestRowView) -> ClickHandler,
) -> Div {
    v_flex()
        .flex_1()
        .min_h_0()
        .gap_3()
        .children((!view.chips.is_empty()).then(|| chips(view, on_action)))
        .children(view.team_lines.iter().map(muted_text))
        .child(list(view, inputs, on_action, on_row))
}

fn scope_rows(view: Option<&PullRequestCardView>) -> Vec<ScopeRow<SavedAction>> {
    DashboardPullRequestFilter::ORDERED
        .into_iter()
        .map(|filter| ScopeRow {
            id: pull_request_filter_id(filter),
            title: SharedString::from(filter_label(filter)),
            meta: view.map(|view| SharedString::from(view.counts.of(filter).to_string())),
            leading: None,
            active: view.is_some_and(|view| view.filter == filter),
            select: SavedAction::SetScope(filter),
            remove: None,
        })
        .collect()
}

fn sort_dropdown(
    sort: PrListSort,
    open: bool,
    on_action: &SavedHandler,
) -> HeaderDropdown<SavedAction> {
    HeaderDropdown {
        id: PR_HEADER_SORT_ID,
        label: SharedString::from(format!("{}{}", copy::PR_FACET_SORT_PREFIX, sort.label())),
        badge: None,
        align: DropdownAlign::End,
        width_px: theme::MENU_WIDTH_PX,
        panel: open.then(|| {
            switcher_panel(SwitcherPanel {
                title: Some(PrFacet::Sort.title()),
                search: None,
                rows: PrListSort::ORDERED
                    .iter()
                    .enumerate()
                    .map(|(index, option)| {
                        facet_option_row(
                            FacetOptionItem {
                                id: pull_request_sort_option_id(index),
                                label: SharedString::from(option.label()),
                                leading: None,
                                selected: *option == sort,
                                count: None,
                                on_click: SavedAction::SetSort(*option),
                            },
                            on_action,
                        )
                    })
                    .collect(),
                empty: copy::PR_FACET_EMPTY,
                footer: Vec::new(),
            })
        }),
        actions: menu_actions(PrFacet::Sort),
    }
}

fn menu_actions(menu: PrFacet) -> MenuActions<SavedAction> {
    MenuActions { open: SavedAction::OpenHeaderMenu(menu), close: SavedAction::CloseHeaderMenu }
}

struct HeaderInputs<'a> {
    on_action: &'a SavedHandler,
    on_sync: ClickHandler,
    on_plan_stack: ClickHandler,
    filters_panel: Option<AnyElement>,
    menu: Option<PrFacet>,
    sort: PrListSort,
    search: &'a Entity<InputState>,
}

fn header(
    card: Option<&PullRequestCardView>,
    syncing: bool,
    active: usize,
    inputs: HeaderInputs<'_>,
) -> Div {
    let HeaderInputs { on_action, on_sync, on_plan_stack, filters_panel, menu, sort, search } =
        inputs;
    pull_request_header(
        PullRequestHeader {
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
                items: vec![
                    OverflowItem {
                        id: SharedString::from(PR_PLAN_STACK_ID),
                        label: SharedString::from(copy::STACK_ACTION_PLAN),
                        selected: None,
                        on_click: on_plan_stack,
                    },
                    OverflowItem {
                        id: SharedString::from(PR_HEADER_SAVE_VIEW_ID),
                        label: SharedString::from(copy::PR_VIEW_SAVE),
                        selected: None,
                        on_click: Box::new(action_click(on_action, SavedAction::SaveFilterAsView)),
                    },
                ],
                open: menu == Some(PrFacet::Overflow),
                actions: menu_actions(PrFacet::Overflow),
            },
            scope: HeaderScope {
                label: SharedString::from(
                    card.map_or(copy::PR_CARD_TITLE, |view| filter_label(view.filter)),
                ),
                rows: scope_rows(card),
                open: menu == Some(PrFacet::Scope),
                actions: menu_actions(PrFacet::Scope),
            },
            states: card.map(|view| {
                states(
                    &PullRequestStateFilter::PROVIDER_STATES,
                    view.state,
                    &view.state_counts,
                    on_action,
                    SavedAction::SetState,
                )
            }),
            filters: HeaderDropdown {
                id: PR_FILTERS_ID,
                label: SharedString::from(copy::PR_NAV_FILTERS),
                badge: Some(active),
                align: DropdownAlign::Start,
                width_px: theme::PR_FILTER_POPOVER_WIDTH_PX,
                panel: filters_panel,
                actions: MenuActions {
                    open: SavedAction::ToggleFilters,
                    close: SavedAction::CloseFilters,
                },
            },
            sort: Some(sort_dropdown(sort, menu == Some(PrFacet::Sort), on_action)),
        },
        on_action,
    )
}

pub fn pull_request_centre(
    state: &PullRequestCardState,
    syncing: bool,
    handlers: PullRequestCentreHandlers<'_>,
) -> Option<Div> {
    let PullRequestCentreHandlers {
        on_action,
        on_sync,
        on_plan_stack,
        menu,
        sort,
        filters_panel,
        on_row,
        query,
        search,
        selected,
        scroll,
        programme_scroll,
        multiplan_body,
        offline,
        now_seconds,
    } = handlers;
    let card = match state {
        PullRequestCardState::Ready(view) => Some(view),
        _ => None,
    };
    let (body, active) = match state {
        PullRequestCardState::Hidden if multiplan_body.is_none() => return None,
        PullRequestCardState::Hidden
        | PullRequestCardState::Loading
        | PullRequestCardState::Unavailable => (div(), 0),
        PullRequestCardState::Ready(view) => {
            let inputs = ListInputs { offline, now_seconds, query, selected, scroll };
            (ready(view, &inputs, on_action, on_row), view.chips.len())
        }
    };
    let frame = v_flex()
        .flex_1()
        .min_h_0()
        .gap_2()
        .p_4()
        .radius_md()
        .border_1()
        .border_color(rgb(theme::palette().border))
        .bg(rgb(theme::palette().surface));
    Some(match multiplan_body {
        Some(multiplan) => frame.child(scrollbar_frame(
            PR_MULTIPLAN_SCROLL_ID,
            programme_scroll,
            div().id(PR_MULTIPLAN_CONTENT_ID).flex().flex_col().child(multiplan),
        )),
        None => frame
            .child(header(
                card,
                syncing,
                active,
                HeaderInputs {
                    on_action,
                    on_sync,
                    on_plan_stack,
                    filters_panel,
                    menu,
                    sort,
                    search,
                },
            ))
            .child(body),
    })
}
