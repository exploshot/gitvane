use gpui::prelude::*;
use gpui::{Div, SharedString, div, rgb};

use crate::atoms::{BadgeTone, badge, heading, meta_text, muted_text};
use crate::copy;
use crate::model::{PullRequestRowView, state_pill};
use crate::molecules::author_chip;
use crate::theme;

fn section(title: &'static str, body: Div) -> Div {
    div().flex().flex_col().gap_1().child(meta_text(title)).child(body.min_w_0())
}

fn reviewers_line(reviewers: &[String]) -> SharedString {
    if reviewers.is_empty() {
        return SharedString::from(copy::REPO_PR_NO_REVIEWERS);
    }
    SharedString::from(reviewers.join(copy::REPO_PR_REVIEWERS_SEPARATOR))
}

fn pill_row(row: &PullRequestRowView) -> Div {
    let state = row.detail.state.as_ref().map(state_pill);
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(meta_text(copy::pr_number(row.number)))
        .children(state.map(|pill| badge(pill.label, pill.tone)))
        .children(row.pills.iter().map(|pill| badge(pill.label.clone(), pill.tone)))
}

fn byline(row: &PullRequestRowView) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .children(row.author.as_deref().map(author_chip))
        .children(row.updated.clone().map(meta_text))
}

pub fn pull_request_overview(row: &PullRequestRowView, actions: Div) -> Div {
    let detail = &row.detail;
    div()
        .flex()
        .flex_col()
        .gap_3()
        .p_3()
        .child(heading(SharedString::from(row.title.clone())).min_w_0())
        .child(pill_row(row))
        .child(byline(row))
        .child(actions)
        .children(detail.branches.clone().map(|branches| {
            section(copy::REPO_PR_SECTION_BRANCHES, muted_text(SharedString::from(branches)))
        }))
        .children(detail.reviewers.as_deref().map(|reviewers| {
            section(copy::REPO_PR_SECTION_REVIEWERS, muted_text(reviewers_line(reviewers)))
        }))
        .children(detail.checks.clone().map(|checks| {
            section(copy::REPO_PR_SECTION_CHECKS, muted_text(SharedString::from(checks)))
        }))
        .children(detail.comments.clone().map(meta_text))
        .children(detail.labels.as_ref().filter(|labels| !labels.is_empty()).map(|labels| {
            section(
                copy::REPO_PR_SECTION_LABELS,
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .children(labels.iter().map(|label| badge(label.clone(), BadgeTone::Info))),
            )
        }))
        .children(detail.description.clone().map(|text| {
            section(
                copy::REPO_PR_SECTION_DESCRIPTION,
                div().text_sm().text_color(rgb(theme::palette().text_secondary)).child(text),
            )
        }))
}
