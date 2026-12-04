use gpui::prelude::*;
use gpui::{Div, ScrollHandle, SharedString, Stateful, div};

use crate::atoms::{
    ActionHandler, ButtonKind, FocusWire, TooltipExt, action_click, button, edit_action, mono_text,
    muted_text, press, press_if, pressable, scrolled_rows, secondary_button, section_title,
    status_dot, text_action, text_input, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    PR_BROWSER_ID, REPO_PR_CLEAR_FILTERS_ID, REPO_PR_LOCAL_BASE_ID, REPO_PR_LOCAL_CANCEL_ID,
    REPO_PR_LOCAL_CREATE_ID, REPO_PR_LOCAL_FORM_SELECTOR, REPO_PR_LOCAL_HEAD_ID,
    REPO_PR_LOCAL_SELECTOR, REPO_PR_LOCAL_TITLE_ID, REPO_PR_NOTICE_SELECTOR,
    REPO_PR_PANEL_SELECTOR, REPO_PR_PLAN_STACK_ID, REPO_PR_REFRESH_ID, REPO_PR_RESULTS_SELECTOR,
    REPO_PR_SHOW_OPEN_ONLY_ID, REPO_PR_SYNC_ID, REPO_PR_VIEW_NAME_ID,
    REPO_PR_VIEW_NAMING_CANCEL_ID, REPO_PR_VIEW_NAMING_SELECTOR, REPO_PR_VIEW_NAMING_SUBMIT_ID,
    REPO_PR_VIEW_SAVE_ID, local_pull_request_row_id, repo_pr_facet_id, repo_pr_facet_option_id,
    repo_pr_state_id, repo_pr_view_id, repo_pr_view_remove_id, repo_pr_view_teams_unknown_id,
};
use crate::model::{
    FreshnessView, LinkedView, LocalPullRequestField, LocalPullRequestForm, LocalRowView,
    NO_COUNTS, PrDensity, PrFacet, PrListSort, PullRequestFilter, PullRequestRowView,
    PullRequestStateFilter, RepositoryPullRequestsAction, RepositoryPullRequestsBody,
    RepositoryPullRequestsModel, SyncIndicator, open_only_query, updated_ago,
};
use crate::molecules::{
    FacetDropdown, FacetOptionItem, NamePromptIds, PullRequestRowOptions, SelectState,
    adornment_element, empty_state, facet_dropdown, filter_tabs, labeled_input, name_prompt,
    panel_frame, pull_request_row, select_row,
};
use crate::organisms::pull_request_states::skeleton_rows;
use crate::theme;
use gpui_base::{h_flex, v_flex};

pub type RepositoryPullRequestsHandler = ActionHandler<RepositoryPullRequestsAction>;

#[derive(Debug, Clone, Copy)]
pub struct ResultsLine {
    pub matched: usize,
    pub total: usize,
    pub millis: f64,
}

pub struct RepositoryPullRequestsView<'a> {
    pub body: Option<&'a RepositoryPullRequestsBody>,
    pub syncing: bool,
    pub selected: Option<&'a str>,
    pub local_form: &'a LocalPullRequestForm,
    pub filter: &'a PullRequestFilter,
    pub density: PrDensity,
    pub results: ResultsLine,
    pub scroll: &'a ScrollHandle,
    pub now_seconds: i64,
    pub branches: Vec<&'a str>,
}

fn repository_list(
    rows: &[&PullRequestRowView],
    selected: Option<&str>,
    filter: &PullRequestFilter,
    density: PrDensity,
    scroll: &ScrollHandle,
    on_action: &RepositoryPullRequestsHandler,
) -> Stateful<Div> {
    let row_height_px = density.row_height_px();
    let window = scrolled_rows(scroll, rows.len(), row_height_px);
    let shown = rows[window.clone()]
        .iter()
        .map(|row| {
            pull_request_row(
                row,
                PullRequestRowOptions {
                    shows_repository: false,
                    density,
                    shows_updated: filter.parsed.sort == PrListSort::Updated,
                    title_marks: filter.parsed.title_marks(&row.title),
                },
                selected == Some(row.key.as_str()),
                action_click(on_action, RepositoryPullRequestsAction::Select(row.number)),
            )
            .into_any_element()
        })
        .collect();
    virtual_list(PR_BROWSER_ID, scroll, rows.len(), window, row_height_px, shown)
}

fn local_row(
    index: usize,
    row: &LocalRowView,
    on_action: &RepositoryPullRequestsHandler,
) -> Stateful<Div> {
    let id = local_pull_request_row_id(index);
    let selector = id.clone();
    pressable(
        local_row_body(row),
        id,
        press(action_click(on_action, RepositoryPullRequestsAction::OpenLocal(row.id.clone()))),
    )
    .debug_selector(move || selector.to_string())
}

