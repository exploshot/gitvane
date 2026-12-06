use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div};

use super::repository_pull_requests::sync_control;
use crate::atoms::{ActionHandler, TooltipExt, action_click, muted_text, press, text_action};
use crate::copy;
use crate::element_ids::{
    PR_FILTERS_ID, PR_HEADER_SCOPE_ID, PR_HEADER_SORT_ID, REPO_PR_PLAN_STACK_ID,
    REPO_PR_VIEW_NAME_ID, REPO_PR_VIEW_NAMING_CANCEL_ID, REPO_PR_VIEW_NAMING_SELECTOR,
    REPO_PR_VIEW_NAMING_SUBMIT_ID, REPO_PR_VIEW_SAVE_ID, repo_pr_facet_id, repo_pr_facet_option_id,
    repo_pr_state_id, repo_pr_view_id, repo_pr_view_remove_id, repo_pr_view_teams_unknown_id,
};
use crate::model::{
    NO_COUNTS, PrFacet, PrListSort, PullRequestHeaderMenu, PullRequestStateFilter,
    RepositoryPullRequestsAction, RepositoryPullRequestsBody, RepositoryPullRequestsModel,
    ViewChipView,
};
use crate::molecules::{
    DropdownAlign, FacetOptionItem, NamePromptIds, OverflowItem, Segment, SwitcherChoice,
    SwitcherPanel, adornment_element, choice_row, facet_option_row, name_prompt, segmented_control,
    switcher_panel,
};
use crate::organisms::{
    DismissHandler, HeaderDropdown, HeaderOverflow, PullRequestHeader, pull_request_header,
};
use crate::theme;
use gpui_base::{h_flex, v_flex};

type Handler = ActionHandler<RepositoryPullRequestsAction>;

pub struct RepositoryHeaderInputs<'a> {
    pub model: &'a RepositoryPullRequestsModel,
    pub search: Div,
    pub filter_input: Div,
    pub now_seconds: i64,
}

fn dismiss(on_action: &Handler, action: RepositoryPullRequestsAction) -> DismissHandler {
    let handler = Rc::clone(on_action);
    Box::new(move |_, _, cx| handler(action.clone(), cx))
}

fn toggle(
    on_action: &Handler,
    open: bool,
    target: RepositoryPullRequestsAction,
    close: RepositoryPullRequestsAction,
) -> crate::atoms::ClickHandler {
    Box::new(action_click(on_action, if open { close } else { target }))
}

fn counted(label: &str, count: Option<&str>) -> SharedString {
    count.map_or_else(
        || SharedString::from(label.to_owned()),
        |count| SharedString::from(copy::pr_counted_label(label, count)),
    )
}

fn scope_row(index: usize, chip: &ViewChipView, on_action: &Handler) -> AnyElement {
    let title = SharedString::from(chip.name.clone());
    let row = choice_row(SwitcherChoice {
        id: repo_pr_view_id(index),
        leading: chip.teams_unknown.then(|| {
            muted_text(copy::PR_VIEW_TEAMS_UNKNOWN_MARK)
                .id(repo_pr_view_teams_unknown_id(index))
                .hint(copy::PR_VIEW_TEAMS_UNKNOWN_HINT)
                .into_any_element()
        }),
        title: title.clone(),
        detail: None,
        tooltip: title,
        meta: chip.count.clone().map(SharedString::from),
        highlighted: chip.active,
        on_click: Box::new(action_click(
            on_action,
            RepositoryPullRequestsAction::SelectView(chip.query.clone(), chip.scope),
        )),
    });
    let remove = chip.id.clone().map(|id| {
        text_action(
            repo_pr_view_remove_id(index),
            copy::PR_VIEW_REMOVE,
            press(action_click(on_action, RepositoryPullRequestsAction::RemoveView(id))),
        )
    });
    h_flex().child(div().flex_1().child(row)).children(remove).into_any_element()
}

fn scope_dropdown(chips: &[ViewChipView], open: bool, on_action: &Handler) -> HeaderDropdown {
    let label = chips
        .iter()
        .find(|chip| chip.active)
        .map_or(copy::REPO_PR_SCOPE_CUSTOM, |chip| chip.name.as_str());
    let close = RepositoryPullRequestsAction::SetHeaderMenu(None);
    HeaderDropdown {
        id: PR_HEADER_SCOPE_ID,
        label: SharedString::from(label.to_owned()),
        badge: None,
        align: DropdownAlign::Start,
        width_px: theme::MENU_WIDTH_PX,
        panel: open.then(|| {
            switcher_panel(SwitcherPanel {
                title: copy::PR_HEADER_SCOPE_TITLE,
                search: None,
                rows: chips
                    .iter()
                    .enumerate()
                    .map(|(index, chip)| scope_row(index, chip, on_action))
                    .collect(),
                empty: copy::PR_FACET_EMPTY,
                footer: Vec::new(),
            })
        }),
        on_toggle: toggle(
            on_action,
            open,
            RepositoryPullRequestsAction::SetHeaderMenu(Some(PullRequestHeaderMenu::Scope)),
            close.clone(),
        ),
        on_dismiss: dismiss(on_action, close),
    }
}

