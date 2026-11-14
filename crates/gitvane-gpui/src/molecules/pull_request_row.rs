use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, rgb};

use crate::atoms::badge;
use crate::copy;
use crate::element_ids::{pull_request_row_id, pull_request_row_selector};
use crate::model::PullRequestRowView;
use crate::theme;

fn meta_text(text: String) -> Div {
    div().text_xs().text_color(rgb(theme::palette().text_muted)).child(SharedString::from(text))
}

pub fn pull_request_row(
    row: &PullRequestRowView,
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
                .child(meta_text(row.repository.clone()))
                .children(row.author.clone().map(meta_text))
                .children(row.account.clone().map(meta_text))
                .children(row.updated.clone().map(meta_text))
                .children(row.pills.iter().map(|pill| badge(pill.label.clone(), pill.tone))),
        )
        .when(clickable, |body| body.cursor_pointer().on_click(on_click));
    div().debug_selector(move || selector).child(body)
}
