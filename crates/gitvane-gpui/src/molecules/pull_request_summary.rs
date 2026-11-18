use gitvane_core::dashboard_pull_requests::{
    DashboardPullRequestCounts, DashboardPullRequestFilter,
};
use gpui::prelude::*;
use gpui::{Div, div};

use crate::atoms::{ButtonKind, ClickHandler, button, count_badge, muted_text};
use crate::copy;
use crate::element_ids::{PR_SUMMARY_OPEN_ID, PR_SUMMARY_SELECTOR};
use crate::model::filter_label;
use crate::molecules::{panel, panel_title, skeleton};

#[derive(Clone, Copy)]
pub enum PullRequestSummaryState {
    Loading,
    Ready(DashboardPullRequestCounts),
}

fn count_line(filter: DashboardPullRequestFilter, counts: DashboardPullRequestCounts) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .child(muted_text(filter_label(filter)))
        .child(count_badge(counts.of(filter).to_string()))
}

pub fn pull_request_summary(state: PullRequestSummaryState, on_open: ClickHandler) -> Div {
    let lines = match state {
        PullRequestSummaryState::Loading => vec![skeleton()],
        PullRequestSummaryState::Ready(counts) => DashboardPullRequestFilter::ORDERED
            .into_iter()
            .map(|filter| count_line(filter, counts).into_any_element())
            .collect(),
    };
    let body = div()
        .flex()
        .flex_col()
        .gap_2()
        .children(lines)
        .child(button(
            ButtonKind::Secondary,
            PR_SUMMARY_OPEN_ID,
            copy::PR_SUMMARY_OPEN,
            true,
            move |event, window, cx| on_open(event, window, cx),
        ))
        .into_any_element();
    panel(PR_SUMMARY_SELECTOR, panel_title(copy::PR_CARD_TITLE, Vec::new()), Some(body))
}
