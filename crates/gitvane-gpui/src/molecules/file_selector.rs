use gpui::prelude::*;
use std::rc::Rc;

use gpui::{
    App, Div, ElementId, MouseButton, MouseDownEvent, Pixels, Point, ScrollHandle, SharedString,
    Stateful, div, px,
};

use crate::atoms::{
    ActionHandler, action_click, focus_stop, reveal_row, scrolled_rows, virtual_list,
};
use crate::copy;
use crate::element_ids::{FILE_LIST_TRUNCATED_SELECTOR, FILE_SELECTOR_ID, KEY_DOWN, KEY_UP};
use crate::model::{CardMove, FileEntry, cursor_target};
use crate::molecules::{changed_file_row, empty_state};
use crate::theme;
use gpui_base::v_flex;

pub type RowContext = Rc<dyn Fn(usize, Point<Pixels>, &mut App)>;

fn file_row<A: Clone + 'static>(
    index: usize,
    file: &FileEntry,
    selected: Option<usize>,
    id_for: fn(usize) -> SharedString,
    action_for: fn(usize) -> A,
    on_select: &ActionHandler<A>,
    on_context: Option<&RowContext>,
) -> Div {
    let id = id_for(index);
    let selector_id = id.clone();
    let context = on_context.cloned();
    div()
        .h(px(theme::sized(theme::ROW_H_DENSE_PX)))
        .debug_selector(move || selector_id.to_string())
        .child(
            changed_file_row(
                id,
                file.title.clone(),
                0,
                file,
                selected == Some(index),
                None,
                action_click(on_select, action_for(index)),
            )
            .when(selected == Some(index), |row| row.aria_active_descendant()),
        )
        .when_some(context, |row, context| {
            row.on_mouse_down(MouseButton::Right, move |event: &MouseDownEvent, _, cx| {
                context(index, event.position, cx)
            })
        })
}

pub fn file_selector<A: Clone + 'static>(
    files: &[FileEntry],
    selected: Option<usize>,
    id_for: fn(usize) -> SharedString,
    action_for: fn(usize) -> A,
    on_select: &ActionHandler<A>,
    on_context: Option<&RowContext>,
) -> Stateful<Div> {
    let truncation = (files.len() > theme::SOURCE_LIST_MAX_ROWS)
        .then(|| empty_state(copy::FILE_LIST_TRUNCATED, None, FILE_LIST_TRUNCATED_SELECTOR));
    let list = v_flex().id(FILE_SELECTOR_ID).children(truncation).children(
        files.iter().take(theme::SOURCE_LIST_MAX_ROWS).enumerate().map(|(index, file)| {
            file_row(index, file, selected, id_for, action_for, on_select, on_context)
        }),
    );
    let total = files.len().min(theme::SOURCE_LIST_MAX_ROWS);
    cursor_list(list, selected, total, action_for, on_select, |_| {})
}

fn cursor_list<A: Clone + 'static>(
    list: Stateful<Div>,
    selected: Option<usize>,
    total: usize,
    action_for: fn(usize) -> A,
    on_select: &ActionHandler<A>,
    reveal: impl Fn(usize) + 'static,
) -> Stateful<Div> {
    let on_select = Rc::clone(on_select);
    focus_stop(list).on_key_down(move |event, _, cx| {
        let movement = match event.keystroke.key.as_str() {
            KEY_UP => CardMove::Previous,
            KEY_DOWN => CardMove::Next,
            _ => return,
        };
        if let Some(index) = cursor_target(movement, selected, total) {
            reveal(index);
            on_select(action_for(index), cx);
            cx.stop_propagation();
        }
    })
}

pub fn windowed_file_selector<A: Clone + 'static>(
    id: impl Into<ElementId>,
    handle: &ScrollHandle,
    files: &[FileEntry],
    selected: Option<usize>,
    id_for: fn(usize) -> SharedString,
    action_for: fn(usize) -> A,
    on_select: &ActionHandler<A>,
) -> Stateful<Div> {
    let total = files.len();
    let window = scrolled_rows(handle, total, theme::sized(theme::ROW_H_DENSE_PX));
    let rows = files[window.clone()]
        .iter()
        .enumerate()
        .map(|(offset, file)| {
            file_row(window.start + offset, file, selected, id_for, action_for, on_select, None)
                .into_any_element()
        })
        .collect();
    let row_px = theme::sized(theme::ROW_H_DENSE_PX);
    let list = virtual_list(id, handle, total, window, row_px, rows);
    let scroll = handle.clone();
    cursor_list(list, selected, total, action_for, on_select, move |index| {
        reveal_row(&scroll, index, row_px)
    })
}
