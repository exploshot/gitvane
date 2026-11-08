use gpui::prelude::*;
use gpui::{Div, Stateful, div, px, rgb};

use crate::copy;
use crate::element_ids::{MESSAGE_LIST_ID, MESSAGE_LIST_SELECTOR, message_entry_selector};
use crate::messages::Message;
use crate::theme;

fn entry_row(message: &Message) -> Div {
    let selector = message_entry_selector(message.id);
    div()
        .debug_selector(move || selector)
        .flex()
        .flex_col()
        .py_1()
        .child(div().child(message.summary.clone()))
        .children(
            message
                .detail
                .clone()
                .map(|detail| div().text_xs().text_color(rgb(theme::TEXT_MUTED)).child(detail)),
        )
}

pub fn message_list(entries: &[Message]) -> Stateful<Div> {
    div()
        .id(MESSAGE_LIST_ID)
        .debug_selector(|| MESSAGE_LIST_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .max_h(px(theme::MESSAGE_LIST_MAX_HEIGHT_PX))
        .overflow_y_scroll()
        .p_3()
        .border_t_1()
        .border_color(rgb(theme::BORDER))
        .bg(rgb(theme::SURFACE))
        .child(div().text_xs().text_color(rgb(theme::TEXT_MUTED)).child(copy::MESSAGES_TITLE))
        .children(entries.is_empty().then(|| div().child(copy::MESSAGES_EMPTY)))
        .children(entries.iter().rev().map(entry_row))
}
