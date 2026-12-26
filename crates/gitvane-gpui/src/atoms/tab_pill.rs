use gpui::prelude::*;
use gpui::{FontWeight, Rgba, px, rgb};

use crate::atoms::selected_wash;
use crate::theme::{self, ThemeStyle};

pub fn tab_pill<E: Styled>(element: E, selected: bool) -> E {
    let element = element
        .flex()
        .items_center()
        .min_h(px(theme::sized(theme::CONTROL_H_PX)))
        .px_3()
        .radius_md()
        .border_1()
        .border_color(rgb(if selected {
            theme::palette().text_muted
        } else {
            theme::palette().border
        }))
        .bg(rgb(theme::palette().surface));
    selected_wash(element, selected)
}

fn tab_frame<E: Styled>(element: E, text_px: f32) -> E {
    element
        .flex()
        .items_center()
        .gap(px(theme::SPACE_4_PX))
        .h(px(theme::sized(theme::CENTRE_TAB_HEIGHT_PX)))
        .px(px(theme::SPACE_8_PX))
        .rounded(px(theme::RADIUS_MD_PX))
        .text_size(px(text_px))
}

fn tab_weight(selected: bool) -> FontWeight {
    if selected { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM }
}

pub fn toolbar_tab<E: Styled>(element: E, selected: bool) -> E {
    let palette = theme::palette();
    let (background, text) = if selected {
        (palette.accent_bg.rgba().into(), palette.text)
    } else {
        (gpui::transparent_black(), palette.text_muted)
    };
    tab_frame(element, theme::sized(theme::TYPE_ROW_PRIMARY_PX))
        .font_weight(tab_weight(selected))
        .text_color(rgb(text))
        .bg(background)
}

pub fn compact_tab<E: Styled>(element: E, selected: bool) -> E {
    let palette = theme::palette();
    let (background, text): (Rgba, u32) = if selected {
        (palette.accent_bg.rgba(), palette.text)
    } else {
        (rgb(palette.background), palette.text_secondary)
    };
    tab_frame(element, theme::sized(theme::TYPE_CAPTION_PX))
        .font_weight(tab_weight(selected))
        .text_color(rgb(text))
        .bg(background)
}

pub fn underline_tab<E: Styled>(element: E, selected: bool) -> E {
    let palette = theme::palette();
    let (underline, text): (gpui::Hsla, u32) = if selected {
        (rgb(palette.accent).into(), palette.text)
    } else {
        (gpui::transparent_black(), palette.text_secondary)
    };
    element
        .flex()
        .flex_none()
        .items_center()
        .gap(px(theme::SPACE_4_PX))
        .px(px(theme::SPACE_10_PX))
        .py(px(theme::SPACE_8_PX))
        .border_b_2()
        .border_color(underline)
        .text_size(px(theme::sized(theme::TYPE_CAPTION_PX)))
        .font_weight(tab_weight(selected))
        .text_color(rgb(text))
}
