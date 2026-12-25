use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, SharedString, px};

use crate::atoms::{TooltipExt, meta_text};
use crate::copy;
use crate::element_ids::{REVIEW_CREDENTIAL_ID, REVIEW_ISSUES_SELECTOR};
use crate::molecules::{IssueOpen, issue_key_links};
use crate::theme;

pub struct ReviewHeaderControls<'a> {
    pub credential_pending: bool,
    pub issues: &'a [SharedString],
    pub on_issue: Option<&'a IssueOpen>,
}

pub fn review_header_controls(props: &ReviewHeaderControls<'_>) -> Div {
    layout::inline(px(theme::SPACE_8_PX))
        .children(issue_key_links(REVIEW_ISSUES_SELECTOR, props.issues, props.on_issue))
        .children(props.credential_pending.then(|| {
            meta_text(copy::REVIEW_CREDENTIAL_PENDING)
                .id(REVIEW_CREDENTIAL_ID)
                .hint(copy::ACCOUNT_CREDENTIAL_WAITING)
                .debug_selector(|| REVIEW_CREDENTIAL_ID.to_owned())
        }))
}
