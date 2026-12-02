use gitvane_core::issue_references::ReferenceBinding;
use gpui::prelude::*;
use gpui::{div, px};
use gpui_base::{h_flex, v_flex};

use crate::atoms::{ClickHandler, press, text_action};
use crate::copy;
use crate::element_ids::{
    BLAME_CARD_BEFORE_ID, BLAME_CARD_COPY_SELECTOR, BLAME_CARD_ID, BLAME_CARD_SHOW_ID,
};
use crate::model::BlameCommit;
use crate::molecules::{
    HovercardActions, copy_target, hovercard_frame, hovercard_header, identity, issue_key,
    issue_pill,
};
use crate::theme;

pub fn blame_hovercard(
    commit: &BlameCommit,
    issue_binding: ReferenceBinding,
    (on_copy, on_issue, on_issue_hover): &HovercardActions,
    on_show: ClickHandler,
    on_before: Option<ClickHandler>,
) -> impl IntoElement {
    let header = hovercard_header().child(div().min_w_0().child(commit.summary.clone())).children(
        issue_key(&commit.summary, issue_binding)
            .map(|key| issue_pill(key, on_copy, on_issue, on_issue_hover)),
    );
    let sha_line = h_flex()
        .gap(px(theme::COMMIT_CARD_FIELD_GAP_PX))
        .font_family(theme::MONO_FONT_FAMILY)
        .child(commit.short.clone())
        .child(copy_target(BLAME_CARD_COPY_SELECTOR.to_owned(), &commit.sha, on_copy));
    let actions = h_flex()
        .gap(px(theme::COMMIT_CARD_FIELDS_GAP_PX))
        .child(text_action(BLAME_CARD_SHOW_ID, copy::BLAME_SHOW_COMMIT, press(on_show)))
        .children(on_before.map(|before| {
            text_action(BLAME_CARD_BEFORE_ID, copy::BLAME_BEFORE_CHANGE, press(before))
        }));
    hovercard_frame(BLAME_CARD_ID).child(header).child(
        v_flex()
            .gap(px(theme::COMMIT_CARD_SECTION_GAP_PX))
            .p(px(theme::COMMIT_CARD_BODY_PADDING_PX))
            .child(identity(&commit.initials, None, &commit.author, &commit.when))
            .child(sha_line)
            .child(actions),
    )
}
