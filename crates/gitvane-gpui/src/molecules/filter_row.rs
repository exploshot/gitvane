use gpui::prelude::*;
use gpui::{Div, ElementId, Role, SharedString, Stateful, div};

use crate::atoms::{ActionHandler, action_click, count_badge, named, pressable, tab_pill};

pub fn filter_tabs<'a, T: Copy + 'a, A: Clone + 'static, L: Into<SharedString> + 'a>(
    options: impl IntoIterator<Item = T> + 'a,
    is_selected: impl Fn(T) -> bool + 'a,
    id: impl Fn(usize) -> SharedString + 'a,
    label: impl Fn(T) -> L + 'a,
    on_action: &'a ActionHandler<A>,
    action: impl Fn(T) -> A + 'a,
    counts: &'a [Option<String>],
) -> impl Iterator<Item = Stateful<Div>> + 'a {
    options.into_iter().enumerate().map(move |(index, option)| {
        let click = action_click(on_action, action(option));
        let count = counts.get(index).cloned().flatten();
        let id = id(index);
        let selector = id.clone();
        let label: SharedString = label(option).into();
        named(
            pressable(
                tab_pill(
                    div()
                        .flex()
                        .gap_1()
                        .text_xs()
                        .child(label.clone())
                        .children(count.map(count_badge)),
                    is_selected(option),
                ),
                ElementId::from(id),
                true,
                click,
            ),
            Role::Button,
            label,
        )
        .debug_selector(move || selector.to_string())
    })
}
