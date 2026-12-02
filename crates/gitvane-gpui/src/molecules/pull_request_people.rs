use gpui::prelude::*;
use gpui::{Div, Stateful, div};

use crate::atoms::{TooltipExt, avatar, label_badge, status_dot};
use crate::copy;
use crate::element_ids::{pull_request_assignee_id, pull_request_reviewer_id};
use crate::model::{LabelView, ReviewerView, TooltipCard, initials};
use crate::theme;

fn reviewer_card(reviewer: &ReviewerView) -> TooltipCard {
    let card = TooltipCard::titled(reviewer.login.clone());
    match &reviewer.state {
        Some(state) => card.row(copy::REPO_PR_REVIEWER_STATE, state.label.clone()),
        None => card,
    }
}

fn reviewer_avatar(key: &str, reviewer: &ReviewerView) -> Stateful<Div> {
    div()
        .id(pull_request_reviewer_id(key, reviewer.team, &reviewer.login))
        .card_hint(reviewer_card(reviewer))
        .flex()
        .flex_none()
        .items_center()
        .gap_0p5()
        .child(
            avatar(initials(&reviewer.login), theme::ISSUE_AVATAR_PX)
                .image(reviewer.avatar.clone()),
        )
        .children(reviewer.state.as_ref().map(|state| status_dot(state.tone.color())))
}

pub fn assignee_stack(key: &str, assignees: &[ReviewerView]) -> Div {
    div().flex().flex_wrap().items_center().gap_1().children(assignees.iter().map(|assignee| {
        div()
            .id(pull_request_assignee_id(key, &assignee.login))
            .card_hint(TooltipCard::titled(assignee.login.clone()))
            .flex_none()
            .child(
                avatar(initials(&assignee.login), theme::ISSUE_AVATAR_PX)
                    .image(assignee.avatar.clone()),
            )
    }))
}

pub fn reviewer_stack(key: &str, reviewers: Option<&[ReviewerView]>) -> Div {
    div().flex().flex_none().items_center().gap_1().children(
        reviewers
            .into_iter()
            .flatten()
            .take(theme::REPO_PR_REVIEWER_AVATARS_MAX)
            .map(|reviewer| reviewer_avatar(key, reviewer)),
    )
}

pub fn label_badges(labels: Option<&[LabelView]>, limit: usize) -> impl Iterator<Item = Div> {
    labels
        .into_iter()
        .flatten()
        .take(limit)
        .map(|label| div().flex_none().child(label_badge(label.name.clone(), label.color)))
}
