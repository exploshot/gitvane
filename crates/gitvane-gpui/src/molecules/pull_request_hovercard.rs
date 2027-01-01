use crate::molecules::content_layout as layout;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{Div, Stateful, div, px, rgb};
use gpui_base::v_flex;

use crate::atoms::{ClickHandler, SharedClickHandler, badge, text_action};
use crate::copy;
use crate::element_ids::{
    PR_HOVERCARD_BROWSER_ID, PR_HOVERCARD_ID, PR_HOVERCARD_NUMBER_ID, PR_HOVERCARD_OPEN_ID,
};
use crate::model::PullRequestRowView;
use crate::molecules::{
    ci_status, hovercard_frame, hovercard_header, hovercard_note, pull_request_summary,
};
use crate::theme;

fn review_status(row: &PullRequestRowView) -> Option<Div> {
    row.detail.decision.as_ref().map(|decision| {
        layout::inline(px(theme::SPACE_4_PX))
            .child(hovercard_note(copy::COMMON_REVIEW))
            .child(badge(decision.label.clone(), decision.tone))
    })
}

pub fn pull_request_hovercard(
    row: &PullRequestRowView,
    on_open: SharedClickHandler,
    on_browser: Option<ClickHandler>,
) -> Stateful<Div> {
    let open = || -> ClickHandler {
        let on_open = Rc::clone(&on_open);
        Box::new(move |event, window, cx| on_open(event, window, cx))
    };
    let number = text_action(PR_HOVERCARD_NUMBER_ID, copy::pr_number(row.number), Some(open()));
    hovercard_frame(
        PR_HOVERCARD_ID,
        hovercard_header().child(div().truncate().child(row.repository.clone())),
        v_flex().child(pull_request_summary(row, number)).child(
            layout::inline(px(theme::SPACE_12_PX))
                .text_color(rgb(theme::palette().text_secondary))
                .children(row.detail.ci.as_ref().map(|ci| ci_status(&row.key, ci)))
                .children(review_status(row)),
        ),
        [(PR_HOVERCARD_OPEN_ID, copy::COMMON_OPEN_PULL_REQUEST, Some(open()))],
        on_browser.map(|handler| (PR_HOVERCARD_BROWSER_ID, handler)),
    )
}
