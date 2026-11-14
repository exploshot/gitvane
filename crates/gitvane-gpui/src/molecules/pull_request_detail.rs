use gpui::prelude::*;
use gpui::{Div, SharedString, div, rgb};

use crate::atoms::{BadgeTone, badge, meta_text};
use crate::copy;
use crate::model::{PullRequestRowDetail, state_pill};
use crate::theme;

fn reviewers_line(reviewers: &[String]) -> SharedString {
    if reviewers.is_empty() {
        return SharedString::from(copy::REPO_PR_NO_REVIEWERS);
    }
    SharedString::from(format!(
        "{}{}",
        copy::REPO_PR_REVIEWERS_PREFIX,
        reviewers.join(copy::REPO_PR_REVIEWERS_SEPARATOR)
    ))
}

pub fn pull_request_detail(detail: &PullRequestRowDetail, expanded: bool) -> Option<Div> {
    (detail != &PullRequestRowDetail::default()).then(|| {
        let description = detail.description.clone().map(|text| {
            let line = div().text_xs().text_color(rgb(theme::palette().text_secondary)).child(text);
            if expanded { line } else { line.truncate() }
        });
        let reviewers = detail.reviewers.as_deref().filter(|_| expanded);
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .children(detail.state.as_ref().map(|state| {
                        let pill = state_pill(state);
                        badge(pill.label, pill.tone)
                    }))
                    .children(detail.checks.clone().map(meta_text))
                    .children(detail.comments.clone().map(meta_text))
                    .children(detail.branches.clone().map(meta_text))
                    .children(detail.labels.as_ref().map(|labels| {
                        div().flex().flex_wrap().gap_2().children(
                            labels.iter().map(|label| badge(label.clone(), BadgeTone::Info)),
                        )
                    })),
            )
            .children(reviewers.map(|list| meta_text(reviewers_line(list))))
            .children(
                detail
                    .decision
                    .as_ref()
                    .filter(|_| expanded)
                    .map(|pill| badge(pill.label.clone(), pill.tone)),
            )
            .children(description)
    })
}
