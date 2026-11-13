use gpui::prelude::*;
use gpui::{Div, SharedString, div, rgb};

use crate::atoms::{ActionHandler, action_click, pressable};
use crate::copy;
use crate::element_ids::FILE_LIST_TRUNCATED_SELECTOR;
use crate::molecules::truncation_notice;
use crate::theme;

pub fn file_selector<'a, A: Clone + 'static>(
    titles: impl Iterator<Item = &'a SharedString>,
    selected: Option<usize>,
    id_for: fn(usize) -> SharedString,
    action_for: fn(usize) -> A,
    on_select: &ActionHandler<A>,
) -> Div {
    let mut shown: Vec<&SharedString> = titles.take(theme::SOURCE_LIST_MAX_ROWS + 1).collect();
    let truncation = truncation_notice(
        shown.len() > theme::SOURCE_LIST_MAX_ROWS,
        copy::FILE_LIST_TRUNCATED,
        FILE_LIST_TRUNCATED_SELECTOR,
    );
    shown.truncate(theme::SOURCE_LIST_MAX_ROWS);
    div().flex().flex_col().gap_1().children(truncation).children(
        shown.into_iter().enumerate().map(|(index, title)| {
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
        }),
    )
}
