use gpui::prelude::*;
use gpui::{Div, SharedString, div};

use crate::atoms::{ActionHandler, action_click, tab_pill, text_action};

pub fn filter_tabs<'a, T: Copy + PartialEq + 'a, A: Clone + 'static>(
    options: impl IntoIterator<Item = T> + 'a,
    selected: T,
    id: fn(usize) -> SharedString,
    label: fn(T) -> &'static str,
    on_action: &'a ActionHandler<A>,
    action: fn(T) -> A,
) -> impl Iterator<Item = Div> + 'a {
    options.into_iter().enumerate().map(move |(index, option)| {
        let click = action_click(on_action, action(option));
        tab_pill(
            div().child(text_action(id(index), label(option), true, click)),
            selected == option,
        )
    })
}
