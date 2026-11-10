use gpui::prelude::*;
use gpui::{Div, SharedString, div, rgb};

use crate::atoms::{ClickHandler, action_button, muted_text, section_title};
use crate::copy;
use crate::element_ids::{DISCARD_CANCEL_ID, DISCARD_CONFIRM_ID, DISCARD_CONFIRM_SELECTOR};
use crate::theme;

pub fn discard_confirmation(
    title: &'static str,
    subject: &str,
    warning: &'static str,
    confirm_label: &'static str,
    on_confirm: ClickHandler,
    on_cancel: ClickHandler,
) -> Div {
    div()
        .debug_selector(|| DISCARD_CONFIRM_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::DANGER))
        .bg(rgb(theme::palette().surface_raised))
        .child(section_title(title))
        .child(muted_text(SharedString::from(subject.to_owned())))
        .child(muted_text(warning))
        .child(
            div()
                .flex()
                .gap_2()
                .child(action_button(
                    DISCARD_CONFIRM_ID,
                    confirm_label,
                    true,
                    move |event, window, cx| on_confirm(event, window, cx),
                ))
                .child(action_button(
                    DISCARD_CANCEL_ID,
                    copy::ACTION_CANCEL,
                    true,
                    move |event, window, cx| on_cancel(event, window, cx),
                )),
        )
}
