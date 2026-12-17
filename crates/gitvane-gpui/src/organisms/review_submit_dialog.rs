use gpui::prelude::*;
use gpui::{AnyElement, App, Div, FocusHandle, KeyDownEvent, Window, deferred};

use crate::atoms::{ActionHandler, SurfaceVariant, section_title, surface};
use crate::copy;
use crate::element_ids::{
    REVIEW_SUBMIT_BODY_ID, REVIEW_SUBMIT_CANCEL_ID, REVIEW_SUBMIT_CONFIRM_ID,
};
use crate::molecules::{DraftEditor, draft_editor};
use crate::organisms::provider_review::{ReviewAction, ReviewHandler};
use crate::organisms::{FocusTrap, modal_frame};
use crate::theme;

const DIALOG_PRIORITY: usize = 1;

pub struct ReviewSubmitDialog<'a, A = ReviewAction> {
    pub title: &'a str,
    pub placeholder: &'static str,
    pub confirm_label: &'static str,
    pub busy_label: &'static str,
    pub confirm: A,
    pub cancel: A,
    pub type_text: fn(String) -> A,
    pub body: &'a str,
    pub submitting: bool,
    pub blocked: Option<&'static str>,
}

pub fn review_submit_panel<A: Clone + 'static>(
    dialog: &ReviewSubmitDialog<'_, A>,
    on_action: &ActionHandler<A>,
) -> Div {
    surface(SurfaceVariant::Menu).gap_2().child(section_title(dialog.title)).child(draft_editor(
        DraftEditor {
            field: REVIEW_SUBMIT_BODY_ID.into(),
            save_id: REVIEW_SUBMIT_CONFIRM_ID.into(),
            cancel_id: REVIEW_SUBMIT_CANCEL_ID.into(),
            placeholder: dialog.placeholder,
            save_label: if dialog.submitting { dialog.busy_label } else { dialog.confirm_label },
            cancel_label: copy::CANCEL,
            buffer: dialog.body,
            height_px: theme::REVIEW_BODY_MIN_HEIGHT_PX,
            blocked: dialog.blocked,
            busy: dialog.submitting,
            readonly: dialog.submitting,
            autofocus: true,
            type_text: dialog.type_text,
            save: dialog.confirm.clone(),
            cancel: dialog.cancel.clone(),
            extra: None,
        },
        on_action,
    ))
}

pub fn review_submit_dialog(
    dialog: &ReviewSubmitDialog<'_>,
    focus: &FocusHandle,
    on_key: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static,
    on_action: &ReviewHandler,
) -> AnyElement {
    deferred(
        modal_frame(review_submit_panel(dialog, on_action)).trap_focus(focus).on_key_down(on_key),
    )
    .with_priority(DIALOG_PRIORITY)
    .into_any_element()
}