fn states(
    model: &RepositoryPullRequestsModel,
    counts: &[Option<String>],
    on_action: &Handler,
) -> Vec<Segment> {
    PullRequestStateFilter::ORDERED
        .into_iter()
        .enumerate()
        .map(|(index, option)| Segment {
            id: repo_pr_state_id(index),
            label: counted(option.label(), counts.get(index).and_then(|count| count.as_deref())),
            active: option == model.filter().state,
            focus: None,
            on_click: Some(Box::new(action_click(
                on_action,
                RepositoryPullRequestsAction::SetStateFilter(option),
            ))),
        })
        .collect()
}

fn facet_rows(
    model: &RepositoryPullRequestsModel,
    facet_index: usize,
    on_action: &Handler,
) -> Vec<AnyElement> {
    model
        .facet_options()
        .iter()
        .enumerate()
        .map(|(position, option)| {
            facet_option_row(
                FacetOptionItem {
                    id: repo_pr_facet_option_id(facet_index, position),
                    label: SharedString::from(option.label.clone()),
                    leading: option.adornment.as_ref().map(adornment_element),
                    selected: option.selected,
                    count: option.count,
                    on_click: RepositoryPullRequestsAction::ToggleFacet(
                        option.key,
                        option.value.clone(),
                    ),
                },
                on_action,
            )
        })
        .collect()
}

fn facet_tabs(model: &RepositoryPullRequestsModel, on_action: &Handler) -> Div {
    let parsed = &model.filter().parsed;
    segmented_control(
        PrFacet::ALL
            .into_iter()
            .enumerate()
            .filter(|(_, facet)| !facet.single_select())
            .map(|(index, facet)| {
                let active = parsed.active_count(facet);
                Segment {
                    id: repo_pr_facet_id(index),
                    label: counted(
                        facet.title(),
                        (active > 0).then(|| active.to_string()).as_deref(),
                    ),
                    active: model.facet_open() == Some(facet),
                    focus: None,
                    on_click: Some(Box::new(action_click(
                        on_action,
                        RepositoryPullRequestsAction::SetFacetMenu(Some(facet)),
                    ))),
                }
            })
            .collect(),
    )
}

fn filters_dropdown(
    model: &RepositoryPullRequestsModel,
    filter_input: Div,
    open: Option<(usize, PrFacet)>,
    on_action: &Handler,
) -> HeaderDropdown {
    let parsed = &model.filter().parsed;
    let active: usize = PrFacet::ALL
        .into_iter()
        .filter(|facet| !facet.single_select())
        .map(|facet| parsed.active_count(facet))
        .sum();
    let close = RepositoryPullRequestsAction::SetFacetMenu(None);
    let panel = open.filter(|(_, facet)| !facet.single_select()).map(|(index, facet)| {
        let filter = facet.filterable().then_some(filter_input);
        let tabs = v_flex().gap_1().child(facet_tabs(model, on_action)).children(filter);
        switcher_panel(SwitcherPanel {
            title: copy::PR_NAV_FILTERS,
            search: Some(tabs.into_any_element()),
            rows: facet_rows(model, index, on_action),
            empty: copy::PR_FACET_EMPTY,
            footer: Vec::new(),
        })
    });
    HeaderDropdown {
        id: PR_FILTERS_ID,
        label: SharedString::from(copy::PR_NAV_FILTERS),
        badge: Some(active),
        align: DropdownAlign::Start,
        width_px: theme::PR_FILTER_POPOVER_WIDTH_PX,
        on_toggle: toggle(
            on_action,
            panel.is_some(),
            RepositoryPullRequestsAction::SetFacetMenu(Some(PrFacet::Author)),
            close.clone(),
        ),
        panel,
        on_dismiss: dismiss(on_action, close),
    }
}

