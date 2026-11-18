use gpui::prelude::*;
use gpui::{AnyElement, Div, ScrollHandle, SharedString, Stateful, div, px, rgb};

use crate::atoms::{
    ActionHandler, action_button, action_click, muted_text, pressable, scrolled_rows, search_field,
    section_title, status_dot, tab_pill, text_action, text_tooltip, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    REPO_PR_ASIDE_SELECTOR, REPO_PR_CLOSE_DETAIL_ID, REPO_PR_LIST_ID, REPO_PR_LOAD_MORE_ID,
    REPO_PR_LOCAL_BASE_ID, REPO_PR_LOCAL_CANCEL_ID, REPO_PR_LOCAL_CREATE_ID,
    REPO_PR_LOCAL_FORM_SELECTOR, REPO_PR_LOCAL_HEAD_ID, REPO_PR_LOCAL_SELECTOR,
    REPO_PR_LOCAL_TITLE_ID, REPO_PR_NOTICE_SELECTOR, REPO_PR_OPEN_BROWSER_ID,
    REPO_PR_OPEN_REVIEW_ID, REPO_PR_OVERVIEW_ID, REPO_PR_PANEL_SELECTOR, REPO_PR_REFRESH_ID,
    REPO_PR_SEARCH_ID, REPO_PR_SHOW_ALL_ID, REPO_PR_SORT_ID, REPO_PR_SYNC_ID,
    REPO_PR_VERDICT_PREFIX, local_pull_request_row_id, repo_pr_state_id,
};
use crate::model::{
    CiInsightsBody, FreshnessView, LinkedView, LocalPullRequestField, LocalPullRequestForm,
    LocalRowView, PreviewPanelView, PullRequestFilter, PullRequestRowView, PullRequestStateFilter,
    RepositoryPullRequestsAction, RepositoryPullRequestsBody, ReviewTarget, ReviewVerdict,
    SyncIndicator, updated_ago, verdict_block,
};
use crate::molecules::{
    FIELD_MIN_HEIGHT_PX, SelectState, VerdictControl, empty_state, labeled_input, panel_frame,
    pull_request_overview, pull_request_row, review_actions, select_row,
};
use crate::organisms::{ci_insights_panel, pr_preview_panel};
use crate::theme;

pub type RepositoryPullRequestsHandler = ActionHandler<RepositoryPullRequestsAction>;

pub struct RepositoryPullRequestsView<'a> {
    pub body: Option<&'a RepositoryPullRequestsBody>,
    pub syncing: bool,
    pub selected: Option<u64>,
    pub local_form: &'a LocalPullRequestForm,
    pub filter: &'a PullRequestFilter,
    pub scroll: &'a ScrollHandle,
    pub now_seconds: i64,
    pub branches: Vec<&'a str>,
}

fn list(
    rows: &[&PullRequestRowView],
    selected: Option<u64>,
    scroll: &ScrollHandle,
    on_action: &RepositoryPullRequestsHandler,
) -> Stateful<Div> {
    let row_px = theme::REPO_PR_ROW_HEIGHT_PX;
    let window = scrolled_rows(scroll, rows.len(), row_px);
    let shown = rows[window.clone()]
        .iter()
        .map(|row| {
            let action = RepositoryPullRequestsAction::Select(row.number);
            pull_request_row(row, false, true, true, action_click(on_action, action))
                .when(selected == Some(row.number), |row| {
                    row.bg(rgb(theme::palette().surface_raised))
                        .border_l_2()
                        .border_color(rgb(theme::palette().accent))
                })
                .into_any_element()
        })
        .collect();
    virtual_list(REPO_PR_LIST_ID, scroll, rows.len(), window, row_px, shown)
        .flex_none()
        .h(px(theme::REPO_PR_LIST_ROWS as f32 * row_px))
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
        true,
        action_click(on_action, RepositoryPullRequestsAction::OpenLocal(row.key.clone())),
    )
    .debug_selector(move || selector.to_string())
}

