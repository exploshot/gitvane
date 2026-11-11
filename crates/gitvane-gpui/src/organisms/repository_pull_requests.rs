use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::{
    ActionHandler, action_button, action_click, muted_text, section_title, text_action,
};
use crate::copy;
use crate::element_ids::{
    REPO_PR_CLOSE_ID, REPO_PR_LIST_ID, REPO_PR_LOCAL_SELECTOR, REPO_PR_NOTICE_SELECTOR,
    REPO_PR_OPEN_ID, REPO_PR_PANEL_SELECTOR, REPO_PR_REFRESH_ID, REPO_PR_SYNC_ID,
};
use crate::model::{
    CiInsightsBody, LinkedView, LocalRowView, PullRequestRowView, RepositoryPullRequestsAction,
    RepositoryPullRequestsBody,
};
use crate::molecules::{empty_state, pull_request_row};
use crate::organisms::ci_insights_panel;
use crate::theme;

pub type RepositoryPullRequestsHandler = ActionHandler<RepositoryPullRequestsAction>;

pub struct RepositoryPullRequestsView<'a> {
    pub body: Option<&'a RepositoryPullRequestsBody>,
    pub syncing: bool,
    pub selected: Option<u64>,
    pub ci: Option<&'a CiInsightsBody>,
}

pub fn repository_pull_requests_toolbar(
    enabled: bool,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    div().child(action_button(
        REPO_PR_OPEN_ID,
        copy::REPO_PR_OPEN,
        enabled,
        action_click(on_action, RepositoryPullRequestsAction::Open),
    ))
}

fn scroll_list(rows: impl IntoIterator<Item = Div>) -> Div {
    div().child(
        div()
            .id(REPO_PR_LIST_ID)
            .flex()
            .flex_col()
            .gap_1()
            .max_h(px(theme::MANAGEMENT_LIST_MAX_HEIGHT_PX))
            .overflow_y_scroll()
            .children(rows),
    )
}

fn list(
    rows: &[PullRequestRowView],
    selected: Option<u64>,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    scroll_list(rows.iter().map(|row| {
        let action = RepositoryPullRequestsAction::Select(row.number);
        pull_request_row(row, true, action_click(on_action, action))
            .when(selected == Some(row.number), |row| row.bg(rgb(theme::palette().surface_raised)))
    }))
}

fn local_row(row: &LocalRowView) -> Div {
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

fn local_list(rows: &[LocalRowView]) -> Div {
    div()
        .debug_selector(|| REPO_PR_LOCAL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_1()
        .child(section_title(copy::REPO_PR_LOCAL_TITLE))
        .child(if rows.is_empty() {
            empty_state(copy::REPO_PR_LOCAL_EMPTY, None, REPO_PR_NOTICE_SELECTOR)
        } else {
            scroll_list(rows.iter().map(local_row))
        })
}

fn linked(
    view: &LinkedView,
    selected: Option<u64>,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .children(view.stale_remote.clone().map(|line| muted_text(SharedString::from(line))))
        .child(if view.rows.is_empty() {
            empty_state(copy::REPO_PR_EMPTY, None, REPO_PR_NOTICE_SELECTOR)
        } else {
            list(&view.rows, selected, on_action)
        })
        .children(view.truncated.then(|| muted_text(copy::REPO_PR_TRUNCATED)))
}

fn body_content(
    body: &RepositoryPullRequestsBody,
    selected: Option<u64>,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    match body {
        RepositoryPullRequestsBody::Loading => {
            div().child(empty_state(copy::REPO_PR_LOADING, None, REPO_PR_NOTICE_SELECTOR))
        }
        RepositoryPullRequestsBody::Notice { line, detail } => div()
            .child(empty_state(*line, None, REPO_PR_NOTICE_SELECTOR))
            .children(detail.clone().map(|detail| muted_text(SharedString::from(detail)))),
        RepositoryPullRequestsBody::Local(rows) => local_list(rows),
        RepositoryPullRequestsBody::Linked(view) => linked(view, selected, on_action),
    }
}

pub fn repository_pull_requests_panel(
    view: &RepositoryPullRequestsView<'_>,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    let linked_body = matches!(view.body, Some(RepositoryPullRequestsBody::Linked(_)));
    let sync_label = if view.syncing { copy::REPO_PR_SYNCING } else { copy::REPO_PR_SYNC };
    div()
        .debug_selector(|| REPO_PR_PANEL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .px(px(theme::PANEL_PADDING_X_PX))
        .py_2()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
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
                        .children(linked_body.then(|| {
                            action_button(
                                REPO_PR_SYNC_ID,
                                sync_label,
                                !view.syncing,
                                action_click(on_action, RepositoryPullRequestsAction::Sync),
                            )
                        }))
                        .child(text_action(
                            REPO_PR_CLOSE_ID,
                            copy::REPO_PR_CLOSE,
                            true,
                            action_click(on_action, RepositoryPullRequestsAction::Close),
                        )),
                ),
        )
        .children(view.body.map(|body| body_content(body, view.selected, on_action)))
        .children(view.selected.and_then(|_| view.ci).map(|ci| ci_insights_panel(ci, on_action)))
}