fn sort_dropdown(
    model: &RepositoryPullRequestsModel,
    open: Option<(usize, PrFacet)>,
    on_action: &Handler,
) -> HeaderDropdown {
    let sort: PrListSort = model.filter().parsed.sort;
    let close = RepositoryPullRequestsAction::SetFacetMenu(None);
    let panel = open.filter(|(_, facet)| facet.single_select()).map(|(index, facet)| {
        switcher_panel(SwitcherPanel {
            title: facet.title(),
            search: None,
            rows: facet_rows(model, index, on_action),
            empty: copy::PR_FACET_EMPTY,
            footer: Vec::new(),
        })
    });
    HeaderDropdown {
        id: PR_HEADER_SORT_ID,
        label: SharedString::from(format!("{}{}", copy::PR_FACET_SORT_PREFIX, sort.label())),
        badge: None,
        align: DropdownAlign::End,
        width_px: theme::MENU_WIDTH_PX,
        on_toggle: toggle(
            on_action,
            panel.is_some(),
            RepositoryPullRequestsAction::SetFacetMenu(Some(PrFacet::Sort)),
            close.clone(),
        ),
        panel,
        on_dismiss: dismiss(on_action, close),
    }
}

fn overflow(model: &RepositoryPullRequestsModel, on_action: &Handler) -> HeaderOverflow {
    let open = model.header_menu() == Some(PullRequestHeaderMenu::Overflow);
    let close = RepositoryPullRequestsAction::SetHeaderMenu(None);
    HeaderOverflow {
        items: vec![
            OverflowItem {
                id: SharedString::from(REPO_PR_VIEW_SAVE_ID),
                label: SharedString::from(copy::PR_VIEW_SAVE),
                selected: None,
                on_click: Box::new(action_click(
                    on_action,
                    RepositoryPullRequestsAction::StartViewNaming,
                )),
            },
            OverflowItem {
                id: SharedString::from(REPO_PR_PLAN_STACK_ID),
                label: SharedString::from(copy::STACK_ACTION_PLAN),
                selected: None,
                on_click: Box::new(action_click(
                    on_action,
                    RepositoryPullRequestsAction::PlanStack,
                )),
            },
        ],
        open,
        on_toggle: toggle(
            on_action,
            open,
            RepositoryPullRequestsAction::SetHeaderMenu(Some(PullRequestHeaderMenu::Overflow)),
            close.clone(),
        ),
        on_dismiss: dismiss(on_action, close),
    }
}

fn naming_prompt(model: &RepositoryPullRequestsModel, on_action: &Handler) -> Option<Div> {
    model.view_naming().map(|text| {
        name_prompt(
            NamePromptIds {
                selector: REPO_PR_VIEW_NAMING_SELECTOR,
                input: REPO_PR_VIEW_NAME_ID,
                submit: REPO_PR_VIEW_NAMING_SUBMIT_ID,
                cancel: REPO_PR_VIEW_NAMING_CANCEL_ID,
            },
            text,
            on_action,
            RepositoryPullRequestsAction::EditViewName,
            (
                RepositoryPullRequestsAction::SubmitViewName,
                RepositoryPullRequestsAction::CancelViewName,
            ),
        )
    })
}

pub fn repository_pull_request_header(
    inputs: RepositoryHeaderInputs<'_>,
    on_action: &Handler,
) -> Div {
    let RepositoryHeaderInputs { model, search, filter_input, now_seconds } = inputs;
    let no_counts = NO_COUNTS;
    let (counts, freshness) = match model.body() {
        Some(RepositoryPullRequestsBody::Linked(linked)) => {
            (linked.counts.as_slice(), Some(&linked.freshness))
        }
        _ => (no_counts.as_slice(), None),
    };
    let open =
        PrFacet::ALL.into_iter().enumerate().find(|(_, facet)| model.facet_open() == Some(*facet));
    let chips = model.view_chips();
    let filters = filters_dropdown(model, filter_input, open, on_action);
    let header = pull_request_header(PullRequestHeader {
        title: copy::REPO_PR_OPEN,
        count: Some(model.matched_count()),
        search: search.into_any_element(),
        sync: sync_control(
            freshness,
            now_seconds,
            if model.syncing() { copy::PR_SYNCING } else { copy::REPO_PR_SYNC },
            model.syncing(),
            on_action,
        )
        .into_any_element(),
        overflow: overflow(model, on_action),
        scope: scope_dropdown(
            &chips,
            model.header_menu() == Some(PullRequestHeaderMenu::Scope),
            on_action,
        ),
        states: Some(states(model, counts, on_action)),
        filters,
        sort: Some(sort_dropdown(model, open, on_action)),
    });
    v_flex().gap_2().child(header).children(naming_prompt(model, on_action))
}
