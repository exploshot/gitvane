use gpui::prelude::*;
use gpui::{Div, ScrollHandle, SharedString, Stateful, div};

use crate::atoms::{
    ActionHandler, ButtonKind, TooltipExt, action_click, button, edit_action, mono_text,
    muted_text, press, press_if, pressable, scrolled_rows, section_title, status_dot, text_action,
    text_input, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    PR_BROWSER_ID, REPO_PR_CLEAR_FILTERS_ID, REPO_PR_LOCAL_BASE_ID, REPO_PR_LOCAL_CANCEL_ID,
    REPO_PR_LOCAL_CREATE_ID, REPO_PR_LOCAL_FORM_SELECTOR, REPO_PR_LOCAL_HEAD_ID,
    REPO_PR_LOCAL_SELECTOR, REPO_PR_LOCAL_TITLE_ID, REPO_PR_NOTICE_SELECTOR,
    REPO_PR_PANEL_SELECTOR, REPO_PR_SHOW_OPEN_ONLY_ID, REPO_PR_SYNC_ID, local_pull_request_row_id,
};
use crate::model::{
    FreshnessView, LinkedView, LocalPullRequestField, LocalPullRequestForm, LocalRowView,
    PrDensity, PrListSort, PullRequestFilter, PullRequestRowView, RepositoryPullRequestsAction,
    RepositoryPullRequestsBody, SyncIndicator, open_only_query, updated_ago,
};
use crate::molecules::{
    PullRequestRowOptions, SelectState, empty_state, labeled_input, panel_frame, pull_request_row,
    select_row,
};
use crate::organisms::pull_request_states::skeleton_rows;
use crate::theme;
use gpui_base::{h_flex, v_flex};

pub type RepositoryPullRequestsHandler = ActionHandler<RepositoryPullRequestsAction>;

pub struct RepositoryPullRequestsView<'a> {
    pub body: Option<&'a RepositoryPullRequestsBody>,
    pub syncing: bool,
    pub selected: Option<&'a str>,
    pub local_form: &'a LocalPullRequestForm,
    pub filter: &'a PullRequestFilter,
    pub density: PrDensity,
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
    (filter, density): (&PullRequestFilter, PrDensity),
    scroll: &ScrollHandle,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    let visible = view.visible(filter);
    v_flex().flex_1().min_h_0().gap_1().child(
        if (view.loading || view.paging) && visible.is_empty() {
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
        },
    )
}

fn unloaded() -> Div {
    v_flex().gap_1().child(skeleton_rows(theme::PR_SKELETON_ROWS))
}

fn body_content(
    body: &RepositoryPullRequestsBody,
    view: &RepositoryPullRequestsView<'_>,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    match body {
        RepositoryPullRequestsBody::Notice { line, detail } => div()
            .child(empty_state(line, None, REPO_PR_NOTICE_SELECTOR))
            .children(detail.clone().map(|detail| muted_text(SharedString::from(detail)))),
        RepositoryPullRequestsBody::Local(rows) => {
            local_list(rows, view.local_form, &view.branches, on_action)
        }
        RepositoryPullRequestsBody::Linked(linked_view) => {
            linked(linked_view, view.selected, (view.filter, view.density), view.scroll, on_action)
        }
    }
}

pub(super) fn sync_control(
    freshness: Option<&FreshnessView>,
    now_seconds: i64,
    label: &'static str,
    syncing: bool,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    let palette = theme::palette();
    let dot = freshness.and_then(|freshness| freshness.indicator).map(|indicator| {
        status_dot(match indicator {
            SyncIndicator::Stale => palette.warning,
            SyncIndicator::Failed => palette.danger,
        })
    });
    let tooltip = match freshness.and_then(|freshness| freshness.fetched_at) {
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
    header: Div,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    let titled = matches!(
        view.body,
        Some(RepositoryPullRequestsBody::Notice { .. } | RepositoryPullRequestsBody::Local(_))
    );
    let top = if titled {
        let sync_label = if view.syncing { copy::PR_SYNCING } else { copy::REPO_PR_SYNC };
        h_flex().justify_between().child(section_title(copy::REPO_PR_OPEN)).child(
            h_flex().gap_2().child(sync_control(
                None,
                view.now_seconds,
                sync_label,
                view.syncing,
                on_action,
            )),
        )
    } else {
        header
    };
    panel_frame(REPO_PR_PANEL_SELECTOR).child(top).child(match view.body {
        Some(body) => body_content(body, view, on_action),
        None => unloaded(),
    })
}
