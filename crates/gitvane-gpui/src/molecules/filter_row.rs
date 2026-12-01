use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::atoms::{ActionHandler, action_click, count_badge, tab_pill, text_action};

pub fn filter_tabs<'a, T: Copy + PartialEq + 'a, A: Clone + 'static>(
    options: impl IntoIterator<Item = T> + 'a,
    selected: T,
    id: fn(usize) -> SharedString,
    label: fn(T) -> &'static str,
    on_action: &'a ActionHandler<A>,
    action: fn(T) -> A,
    counts: &'a [Option<String>],
) -> impl Iterator<Item = Div> + 'a {
    options.into_iter().enumerate().map(move |(index, option)| {
        let click = action_click(on_action, action(option));
        let count = counts.get(index).cloned().flatten();
        tab_pill(
            div()
                .flex()
                .gap_1()
                .child(text_action(id(index), label(option), true, click))
                .children(count.map(count_badge)),
            selected == option,
        )
    })
}
