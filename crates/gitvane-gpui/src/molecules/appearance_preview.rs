use gpui::prelude::*;
use gpui::{Div, FontWeight, div, px, rgb};

use crate::atoms::{SurfaceVariant, surface};
use crate::copy;
use crate::element_ids::APPEARANCE_PREVIEW_SELECTOR;
use crate::theme::{self, ThemeStyle};

pub fn appearance_preview() -> Div {
    let palette = theme::palette();
    surface(SurfaceVariant::Standard)
        .debug_selector(|| APPEARANCE_PREVIEW_SELECTOR.to_owned())
        .gap(px(theme::SPACE_8_PX))
        .p_4()
        .mt_3()
        .child(div().font_weight(FontWeight::SEMIBOLD).child(copy::APPEARANCE_PREVIEW_TITLE))
        .child(div().child(copy::APPEARANCE_PREVIEW_TEXT))
        .child(
            div().flex().child(
                div()
                    .px_3()
                    .py_1()
                    .radius_md()
                    .bg(rgb(palette.accent))
                    .text_color(rgb(palette.background))
                    .child(copy::APPEARANCE_PREVIEW_ACTION),
            ),
        )
}