fn local_row_body(row: &LocalRowView) -> Div {
    v_flex()
        .gap_1()
        .py_1()
        .child(div().child(SharedString::from(row.title.clone())))
        .child(muted_text(SharedString::from(row.reference.clone())))
        .child(muted_text(SharedString::from(format!(
            "{}{}",
            copy::REPO_PR_LOCAL_REVISION,
            row.revision
        ))))
}

fn branch_select(
    selector: &'static str,
    label: &'static str,
    field: LocalPullRequestField,
    form: &LocalPullRequestForm,
    branches: &[&str],
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    let chosen = form.text(field);
    let value = match (chosen.is_empty(), branches.is_empty()) {
        (false, _) => chosen,
        (true, false) => copy::REPO_PR_LOCAL_BRANCH_PLACEHOLDER,
        (true, true) => copy::REPO_PR_NO_LOCAL_BRANCHES,
    };
    select_row(
        selector,
        label,
        value,
        SelectState {
            open: form.menu() == Some(field),
            enabled: !form.creating() && !branches.is_empty(),
        },
        move |open| RepositoryPullRequestsAction::SetLocalMenu(open.then_some(field)),
        branches
            .iter()
            .map(|branch| {
                (
                    SharedString::from((*branch).to_owned()),
                    RepositoryPullRequestsAction::PickLocal(field, (*branch).to_owned()),
                )
            })
            .collect(),
        on_action,
    )
}

