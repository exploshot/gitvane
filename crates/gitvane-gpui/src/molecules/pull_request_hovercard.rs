use gpui::prelude::*;
use gpui::{Div, Stateful, div, px, rgb};
use gpui_base::{h_flex, v_flex};

use crate::atoms::{ClickHandler, badge, meta_text, text_action};
use crate::copy;
use crate::element_ids::{PR_HOVERCARD_BROWSER_ID, PR_HOVERCARD_ID, PR_HOVERCARD_OPEN_ID};
use crate::model::PullRequestRowView;
use crate::molecules::{ci_status, hovercard_frame, hovercard_header, pull_request_summary};
use crate::theme;

fn review_status(row: &PullRequestRowView) -> Option<Div> {
    row.detail.decision.as_ref().map(|decision| {
        h_flex()
            .gap(px(theme::SPACE_4_PX))
            .child(meta_text(copy::PR_HOVERCARD_REVIEW))
            .child(badge(decision.label.clone(), decision.tone))
    })
}

pub fn pull_request_hovercard(
    row: &PullRequestRowView,
    on_open: ClickHandler,
    on_browser: Option<ClickHandler>,
) -> Stateful<Div> {
    hovercard_frame(PR_HOVERCARD_ID)
        .child(hovercard_header().child(div().truncate().child(row.repository.clone())))
        .child(
            v_flex()
                .gap(px(theme::SPACE_12_PX))
                .p(px(theme::SPACE_14_PX))
                .child(pull_request_summary(row))
                .child(
                    h_flex()
                        .gap(px(theme::SPACE_12_PX))
                        .text_color(rgb(theme::palette().text_secondary))
                        .children(row.detail.ci.as_ref().map(|ci| ci_status(&row.key, ci)))
                        .children(review_status(row)),
                )
                .child(text_action(PR_HOVERCARD_OPEN_ID, copy::PR_HOVERCARD_OPEN, Some(on_open)))
                .children(on_browser.map(|handler| {
                    text_action(PR_HOVERCARD_BROWSER_ID, copy::REPO_PR_OPEN_BROWSER, Some(handler))
                })),
        )
}
