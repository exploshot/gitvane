use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString};

use super::pull_request_preview_panel::{lines, pr_preview_panel};
use crate::atoms::{action_click, muted_text, secondary_button, section_title};
use crate::copy;
use crate::element_ids::{
    PR_PREVIEW_COMPARE_CLOSE_ID, PR_PREVIEW_COMPARE_COPY_ID, PR_PREVIEW_COMPARE_ID,
    PR_PREVIEW_COMPARE_START_ID, PR_PREVIEW_COMPARISON_SELECTOR,
};
use crate::model::{ComparisonAction, ComparisonView, PreviewSide, RepositoryPullRequestsAction};
use crate::molecules::ruled_section;
use crate::organisms::RepositoryPullRequestsHandler;

pub(super) fn comparison_controls(
    view: &ComparisonView,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    let control = |id: &'static str, label: &'static str, action: ComparisonAction| {
        let action = RepositoryPullRequestsAction::Comparison(action);
        secondary_button(id, label, action_click(on_action, action))
    };
    ruled_section(PR_PREVIEW_COMPARISON_SELECTOR)
        .child(section_title(copy::PREVIEW_COMPARE_TITLE))
        .child(
            layout::inline(layout::NORMAL)
                .children(view.can_pin.then(|| {
                    let label = if view.can_close {
                        copy::PREVIEW_COMPARE_REFRESH
                    } else {
                        copy::PREVIEW_COMPARE
                    };
                    control(
                        PR_PREVIEW_COMPARE_ID,
                        label.as_str(),
                        ComparisonAction::Pin(view.number),
                    )
                }))
                .children(view.can_start.then(|| {
                    control(
                        PR_PREVIEW_COMPARE_START_ID,
                        copy::PREVIEW_COMPARE_START.as_str(),
                        ComparisonAction::Start,
                    )
                }))
                .children(view.can_copy.then(|| {
                    control(
                        PR_PREVIEW_COMPARE_COPY_ID,
                        copy::PREVIEW_COPY_CONFIGURATION.as_str(),
                        ComparisonAction::CopyConfiguration,
                    )
                }))
                .children(view.can_close.then(|| {
                    control(
                        PR_PREVIEW_COMPARE_CLOSE_ID,
                        copy::PREVIEW_COMPARE_CLOSE.as_str(),
                        ComparisonAction::Close,
                    )
                })),
        )
        .children(view.notice.map(muted_text))
        .children(view.stale.then(|| muted_text(copy::PREVIEW_COMPARE_STALE)))
}

pub fn preview_comparison_panel(
    view: &ComparisonView,
    on_action: &RepositoryPullRequestsHandler,
) -> Div {
    comparison_controls(view, on_action)
        .children(lines(&view.revisions))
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