fn local_form(
    form: &LocalPullRequestForm,
    branches: &[&str],
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    div()
        .debug_selector(|| REPO_PR_LOCAL_FORM_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .child(branch_select(
            REPO_PR_LOCAL_BASE_ID,
            copy::REPO_PR_LOCAL_BASE,
            LocalPullRequestField::Base,
            form,
            branches,
            on_action,
        ))
        .child(branch_select(
            REPO_PR_LOCAL_HEAD_ID,
            copy::REPO_PR_LOCAL_HEAD,
            LocalPullRequestField::Head,
            form,
            branches,
            on_action,
        ))
        .child(labeled_input(
            copy::REPO_PR_LOCAL_TITLE_FIELD,
            text_input(
                REPO_PR_LOCAL_TITLE_ID,
                form.text(LocalPullRequestField::Title),
                copy::REPO_PR_LOCAL_TITLE_PLACEHOLDER,
                edit_action(on_action, |text| {
                    RepositoryPullRequestsAction::EditLocal(LocalPullRequestField::Title, text)
                }),
            )
            .on_enter_action(on_action, RepositoryPullRequestsAction::CreateLocal),
        ))
        .child(
            h_flex()
                .gap_3()
                .child(text_action(
                    REPO_PR_LOCAL_CREATE_ID,
                    copy::REPO_PR_LOCAL_CREATE,
                    press_if(
                        !form.creating(),
                        action_click(on_action, RepositoryPullRequestsAction::CreateLocal),
                    ),
                ))
                .child(text_action(
                    REPO_PR_LOCAL_CANCEL_ID,
                    copy::REPO_PR_LOCAL_CANCEL,
                    press_if(
                        !form.creating(),
                        action_click(on_action, RepositoryPullRequestsAction::CancelLocal),
                    ),
                )),
        )
}

fn local_list(
    rows: &[LocalRowView],
    form: &LocalPullRequestForm,
    branches: &[&str],
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    div()
        .debug_selector(|| REPO_PR_LOCAL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_1()
        .child(section_title(copy::REPO_PR_LOCAL_TITLE))
        .child(if rows.is_empty() {
            empty_state(copy::REPO_PR_LOCAL_EMPTY, None, REPO_PR_NOTICE_SELECTOR)
        } else {
            v_flex().gap_1().children(
                rows.iter().enumerate().map(|(index, row)| local_row(index, row, on_action)),
            )
        })
        .child(local_form(form, branches, on_action))
}

fn filter_toolbar(
    filter: &PullRequestFilter,
    counts: &[Option<String>],
    search: Div,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    v_flex().gap_2().child(search).child(
        h_flex()
            .flex_wrap()
            .gap_2()
            .children(filter_tabs(
                PullRequestStateFilter::ORDERED,
                |option| option == filter.state,
                repo_pr_state_id,
                PullRequestStateFilter::label,
                on_action,
                RepositoryPullRequestsAction::SetStateFilter,
                counts,
            ))
            .child(secondary_button(
                REPO_PR_PLAN_STACK_ID,
                copy::STACK_ACTION_PLAN,
                action_click(on_action, RepositoryPullRequestsAction::PlanStack),
            )),
    )
}

fn results_bar(results: ResultsLine) -> Div {
    h_flex().items_center().gap_2().child(
        div().debug_selector(|| REPO_PR_RESULTS_SELECTOR.to_owned()).child(muted_text(
            SharedString::from(copy::repo_pr_results(
                results.matched,
                results.total,
                results.millis,
            )),
        )),
    )
}

fn filtered_out(filter: &PullRequestFilter, on_action: &RepositoryPullRequestsHandler) -> Div {
    empty_state(copy::REPO_PR_NO_MATCH, None, REPO_PR_NOTICE_SELECTOR)
        .children(
            (!filter.query.is_empty())
                .then(|| mono_text(filter.query.clone(), theme::palette().text_secondary)),
        )
        .child(
            h_flex()
                .gap_3()
                .child(text_action(
                    REPO_PR_CLEAR_FILTERS_ID,
                    copy::REPO_PR_CLEAR_FILTERS,
                    press_if(
                        !filter.query.is_empty(),
                        action_click(
                            on_action,
                            RepositoryPullRequestsAction::SetQuery(String::new()),
                        ),
                    ),
                ))
                .child(text_action(
                    REPO_PR_SHOW_OPEN_ONLY_ID,
                    copy::REPO_PR_SHOW_OPEN_ONLY,
                    press(action_click(
                        on_action,
                        RepositoryPullRequestsAction::SetQuery(open_only_query()),
                    )),
                )),
        )
}

fn linked(
    view: &LinkedView,
    selected: Option<&str>,
    (filter, density, results): (&PullRequestFilter, PrDensity, ResultsLine),
    search: Div,
    scroll: &ScrollHandle,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    let visible = view.visible(filter);
    v_flex()
        .flex_1()
        .min_h_0()
        .gap_1()
        .children(view.stale_remote.clone().map(|line| muted_text(SharedString::from(line))))
        .child(filter_toolbar(filter, &view.counts, search, on_action))
        .child(results_bar(results))
        .child(if (view.loading || view.paging) && visible.is_empty() {
            skeleton_rows(theme::PR_SKELETON_ROWS).into_any_element()
        } else if view.rows.is_empty() {
            empty_state(copy::REPO_PR_EMPTY, None, REPO_PR_NOTICE_SELECTOR)
                .child(muted_text(SharedString::from(filter.state.empty_detail())))
                .into_any_element()
        } else if visible.is_empty() {
            filtered_out(filter, on_action).into_any_element()
        } else {
            repository_list(&visible, selected, filter, density, scroll, on_action)
                .into_any_element()
        })
        .children(view.truncated.then(|| muted_text(copy::PR_NOTICE_TRUNCATED)))
}

fn unloaded(
    filter: &PullRequestFilter,
    search: Div,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    v_flex()
        .gap_1()
        .child(filter_toolbar(filter, &NO_COUNTS, search, on_action))
        .child(skeleton_rows(theme::PR_SKELETON_ROWS))
}

fn body_content(
    body: &RepositoryPullRequestsBody,
    view: &RepositoryPullRequestsView<'_>,
    search: Div,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    match body {
        RepositoryPullRequestsBody::Notice { line, detail } => div()
            .child(empty_state(line, None, REPO_PR_NOTICE_SELECTOR))
            .children(detail.clone().map(|detail| muted_text(SharedString::from(detail)))),
        RepositoryPullRequestsBody::Local(rows) => {
            local_list(rows, view.local_form, &view.branches, on_action)
        }
        RepositoryPullRequestsBody::Linked(linked_view) => linked(
            linked_view,
            view.selected,
            (view.filter, view.density, view.results),
            search,
            view.scroll,
            on_action,
        ),
    }
}

fn sync_control(
    freshness: &FreshnessView,
    now_seconds: i64,
    label: &'static str,
    syncing: bool,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    let palette = theme::palette();
    let dot = freshness.indicator.map(|indicator| {
        status_dot(match indicator {
            SyncIndicator::Stale => palette.warning,
            SyncIndicator::Failed => palette.danger,
        })
    });
    let tooltip = match freshness.fetched_at {
        Some(fetched) => copy::repo_pr_synced(&updated_ago(now_seconds, fetched)),
        None => copy::REPO_PR_NEVER_SYNCED.to_owned(),
    };
    h_flex().gap_1().children(dot).child(
        button(
            ButtonKind::Secondary,
            REPO_PR_SYNC_ID,
            label,
            press_if(!syncing, action_click(on_action, RepositoryPullRequestsAction::Sync)),
        )
        .hint(SharedString::from(tooltip)),
    )
}

pub fn repository_pull_requests_panel(
    view: &RepositoryPullRequestsView<'_>,
    search: Div,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    let freshness = match view.body {
        Some(RepositoryPullRequestsBody::Linked(linked)) => Some(&linked.freshness),
        _ => None,
    };
    let sync_label = if view.syncing { copy::PR_SYNCING } else { copy::REPO_PR_SYNC };
    panel_frame(REPO_PR_PANEL_SELECTOR)
        .child(
            h_flex().justify_between().child(section_title(copy::REPO_PR_OPEN)).child(
                h_flex()
                    .gap_2()
                    .child(secondary_button(
                        REPO_PR_REFRESH_ID,
                        copy::REPO_PR_REFRESH,
                        action_click(on_action, RepositoryPullRequestsAction::Refresh),
                    ))
                    .children(freshness.map(|freshness| {
                        sync_control(
                            freshness,
                            view.now_seconds,
                            sync_label,
                            view.syncing,
                            on_action,
                        )
                    })),
            ),
        )
        .child(match view.body {
            Some(body) => body_content(body, view, search, on_action),
            None => unloaded(view.filter, search, on_action),
        })
}

pub fn pr_view_bar(
    model: &RepositoryPullRequestsModel,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    let chips = model.view_chips();
    let counts: Vec<Option<String>> = chips.iter().map(|chip| chip.count.clone()).collect();
    let tabs = filter_tabs(
        chips.iter(),
        |chip| chip.active,
        repo_pr_view_id,
        |chip| chip.name.clone(),
        on_action,
        |chip| RepositoryPullRequestsAction::SelectView(chip.query.clone(), chip.scope),
        &counts,
    );
    let bar = h_flex().flex_wrap().items_center().gap_2().children(
        tabs.zip(chips.iter()).enumerate().map(|(index, (tab, chip))| {
            let remove = chip.id.clone().map(|id| {
                text_action(
                    repo_pr_view_remove_id(index),
                    copy::PR_VIEW_REMOVE,
                    press(action_click(on_action, RepositoryPullRequestsAction::RemoveView(id))),
                )
            });
            let tab = tab.children(chip.teams_unknown.then(|| {
                muted_text(copy::PR_VIEW_TEAMS_UNKNOWN_MARK)
                    .id(repo_pr_view_teams_unknown_id(index))
                    .hint(copy::PR_VIEW_TEAMS_UNKNOWN_HINT)
            }));
            h_flex().gap_1().child(tab).children(remove)
        }),
    );
    let save = text_action(
        REPO_PR_VIEW_SAVE_ID,
        copy::PR_VIEW_SAVE,
        press(action_click(on_action, RepositoryPullRequestsAction::StartViewNaming)),
    );
    let prompt = model.view_naming().map(|text| {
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
    });
    v_flex().gap_2().child(bar.child(save)).children(prompt)
}

pub fn pr_facet_bar(
    model: &RepositoryPullRequestsModel,
    filter_input: Div,
    (ring, cx): FocusWire<'_>,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    let parsed = &model.filter().parsed;
    let open = model.facet_open();
    let mut filter_input = Some(filter_input);
    h_flex().flex_wrap().items_center().gap_2().children(PrFacet::ALL.into_iter().enumerate().map(
        |(index, facet)| {
            let is_open = open == Some(facet);
            let label = if facet.single_select() {
                SharedString::from(format!("{}{}", copy::PR_FACET_SORT_PREFIX, parsed.sort.label()))
            } else {
                SharedString::from(facet.title())
            };
            let options = if is_open {
                model
                    .facet_options()
                    .iter()
                    .enumerate()
                    .map(|(position, option)| FacetOptionItem {
                        id: repo_pr_facet_option_id(index, position),
                        label: SharedString::from(option.label.clone()),
                        leading: option.adornment.as_ref().map(adornment_element),
                        selected: option.selected,
                        count: option.count,
                        on_click: RepositoryPullRequestsAction::ToggleFacet(
                            option.key,
                            option.value.clone(),
                        ),
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let id = repo_pr_facet_id(index);
            facet_dropdown(
                FacetDropdown {
                    id: id.clone(),
                    label,
                    title: facet.title(),
                    badge: Some(parsed.active_count(facet))
                        .filter(|count| !facet.single_select() && *count > 0),
                    open: is_open,
                    filter: (is_open && facet.filterable())
                        .then(|| filter_input.take())
                        .flatten()
                        .map(IntoElement::into_any_element),
                    options,
                    empty: copy::PR_FACET_EMPTY,
                    open_action: RepositoryPullRequestsAction::SetFacetMenu(Some(facet)),
                    close_action: RepositoryPullRequestsAction::SetFacetMenu(None),
                },
                &ring.handle(&id, cx),
                on_action,
            )
        },
    ))
}
