use gpui::prelude::*;
use gpui::{AnyElement, App, Div, FocusHandle, KeyDownEvent, SharedString, Window, div, px};

use crate::atoms::{
    ActionHandler, ScrollRegion, SurfaceVariant, meta_text, section_title, surface,
};
use crate::copy;
use crate::element_ids::{
    REVIEW_SUBMIT_BODY_ID, REVIEW_SUBMIT_CANCEL_ID, REVIEW_SUBMIT_CONFIRM_ID,
    REVIEW_SUBMIT_DRAFTS_ID,
};
use crate::model::PendingRow;
use crate::molecules::content_layout as layout;
use crate::molecules::{DraftEditor, FocusTrap, draft_editor, window_layer};
use crate::organisms::modal_frame;
use crate::organisms::provider_review::{ReviewAction, ReviewHandler};
use crate::theme;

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

fn listed_drafts(title: String, rows: &[PendingRow]) -> Div {
    let entries = rows.iter().map(|row| {
        div().child(meta_text(row.location.clone())).child(SharedString::from(row.body.clone()))
    });
    div().child(section_title(title)).child(
        layout::column(layout::NORMAL)
            .max_h(px(theme::CONFIRMATION_LINES_MAX_HEIGHT_PX))
            .scroll_y_fit(REVIEW_SUBMIT_DRAFTS_ID)
            .children(entries),
    )
}

pub fn sent_drafts_summary(rows: &[PendingRow]) -> Div {
    let listed = rows.len().min(theme::QUICK_REVIEW_LISTED_DRAFTS);
    listed_drafts(copy::review_drafts_go_along(rows.len()), &rows[..listed])
        .children((listed < rows.len()).then(|| meta_text(copy::REVIEW_DRAFTS_OPEN_TO_READ)))
}

pub fn review_submit_dialog(
    dialog: &ReviewSubmitDialog<'_>,
    drafts: &[PendingRow],
    focus: &FocusHandle,
    on_key: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static,
    on_action: &ReviewHandler,
) -> AnyElement {
    let panel = review_submit_panel(dialog, on_action).children(
        (!drafts.is_empty())
            .then(|| listed_drafts(copy::REVIEW_SUBMIT_DRAFTS_HEADING.to_owned(), drafts)),
    );
    window_layer(
        modal_frame(panel).trap_focus(focus).on_key_down(on_key),
        theme::MODAL_SHELL_PRIORITY,
    )
}
