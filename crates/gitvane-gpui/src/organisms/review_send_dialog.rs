use gpui::prelude::*;
use gpui::{AnyElement, FocusHandle, SharedString};

use super::local_review::LocalReviewHandler;
use super::modal_overlay::{FormDialog, form_dialog};
use crate::atoms::{ButtonKind, action_press, button, muted_text};
use crate::copy;
use crate::element_ids::{
    LOCAL_REVIEW_SEND_AGENT_CANCEL_ID, LOCAL_REVIEW_SEND_AGENT_CONFIRM_ID,
    LOCAL_REVIEW_SEND_AGENT_SELECTOR,
};
use crate::model::{LocalReviewAction, PendingSend};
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
                .child(muted_text(SharedString::from(sending.message.clone()))),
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
                action_press(on_action, LocalReviewAction::ConfirmSend),
            ),
        },
        focus,
        on_action,
        LocalReviewAction::CancelSend,
    )
}
