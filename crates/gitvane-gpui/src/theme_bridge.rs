use gpui::{App, Hsla, rgb};
use gpui_component::{Theme, ThemeMode};

use crate::theme::Palette;

const SELECTION_ALPHA: f32 = 0.45;
const SEARCH_MATCH_ALPHA: f32 = 0.20;
const SEARCH_MATCH_ACTIVE_ALPHA: f32 = 0.40;

fn hsla(color: u32) -> Hsla {
    rgb(color).into()
}

pub fn sync(palette: &Palette, cx: &mut App) {
    if !cx.has_global::<Theme>() {
        return;
    }
    let mode = if palette.is_dark { ThemeMode::Dark } else { ThemeMode::Light };
    Theme::change(mode, None, cx);
    Theme::update(cx, |theme| {
        let colors = &mut theme.colors;
        colors.background = hsla(palette.surface);
        colors.foreground = hsla(palette.text);
        colors.muted = hsla(palette.surface_sunken);
        colors.muted_foreground = hsla(palette.text_muted);
        colors.border = hsla(palette.border);
        colors.input = hsla(palette.surface);
        colors.ring = hsla(palette.text_muted);
        colors.caret = hsla(palette.text);
        colors.selection = hsla(palette.accent).opacity(SELECTION_ALPHA);
        colors.search_match = hsla(palette.accent).opacity(SEARCH_MATCH_ALPHA);
        colors.search_match_active = hsla(palette.accent).opacity(SEARCH_MATCH_ACTIVE_ALPHA);
        colors.accent = hsla(palette.accent);
        colors.accent_foreground = hsla(palette.on_accent);
        colors.primary = hsla(palette.accent);
        colors.popover = hsla(palette.surface_raised);
        colors.popover_foreground = hsla(palette.text);
        colors.secondary = hsla(palette.surface_raised);
        colors.list = hsla(palette.surface);
    });
}