fn local_row_body(row: &LocalRowView) -> Div {
    div()
        .flex()
        .flex_col()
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
            REPO_PR_LOCAL_TITLE_ID,
            copy::REPO_PR_LOCAL_TITLE_FIELD,
            form.text(LocalPullRequestField::Title),
            copy::REPO_PR_LOCAL_TITLE_PLACEHOLDER,
            form.focused() == Some(LocalPullRequestField::Title),
            FIELD_MIN_HEIGHT_PX,
            action_click(
                on_action,
                RepositoryPullRequestsAction::FocusLocal(LocalPullRequestField::Title),
            ),
        ))
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(text_action(
                    REPO_PR_LOCAL_CREATE_ID,
                    copy::REPO_PR_LOCAL_CREATE,
                    !form.creating(),
                    action_click(on_action, RepositoryPullRequestsAction::CreateLocal),
                ))
                .child(text_action(
                    REPO_PR_LOCAL_CANCEL_ID,
                    copy::REPO_PR_LOCAL_CANCEL,
                    !form.creating(),
                    action_click(on_action, RepositoryPullRequestsAction::CancelLocal),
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
            div().flex().flex_col().gap_1().children(
                rows.iter().enumerate().map(|(index, row)| local_row(index, row, on_action)),
            )
        })
        .child(local_form(form, branches, on_action))
}

fn filter_toolbar(filter: &PullRequestFilter, on_action: &RepositoryPullRequestsHandler) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            search_field(
                REPO_PR_SEARCH_ID,
                &filter.query,
                copy::REPO_PR_SEARCH_PLACEHOLDER,
                filter.search_focused,
            )
            .on_click(action_click(on_action, RepositoryPullRequestsAction::FocusSearch)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .children(PullRequestStateFilter::ORDERED.into_iter().enumerate().map(
                    |(index, state)| {
                        tab_pill(
                            div().child(text_action(
                                repo_pr_state_id(index),
                                state.label(),
                                true,
                                action_click(
                                    on_action,
                                    RepositoryPullRequestsAction::SetStateFilter(state),
                                ),
                            )),
                            filter.state == state,
                        )
                    },
                ))
                .child(action_button(
                    REPO_PR_SORT_ID,
                    filter.sort.label(),
                    true,
                    action_click(on_action, RepositoryPullRequestsAction::CycleSort),
                )),
        )
}

fn overview_actions(row: &PullRequestRowView, on_action: &RepositoryPullRequestsHandler) -> Div {
    let verdicts = ReviewVerdict::ALL.map(|verdict| VerdictControl {
        verdict,
        blocked: verdict_block(verdict, row.is_open(), None),
    });
    div()
        .debug_selector(|| REPO_PR_ASIDE_SELECTOR.to_owned())
        .flex()
        .flex_wrap()
        .items_center()
        .gap_3()
        .child(text_action(
            REPO_PR_OPEN_REVIEW_ID,
            copy::REPO_PR_OPEN_REVIEW,
            true,
            action_click(
                on_action,
                RepositoryPullRequestsAction::OpenReview(ReviewTarget::from_row(row)),
            ),
        ))
        .child(text_action(
            REPO_PR_OPEN_BROWSER_ID,
            copy::REPO_PR_OPEN_BROWSER,
            true,
            action_click(
                on_action,
                RepositoryPullRequestsAction::OpenInBrowser(ReviewTarget::from_row(row)),
            ),
        ))
        .child(review_actions(REPO_PR_VERDICT_PREFIX, &verdicts, |verdict| {
            Box::new(action_click(
                on_action,
                RepositoryPullRequestsAction::OpenReview(
                    ReviewTarget::from_row(row).with_verdict(verdict),
                ),
            ))
        }))
        .child(text_action(
            REPO_PR_CLOSE_DETAIL_ID,
            copy::REPO_PR_CLOSE_DETAIL,
            true,
            action_click(on_action, RepositoryPullRequestsAction::CloseDetail),
        ))
}

pub struct PullRequestOverview<'a> {
    pub row: &'a PullRequestRowView,
    pub ci: Option<&'a CiInsightsBody>,
    pub preview: Option<&'a PreviewPanelView>,
}

pub fn pull_request_overview_body(
    overview: &PullRequestOverview<'_>,
    on_action: &RepositoryPullRequestsHandler,
) -> AnyElement {
    div()
        .id(REPO_PR_OVERVIEW_ID)
        .flex()
        .flex_col()
        .size_full()
        .overflow_y_scroll()
        .child(pull_request_overview(overview.row, overview_actions(overview.row, on_action)))
        .children(overview.ci.map(|ci| ci_insights_panel(ci, on_action)))
        .children(overview.preview.map(|preview| pr_preview_panel(preview, on_action)))
        .into_any_element()
}

