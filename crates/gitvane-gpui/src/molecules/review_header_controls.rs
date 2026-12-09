use gpui::prelude::*;
use gpui::{Div, SharedString, div, px};

use crate::atoms::{BadgeTone, TooltipExt, badge};
use crate::copy;
use crate::element_ids::{REVIEW_CREDENTIAL_ID, REVIEW_ISSUES_SELECTOR};
use crate::theme;

pub struct ReviewHeaderControls<'a> {
    pub credential_pending: bool,
    pub issues: &'a [SharedString],
}

pub fn review_header_controls(props: &ReviewHeaderControls<'_>) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(theme::SPACE_8_PX))
        .children((!props.issues.is_empty()).then(|| {
            div()
                .flex()
                .items_center()
                .gap(px(theme::SPACE_8_PX))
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
}
