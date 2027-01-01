use crate::organisms::modal_around;
use crate::symbols;
use gpui::prelude::*;
use gpui::{AnyElement, Div, FocusHandle, SharedString};

use super::repository_pull_requests::sync_control;
use crate::atoms::{ActionHandler, TooltipExt, action_click, muted_text};
use crate::copy;
use crate::element_ids::{
    PR_FILTERS_ID, PR_HEADER_SORT_ID, REPO_PR_PLAN_STACK_ID, REPO_PR_RELEASE_CONFIRMATION,
    REPO_PR_RELEASE_REPOSITORY_OFFLINE_ID, REPO_PR_TAKE_MARKED_OFFLINE_ID,
    REPO_PR_TAKE_REPOSITORY_OFFLINE_ID, REPO_PR_VIEW_NAME_ID, REPO_PR_VIEW_NAMING_CANCEL_ID,
    REPO_PR_VIEW_NAMING_SELECTOR, REPO_PR_VIEW_NAMING_SUBMIT_ID, REPO_PR_VIEW_SAVE_ID,
    repo_pr_facet_id, repo_pr_facet_option_id, repo_pr_state_id, repo_pr_view_id,
    repo_pr_view_remove_id, repo_pr_view_teams_unknown_id,
};
use crate::model::{
    NO_COUNTS, PrFacet, PrListSort, PullRequestStateFilter, RepositoryPullRequestsAction,
    RepositoryPullRequestsBody, RepositoryPullRequestsModel, ViewChipView, updated_ago,
};
use crate::molecules::{
    DropdownAlign, FacetOptionItem, OverflowItem, Segment, SwitcherPanel, adornment_element,
    facet_option_row, segmented_control, switcher_panel,
};
use crate::organisms::{
    HeaderDropdown, HeaderOverflow, HeaderScope, MenuActions, NamePromptIds, PullRequestHeader,
    ScopeRow, discard_confirmation, name_prompt, pull_request_header,
};
use crate::theme;
use gpui_base::v_flex;

type Handler = ActionHandler<RepositoryPullRequestsAction>;

pub struct RepositoryHeaderInputs<'a> {
    pub model: &'a RepositoryPullRequestsModel,
    pub search: Div,
    pub filter_input: Div,
    pub now_seconds: i64,
}

fn scope_rows(chips: &[ViewChipView]) -> Vec<ScopeRow<RepositoryPullRequestsAction>> {
    chips
        .iter()
        .enumerate()
        .map(|(index, chip)| ScopeRow {
            id: repo_pr_view_id(index),
            title: SharedString::from(chip.name.clone()),
            meta: chip.count.clone().map(SharedString::from),
            leading: chip.teams_unknown.then(|| {
                muted_text(symbols::PR_VIEW_TEAMS_UNKNOWN_MARK)
                    .id(repo_pr_view_teams_unknown_id(index))
                    .hint(copy::PR_VIEW_TEAMS_UNKNOWN_HINT.as_str())
                    .into_any_element()
            }),
            active: chip.active,
            select: RepositoryPullRequestsAction::SelectView(chip.query.clone(), chip.scope),
            remove: chip.id.clone().map(|id| {
                (repo_pr_view_remove_id(index), RepositoryPullRequestsAction::RemoveView(id))
            }),
        })
        .collect()
}

fn menu(facet: Option<PrFacet>) -> MenuActions<RepositoryPullRequestsAction> {
    MenuActions {
        open: RepositoryPullRequestsAction::SetFacetMenu(facet),
        close: RepositoryPullRequestsAction::SetFacetMenu(None),
    }
}

