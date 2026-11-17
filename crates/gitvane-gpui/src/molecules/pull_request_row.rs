use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{avatar, badge, meta_text};
use crate::copy;
use crate::element_ids::{pull_request_row_id, pull_request_row_selector};
use crate::model::{PullRequestRowView, initials};
use crate::molecules::pull_request_detail;
use crate::theme;

pub fn pull_request_row(
    row: &PullRequestRowView,
    shows_repository: bool,
    clickable: bool,
    fixed: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let selector = pull_request_row_selector(&row.key);
    div()
        .id(pull_request_row_id(&row.key))
        .debug_selector(move || selector)
        .flex()
        .flex_col()
        .gap_1()
        .py_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(rgb(theme::palette().text_muted))
                        .child(copy::pr_number(row.number)),
                )
                .child(div().min_w_0().truncate().child(SharedString::from(row.title.clone()))),
        )
        .child(
            div()
                .flex()
                .when(fixed, |chips| chips.overflow_hidden())
                .when(!fixed, |chips| chips.flex_wrap())
                .items_center()
                .gap_2()
                .children(shows_repository.then(|| meta_text(row.repository.clone())))
                .children(row.author.as_deref().map(author_chip))
                .children(row.account.clone().map(meta_text))
                .children(row.updated.clone().map(meta_text))
                .children(row.pills.iter().map(|pill| badge(pill.label.clone(), pill.tone))),
        )
        .children(pull_request_detail(&row.detail, false))
        .when(clickable, |body| body.cursor_pointer().on_click(on_click))
        .when(fixed, |body| body.h(px(theme::REPO_PR_ROW_HEIGHT_PX)).overflow_hidden())
}

pub fn author_chip(author: &str) -> Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(avatar(initials(author), theme::ISSUE_AVATAR_PX))
        .child(meta_text(author.to_owned()))
}
