use crate::molecules::content_layout as layout;
use gitvane_core::issue_references::ReferenceBinding;
use gpui::prelude::*;
use gpui::{div, px, rgb};
use gpui_base::v_flex;

use crate::atoms::{AvatarSource, ClickHandler};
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
    picture: Option<AvatarSource>,
    issue_binding: ReferenceBinding,
    (on_copy, on_issue, on_issue_hover): &HovercardActions,
    on_show: Option<ClickHandler>,
    on_before: Option<ClickHandler>,
) -> impl IntoElement {
    let header = hovercard_header().child(div().min_w_0().child(commit.summary.clone())).children(
        issue_key(&commit.summary, issue_binding)
            .map(|key| issue_pill(key, on_copy, on_issue, on_issue_hover)),
    );
    let sha_line = layout::inline(px(theme::SPACE_4_PX))
        .font_family(theme::MONO_FONT_FAMILY)
        .child(commit.short.clone())
        .child(copy_target(BLAME_CARD_COPY_SELECTOR.to_owned(), &commit.sha, on_copy));
    hovercard_frame(
        BLAME_CARD_ID,
        header,
        v_flex()
            .child(identity(&commit.initials, picture, &commit.author, &commit.email))
            .child(div().text_color(rgb(theme::palette().text_muted)).child(commit.when.clone()))
            .child(sha_line),
        [
            on_show.map(|show| (BLAME_CARD_SHOW_ID, copy::BLAME_SHOW_COMMIT, Some(show))),
            on_before.map(|before| (BLAME_CARD_BEFORE_ID, copy::BLAME_BEFORE_CHANGE, Some(before))),
        ]
        .into_iter()
        .flatten(),
        None,
    )
}
