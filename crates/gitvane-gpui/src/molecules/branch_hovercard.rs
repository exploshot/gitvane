use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{SharedString, div, px, rgb};

use crate::atoms::ref_chip;
use crate::copy;
use crate::element_ids::BRANCH_CARD_ID;
use crate::model::BranchCardView;
use crate::molecules::{NO_ACTIONS, hovercard_field, hovercard_frame, hovercard_header};
use crate::theme;
use gpui_base::v_flex;

pub fn branch_hovercard(card: &BranchCardView) -> impl IntoElement {
    let palette = theme::palette();
    let entry = &card.entry;
    let header = hovercard_header()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(theme::SPACE_8_PX))
        .child(ref_chip(SharedString::from(entry.name.clone()), entry.color, entry.kind))
        .child(
            div()
                .flex_none()
                .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
                .font_weight(gpui::FontWeight::NORMAL)
                .text_color(rgb(palette.text_muted))
                .child(entry.kind_label()),
        );
    let relation = entry
        .tracking
        .sentence()
        .map(|line| div().text_color(rgb(palette.text_secondary)).child(SharedString::from(line)));
    let tip = layout::row(px(theme::SPACE_6_PX))
        .items_baseline()
        .child(
            div()
                .flex_none()
                .font_family(theme::MONO_FONT_FAMILY)
                .text_color(rgb(palette.text_muted))
                .child(card.tip_short.clone()),
        )
        .child(layout::flexible().truncate().child(card.tip_summary.clone()));
    hovercard_frame(
        BRANCH_CARD_ID,
        header,
        v_flex().children(relation).child(hovercard_field(copy::BRANCH_CARD_TIP).child(tip)),
        NO_ACTIONS,
        None,
    )
}
