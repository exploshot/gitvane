use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, Window, div, px};

use crate::atoms::{BadgeTone, IconName, TooltipExt, badge, control_button};
use crate::copy;
use crate::element_ids::{
    REVIEW_CREDENTIAL_ID, REVIEW_PATCH_ID, REVIEW_PREVIEW_ID, REVIEW_SAVED_ID,
};
use crate::theme;

pub struct ReviewHeaderControls {
    pub ready: bool,
    pub preview_block: Option<&'static str>,
    pub patch_block: Option<&'static str>,
    pub saved: bool,
    pub credential_pending: bool,
}

fn gate(ready: bool, label: &'static str, block: Option<&'static str>) -> (bool, &'static str) {
    if !ready {
        return (false, copy::REVIEW_LOADING);
    }
    match block {
        Some(reason) => (false, reason),
        None => (true, label),
    }
}

fn header_button(
    id: &'static str,
    glyph: IconName,
    label: &'static str,
    (enabled, tooltip): (bool, &'static str),
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    control_button(id, glyph, Some(label.into()), tooltip.into(), enabled, on_click)
        .h(px(theme::REVIEW_ACTION_BUTTON_HEIGHT_PX))
        .debug_selector(|| id.to_owned())
}

pub fn review_header_controls(
    props: &ReviewHeaderControls,
    on_preview: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_patch: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(theme::REVIEW_ACTION_GROUP_GAP_PX))
        .children(props.credential_pending.then(|| {
            badge(copy::REVIEW_CREDENTIAL_PENDING, BadgeTone::Warning)
                .id(REVIEW_CREDENTIAL_ID)
                .hint(copy::ACCOUNT_CREDENTIAL_PENDING)
                .debug_selector(|| REVIEW_CREDENTIAL_ID.to_owned())
        }))
        .children(props.saved.then(|| {
            badge(copy::REVIEW_DRAFT_SAVED, BadgeTone::Success)
                .id(REVIEW_SAVED_ID)
                .hint(copy::REVIEW_DRAFT_SAVED_HINT)
                .debug_selector(|| REVIEW_SAVED_ID.to_owned())
        }))
        .child(header_button(
            REVIEW_PREVIEW_ID,
            IconName::Eye,
            copy::REVIEW_PREVIEW,
            gate(props.ready, copy::REVIEW_PREVIEW, props.preview_block),
            on_preview,
        ))
        .child(header_button(
            REVIEW_PATCH_ID,
            IconName::Download,
            copy::REVIEW_PATCH_DOWNLOAD,
            gate(props.ready, copy::REVIEW_PATCH_DOWNLOAD, props.patch_block),
            on_patch,
        ))
}
