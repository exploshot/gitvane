use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Window, div, px};

use crate::atoms::{BadgeTone, HoverHandler, IconName, TooltipExt, badge, control_button_bare};
use crate::copy;
use crate::element_ids::{
    REVIEW_CREDENTIAL_ID, REVIEW_ISSUES_SELECTOR, REVIEW_PATCH_ID, REVIEW_PREVIEW_ID,
};
use crate::theme;

pub struct ReviewHeaderControls<'a> {
    pub preview: (bool, &'static str),
    pub patch: (bool, &'static str),
    pub credential_pending: bool,
    pub issues: &'a [SharedString],
}

fn header_button(
    id: &'static str,
    glyph: IconName,
    label: &'static str,
    (enabled, tooltip): (bool, &'static str),
    hover: Option<HoverHandler>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let button = control_button_bare(id, glyph, Some(label.into()), enabled, on_click);
    match hover {
        Some(hover) => button.on_hover(hover),
        None => button.hint(tooltip),
    }
    .h(px(theme::REVIEW_ACTION_BUTTON_HEIGHT_PX))
    .debug_selector(|| id.to_owned())
}

pub fn review_header_controls(
    props: &ReviewHeaderControls<'_>,
    on_preview: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_preview_hover: Option<HoverHandler>,
    on_patch: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(theme::REVIEW_ACTION_GROUP_GAP_PX))
        .children((!props.issues.is_empty()).then(|| {
            div()
                .flex()
                .items_center()
                .gap(px(theme::REVIEW_ACTION_GROUP_GAP_PX))
                .id(REVIEW_ISSUES_SELECTOR)
                .hint(copy::REVIEW_REFERENCED_ISSUE)
                .debug_selector(|| REVIEW_ISSUES_SELECTOR.to_owned())
                .children(props.issues.iter().map(|key| badge(key.clone(), BadgeTone::Accent)))
        }))
        .children(props.credential_pending.then(|| {
            badge(copy::REVIEW_CREDENTIAL_PENDING, BadgeTone::Warning)
                .id(REVIEW_CREDENTIAL_ID)
                .hint(copy::ACCOUNT_CREDENTIAL_PENDING)
                .debug_selector(|| REVIEW_CREDENTIAL_ID.to_owned())
        }))
        .child(header_button(
            REVIEW_PREVIEW_ID,
            IconName::Eye,
            copy::REVIEW_PREVIEW,
            props.preview,
            on_preview_hover,
            on_preview,
        ))
        .child(header_button(
            REVIEW_PATCH_ID,
            IconName::Download,
            copy::REVIEW_PATCH_DOWNLOAD,
            props.patch,
            None,
            on_patch,
        ))
}
