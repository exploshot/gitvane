use gpui::prelude::*;
use gpui::{Div, SharedString, div, rgb};

use crate::atoms::{ActionHandler, action_click, pressable};
use crate::theme;

pub fn file_selector(
    titles: &[SharedString],
    selected: Option<usize>,
    id_for: fn(usize) -> SharedString,
    on_select: &ActionHandler<usize>,
) -> Div {
    div().flex().flex_col().gap_1().children(titles.iter().enumerate().map(|(index, title)| {
        let id = id_for(index);
        let selector_id = id.clone();
        div()
            .when(selected == Some(index), |row| row.bg(rgb(theme::palette().surface_raised)))
            .child(
                pressable(
                    div().truncate().child(title.clone()),
                    id,
                    true,
                    action_click(on_select, index),
                )
                .debug_selector(move || selector_id.to_string()),
            )
    }))
}
