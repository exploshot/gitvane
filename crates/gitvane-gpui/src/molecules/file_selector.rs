use gpui::prelude::*;
use gpui::{Div, SharedString, div, rgb};

use crate::atoms::{ActionHandler, action_click, pressable};
use crate::theme;

pub fn file_selector<'a, A: Clone + 'static>(
    titles: impl Iterator<Item = &'a SharedString>,
    selected: Option<usize>,
    id_for: fn(usize) -> SharedString,
    action_for: fn(usize) -> A,
    on_select: &ActionHandler<A>,
) -> Div {
    let shown = titles.take(theme::SOURCE_LIST_MAX_ROWS);
    div().flex().flex_col().gap_1().children(shown.enumerate().map(|(index, title)| {
        let id = id_for(index);
        let selector_id = id.clone();
        div()
            .when(selected == Some(index), |row| row.bg(rgb(theme::palette().surface_raised)))
            .child(
                pressable(
                    div().truncate().child(title.clone()),
                    id,
                    true,
                    action_click(on_select, action_for(index)),
                )
                .debug_selector(move || selector_id.to_string()),
            )
    }))
}
