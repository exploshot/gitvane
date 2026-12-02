use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div};

use crate::atoms::{Avatar, TooltipExt, avatar, label_badge, status_dot};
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

fn reviewer_picture(reviewer: &ReviewerView) -> Avatar {
    let picture = avatar(initials(&reviewer.login), theme::ISSUE_AVATAR_PX)
        .image(reviewer.avatar.clone());
    if reviewer.team { picture } else { picture.login(reviewer.login.clone()) }
}

fn reviewer_avatar(id: SharedString, reviewer: &ReviewerView) -> Stateful<Div> {
    div()
        .id(id)
        .card_hint(reviewer_card(reviewer))
        .flex()
        .flex_none()
        .items_center()
        .gap_0p5()
        .child(reviewer_picture(reviewer))
        .children(reviewer.state.as_ref().map(|state| status_dot(state.tone.color())))
}

pub fn assignee_stack(key: &str, assignees: &[ReviewerView]) -> Div {
    div().flex().flex_wrap().items_center().gap_1().children(
        assignees.iter().map(|assignee| {
            reviewer_avatar(pull_request_assignee_id(key, &assignee.login), assignee)
        }),
    )
}

pub fn reviewer_stack(key: &str, reviewers: Option<&[ReviewerView]>) -> Div {
    div().flex().flex_none().items_center().gap_1().children(
        reviewers.into_iter().flatten().take(theme::REPO_PR_REVIEWER_AVATARS_MAX).map(|reviewer| {
            reviewer_avatar(pull_request_reviewer_id(key, reviewer.team, &reviewer.login), reviewer)
        }),
    )
}

pub fn label_badges(labels: Option<&[LabelView]>, limit: usize) -> impl Iterator<Item = Div> {
    labels
        .into_iter()
        .flatten()
        .take(limit)
        .map(|label| div().flex_none().child(label_badge(label.name.clone(), label.color)))
}
