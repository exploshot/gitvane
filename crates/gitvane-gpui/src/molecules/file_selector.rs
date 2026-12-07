use gpui::prelude::*;
use std::rc::Rc;

use gpui::{App, Div, MouseButton, MouseDownEvent, Pixels, Point, SharedString, div, px};

use crate::atoms::{ActionHandler, action_click};
use crate::copy;
use crate::element_ids::FILE_LIST_TRUNCATED_SELECTOR;
use crate::model::FileEntry;
use crate::molecules::{changed_file_row, empty_state};
use crate::theme;
use gpui_base::v_flex;

pub type RowContext = Rc<dyn Fn(usize, Point<Pixels>, &mut App)>;

pub fn file_selector<A: Clone + 'static>(
    files: &[FileEntry],
    selected: Option<usize>,
    id_for: fn(usize) -> SharedString,
    action_for: fn(usize) -> A,
    on_select: &ActionHandler<A>,
    on_context: Option<&RowContext>,
) -> Div {
    let truncation = (files.len() > theme::SOURCE_LIST_MAX_ROWS)
        .then(|| empty_state(copy::FILE_LIST_TRUNCATED, None, FILE_LIST_TRUNCATED_SELECTOR));
    v_flex().children(truncation).children(
        files.iter().take(theme::SOURCE_LIST_MAX_ROWS).enumerate().map(|(index, file)| {
            let id = id_for(index);
            let selector_id = id.clone();
            let context = on_context.cloned();
            div()
                .h(px(theme::CONTROL_H_SM_PX))
                .debug_selector(move || selector_id.to_string())
                .child(changed_file_row(
                    id,
                    file.title.clone(),
                    0,
                    file,
                    selected == Some(index),
                    None,
                    action_click(on_select, action_for(index)),
                ))
                .when_some(context, |row, context| {
                    row.on_mouse_down(MouseButton::Right, move |event: &MouseDownEvent, _, cx| {
                        context(index, event.position, cx)
                    })
                })
        }),
    )
}
