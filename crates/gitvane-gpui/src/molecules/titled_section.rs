use gpui::prelude::*;
use gpui::{AnyElement, Div, div, rgb};
use gpui_base::v_flex;

use crate::atoms::{muted_text, section_title};
use crate::theme;

pub fn titled_section(
    title: &'static str,
    header: impl IntoIterator<Item = AnyElement>,
    rows: impl IntoIterator<Item = Div>,
    empty: &'static str,
) -> Div {
    let rows: Vec<Div> = rows.into_iter().collect();
    let empty_line = rows.is_empty().then(|| muted_text(empty));
    let heading = div().flex().items_center().gap_2().child(section_title(title)).children(header);
    v_flex().gap_2().child(heading).children(rows).children(empty_line)
}

pub fn ruled_section(selector: &'static str) -> Div {
    v_flex()
        .debug_selector(move || selector.to_owned())
        .gap_2()
        .pt_2()
        .border_t_1()
        .border_color(rgb(theme::palette().border))
}
