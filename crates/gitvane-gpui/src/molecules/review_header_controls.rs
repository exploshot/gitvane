use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, Window, div, px};

use crate::atoms::{
    BadgeTone, HoverHandler, IconName, TooltipExt, badge, control_button, control_button_bare,
};
use crate::copy;
use crate::element_ids::{REVIEW_CREDENTIAL_ID, REVIEW_PATCH_ID, REVIEW_PREVIEW_ID};
use crate::theme;

pub struct ReviewHeaderControls {
    pub preview: (bool, &'static str),
    pub patch: (bool, &'static str),
    pub credential_pending: bool,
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
    on_preview_hover: Option<HoverHandler>,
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
        .child(match on_preview_hover {
            Some(hover) => control_button_bare(
                REVIEW_PREVIEW_ID,
                IconName::Eye,
                Some(copy::REVIEW_PREVIEW.into()),
                props.preview.0,
                on_preview,
            )
            .h(px(theme::REVIEW_ACTION_BUTTON_HEIGHT_PX))
            .debug_selector(|| REVIEW_PREVIEW_ID.to_owned())
            .on_hover(move |entered, window, cx| hover(entered, window, cx))
            .into_any_element(),
            None => header_button(
                REVIEW_PREVIEW_ID,
                IconName::Eye,
                copy::REVIEW_PREVIEW,
                props.preview,
                on_preview,
            )
            .into_any_element(),
        })
        .child(header_button(
            REVIEW_PATCH_ID,
            IconName::Download,
            copy::REVIEW_PATCH_DOWNLOAD,
            props.patch,
            on_patch,
        ))
}
