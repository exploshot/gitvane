use gitvane_core::issue_references::ReferenceBinding;
use gpui::prelude::*;
use gpui::{SharedString, div, px, rgb};
use gpui_base::v_flex;

use crate::atoms::{ClickHandler, IconName, avatar, text_action};
use crate::copy;
use crate::element_ids::{
    BLAME_CARD_BEFORE_ID, BLAME_CARD_COPY_SELECTOR, BLAME_CARD_ID, BLAME_CARD_SHOW_ID,
};
use crate::model::BlameCommit;
use crate::molecules::{
    HashAction, IssueHover, IssueOpen, hash_copy_button, hovercard_frame, hovercard_header,
    issue_key, issue_pill,
};
use crate::theme;

pub struct BlameHovercard<'a> {
    pub commit: &'a BlameCommit,
    pub issue_binding: ReferenceBinding<'a>,
    pub on_copy: &'a HashAction,
    pub on_issue: &'a IssueOpen,
    pub on_issue_hover: &'a IssueHover,
    pub on_show: ClickHandler,
    pub on_before: Option<ClickHandler>,
}

pub fn blame_hovercard(props: BlameHovercard) -> impl IntoElement {
    let BlameHovercard {
        commit,
        issue_binding,
        on_copy,
        on_issue,
        on_issue_hover,
        on_show,
        on_before,
    } = props;
    let palette = theme::palette();
    let copy_action = std::rc::Rc::clone(on_copy);
    let sha = commit.sha.clone();
    let header = hovercard_header().child(div().min_w_0().child(commit.summary.clone())).children(
        issue_key(&commit.summary, issue_binding)
            .map(|key| issue_pill(key, on_copy, on_issue, on_issue_hover)),
    );
    let identity = div()
        .flex()
        .items_center()
        .gap(px(theme::COMMIT_CARD_IDENTITY_ROW_GAP_PX))
        .child(avatar(commit.initials.clone(), theme::COMMIT_CARD_AVATAR_PX))
        .child(
            v_flex()
                .min_w_0()
                .child(div().child(commit.author.clone()))
                .child(div().text_color(rgb(palette.text_muted)).child(commit.when.clone())),
        );
    let sha_line = div()
        .flex()
        .items_center()
        .gap(px(theme::COMMIT_CARD_FIELD_GAP_PX))
        .font_family(theme::MONO_FONT_FAMILY)
        .child(commit.short.clone())
        .child(hash_copy_button(
            SharedString::from(BLAME_CARD_COPY_SELECTOR),
            &commit.sha,
            IconName::Copy,
            move |_, _, cx| copy_action(&sha, cx),
        ));
    let actions = div()
        .flex()
        .items_center()
        .gap(px(theme::COMMIT_CARD_FIELDS_GAP_PX))
        .child(text_action(BLAME_CARD_SHOW_ID, copy::BLAME_SHOW_COMMIT, true, on_show))
        .children(on_before.map(|before| {
            text_action(BLAME_CARD_BEFORE_ID, copy::BLAME_BEFORE_CHANGE, true, before)
        }));
    hovercard_frame(BLAME_CARD_ID).child(header).child(
        v_flex()
            .gap(px(theme::COMMIT_CARD_SECTION_GAP_PX))
            .p(px(theme::COMMIT_CARD_BODY_PADDING_PX))
            .child(identity)
            .child(sha_line)
            .child(actions),
    )
}
