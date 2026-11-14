use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::{
    ActionHandler, action_button, action_click, muted_text, pressable, search_field, section_title,
    tab_pill, text_action,
};
use crate::copy;
use crate::element_ids::{
    REPO_PR_LOCAL_CANCEL_ID, REPO_PR_LOCAL_CREATE_ID, REPO_PR_LOCAL_CREATE_SELECTOR,
    REPO_PR_LOCAL_FORM_SELECTOR, REPO_PR_LOCAL_SELECTOR, REPO_PR_NOTICE_SELECTOR,
    REPO_PR_PANEL_SELECTOR, REPO_PR_REFRESH_ID, REPO_PR_SEARCH_ID, REPO_PR_SHOW_ALL_STATES_ID,
    REPO_PR_SORT_ID, REPO_PR_SYNC_ID, local_pull_request_field_id, local_pull_request_row_id,
    repo_pr_state_id,
};
use crate::model::{
    CiInsightsBody, LinkedView, LocalPullRequestField, LocalPullRequestForm, LocalRowView,
    PreviewPanelView, PullRequestFilter, PullRequestRowView, PullRequestStateFilter,
    RepositoryPullRequestsAction, RepositoryPullRequestsBody,
};
use crate::molecules::{FIELD_MIN_HEIGHT_PX, empty_state, labeled_input, pull_request_row};
use crate::organisms::{ci_insights_panel, pr_preview_panel};
use crate::theme;

pub type RepositoryPullRequestsHandler = ActionHandler<RepositoryPullRequestsAction>;

pub struct RepositoryPullRequestsView<'a> {
    pub body: Option<&'a RepositoryPullRequestsBody>,
    pub syncing: bool,
    pub selected: Option<u64>,
    pub ci: Option<&'a CiInsightsBody>,
    pub local_form: &'a LocalPullRequestForm,
    pub preview: Option<&'a PreviewPanelView>,
    pub filter: &'a PullRequestFilter,
}

fn row_list(rows: impl IntoIterator<Item = Div>) -> Div {
    div().flex().flex_col().gap_1().children(rows)
}

fn list(
    rows: &[&PullRequestRowView],
    selected: Option<u64>,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    row_list(rows.iter().copied().map(|row| {
        let action = RepositoryPullRequestsAction::Select(row.number);
        pull_request_row(row, false, true, action_click(on_action, action))
            .when(selected == Some(row.number), |row| row.bg(rgb(theme::palette().surface_raised)))
    }))
}

fn local_row(index: usize, row: &LocalRowView, on_action: &RepositoryPullRequestsHandler) -> Div {
    let id = local_pull_request_row_id(index);
    let selector = id.clone();
    div().child(
        pressable(
            local_row_body(row),
            id,
            true,
            action_click(on_action, RepositoryPullRequestsAction::OpenLocal(row.key.clone())),
        )
        .debug_selector(move || selector.to_string()),
    )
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

fn local_form(form: &LocalPullRequestForm, on_action: &RepositoryPullRequestsHandler) -> Div {
    div()
        .debug_selector(|| REPO_PR_LOCAL_FORM_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .children(LocalPullRequestField::ORDERED.into_iter().enumerate().map(|(index, field)| {
            labeled_input(
                local_pull_request_field_id(index),
                field.label(),
                form.text(field),
                field.placeholder(),
                form.focused() == Some(field),
                FIELD_MIN_HEIGHT_PX,
                action_click(on_action, RepositoryPullRequestsAction::FocusLocal(field)),
            )
        }))
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(div().debug_selector(|| REPO_PR_LOCAL_CREATE_SELECTOR.to_owned()).child(
                    text_action(
                        REPO_PR_LOCAL_CREATE_ID,
                        copy::REPO_PR_LOCAL_CREATE,
                        !form.creating(),
                        action_click(on_action, RepositoryPullRequestsAction::CreateLocal),
                    ),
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
            row_list(rows.iter().enumerate().map(|(index, row)| local_row(index, row, on_action)))
        })
        .child(local_form(form, on_action))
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

fn filtered_out(filter: &PullRequestFilter, on_action: &RepositoryPullRequestsHandler) -> Div {
    div()
        .child(empty_state(
            copy::REPO_PR_FILTERED_OUT,
            Some(copy::REPO_PR_FILTERED_OUT_DETAIL),
            REPO_PR_NOTICE_SELECTOR,
        ))
        .children((filter.state != PullRequestStateFilter::All).then(|| {
            action_button(
                REPO_PR_SHOW_ALL_STATES_ID,
                copy::REPO_PR_SHOW_ALL_STATES,
                true,
                action_click(
                    on_action,
                    RepositoryPullRequestsAction::SetStateFilter(PullRequestStateFilter::All),
                ),
            )
        }))
}

fn linked(
    view: &LinkedView,
    selected: Option<u64>,
    filter: &PullRequestFilter,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    let visible = view.visible(filter);
    div()
        .flex()
        .flex_col()
        .gap_1()
        .children(view.stale_remote.clone().map(|line| muted_text(SharedString::from(line))))
        .children((!view.rows.is_empty()).then(|| filter_toolbar(filter, on_action)))
        .child(if view.rows.is_empty() {
            empty_state(copy::REPO_PR_EMPTY, None, REPO_PR_NOTICE_SELECTOR)
        } else if visible.is_empty() {
            filtered_out(filter, on_action)
        } else {
            list(&visible, selected, on_action)
        })
        .children(view.truncated.then(|| muted_text(copy::REPO_PR_TRUNCATED)))
}

fn body_content(
    body: &RepositoryPullRequestsBody,
    selected: Option<u64>,
    form: &LocalPullRequestForm,
    filter: &PullRequestFilter,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    match body {
        RepositoryPullRequestsBody::Loading => div(),
        RepositoryPullRequestsBody::Notice { line, detail } => div()
            .child(empty_state(line, None, REPO_PR_NOTICE_SELECTOR))
            .children(detail.clone().map(|detail| muted_text(SharedString::from(detail)))),
        RepositoryPullRequestsBody::Local(rows) => local_list(rows, form, on_action),
        RepositoryPullRequestsBody::Linked(view) => linked(view, selected, filter, on_action),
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
                        })),
                ),
        )
        .children(
            view.body.map(|body| {
                body_content(body, view.selected, view.local_form, view.filter, on_action)
            }),
        )
        .children(view.selected.and(view.ci).map(|ci| ci_insights_panel(ci, on_action)))
        .children(view.preview.map(|preview| pr_preview_panel(preview, on_action)))
}
