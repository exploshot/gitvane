use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, FontWeight, SharedString, Window, div, rgb};

use crate::atoms::{BadgeTone, IconName, action_button, badge, icon};
use crate::copy;
use crate::element_ids::{attention_action_id, attention_action_selector, attention_row_selector};
use crate::model::AttentionView;
use crate::theme;

pub fn attention_row(
    item: &AttentionView,
    glyph: IconName,
    urgent: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let selector = attention_row_selector(&item.path);
    let action_selector = attention_action_selector(&item.path);
    let action_id = attention_action_id(&item.path);
    let tone = if urgent { theme::palette().danger } else { theme::palette().text_secondary };
    div()
        .debug_selector(move || selector)
        .flex()
        .items_center()
        .gap_3()
        .py_1()
        .child(icon(glyph, tone))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(SharedString::from(item.title.clone())),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(tone))
                        .child(SharedString::from(item.label.clone())),
                ),
        )
        .children(item.stale.then(|| badge(copy::ATTENTION_STALE, BadgeTone::Warning)))
        .children(item.checking.then(|| badge(copy::CHECKING, BadgeTone::Neutral)))
        .child(div().debug_selector(move || action_selector).child(action_button(
            action_id,
            item.button,
            true,
            on_click,
        )))
}
