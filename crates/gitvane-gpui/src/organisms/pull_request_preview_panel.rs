use gpui::prelude::*;
use gpui::{Div, ElementId, SharedString, Stateful, div, rgb};

use crate::atoms::{ButtonKind, action_click, button, muted_text, section_title};
use crate::copy;
use crate::element_ids::{
    PR_PREVIEW_APPROVE_ID, PR_PREVIEW_BASE_PANEL_SELECTOR, PR_PREVIEW_BASE_SUFFIX,
    PR_PREVIEW_CLOSE_ID, PR_PREVIEW_OPEN_ID, PR_PREVIEW_PANEL_SELECTOR, PR_PREVIEW_REFRESH_ID,
    PR_PREVIEW_START_ID, PR_PREVIEW_STOP_ID,
};
use crate::model::{PreviewAction, PreviewPanelView, PreviewSide, RepositoryPullRequestsAction};
use crate::organisms::RepositoryPullRequestsHandler;
use crate::theme;

pub(super) fn lines(rows: &[String]) -> impl Iterator<Item = Div> {
    rows.iter().map(|row| div().child(muted_text(SharedString::from(row.clone()))))
}

fn control(
    side: PreviewSide,
    id: &'static str,
    label: &'static str,
    action: PreviewAction,
    on_action: &RepositoryPullRequestsHandler,
) -> Stateful<Div> {
    let (id, action) = match side {
        PreviewSide::Head => (ElementId::from(id), RepositoryPullRequestsAction::Preview(action)),
        PreviewSide::Base => (
            ElementId::from((ElementId::from(id), PR_PREVIEW_BASE_SUFFIX)),
            RepositoryPullRequestsAction::BasePreview(action),
        ),
    };
    button(ButtonKind::Secondary, id, label, true, action_click(on_action, action))
}

pub fn pr_preview_panel(
    view: &PreviewPanelView,
    side: PreviewSide,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    let start_label = if view.retry { copy::MANAGED_RETRY } else { copy::PREVIEW_START };
    let (title_prefix, selector) = match side {
        PreviewSide::Head => (copy::PREVIEW_TITLE_PREFIX, PR_PREVIEW_PANEL_SELECTOR),
        PreviewSide::Base => (copy::PREVIEW_BASE_TITLE_PREFIX, PR_PREVIEW_BASE_PANEL_SELECTOR),
    };
    let title = SharedString::from(format!("{title_prefix}{}", view.number));
    let dropped = (view.dropped_log_bytes > 0)
        .then(|| format!("{}{}", copy::PREVIEW_DROPPED_LOG_PREFIX, view.dropped_log_bytes));
    div()
        .debug_selector(|| selector.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .pt_2()
        .border_t_1()
        .border_color(rgb(theme::palette().border))
        .child(section_title(title))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .children(view.can_open.then(|| {
                    control(
                        side,
                        PR_PREVIEW_OPEN_ID,
                        copy::PREVIEW_OPEN,
                        PreviewAction::Open(view.number),
                        on_action,
                    )
                }))
                .children(view.can_approve.then(|| {
                    control(
                        side,
                        PR_PREVIEW_APPROVE_ID,
                        copy::PREVIEW_APPROVE,
                        PreviewAction::Approve,
                        on_action,
                    )
                }))
                .children(view.can_start.then(|| {
                    control(side, PR_PREVIEW_START_ID, start_label, PreviewAction::Start, on_action)
                }))
                .children(view.can_stop.then(|| {
                    control(
                        side,
                        PR_PREVIEW_STOP_ID,
                        copy::PREVIEW_STOP,
                        PreviewAction::Stop,
                        on_action,
                    )
                }))
                .children(view.can_refresh.then(|| {
                    control(
                        side,
                        PR_PREVIEW_REFRESH_ID,
                        copy::PREVIEW_REFRESH,
                        PreviewAction::Refresh,
                        on_action,
                    )
                }))
                .children(view.can_close.then(|| {
                    control(
                        side,
                        PR_PREVIEW_CLOSE_ID,
                        copy::PREVIEW_CLOSE,
                        PreviewAction::Close,
                        on_action,
                    )
                })),
        )
        .children(view.notice.map(muted_text))
        .children(view.phase.map(muted_text))
        .children(view.endpoint.clone().map(|endpoint| {
            muted_text(SharedString::from(format!("{}{}", copy::PREVIEW_ENDPOINT_PREFIX, endpoint)))
        }))
        .children(lines(&view.commands))
        .children(lines(&view.logs))
        .children(dropped.map(|line| muted_text(SharedString::from(line))))
}
