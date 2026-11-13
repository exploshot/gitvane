use gpui::prelude::*;
use gpui::{Div, SharedString, div, rgb};

use crate::atoms::{ClickHandler, action_button, muted_text, section_title};
use crate::copy;
use crate::element_ids::ConfirmationIds;
use crate::theme;

pub fn danger_panel() -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::palette().danger))
}

pub fn discard_confirmation(
    ids: ConfirmationIds,
    title: &'static str,
    subject: &str,
    warning: &'static str,
    confirm_label: &'static str,
    on_confirm: ClickHandler,
    on_cancel: ClickHandler,
) -> Div {
    danger_panel()
        .debug_selector(|| ids.selector.to_owned())
        .bg(rgb(theme::palette().surface_raised))
        .child(section_title(title))
        .child(muted_text(SharedString::from(subject.to_owned())))
        .child(muted_text(warning))
        .child(
            div()
                .flex()
                .gap_2()
                .child(
                    action_button(ids.confirm_id, confirm_label, true, move |event, window, cx| {
                        on_confirm(event, window, cx)
                    })
                    .debug_selector(move || ids.confirm_id.to_owned()),
                )
                .child(action_button(
                    ids.cancel_id,
                    copy::ACTION_CANCEL,
                    true,
                    move |event, window, cx| on_cancel(event, window, cx),
                )),
        )
}
