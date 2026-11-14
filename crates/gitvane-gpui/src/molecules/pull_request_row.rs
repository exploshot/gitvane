use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, rgb};

use crate::atoms::{BadgeTone, badge, meta_text};
use crate::copy;
use crate::element_ids::{pull_request_row_id, pull_request_row_selector};
use crate::model::{PullRequestRowView, state_pill};
use crate::theme;

pub fn pull_request_row(
    row: &PullRequestRowView,
    shows_repository: bool,
    clickable: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let selector = pull_request_row_selector(&row.key);
    let body: Stateful<Div> = div()
        .id(pull_request_row_id(&row.key))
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
                .flex_wrap()
                .items_center()
                .gap_2()
                .children(shows_repository.then(|| meta_text(row.repository.clone())))
                .children(row.author.clone().map(meta_text))
                .children(row.account.clone().map(meta_text))
                .children(row.updated.clone().map(meta_text))
                .children(row.pills.iter().map(|pill| badge(pill.label.clone(), pill.tone))),
        )
        .children(detail_line(row))
        .children(row.detail.description.clone().map(|text| {
            div().text_xs().text_color(rgb(theme::palette().text_secondary)).truncate().child(text)
        }))
        .when(clickable, |body| body.cursor_pointer().on_click(on_click));
    div().debug_selector(move || selector).child(body)
}

fn detail_line(row: &PullRequestRowView) -> Option<Div> {
    let detail = &row.detail;
    let has_detail = detail.state.is_some()
        || detail.checks.is_some()
        || detail.comments.is_some()
        || detail.branches.is_some()
        || !detail.labels.is_empty();
    has_detail.then(|| {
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
            .children(detail.labels.iter().map(|label| badge(label.clone(), BadgeTone::Info)))
    })
}
