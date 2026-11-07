use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Window, div};

use crate::atoms::{BadgeTone, action_button, badge, muted_text};
use crate::copy;
use crate::element_ids::{attention_action_id, attention_action_selector, attention_row_selector};
use crate::model::AttentionView;

pub fn attention_row(
    item: &AttentionView,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let selector = attention_row_selector(&item.path);
    let action_selector = attention_action_selector(&item.path);
    let action_id = attention_action_id(&item.path);
    div()
        .debug_selector(move || selector)
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .py_1()
        .child(
            div()
                .flex()
                .flex_col()
                .child(div().child(SharedString::from(item.title.text().to_owned())))
                .child(muted_text(SharedString::from(item.label.clone()))),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .children(item.stale.then(|| badge(copy::ATTENTION_STALE, BadgeTone::Warning)))
                .children(item.checking.then(|| badge(copy::CHECKING, BadgeTone::Neutral)))
                .child(div().debug_selector(move || action_selector).child(action_button(
                    action_id,
                    item.button,
                    true,
                    on_click,
                ))),
        )
}
