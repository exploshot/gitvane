use gpui::prelude::*;
use gpui::{
    App, ClickEvent, Div, Hsla, SharedString, Stateful, Window, div, px, rgb, transparent_black,
};

use shared_types::pr_query::PrQueryState;

use crate::atoms::{BadgeTone, IconName, avatar, badge, icon, meta_text, status_dot};
use crate::copy;
use crate::element_ids::{pull_request_row_id, pull_request_row_selector};
use crate::model::{PullRequestRowView, ReviewerView, initials};
use crate::theme;

const ROW_LABEL_LIMIT: usize = 2;

fn state_icon(row: &PullRequestRowView) -> Option<impl IntoElement> {
    let palette = theme::palette();
    let (name, color) = match row.detail.state.as_ref()? {
        PrQueryState::Open => (IconName::GitPullRequest, palette.success),
        PrQueryState::Merged => (IconName::GitMerge, palette.accent),
        PrQueryState::Closed | PrQueryState::Locked => (IconName::CircleX, palette.danger),
    };
    Some(icon(name, color))
}

fn reviewer_avatar(reviewer: &ReviewerView) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_0p5()
        .child(avatar(initials(&reviewer.login), theme::ISSUE_AVATAR_PX))
        .children(reviewer.state.as_ref().map(|state| status_dot(state.tone.color())))
}

pub fn pull_request_row(
    row: &PullRequestRowView,
    shows_repository: bool,
    selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let selector = pull_request_row_selector(&row.key);
    let palette = theme::palette();
    let edge: Hsla = if selected { rgb(palette.accent).into() } else { transparent_black() };
    div()
        .id(pull_request_row_id(&row.key))
        .debug_selector(move || selector)
        .flex()
        .flex_col()
        .justify_center()
        .gap_1()
        .px_2()
        .h(px(theme::REPO_PR_ROW_HEIGHT_PX))
        .overflow_hidden()
        .border_l_2()
        .border_color(edge)
        .when(selected, |body| body.bg(palette.accent_bg.rgba()))
        .hover(|hover| hover.bg(rgb(palette.wash_hover)))
        .cursor_pointer()
        .on_click(on_click)
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .children(state_icon(row))
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(rgb(palette.text_muted))
                        .child(copy::pr_number(row.number)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(row.title.clone())),
                )
                .child(
                    div().flex().flex_none().items_center().gap_1().children(
                        row.detail
                            .reviewers
                            .iter()
                            .flatten()
                            .take(theme::REPO_PR_REVIEWER_AVATARS_MAX)
                            .map(reviewer_avatar),
                    ),
                )
                .child(
                    div().flex().flex_none().items_center().gap_1().children(
                        row.pills.iter().map(|pill| badge(pill.label.clone(), pill.tone)),
                    ),
                ),
        )
        .child(
            div()
                .flex()
                .overflow_hidden()
                .items_center()
                .gap_2()
                .children(shows_repository.then(|| meta_text(row.repository.clone())))
                .children(row.author.as_deref().map(author_chip))
                .children(row.account.clone().map(meta_text))
                .children(row.updated.clone().map(meta_text))
                .children(row.detail.comments.clone().map(meta_text))
                .children(
                    row.detail.labels.iter().flatten().take(ROW_LABEL_LIMIT).map(|label| {
                        div().flex_none().child(badge(label.clone(), BadgeTone::Info))
                    }),
                ),
        )
}

pub fn author_chip(author: &str) -> Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(avatar(initials(author), theme::ISSUE_AVATAR_PX))
        .child(meta_text(author.to_owned()))
}
