use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Div, FontWeight, HighlightStyle, SharedString, Stateful,
    StyledText, Window, div, rgb,
};
use shared_types::HistorySearchHit;

use crate::atoms::{press, pressable};
use crate::element_ids::{code_line_hit_selector, code_search_hit_id, code_search_hit_selector};
use crate::model::{CodeFileMatch, short_oid};
use crate::theme::{self, ThemeStyle};

fn hit_row(
    selector: String,
    id: SharedString,
    leading: String,
    body: AnyElement,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    pressable(
        div()
            .debug_selector(move || selector)
            .flex()
            .gap_2()
            .px_2()
            .py_0p5()
            .type_primary()
            .child(
                div()
                    .flex_none()
                    .font_family(theme::MONO_FONT_FAMILY)
                    .text_color(rgb(theme::palette().text_muted))
                    .child(SharedString::from(leading)),
            )
            .child(layout::flexible().truncate().child(body)),
        id,
        press(on_click),
    )
}

pub fn code_search_hit(
    hit: &HistorySearchHit,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    hit_row(
        code_search_hit_selector(&hit.sha),
        code_search_hit_id(&hit.sha),
        short_oid(&hit.sha),
        SharedString::from(hit.summary.clone()).into_any_element(),
        on_click,
    )
}

pub fn code_line_hit(
    position: usize,
    found: &CodeFileMatch,
    selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let palette = theme::palette();
    let marked = found.highlight.clone().map(|range| {
        let style = HighlightStyle {
            color: Some(rgb(palette.accent).into()),
            font_weight: Some(FontWeight::BOLD),
            ..HighlightStyle::default()
        };
        (range, style)
    });
    let body = div()
        .font_family(theme::MONO_FONT_FAMILY)
        .child(StyledText::new(found.text.clone()).with_highlights(marked));
    let selector = code_line_hit_selector(position);
    hit_row(
        selector.clone(),
        SharedString::from(selector),
        found.line.to_string(),
        body.into_any_element(),
        on_click,
    )
    .when(selected, |row| row.bg(palette.accent_bg.rgba()))
}

pub fn code_file_header(path: &str) -> Div {
    div()
        .px_2()
        .pt_1()
        .truncate()
        .type_primary()
        .text_color(rgb(theme::palette().text_muted))
        .child(SharedString::from(path.to_owned()))
}
