use super::content_layout as layout;
use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, rgb};
use gpui_base::v_flex;

use crate::atoms::{muted_text, section_title};
use crate::theme;

pub fn titled_section(
    title: impl Into<SharedString>,
    header: impl IntoIterator<Item = AnyElement>,
    rows: impl IntoIterator<Item = Div>,
    empty: impl Into<SharedString>,
) -> Div {
    let rows: Vec<Div> = rows.into_iter().collect();
    let empty_line = rows.is_empty().then(|| muted_text(empty));
    section_frame(section_title(title), header, rows).children(empty_line)
}

pub fn section_frame(
    title: impl IntoElement,
    header: impl IntoIterator<Item = impl IntoElement>,
    rows: impl IntoIterator<Item = impl IntoElement>,
) -> Div {
    let heading = layout::inline(layout::NORMAL).child(title).children(header);
    v_flex().gap_2().child(heading).children(rows)
}

pub fn ruled_section(selector: &'static str) -> Div {
    v_flex()
        .debug_selector(move || selector.to_owned())
        .gap_2()
        .pt_2()
        .border_t_1()
        .border_color(rgb(theme::palette().border))
}
