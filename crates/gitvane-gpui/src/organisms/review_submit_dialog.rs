use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, FocusHandle, KeyDownEvent, ScrollHandle, SharedString, Window, div, px,
};

use crate::atoms::{
    ActionHandler, ScrollRegion, SurfaceVariant, meta_text, muted_text, section_title,
    steady_scrollbar_frame, surface,
};
use crate::copy;
use crate::element_ids::{
    REVIEW_SUBMIT_BODY_ID, REVIEW_SUBMIT_CANCEL_ID, REVIEW_SUBMIT_CONFIRM_ID,
    REVIEW_SUBMIT_DRAFTS_FRAME_ID, REVIEW_SUBMIT_DRAFTS_ID,
};
use crate::model::PendingRow;
use crate::molecules::content_layout as layout;
use crate::molecules::{DraftEditor, DraftEditorExtra, FocusTrap, draft_editor, window_layer};
use crate::organisms::modal_frame;
use crate::organisms::provider_review::{ReviewAction, ReviewHandler};
use crate::organisms::review_side_pane::pending_badge;
use crate::theme;

pub struct ReviewSubmitDialog<'a, A = ReviewAction> {
    pub title: &'a str,
    pub placeholder: &'static str,
    pub confirm_label: &'static str,
    pub busy_label: &'static str,
    pub confirm: A,
    pub cancel: A,
    pub dismiss: A,
    pub type_text: fn(String) -> A,
    pub body: &'a str,
    pub submitting: bool,
    pub blocked: Option<&'static str>,
    pub note: Option<&'static str>,
    pub take_back: Option<DraftEditorExtra<A>>,
}

pub fn review_submit_panel<A: Clone + 'static>(
    dialog: &ReviewSubmitDialog<'_, A>,
    on_action: &ActionHandler<A>,
) -> Div {
    let titled = surface(SurfaceVariant::Menu).gap_2().child(section_title(dialog.title));
    titled.children(dialog.note.map(muted_text)).child(draft_editor(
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
            readonly: dialog.submitting || dialog.take_back.is_some(),
            autofocus: true,
            type_text: dialog.type_text,
            save: dialog.confirm.clone(),
            cancel: dialog.cancel.clone(),
            dismiss: Some(dialog.dismiss.clone()),
            extra: dialog.take_back.clone(),
        },
        on_action,
    ))
}

fn draft_entries(rows: &[PendingRow]) -> Div {
    layout::column(layout::NORMAL).children(rows.iter().map(|row| {
        div()
            .child(
                layout::inline(layout::NORMAL)
                    .child(meta_text(row.location.clone()))
                    .children(pending_badge(row)),
            )
            .child(SharedString::from(row.body.clone()))
    }))
}

fn drafts_section(rows: &[PendingRow], list: impl IntoElement) -> Div {
    div().child(section_title(copy::review_drafts_go_along(rows.len()))).child(list)
}

pub fn sent_drafts_summary(rows: &[PendingRow]) -> Div {
    let list = draft_entries(rows)
        .max_h(px(theme::CONFIRMATION_LINES_MAX_HEIGHT_PX))
        .scroll_y_fit(REVIEW_SUBMIT_DRAFTS_ID);
    drafts_section(rows, list)
}

fn scrolled_drafts(rows: &[PendingRow], scroll: &ScrollHandle) -> Div {
    let list = div().flex().flex_col().h(px(theme::REVIEW_SUBMIT_DRAFTS_HEIGHT_PX)).child(
        steady_scrollbar_frame(
            REVIEW_SUBMIT_DRAFTS_FRAME_ID,
            scroll,
            draft_entries(rows).id(REVIEW_SUBMIT_DRAFTS_ID),
        ),
    );
    drafts_section(rows, list)
}

pub fn review_submit_dialog(
    dialog: &ReviewSubmitDialog<'_>,
    drafts: &[PendingRow],
    drafts_scroll: &ScrollHandle,
    focus: &FocusHandle,
    on_key: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static,
    on_action: &ReviewHandler,
) -> AnyElement {
    let panel = review_submit_panel(dialog, on_action)
        .children((!drafts.is_empty()).then(|| scrolled_drafts(drafts, drafts_scroll)));
    window_layer(
        modal_frame(panel).trap_focus(focus).on_key_down(on_key),
        theme::MODAL_SHELL_PRIORITY,
    )
}