fn linked(
    view: &LinkedView,
    selected: Option<u64>,
    filter: &PullRequestFilter,
    scroll: &ScrollHandle,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    let visible = view.visible(filter);
    div()
        .flex()
        .flex_col()
        .gap_1()
        .children(view.stale_remote.clone().map(|line| muted_text(SharedString::from(line))))
        .child(filter_toolbar(filter, on_action))
        .child(if view.loading && visible.is_empty() {
            div().into_any_element()
        } else if view.rows.is_empty() {
            empty_state(copy::REPO_PR_EMPTY, None, REPO_PR_NOTICE_SELECTOR)
                .child(muted_text(SharedString::from(filter.state.empty_detail())))
                .children((filter.state != PullRequestStateFilter::All).then(|| {
                    text_action(
                        REPO_PR_SHOW_ALL_ID,
                        copy::REPO_PR_SHOW_ALL_STATES,
                        true,
                        action_click(
                            on_action,
                            RepositoryPullRequestsAction::SetStateFilter(
                                PullRequestStateFilter::All,
                            ),
                        ),
                    )
                }))
                .into_any_element()
        } else if visible.is_empty() {
            empty_state(
                copy::REPO_PR_FILTERED_OUT,
                Some(copy::REPO_PR_FILTERED_OUT_DETAIL),
                REPO_PR_NOTICE_SELECTOR,
            )
            .into_any_element()
        } else {
            list(&visible, selected, scroll, on_action).into_any_element()
        })
        .children(view.truncated.then(|| muted_text(copy::PR_NOTICE_TRUNCATED)))
        .children((view.has_more && !view.loading).then(|| {
            text_action(
                REPO_PR_LOAD_MORE_ID,
                copy::INSIGHTS_LOAD_MORE,
                !view.paging,
                action_click(on_action, RepositoryPullRequestsAction::LoadMore),
            )
        }))
}

fn unloaded(filter: &PullRequestFilter, on_action: &RepositoryPullRequestsHandler) -> Div {
    div().flex().flex_col().gap_1().child(filter_toolbar(filter, on_action))
}

fn body_content(
    body: &RepositoryPullRequestsBody,
    selected: Option<u64>,
    form: &LocalPullRequestForm,
    filter: &PullRequestFilter,
    scroll: &ScrollHandle,
    branches: &[&str],
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    match body {
        RepositoryPullRequestsBody::Notice { line, detail } => div()
            .child(empty_state(line, None, REPO_PR_NOTICE_SELECTOR))
            .children(detail.clone().map(|detail| muted_text(SharedString::from(detail)))),
        RepositoryPullRequestsBody::Local(rows) => local_list(rows, form, branches, on_action),
        RepositoryPullRequestsBody::Linked(view) => {
            linked(view, selected, filter, scroll, on_action)
        }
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
    div().flex().items_center().gap_1().children(dot).child(
        action_button(
            REPO_PR_SYNC_ID,
            label,
            !syncing,
            action_click(on_action, RepositoryPullRequestsAction::Sync),
        )
        .tooltip(text_tooltip(SharedString::from(tooltip))),
    )
}

pub fn repository_pull_requests_panel(
    view: &RepositoryPullRequestsView<'_>,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    let freshness = match view.body {
        Some(RepositoryPullRequestsBody::Linked(linked)) => Some(&linked.freshness),
        _ => None,
    };
    let sync_label = if view.syncing { copy::PR_SYNCING } else { copy::REPO_PR_SYNC };
    panel_frame(REPO_PR_PANEL_SELECTOR)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_title(copy::REPO_PR_OPEN))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(action_button(
                            REPO_PR_REFRESH_ID,
                            copy::REPO_PR_REFRESH,
                            true,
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
            Some(body) => body_content(
                body,
                view.selected,
                view.local_form,
                view.filter,
                view.scroll,
                &view.branches,
                on_action,
            ),
            None => unloaded(view.filter, on_action),
        })
}
