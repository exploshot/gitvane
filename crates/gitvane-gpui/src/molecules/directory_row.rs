use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, ElementId, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{muted_text, press, pressable};
use crate::copy;
use crate::theme::{self, ThemeStyle};

pub fn directory_row(
    id: impl Into<ElementId>,
    label: SharedString,
    depth: usize,
    files: usize,
    reviewed: Option<usize>,
    collapsed: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let marker =
        if collapsed { copy::DETAIL_DIRECTORY_COLLAPSED } else { copy::DETAIL_DIRECTORY_EXPANDED };
    pressable(
        div()
            .flex()
            .size_full()
            .items_center()
            .gap_2()
            .pl(px(theme::SPACE_16_PX + depth as f32 * theme::DETAIL_TREE_INDENT_PX))
            .pr(px(theme::SPACE_16_PX))
            .type_primary()
            .child(muted_text(marker))
            .child(
                layout::flexible()
                    .truncate()
                    .text_color(rgb(theme::palette().text_muted))
                    .child(label),
            )
            .child(muted_text(SharedString::from(match reviewed {
                Some(reviewed) => copy::review_folder_progress(reviewed, files),
                None => files.to_string(),
            }))),
        id,
        press(on_click),
    )
}
