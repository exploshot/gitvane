use gpui::prelude::*;
use gpui::{FontWeight, px, rgb};

use crate::theme;

pub fn tab_pill<E: Styled>(element: E, selected: bool) -> E {
    element
        .px_3()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(rgb(if selected {
            theme::palette().text_muted
        } else {
            theme::palette().border
        }))
        .bg(rgb(if selected { theme::palette().surface_raised } else { theme::palette().surface }))
}

pub fn toolbar_tab<E: Styled>(element: E, selected: bool) -> E {
    let palette = theme::palette();
    let (background, text) = if selected {
        (Some(palette.surface_raised), palette.text)
    } else {
        (None, palette.text_muted)
    };
    let element = element
        .flex()
        .items_center()
        .gap(px(theme::CENTRE_TAB_GAP_PX))
        .h(px(theme::CENTRE_TAB_HEIGHT_PX))
        .px(px(theme::CENTRE_TAB_PADDING_X_PX))
        .rounded(px(theme::CENTRE_TAB_RADIUS_PX))
        .text_size(px(theme::TOOLBAR_TEXT_PX))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(text));
    match background {
        Some(fill) => element.bg(rgb(fill)),
        None => element,
    }
}

pub fn compact_tab<E: Styled>(element: E, selected: bool) -> E {
    let palette = theme::palette();
    let (background, text, weight) = if selected {
        (palette.accent_bg, palette.accent, FontWeight::SEMIBOLD)
    } else {
        (palette.background, palette.text_secondary, FontWeight::MEDIUM)
    };
    element
        .flex()
        .items_center()
        .gap(px(theme::CENTRE_TAB_GAP_PX))
        .h(px(theme::CENTRE_TAB_HEIGHT_PX))
        .px(px(theme::CENTRE_TAB_PADDING_X_PX))
        .rounded(px(theme::CENTRE_TAB_RADIUS_PX))
        .text_size(px(theme::CENTRE_TAB_TEXT_PX))
        .font_weight(weight)
        .text_color(rgb(text))
        .bg(rgb(background))
}
