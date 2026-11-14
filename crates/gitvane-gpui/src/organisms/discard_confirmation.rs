use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::{ClickHandler, action_button, muted_text, section_title};
use crate::copy;
use crate::element_ids::ConfirmationIds;
use crate::model::{ConsequenceView, ManagementConfirmation};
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

pub fn modal_frame(content: Div) -> Div {
    div()
        .absolute()
        .size_full()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .child(div().w(px(theme::CONFIRM_MODAL_WIDTH_PX)).child(content))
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
    let text = ManagementConfirmation {
        title,
        warning,
        confirm: confirm_label,
        subject: subject.to_owned(),
    };
    consequence_confirmation(ids, &text, &ConsequenceView::none(), on_confirm, on_cancel)
}

pub fn consequence_confirmation(
    ids: ConfirmationIds,
    text: &ManagementConfirmation,
    consequence: &ConsequenceView,
    on_confirm: ClickHandler,
    on_cancel: ClickHandler,
) -> Div {
    let danger = rgb(theme::palette().danger);
    danger_panel()
        .debug_selector(|| ids.selector.to_owned())
        .bg(rgb(theme::palette().surface_raised))
        .child(section_title(text.title))
        .child(muted_text(SharedString::from(text.subject.clone())))
        .child(muted_text(text.warning))
        .children(consequence.lines.iter().cloned().map(muted_text))
        .children(
            (!consequence.blockers.is_empty())
                .then(|| muted_text(copy::CONSEQUENCE_BLOCKERS_HEADING).text_color(danger)),
        )
        .children(
            consequence
                .blockers
                .iter()
                .cloned()
                .map(|blocker| muted_text(blocker).text_color(danger)),
        )
        .child(
            div()
                .flex()
                .gap_2()
                .child(
                    action_button(
                        ids.confirm_id,
                        text.confirm,
                        consequence.confirmable,
                        move |event, window, cx| on_confirm(event, window, cx),
                    )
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
