use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, SharedString, Window, div, px, rgb};

use crate::atoms::{BadgeTone, badge, pressable, search_field};
use crate::copy;
use crate::element_ids::{
    PALETTE_EMPTY_SELECTOR, PALETTE_FILTER_ID, PALETTE_FILTER_SELECTOR, PALETTE_SELECTOR,
    palette_row_selector,
};
use crate::model::CommandPalette;
use crate::molecules::empty_state;
use crate::shortcuts::{Platform, ShortcutEntry, ShortcutRegistry};
use crate::theme;

pub type PickHandler = Rc<dyn Fn(&'static str, &mut Window, &mut App)>;

fn command_row(
    entry: &ShortcutEntry,
    platform: Platform,
    active: bool,
    on_pick: &PickHandler,
) -> impl IntoElement {
    let selector = SharedString::from(palette_row_selector(entry.id));
    let debug = selector.clone();
    let background =
        if active { theme::palette().surface } else { theme::palette().surface_raised };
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
            .bg(rgb(background))
            .child(div().child(entry.label))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .font_family(theme::MONO_FONT_FAMILY)
                    .children(
                        entry
                            .tokens(platform)
                            .into_iter()
                            .map(|token| badge(token, BadgeTone::Neutral)),
                    ),
            ),
        selector,
        true,
        {
            let on_pick = Rc::clone(on_pick);
            let id = entry.id;
            move |_, window, cx| on_pick(id, window, cx)
        },
    )
}

pub fn command_palette(
    registry: &ShortcutRegistry,
    palette: &CommandPalette,
    on_pick: &PickHandler,
) -> Div {
    let commands = registry.commands(palette.query());
    let active = palette.active(commands.len());
    let empty = commands
        .is_empty()
        .then(|| empty_state(copy::PALETTE_NO_MATCHES, None, PALETTE_EMPTY_SELECTOR));
    div()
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
        .child(div().debug_selector(|| PALETTE_FILTER_SELECTOR.to_owned()).child(search_field(
            PALETTE_FILTER_ID,
            palette.query(),
            copy::PALETTE_PLACEHOLDER,
            true,
        )))
        .children(empty)
        .children(commands.into_iter().enumerate().map(|(index, entry)| {
            command_row(entry, registry.platform(), active == Some(index), on_pick)
        }))
}
