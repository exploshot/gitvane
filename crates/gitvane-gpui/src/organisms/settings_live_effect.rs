use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, px, rgb};

use crate::atoms::{SurfaceVariant, heading, muted_text, section_title, surface};
use crate::copy;
use crate::element_ids::{SETTINGS_LIVE_EFFECT_CARD_SELECTOR, SETTINGS_LIVE_EFFECT_SELECTOR};
use crate::model::EffectCard;
use crate::theme;

fn effect_card(card: &EffectCard) -> Div {
    surface(SurfaceVariant::Standard)
        .debug_selector(|| SETTINGS_LIVE_EFFECT_CARD_SELECTOR.to_owned())
        .p_3()
        .gap_1()
        .child(section_title(card.heading))
        .children(card.lines.iter().map(|line| muted_text(line.clone())))
}

pub fn settings_live_effect(cards: &[EffectCard]) -> Div {
    layout::column(layout::LOOSE)
        .debug_selector(|| SETTINGS_LIVE_EFFECT_SELECTOR.to_owned())
        .w(px(theme::PANE_NAV_DEFAULT_PX))
        .flex_none()
        .p_4()
        .border_l_1()
        .border_color(rgb(theme::palette().border))
        .child(heading(copy::SETTINGS_LIVE_EFFECT))
        .children(cards.iter().map(effect_card))
}
