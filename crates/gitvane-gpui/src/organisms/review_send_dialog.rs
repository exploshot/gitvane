use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, Div, ElementId, FocusHandle, SharedString, Stateful};

use super::local_review::LocalReviewHandler;
use super::modal_overlay::{FormDialog, form_dialog};
use crate::atoms::{ButtonKind, action_press, action_press_if, button, muted_text};
use crate::copy;
use crate::element_ids::{
    LOCAL_REVIEW_SEND_AGENT_CANCEL_ID, LOCAL_REVIEW_SEND_AGENT_CONFIRM_ID,
    LOCAL_REVIEW_SEND_AGENT_SELECTOR, LOCAL_REVIEW_UNVERIFIED_PREFIX,
};
use crate::model::{LocalReviewAction, PendingSend};
use crate::molecules::{section_caption, toggle_chip};
use gpui_base::v_flex;

pub fn review_send_dialog(
    sending: &PendingSend,
    focus: &FocusHandle,
    on_action: &LocalReviewHandler,
) -> AnyElement {
    form_dialog(
        FormDialog {
            selector: LOCAL_REVIEW_SEND_AGENT_SELECTOR,
            title: copy::LOCAL_REVIEW_SEND_AGENT_TITLE,
            body: v_flex()
                .child(SharedString::from(copy::local_review_send_recipient(&sending.recipient)))
                .children(
                    sending.message.clone().map(|message| muted_text(SharedString::from(message))),
                )
                .children(
                    (!sending.unverified.is_empty())
                        .then(|| section_caption(copy::LOCAL_REVIEW_UNVERIFIED_HEADING, None)),
                )
                .children(sending.unverified.iter().enumerate().map(|(index, comment)| {
                    let pressed = sending.chosen.contains(&comment.key);
                    v_flex()
                        .child(include_chip(index, pressed, on_action))
                        .child(muted_text(SharedString::from(comment.note.clone())))
                })),
            cancel: button(
                ButtonKind::Secondary,
                LOCAL_REVIEW_SEND_AGENT_CANCEL_ID,
                copy::CANCEL,
                action_press(on_action, LocalReviewAction::CancelSend),
            ),
            submit: button(
                ButtonKind::Primary,
                LOCAL_REVIEW_SEND_AGENT_CONFIRM_ID,
                copy::LOCAL_REVIEW_SEND_AGENT_CONFIRM,
                action_press_if(
                    sending.message.is_some(),
                    on_action,
                    LocalReviewAction::ConfirmSend,
                ),
            ),
        },
        focus,
        on_action,
        LocalReviewAction::CancelSend,
    )
}

fn include_chip(index: usize, pressed: bool, on_action: &LocalReviewHandler) -> Stateful<Div> {
    let handler = Rc::clone(on_action);
    toggle_chip(
        ElementId::from(SharedString::from(format!("{LOCAL_REVIEW_UNVERIFIED_PREFIX}{index}"))),
        copy::LOCAL_REVIEW_UNVERIFIED_INCLUDE.to_owned(),
        pressed,
        true,
        move |_, _, cx| handler(LocalReviewAction::ToggleUnverified(index), cx),
    )
}
