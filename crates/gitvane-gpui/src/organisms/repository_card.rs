use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Window, div, px, rgb};

use crate::atoms::{BadgeTone, action_button, badge, muted_text, section_title};
use crate::copy;
use crate::model::{RowBody, RowView};
use crate::molecules::status_line;
use crate::theme;

pub const REPOSITORY_CARD_SELECTOR_PREFIX: &str = "repository-card-";
pub const UNAVAILABLE_STATE_SELECTOR_PREFIX: &str = "unavailable-state-";
pub const REOPEN_ACTION_SELECTOR_PREFIX: &str = "reopen-";

fn body_element(body: &RowBody, path: &str) -> Div {
    match body {
        RowBody::Loading => div().child(muted_text(copy::LOADING)),
        RowBody::Ready(summary) => status_line(&summary.head, &summary.changes, &summary.sync),
        RowBody::Stale(summary) => div()
            .flex()
            .flex_col()
            .gap_1()
            .child(muted_text(copy::STALE))
            .child(status_line(&summary.head, &summary.changes, &summary.sync)),
        RowBody::Unavailable(message) => {
            let selector = format!("{UNAVAILABLE_STATE_SELECTOR_PREFIX}{path}");
            div()
                .debug_selector(move || selector)
                .flex()
                .flex_col()
                .gap_1()
                .child(badge(copy::UNAVAILABLE_BADGE, BadgeTone::Danger))
                .child(muted_text(*message))
        }
        RowBody::RemoteClosed => {
            let selector = format!("{UNAVAILABLE_STATE_SELECTOR_PREFIX}{path}");
            div()
                .debug_selector(move || selector)
                .flex()
                .flex_col()
                .gap_1()
                .child(badge(copy::UNAVAILABLE_BADGE, BadgeTone::Warning))
                .child(muted_text(copy::REMOTE_CLOSED))
        }
    }
}

pub fn repository_card(
    row: &RowView,
    reopening: bool,
    on_action: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let card_selector = format!("{REPOSITORY_CARD_SELECTOR_PREFIX}{}", row.path);
    let action = row.action.map(|_| {
        let selector = format!("{REOPEN_ACTION_SELECTOR_PREFIX}{}", row.path);
        let id = SharedString::from(selector.clone());
        let label = if reopening { copy::REOPENING } else { copy::REOPEN };
        div()
            .debug_selector(move || selector)
            .child(action_button(id, label, !reopening, on_action))
    });
    div()
        .debug_selector(move || card_selector)
        .flex()
        .flex_col()
        .gap_2()
        .min_w(px(theme::CARD_MIN_WIDTH_PX))
        .p_4()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::BORDER))
        .bg(rgb(theme::SURFACE))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_title(SharedString::from(row.title.clone())))
                .children(
                    row.needs_attention.then(|| badge(copy::ATTENTION_BADGE, BadgeTone::Warning)),
                ),
        )
        .child(muted_text(SharedString::from(row.path.clone())))
        .child(body_element(&row.body, &row.path))
        .children(action)
}
