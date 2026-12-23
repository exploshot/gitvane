use gpui::{App, Hsla, rgb};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use gpui_component::highlighter::HighlightTheme;
use gpui_component::{Theme, ThemeMode};
use serde_json::json;

use crate::model::{
    CAPTURE_KINDS, EMBEDDED_CAPTURE, SyntaxFailure, SyntaxLanguage, record_syntax_failure,
};
use crate::theme::{self, Palette};

const STYLE_KEY: &str = "style";
const SYNTAX_KEY: &str = "syntax";
const COLOR_KEY: &str = "color";
const HEX_COLOR_PREFIX: char = '#';

const SELECTION_ALPHA: f32 = 0.45;
const SEARCH_MATCH_ALPHA: f32 = 0.75;

fn hsla(color: u32) -> Hsla {
    rgb(color).into()
}

type ThemeKey = (bool, Option<SyntaxLanguage>, u64);

thread_local! {
    static THEMES: RefCell<HashMap<ThemeKey, Arc<HighlightTheme>>> = RefCell::new(HashMap::new());
}

fn build_theme(dark: bool, language: Option<SyntaxLanguage>) -> Option<Arc<HighlightTheme>> {
    let base = if dark { HighlightTheme::default_dark() } else { HighlightTheme::default_light() };
    let mut value = serde_json::to_value(&*base).ok()?;
    let syntax = value.get_mut(STYLE_KEY)?.get_mut(SYNTAX_KEY)?.as_object_mut()?;
    let kinds = CAPTURE_KINDS.map(|(name, kind)| (name, theme::syntax_color(dark, language, kind)));
    for (capture, color) in
        kinds.into_iter().chain([(EMBEDDED_CAPTURE, theme::palette_of(dark).text)])
    {
        let color = format!("{HEX_COLOR_PREFIX}{color:06x}");
        syntax.insert(capture.to_owned(), json!({ COLOR_KEY: color }));
    }
    serde_json::from_value::<HighlightTheme>(value).ok().map(Arc::new)
}

fn language_theme(dark: bool, language: Option<SyntaxLanguage>) -> Option<Arc<HighlightTheme>> {
    let key = (dark, language, theme::syntax_revision());
    THEMES.with(|themes| themes.borrow_mut().retain(|(_, _, revision), _| *revision == key.2));
    if let Some(cached) = THEMES.with(|themes| themes.borrow().get(&key).cloned()) {
        return Some(cached);
    }
    let built = build_theme(dark, language)?;
    THEMES.with(|themes| themes.borrow_mut().insert(key, built.clone()));
    Some(built)
}

pub fn editor_theme(language: Option<SyntaxLanguage>) -> Option<Arc<HighlightTheme>> {
    let built = language_theme(theme::palette().is_dark, language);
    if built.is_none() {
        record_syntax_failure(SyntaxFailure::UnbuildableTheme);
    }
    built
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
        colors.input = hsla(palette.control_border);
        colors.ring = hsla(palette.accent);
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
        match language_theme(palette.is_dark, None) {
            Some(highlight) => theme.highlight_theme = highlight,
            None => record_syntax_failure(SyntaxFailure::UnbuildableTheme),
        }
    });
}