pub(crate) fn states<A: Clone + 'static>(
    options: &[PullRequestStateFilter],
    active: PullRequestStateFilter,
    counts: &[Option<String>],
    on_action: &ActionHandler<A>,
    select: impl Fn(PullRequestStateFilter) -> A,
) -> Vec<Segment> {
    options
        .iter()
        .copied()
        .enumerate()
        .map(|(index, option)| Segment {
            id: repo_pr_state_id(index),
            label: SharedString::from(copy::pr_counted_label(
                option.label(),
                counts.get(index).and_then(|count| count.as_deref()),
            )),
            active: option == active,
            focus: None,
            on_click: Some(Box::new(action_click(on_action, select(option)))),
            reason: None,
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
            .filter(|(_, facet)| facet.filter_tab())
            .map(|(index, facet)| {
                let active = parsed.active_count(facet);
                Segment {
                    id: repo_pr_facet_id(index),
                    label: SharedString::from(copy::pr_counted_label(
                        facet.title().as_str(),
                        (active > 0).then(|| active.to_string()).as_deref(),
                    )),
                    active: model.facet_open() == Some(facet),
                    focus: None,
                    on_click: Some(Box::new(action_click(
                        on_action,
                        RepositoryPullRequestsAction::SetFacetMenu(Some(facet)),
                    ))),
                    reason: None,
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
) -> HeaderDropdown<RepositoryPullRequestsAction> {
    let parsed = &model.filter().parsed;
    let active: usize = PrFacet::ALL
        .into_iter()
        .filter(|facet| facet.filter_tab())
        .map(|facet| parsed.active_count(facet))
        .sum();
    HeaderDropdown {
        id: PR_FILTERS_ID,
        label: SharedString::from(copy::PR_NAV_FILTERS),
        badge: Some(active),
        align: DropdownAlign::Start,
        width_px: theme::PR_FILTER_POPOVER_WIDTH_PX,
        panel: open.filter(|(_, facet)| facet.filter_tab()).map(|(index, facet)| {
            let filter = facet.filterable().then_some(filter_input);
            let tabs = v_flex().gap_1().child(facet_tabs(model, on_action)).children(filter);
            switcher_panel(SwitcherPanel {
                title: Some(copy::PR_NAV_FILTERS.into()),
                search: Some(tabs.into_any_element()),
                rows: facet_rows(model, index, on_action),
                highlighted: None,
                empty: copy::PR_FACET_EMPTY.into(),
                footer: Vec::new(),
            })
        }),
        actions: menu(Some(PrFacet::Author)),
    }
}

fn sort_dropdown(
    model: &RepositoryPullRequestsModel,
    open: Option<(usize, PrFacet)>,
    on_action: &Handler,
) -> HeaderDropdown<RepositoryPullRequestsAction> {
    let sort: PrListSort = model.filter().parsed.sort;
    HeaderDropdown {
        id: PR_HEADER_SORT_ID,
        label: SharedString::from(copy::pr_facet_sorted_by(sort.label())),
        badge: None,
        align: DropdownAlign::End,
        width_px: theme::MENU_WIDTH_PX,
        panel: open.filter(|(_, facet)| matches!(facet, PrFacet::Sort)).map(|(index, facet)| {
            switcher_panel(SwitcherPanel {
                title: Some(facet.title().into()),
                search: None,
                rows: facet_rows(model, index, on_action),
                highlighted: None,
                empty: copy::PR_FACET_EMPTY.into(),
                footer: Vec::new(),
            })
        }),
        actions: menu(Some(PrFacet::Sort)),
    }
}

fn overflow(
    model: &RepositoryPullRequestsModel,
    now_seconds: i64,
    on_action: &Handler,
) -> HeaderOverflow<RepositoryPullRequestsAction> {
    let item = |id: &'static str, label: &'static str, action: RepositoryPullRequestsAction| {
        OverflowItem {
            id: SharedString::from(id),
            label: SharedString::from(label),
            selected: None,
            on_click: Box::new(action_click(on_action, action)),
        }
    };
    let marked = (!model.marked().is_empty()).then(|| {
        item(
            REPO_PR_TAKE_MARKED_OFFLINE_ID,
            copy::PR_TAKE_MARKED_OFFLINE.as_str(),
            RepositoryPullRequestsAction::TakeMarkedOffline,
        )
    });
    let take = model.repository().is_some().then(|| {
        let label = match model.repository_offline_synced_at() {
            Some(synced) => SharedString::from(copy::pr_repository_offline_ready(
                synced.map(|at| updated_ago(now_seconds, at)).as_deref(),
            )),
            None => SharedString::from(copy::PR_TAKE_REPOSITORY_OFFLINE),
        };
        OverflowItem {
            id: SharedString::from(REPO_PR_TAKE_REPOSITORY_OFFLINE_ID),
            label,
            selected: None,
            on_click: Box::new(action_click(
                on_action,
                RepositoryPullRequestsAction::TakeRepositoryOffline,
            )),
        }
    });
    let release = model.repository_offline_synced_at().map(|_| {
        item(
            REPO_PR_RELEASE_REPOSITORY_OFFLINE_ID,
            copy::COMMON_RELEASE_OFFLINE_COPIES.as_str(),
            RepositoryPullRequestsAction::AskReleaseRepositoryOffline,
        )
    });
    HeaderOverflow {
        items: vec![
            item(
                REPO_PR_VIEW_SAVE_ID,
                copy::PR_VIEW_SAVE.as_str(),
                RepositoryPullRequestsAction::StartViewNaming,
            ),
            item(
                REPO_PR_PLAN_STACK_ID,
                copy::STACK_ACTION_PLAN.as_str(),
                RepositoryPullRequestsAction::PlanStack,
            ),
        ]
        .into_iter()
        .chain(marked)
        .chain(take)
        .chain(release)
        .collect(),
        open: model.facet_open() == Some(PrFacet::Overflow),
        actions: menu(Some(PrFacet::Overflow)),
    }
}

pub fn repository_pull_request_naming(
    model: &RepositoryPullRequestsModel,
    focus: &FocusHandle,
    on_action: &Handler,
) -> Option<AnyElement> {
    model.view_naming().map(|text| {
        name_prompt(
            NamePromptIds {
                title: copy::PR_VIEW_SAVE,
                selector: REPO_PR_VIEW_NAMING_SELECTOR,
                input: REPO_PR_VIEW_NAME_ID,
                submit: REPO_PR_VIEW_NAMING_SUBMIT_ID,
                cancel: REPO_PR_VIEW_NAMING_CANCEL_ID,
            },
            text,
            focus,
            on_action,
            RepositoryPullRequestsAction::EditViewName,
            (
                RepositoryPullRequestsAction::SubmitViewName,
                RepositoryPullRequestsAction::CancelViewName,
            ),
        )
    })
}

fn release_confirmation(
    model: &RepositoryPullRequestsModel,
    on_action: &Handler,
) -> Option<AnyElement> {
    let repository = model.repository().filter(|_| model.release_confirming)?;
    let card = discard_confirmation(
        REPO_PR_RELEASE_CONFIRMATION,
        copy::COMMON_RELEASE_OFFLINE_COPIES.as_str(),
        &repository.full_path,
        copy::PR_RELEASE_OFFLINE_WARNING.as_str(),
        copy::COMMON_RELEASE_OFFLINE_COPIES.as_str(),
        Box::new(action_click(on_action, RepositoryPullRequestsAction::ReleaseRepositoryOffline)),
        Box::new(action_click(
            on_action,
            RepositoryPullRequestsAction::CancelReleaseRepositoryOffline,
        )),
    );
    Some(modal_around(card).show())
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
    let header = pull_request_header(
        PullRequestHeader {
            title: copy::COMMON_PULL_REQUESTS,
            count: Some(model.listed_count()),
            search: search.into_any_element(),
            sync: sync_control(
                freshness,
                now_seconds,
                if model.syncing() { copy::PR_SYNCING } else { copy::COMMON_SYNC },
                model.syncing(),
                on_action,
            )
            .into_any_element(),
            overflow: overflow(model, now_seconds, on_action),
            scope: HeaderScope {
                label: SharedString::from(
                    chips
                        .iter()
                        .find(|chip| chip.active)
                        .map_or(copy::REPO_PR_SCOPE_CUSTOM.as_str(), |chip| chip.name.as_str())
                        .to_owned(),
                ),
                rows: scope_rows(&chips),
                open: model.facet_open() == Some(PrFacet::Scope),
                actions: menu(Some(PrFacet::Scope)),
            },
            states: Some(states(
                &PullRequestStateFilter::ORDERED,
                model.filter().state,
                counts,
                on_action,
                RepositoryPullRequestsAction::SetStateFilter,
            )),
            filters: filters_dropdown(model, filter_input, open, on_action),
            sort: Some(sort_dropdown(model, open, on_action)),
        },
        on_action,
    );
    v_flex().gap_2().child(header).children(release_confirmation(model, on_action))
}
