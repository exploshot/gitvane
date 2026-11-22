use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, Div, Role, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{BadgeTone, badge, muted_text, named, pressable, search_field, section_title};
use crate::copy;
use crate::element_ids::{
    PALETTE_EMPTY_SELECTOR, PALETTE_FILTER_ID, PALETTE_FILTER_SELECTOR, PALETTE_LIST_ID,
    PALETTE_SECTION_ID, PALETTE_SELECTOR, palette_row_selector,
};
use crate::model::{CommandPalette, PaletteEntry, PaletteTarget};
use crate::molecules::{disabled_reason, empty_state};
use crate::theme;

pub type PickHandler = Rc<dyn Fn(PaletteTarget, &mut Window, &mut App)>;

fn palette_row(entry: &PaletteEntry, active: bool, on_pick: &PickHandler) -> impl IntoElement {
    let selector = SharedString::from(palette_row_selector(&entry.key));
    let debug = selector.clone();
    let background =
        if active { theme::palette().accent_bg.rgba() } else { rgb(theme::palette().surface) };
    let enabled = entry.disabled_reason.is_none();
    let row =
        pressable(
            div()
                .debug_selector(move || debug.to_string())
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .px_2()
                .py_1()
                .rounded_md()
                .bg(background)
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(entry.label.clone())
                        .children(entry.detail.clone().map(muted_text))
                        .children(entry.disabled_reason.map(disabled_reason)),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_1()
                        .font_family(theme::MONO_FONT_FAMILY)
                        .children(entry.tokens.iter().map(|token| {
                            badge(SharedString::from(token.clone()), BadgeTone::Neutral)
                        })),
                ),
            selector,
            enabled,
            {
                let on_pick = Rc::clone(on_pick);
                let target = entry.target.clone();
                move |_, window, cx| on_pick(target.clone(), window, cx)
            },
        );
    named(row, Role::ListBoxOption, entry.label.clone())
        .aria_selected(active)
        .when_some(entry.disabled_reason, |row, reason| row.aria_description(reason))
}

fn palette_rows(
    entries: &[PaletteEntry],
    active: Option<usize>,
    on_pick: &PickHandler,
) -> Vec<AnyElement> {
    let mut groups: Vec<(&'static str, Vec<AnyElement>)> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        if groups.last().is_none_or(|(section, _)| *section != entry.section) {
            groups.push((entry.section, vec![section_title(entry.section).into_any_element()]));
        }
        if let Some((_, rows)) = groups.last_mut() {
            rows.push(palette_row(entry, active == Some(index), on_pick).into_any_element());
        }
    }
    groups
        .into_iter()
        .enumerate()
        .map(|(position, (section, rows))| {
            named(
                div().id((PALETTE_SECTION_ID, position)).flex().flex_col().gap_2(),
                Role::Group,
                section,
            )
            .children(rows)
            .into_any_element()
        })
        .collect()
}

pub fn command_palette(
    entries: &[PaletteEntry],
    palette: &CommandPalette,
    on_pick: &PickHandler,
) -> Stateful<Div> {
    let active = palette.active(entries.len());
    let empty = entries
        .is_empty()
        .then(|| empty_state(copy::PALETTE_NO_MATCHES, None, PALETTE_EMPTY_SELECTOR));
    div()
        .id(PALETTE_SELECTOR)
        .debug_selector(|| PALETTE_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .w(px(theme::PALETTE_WIDTH_PX))
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::palette().border))
        .bg(rgb(theme::palette().surface_raised))
        .child(div().debug_selector(|| PALETTE_FILTER_SELECTOR.to_owned()).child(named(
            search_field(PALETTE_FILTER_ID, palette.query(), copy::PALETTE_PLACEHOLDER, true),
            Role::SearchInput,
            copy::PALETTE_PLACEHOLDER,
        )))
        .children(empty)
        .children((!entries.is_empty()).then(|| {
            div()
                .id(PALETTE_LIST_ID)
                .role(Role::ListBox)
                .aria_label(copy::PALETTE_LABEL)
                .flex()
                .flex_col()
                .gap_2()
                .children(palette_rows(entries, active, on_pick))
        }))
}
