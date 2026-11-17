use gpui::prelude::*;
use std::rc::Rc;

use gpui::{App, Div, MouseButton, MouseDownEvent, Pixels, Point, SharedString, div, rgb};

use crate::atoms::{ActionHandler, action_click, pressable};
use crate::copy;
use crate::element_ids::FILE_LIST_TRUNCATED_SELECTOR;
use crate::molecules::empty_state;
use crate::theme;

pub type RowContext = Rc<dyn Fn(usize, Point<Pixels>, &mut App)>;

pub fn file_selector<'a, A: Clone + 'static>(
    titles: impl Iterator<Item = &'a SharedString>,
    selected: Option<usize>,
    id_for: fn(usize) -> SharedString,
    action_for: fn(usize) -> A,
    on_select: &ActionHandler<A>,
    on_context: Option<&RowContext>,
) -> Div {
    let mut shown: Vec<&SharedString> = titles.take(theme::SOURCE_LIST_MAX_ROWS + 1).collect();
    let truncation = (shown.len() > theme::SOURCE_LIST_MAX_ROWS)
        .then(|| empty_state(copy::FILE_LIST_TRUNCATED, None, FILE_LIST_TRUNCATED_SELECTOR));
    shown.truncate(theme::SOURCE_LIST_MAX_ROWS);
    div().flex().flex_col().gap_1().children(truncation).children(
        shown.into_iter().enumerate().map(|(index, title)| {
            let id = id_for(index);
            let selector_id = id.clone();
            let context = on_context.cloned();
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
                .when_some(context, |row, context| {
                    row.on_mouse_down(MouseButton::Right, move |event: &MouseDownEvent, _, cx| {
                        context(index, event.position, cx)
                    })
                })
        }),
    )
}
