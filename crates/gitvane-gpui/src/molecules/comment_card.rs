use gpui::prelude::*;
use gpui::{AnyElement, Div, ElementId, SharedString, div, px, rgb};

use crate::atoms::{
    ClickHandler, SurfaceVariant, TooltipExt, avatar, meta_text, surface, text_action,
};
use crate::copy;
use crate::model::initials;
use crate::model::times::{MILLIS_PER_SECOND, absolute_label, relative_short};
use crate::theme;
use gpui_base::h_flex;

pub enum CommentTime {
    Label(SharedString),
    Millis { created_at_millis: i64, now: i64 },
}

pub struct CommentFold {
    pub long: bool,
    pub folded: bool,
    pub on_toggle: ClickHandler,
}

pub struct CommentCard {
    pub id: ElementId,
    pub author: Option<SharedString>,
    pub time: Option<CommentTime>,
    pub body: AnyElement,
    pub fold: Option<CommentFold>,
}

pub fn comment_card(card: CommentCard) -> Div {
    let CommentCard { id, author, time, body, fold } = card;
    let time_label = time.map(|time| match time {
        CommentTime::Label(label) => meta_text(label).into_any_element(),
        CommentTime::Millis { created_at_millis, now } => {
            let seconds = created_at_millis / MILLIS_PER_SECOND;
            let label = meta_text(relative_short(seconds, now)).id((id.clone(), "time"));
            match absolute_label(created_at_millis) {
                Some(exact) => label.hint(exact),
                None => label,
            }
            .into_any_element()
        }
    });
    let (long, folded, on_toggle) = match fold {
        Some(fold) => (fold.long, fold.folded, Some(fold.on_toggle)),
        None => (false, false, None),
    };
    let palette = theme::palette();
    surface(SurfaceVariant::Standard)
        .rounded(px(theme::RADIUS_LG_PX))
        .overflow_hidden()
        .child(
            h_flex()
                .items_center()
                .gap(px(theme::INLINE_GROUP_GAP_PX))
                .px(px(theme::SPACE_14_PX))
                .py(px(theme::SPACE_8_PX))
                .bg(rgb(palette.surface_raised))
                .border_b_1()
                .border_color(palette.row_divider.rgba())
                .children(
                    author.as_ref().map(|name| avatar(initials(name), theme::AVATAR_GRAPH_PX)),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .when_none(&author, |name| name.child(copy::ISSUE_COMMENT_NO_AUTHOR))
                        .children(author),
                )
                .children(time_label),
        )
        .child(
            div()
                .px(px(theme::SPACE_14_PX))
                .py(px(theme::SPACE_12_PX))
                .when(long && folded, |el| {
                    el.max_h(px(theme::COMMENT_CARD_FOLD_HEIGHT_PX)).overflow_hidden()
                })
                .child(body),
        )
        .children(long.then(|| {
            div().px(px(theme::SPACE_14_PX)).pb(px(theme::SPACE_8_PX)).child(text_action(
                (id, "fold"),
                if folded { copy::ISSUE_COMMENT_SHOW_WHOLE } else { copy::ISSUE_COMMENT_SHOW_LESS },
                on_toggle,
            ))
        }))
}
