use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, FontWeight, SharedString, div, px, relative, rgb};

use crate::atoms::{AvatarSource, avatar};
use crate::element_ids::DETAIL_IDENTITY_SELECTOR;
use crate::theme;

pub fn commit_identity(
    author: &SharedString,
    initials: &SharedString,
    picture: Option<AvatarSource>,
    committed: &SharedString,
) -> Div {
    let palette = theme::palette();
    layout::inline(px(theme::INLINE_GROUP_GAP_PX))
        .debug_selector(|| DETAIL_IDENTITY_SELECTOR.to_owned())
        .line_height(relative(theme::DETAIL_IDENTITY_LINE_HEIGHT))
        .child(avatar(initials.clone(), theme::AVATAR_DETAIL_PX).image(picture))
        .child(
            div()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_size(px(theme::sized(theme::DETAIL_IDENTITY_NAME_TEXT_PX)))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(palette.text))
                        .child(author.clone()),
                )
                .child(
                    div()
                        .text_size(px(theme::sized(theme::TEXT_DETAIL_PX)))
                        .text_color(rgb(palette.text_muted))
                        .child(committed.clone()),
                ),
        )
}
