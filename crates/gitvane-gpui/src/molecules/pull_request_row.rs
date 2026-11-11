use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Stateful, Window, div, rgb};

use crate::atoms::{ClickHandler, badge, muted_text, text_action};
use crate::copy;
use crate::element_ids::{ci_trends_id, pull_request_row_id, pull_request_row_selector};
use crate::model::PullRequestRowView;
use crate::theme;

pub fn pull_request_row(
    row: &PullRequestRowView,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_trends: Option<ClickHandler>,
) -> Div {
    let selector = pull_request_row_selector(&row.key);
    let clickable = row.web_url.is_some();
    let body: Stateful<Div> = div()
        .id(pull_request_row_id(&row.key))
        .flex()
        .flex_col()
        .gap_1()
        .py_1()
        .child(div().child(SharedString::from(row.title.clone())))
        .child(muted_text(SharedString::from(format!("{} #{}", row.repository, row.number))))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .children(row.pills.iter().map(|pill| badge(pill.label.clone(), pill.tone)))
                .children(row.account.clone().map(|account| {
                    div().text_xs().text_color(rgb(theme::palette().text_muted)).child(account)
                }))
                .children(row.updated.clone().map(|updated| {
                    div()
                        .ml_auto()
                        .text_xs()
                        .text_color(rgb(theme::palette().text_muted))
                        .child(updated)
                })),
        )
        .when(clickable, |body| body.cursor_pointer().on_click(on_click));
    div().debug_selector(move || selector).child(body).children(on_trends.map(|handler| {
        text_action(ci_trends_id(&row.key), copy::CI_OPEN, true, move |event, window, cx| {
            handler(event, window, cx)
        })
    }))
}
