use gpui::prelude::*;
use gpui::{App, ClickEvent, ElementId, SharedString, Stateful, Window, div, px, rgb};

use crate::atoms::{muted_text, pressable};
use crate::model::FileEntry;
use crate::molecules::stat_bar;
use crate::theme;

pub fn changed_file_row(
    id: impl Into<ElementId>,
    file: &FileEntry,
    selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<gpui::Div> {
    pressable(
        div()
            .flex()
            .size_full()
            .items_center()
            .gap_2()
            .px(px(theme::PANEL_PADDING_X_PX))
            .text_sm()
            .when(selected, |row| row.bg(rgb(theme::palette().surface_raised)))
            .child(div().flex_1().min_w_0().truncate().child(file.title.clone()))
            .children(file.counts.map(stat_bar))
            .child(muted_text(SharedString::from(file.status))),
        id,
        true,
        on_click,
    )
}
