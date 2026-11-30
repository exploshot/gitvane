use gpui::Div;
use gpui::prelude::*;
use gpui_base::v_flex;

use crate::atoms::{muted_text, section_title};

pub fn titled_section(
    title: &'static str,
    rows: impl IntoIterator<Item = Div>,
    empty: &'static str,
) -> Div {
    let rows: Vec<Div> = rows.into_iter().collect();
    let empty_line = rows.is_empty().then(|| muted_text(empty));
    v_flex().gap_2().child(section_title(title)).children(rows).children(empty_line)
}
