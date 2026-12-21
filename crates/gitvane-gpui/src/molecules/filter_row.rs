use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, Role, SharedString, Stateful};

use crate::atoms::{ActionHandler, action_click, count_badge, named, press, pressable, tab_pill};
use crate::theme::ThemeStyle;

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
                    layout::row(layout::COMPACT)
                        .type_secondary()
                        .child(label.clone())
                        .children(count.map(count_badge)),
                    is_selected(option),
                ),
                id,
                press(click),
            ),
            Role::Button,
            label,
        )
        .debug_selector(move || selector.to_string())
    })
}
