use std::collections::BTreeMap;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, HighlightStyle, StyledText, div, px, rgb};
use shared_types::durable::parse_syntax_color;
use workspace_runtime::settings_document::{SettingChange, SettingEdit, SettingValue};

use crate::atoms::{
    ActionHandler, action_click, color_swatch, muted_text, press, pressable, tab_pill, text_action,
    text_input,
};
use crate::copy;
use crate::element_ids::setting_control_id;
use crate::element_ids::setting_entry_row_id;
use crate::model::{SyntaxKind, SyntaxLanguage, text_emphases, text_runs};
use crate::molecules::label_actions_row;
use crate::theme;
use crate::theme::ThemeStyle;
use gpui_base::{h_flex, v_flex};

pub type SyntaxHexTypedHandler = Rc<dyn Fn(SyntaxKind, String, &mut App)>;

#[derive(Clone)]
pub struct SyntaxEditorHandlers {
    pub language: ActionHandler<SyntaxLanguage>,
    pub hex_typed: SyntaxHexTypedHandler,
    pub hex_commit: ActionHandler<SyntaxKind>,
}

#[derive(Clone, Copy)]
pub struct SyntaxEditorState<'a> {
    pub language: SyntaxLanguage,
    pub hex: Option<(SyntaxKind, &'a str)>,
}

fn preview(language: SyntaxLanguage, sample: &'static str) -> Div {
    let dark = theme::palette().is_dark;
    let emphases = text_emphases(Some(language), std::iter::once(sample));
    let highlights = emphases
        .iter()
        .flat_map(|emphasis| text_runs(sample, emphasis).into_owned())
        .filter_map(|run| {
            let kind = run.syntax?;
            let color = rgb(theme::syntax_color(dark, Some(language), kind));
            Some((run.range, HighlightStyle { color: Some(color.into()), ..Default::default() }))
        })
        .collect::<Vec<_>>();
    div()
        .w_full()
        .p_2()
        .radius_md()
        .bg(rgb(theme::palette().background))
        .font_family(theme::MONO_FONT_FAMILY)
        .text_size(px(theme::sized(theme::TYPE_ROW_SECONDARY_PX)))
        .child(StyledText::new(sample).with_highlights(highlights))
}

fn with_override(
    colors: &BTreeMap<String, String>,
    key: String,
    color: Option<u32>,
) -> SettingValue {
    let mut next = colors.clone();
    match color {
        Some(color) => next.insert(key, theme::syntax_color_hex(color)),
        None => next.remove(&key),
    };
    SettingValue::SyntaxColors(next)
}

fn kind_row(
    key: &'static str,
    state: SyntaxEditorState,
    kind: SyntaxKind,
    colors: &BTreeMap<String, String>,
    handlers: &SyntaxEditorHandlers,
    edit: &ActionHandler<SettingEdit>,
) -> Div {
    let language = state.language;
    let dark = theme::palette().is_dark;
    let slug = theme::syntax_color_key(language, kind);
    let overridden = colors.get(&slug).and_then(|color| parse_syntax_color(color));
    let effective = theme::syntax_color(dark, Some(language), kind);
    let set = |color: Option<u32>| {
        action_click(
            edit,
            SettingEdit {
                key,
                change: SettingChange::Set(with_override(colors, slug.clone(), color)),
            },
        )
    };
    let swatches = theme::SYNTAX_PRESET_COLORS.map(|color| {
        pressable(
            div().child(color_swatch(color, color == effective)),
            setting_control_id(key, &format!("{slug}-{color:06x}")),
            press(set(Some(color))),
        )
        .into_any_element()
    });
    let reset = text_action(
        setting_control_id(key, &format!("{slug}-reset")),
        copy::SYNTAX_RESET,
        overridden.is_some().then(|| Box::new(set(None)) as _),
    )
    .into_any_element();
    let shown = match state.hex {
        Some((editing, buffer)) if editing == kind => buffer.to_owned(),
        _ => theme::syntax_color_hex(effective),
    };
    let typed = Rc::clone(&handlers.hex_typed);
    let hex = div()
        .w(px(theme::SYNTAX_HEX_FIELD_PX))
        .child(
            text_input(
                setting_control_id(key, &format!("{slug}-hex")),
                &shown,
                copy::SYNTAX_HEX_PLACEHOLDER,
                move |text, _, cx| typed(kind, text, cx),
            )
            .on_enter_action(&handlers.hex_commit, kind),
        )
        .into_any_element();
    label_actions_row(
        setting_entry_row_id(&slug),
        copy::syntax_kind_label(kind),
        &copy::ABOUT_SYNTAX_COLOR,
        swatches.into_iter().chain([hex, reset]),
    )
    .text_color(rgb(effective))
}

pub fn syntax_colors_editor(
    key: &'static str,
    colors: &BTreeMap<String, String>,
    state: SyntaxEditorState,
    handlers: &SyntaxEditorHandlers,
    edit: &ActionHandler<SettingEdit>,
) -> Div {
    let language = state.language;
    let sample = copy::SYNTAX_LANGUAGE_COPY
        .iter()
        .find(|(candidate, ..)| *candidate == language)
        .map(|(_, _, sample)| *sample);
    let chips = copy::SYNTAX_LANGUAGE_COPY.iter().map(|(candidate, label, _)| {
        let candidate: SyntaxLanguage = *candidate;
        pressable(
            tab_pill(div(), candidate == language).child(muted_text(*label)),
            setting_control_id(key, candidate),
            press(action_click(&handlers.language, candidate)),
        )
    });
    v_flex()
        .w_full()
        .gap_2()
        .child(h_flex().flex_wrap().gap_2().children(chips))
        .children(sample.map(|sample| preview(language, sample)))
        .children(SyntaxKind::ALL.map(|kind| kind_row(key, state, kind, colors, handlers, edit)))
}
