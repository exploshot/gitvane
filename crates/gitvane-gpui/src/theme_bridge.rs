use gpui::{App, Hsla, rgb};
use std::sync::Arc;

use gpui_component::highlighter::HighlightTheme;
use gpui_component::{Theme, ThemeMode};
use serde_json::json;

use crate::model::{CAPTURE_KINDS, SyntaxFailure, record_syntax_failure};
use crate::theme::{self, Palette};

const SELECTION_ALPHA: f32 = 0.45;
const SEARCH_MATCH_ALPHA: f32 = 0.75;

fn hsla(color: u32) -> Hsla {
    rgb(color).into()
}

fn highlight_theme(dark: bool) -> Option<Arc<HighlightTheme>> {
    let base = if dark { HighlightTheme::default_dark() } else { HighlightTheme::default_light() };
    let mut value = serde_json::to_value(&*base).ok()?;
    let syntax = value.get_mut("style")?.get_mut("syntax")?.as_object_mut()?;
    for (capture, kind) in CAPTURE_KINDS {
        let color = format!("#{:06x}", theme::syntax_color(dark, None, kind));
        syntax.insert(capture.to_owned(), json!({ "color": color }));
    }
    serde_json::from_value::<HighlightTheme>(value).ok().map(Arc::new)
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
        colors.search_match_active = hsla(palette.accent);
        colors.accent = hsla(palette.accent);
        colors.accent_foreground = hsla(palette.on_accent);
        colors.primary = hsla(palette.accent);
        colors.popover = hsla(palette.surface_raised);
        colors.popover_foreground = hsla(palette.text);
        colors.secondary = hsla(palette.surface_raised);
        colors.list = hsla(palette.surface);
        match highlight_theme(palette.is_dark) {
            Some(highlight) => theme.highlight_theme = highlight,
            None => record_syntax_failure(SyntaxFailure::UnbuildableTheme),
        }
    });
}
