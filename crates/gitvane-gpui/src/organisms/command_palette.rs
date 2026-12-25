use crate::molecules::content_layout as layout;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Div, Entity, Pixels, Role, ScrollHandle, SharedString, Stateful, Window, div,
    px, rgb,
};

use gpui_component::input::InputState;

use crate::atoms::{
    BadgeTone, badge, input_field, marked_text, meta_text, muted_text, named, press_if, pressable,
    scrollbar_frame, section_title,
};
use crate::copy;
use crate::element_ids::{
    PALETTE_BODY_ID, PALETTE_EMPTY_SELECTOR, PALETTE_FILTER_ID, PALETTE_FILTER_SELECTOR,
    PALETTE_HINT_SELECTOR, PALETTE_LIST_ID, PALETTE_SELECTOR, palette_row_selector,
};
use crate::model::{CommandPalette, PaletteEntry, PaletteTarget};
use crate::molecules::{disabled_reason, empty_state};
use crate::theme::{self, ThemeStyle};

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
                .radius_md()
                .bg(background)
                .child(
                    layout::row(layout::NORMAL)
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(marked_text(entry.label.clone(), &entry.matched)),
                        )
                        .children(
                            entry
                                .detail
                                .clone()
                                .map(|detail| div().min_w_0().truncate().child(muted_text(detail))),
                        )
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
            press_if(enabled, {
                let on_pick = Rc::clone(on_pick);
                let target = entry.target.clone();
                move |_, window, cx| on_pick(target.clone(), window, cx)
            }),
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
    let mut offset = 0;
    entries
        .chunk_by(|left, right| left.section == right.section)
        .flat_map(|group| {
            let first = offset;
            offset += group.len();
            let rows = group.iter().enumerate().map(move |(within, entry)| {
                palette_row(entry, active == Some(first + within), on_pick).into_any_element()
            });
            std::iter::once(section_title(group[0].section).into_any_element()).chain(rows)
        })
        .collect()
}

pub fn palette_child_index(entries: &[PaletteEntry], active: usize) -> Option<usize> {
    let through = entries.get(..=active)?;
    let groups = through.chunk_by(|left, right| left.section == right.section);
    let (count, last) = groups.fold((0, 0), |(count, _), group| (count + 1, group.len()));
    Some(active + count - usize::from(last == 1))
}

pub fn command_palette(
    palette: &CommandPalette,
    filter: &Entity<InputState>,
    max_height: Pixels,
    scroll: &ScrollHandle,
    on_pick: &PickHandler,
) -> Stateful<Div> {
    let entries = palette.entries();
    let active = palette.active(entries.len());
    let hint = palette
        .query()
        .is_empty()
        .then(|| meta_text(copy::PALETTE_HINT).debug_selector(|| PALETTE_HINT_SELECTOR.to_owned()));
    let searching = palette.searching().then(|| meta_text(copy::PALETTE_SEARCHING));
    let empty = (entries.is_empty() && !palette.searching())
        .then(|| empty_state(copy::PALETTE_NO_MATCHES, None, PALETTE_EMPTY_SELECTOR));
    div()
        .id(PALETTE_SELECTOR)
        .debug_selector(|| PALETTE_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .w(px(theme::PALETTE_WIDTH_PX))
        .h(px(theme::PALETTE_HEIGHT_PX))
        .max_h(max_height)
        .p_3()
        .radius_md()
        .border_1()
        .border_color(rgb(theme::palette().border))
        .bg(rgb(theme::palette().surface_raised))
        .child(div().debug_selector(|| PALETTE_FILTER_SELECTOR.to_owned()).child(named(
            div().id(PALETTE_FILTER_ID).child(input_field(filter)),
            Role::SearchInput,
            copy::PALETTE_PLACEHOLDER,
        )))
        .children(hint)
        .children(searching)
        .children(empty)
        .children((!entries.is_empty()).then(|| {
            scrollbar_frame(
                PALETTE_BODY_ID,
                scroll,
                div()
                    .id(PALETTE_LIST_ID)
                    .role(Role::ListBox)
                    .aria_label(copy::PALETTE_LABEL)
                    .flex()
                    .flex_col()
                    .gap_2()
                    .children(palette_rows(entries, active, on_pick)),
            )
        }))
}
