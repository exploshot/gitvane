use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, rgb};

use crate::atoms::{action_button, action_click, muted_text, section_title};
use crate::copy;
use crate::element_ids::{
    PR_PREVIEW_APPROVE_ID, PR_PREVIEW_CLOSE_ID, PR_PREVIEW_OPEN_ID, PR_PREVIEW_PANEL_SELECTOR,
    PR_PREVIEW_REFRESH_ID, PR_PREVIEW_START_ID, PR_PREVIEW_STOP_ID,
};
use crate::model::{PreviewAction, PreviewPanelView, RepositoryPullRequestsAction};
use crate::organisms::RepositoryPullRequestsHandler;
use crate::theme;

fn lines(rows: &[String]) -> impl Iterator<Item = Div> {
    rows.iter().map(|row| div().child(muted_text(SharedString::from(row.clone()))))
}

fn control(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    action: PreviewAction,
    on_action: &RepositoryPullRequestsHandler,
) -> Stateful<Div> {
    action_button(
        id,
        label,
        enabled,
        action_click(on_action, RepositoryPullRequestsAction::Preview(action)),
    )
}

pub fn pr_preview_panel(view: &PreviewPanelView, on_action: &RepositoryPullRequestsHandler) -> Div {
    let start_label = if view.retry { copy::PREVIEW_RETRY } else { copy::PREVIEW_START };
    let title = SharedString::from(format!("{}{}", copy::PREVIEW_TITLE_PREFIX, view.number));
    let dropped = (view.dropped_log_bytes > 0)
        .then(|| format!("{}{}", copy::PREVIEW_DROPPED_LOG_PREFIX, view.dropped_log_bytes));
    div()
        .debug_selector(|| PR_PREVIEW_PANEL_SELECTOR.to_owned())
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
                        PR_PREVIEW_OPEN_ID,
                        copy::PREVIEW_OPEN,
                        true,
                        PreviewAction::Open(view.number),
                        on_action,
                    )
                }))
                .children(view.can_approve.then(|| {
                    control(
                        PR_PREVIEW_APPROVE_ID,
                        copy::PREVIEW_APPROVE,
                        true,
                        PreviewAction::Approve,
                        on_action,
                    )
                }))
                .children(view.can_start.then(|| {
                    control(PR_PREVIEW_START_ID, start_label, true, PreviewAction::Start, on_action)
                }))
                .children(view.can_stop.then(|| {
                    control(
                        PR_PREVIEW_STOP_ID,
                        copy::PREVIEW_STOP,
                        true,
                        PreviewAction::Stop,
                        on_action,
                    )
                }))
                .children(view.can_refresh.then(|| {
                    control(
                        PR_PREVIEW_REFRESH_ID,
                        copy::PREVIEW_REFRESH,
                        true,
                        PreviewAction::Refresh,
                        on_action,
                    )
                }))
                .children(view.can_close.then(|| {
                    control(
                        PR_PREVIEW_CLOSE_ID,
                        copy::PREVIEW_CLOSE,
                        true,
                        PreviewAction::Close,
                        on_action,
                    )
                })),
        )
        .children(view.notice.map(muted_text))
        .children(view.phase.map(muted_text))
        .children(view.failure.map(muted_text))
        .children(view.endpoint.clone().map(|endpoint| {
            muted_text(SharedString::from(format!("{}{}", copy::PREVIEW_ENDPOINT_PREFIX, endpoint)))
        }))
        .children(lines(&view.commands))
        .children(lines(&view.logs))
        .children(dropped.map(|line| muted_text(SharedString::from(line))))
}
