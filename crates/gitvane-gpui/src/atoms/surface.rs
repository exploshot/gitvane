use gpui::prelude::*;
use gpui::{Div, div, px, rgb, rgba};

use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceVariant {
    Standard,
    Island,
    Menu,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfaceStyle {
    pub radius_px: f32,
    pub border: u32,
    pub background: u32,
    pub padding_px: f32,
}

pub fn surface_style(variant: SurfaceVariant) -> SurfaceStyle {
    let palette = theme::palette();
    match variant {
        SurfaceVariant::Standard => SurfaceStyle {
            radius_px: theme::RADIUS_MD_PX,
            border: palette.panel_border,
            background: theme::solid(palette.panel_background),
            padding_px: 0.0,
        },
        SurfaceVariant::Island => SurfaceStyle {
            radius_px: theme::RADIUS_LG_PX,
            border: palette.island_border,
            background: palette.island_background.bits(),
            padding_px: 0.0,
        },
        SurfaceVariant::Menu => SurfaceStyle {
            radius_px: theme::RADIUS_MD_PX,
            border: palette.border,
            background: theme::solid(palette.panel_background),
            padding_px: theme::MENU_PADDING_PX,
        },
    }
}

pub fn surface(variant: SurfaceVariant) -> Div {
    let style = surface_style(variant);
    let base = v_flex()
        .min_w_0()
        .rounded(px(style.radius_px))
        .border(px(theme::PANEL_BORDER_PX))
        .border_color(rgb(style.border))
        .bg(rgba(style.background))
        .p(px(style.padding_px));
    match variant {
        SurfaceVariant::Standard => base,
        SurfaceVariant::Island => base.overflow_hidden().shadow(vec![theme::island_shadow()]),
        SurfaceVariant::Menu => base.shadow(theme::shadow_lg()),
    }
}

pub fn opaque_surface(variant: SurfaceVariant) -> Div {
    let palette = theme::palette();
    match variant {
        SurfaceVariant::Island => surface(variant)
            .bg(rgb(theme::composite(palette.background, palette.island_background))),
        SurfaceVariant::Standard | SurfaceVariant::Menu => surface(variant),
    }
}

pub fn dialog_panel(border: u32) -> Div {
    v_flex()
        .gap_3()
        .p_4()
        .radius_md()
        .border_1()
        .border_color(rgb(border))
        .bg(rgb(theme::palette().surface_raised))
}

pub fn dialog_actions(secondary: impl IntoElement, primary: impl IntoElement) -> Div {
    div().flex().items_center().justify_end().gap_2().child(secondary).child(primary)
}

pub fn inline_row() -> Div {
    div().flex().items_center().gap_2()
}

pub fn toolbar_divider() -> Div {
    vertical_divider(theme::TOOLBAR_DIVIDER_HEIGHT_PX)
}

pub fn vertical_divider(height_px: f32) -> Div {
    div()
        .flex_none()
        .w(px(theme::PANEL_BORDER_PX))
        .h(px(height_px))
        .bg(rgb(theme::palette().border))
}
