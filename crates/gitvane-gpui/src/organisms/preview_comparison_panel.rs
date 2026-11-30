use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div, rgb};

use super::pull_request_preview_panel::{lines, pr_preview_panel};
use crate::atoms::{ButtonKind, action_click, button, muted_text, section_title};
use crate::copy;
use crate::element_ids::{
    PR_PREVIEW_COMPARE_CLOSE_ID, PR_PREVIEW_COMPARE_ID, PR_PREVIEW_COMPARE_REFRESH_ID,
    PR_PREVIEW_COMPARISON_SELECTOR,
};
use crate::model::{ComparisonAction, ComparisonView, PreviewSide, RepositoryPullRequestsAction};
use crate::organisms::RepositoryPullRequestsHandler;
use crate::theme;

fn control(
    id: &'static str,
    label: &'static str,
    action: ComparisonAction,
    on_action: &RepositoryPullRequestsHandler,
) -> Stateful<Div> {
    button(
        ButtonKind::Secondary,
        id,
        label,
        true,
        action_click(on_action, RepositoryPullRequestsAction::Comparison(action)),
    )
}

pub fn preview_comparison_panel(
    view: &ComparisonView,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    let pin = ComparisonAction::Pin(view.number);
    div()
        .debug_selector(|| PR_PREVIEW_COMPARISON_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .pt_2()
        .border_t_1()
        .border_color(rgb(theme::palette().border))
        .child(section_title(copy::PREVIEW_COMPARE_TITLE))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .children(
                    view.can_compare.then(|| {
                        control(PR_PREVIEW_COMPARE_ID, copy::PREVIEW_COMPARE, pin, on_action)
                    }),
                )
                .children(view.can_refresh.then(|| {
                    control(
                        PR_PREVIEW_COMPARE_REFRESH_ID,
                        copy::PREVIEW_COMPARE_REFRESH,
                        pin,
                        on_action,
                    )
                }))
                .children(view.can_close.then(|| {
                    control(
                        PR_PREVIEW_COMPARE_CLOSE_ID,
                        copy::PREVIEW_COMPARE_CLOSE,
                        ComparisonAction::Close,
                        on_action,
                    )
                })),
        )
        .children(view.notice.map(muted_text))
        .children(view.stale.then(|| muted_text(copy::PREVIEW_COMPARE_STALE)))
        .children(lines(&view.revisions))
        .children(view.loading.then(|| muted_text(copy::PREVIEW_COMPARE_LOADING)))
        .children(lines(&view.changed))
        .children(
            (view.hidden > 0).then(|| {
                muted_text(SharedString::from(copy::preview_comparison_hidden(view.hidden)))
            }),
        )
        .children(
            view.base_panel
                .as_ref()
                .map(|panel| pr_preview_panel(panel, PreviewSide::Base, on_action)),
        )
}
