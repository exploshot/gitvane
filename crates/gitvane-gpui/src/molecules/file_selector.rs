use gpui::prelude::*;
use std::rc::Rc;

use gpui::{
    App, Div, ElementId, MouseButton, MouseDownEvent, Pixels, Point, ScrollHandle, SharedString,
    Stateful, div, px,
};

use crate::atoms::{ActionHandler, action_click, scrolled_rows, virtual_list};
use crate::copy;
use crate::element_ids::FILE_LIST_TRUNCATED_SELECTOR;
use crate::model::FileEntry;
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
) -> Stateful<Div> {
    let id = id_for(index);
    let selector_id = id.clone();
    let context = on_context.cloned();
    div()
        .h(px(theme::ROW_H_DENSE_PX))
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
}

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
            file_row(index, file, selected, id_for, action_for, on_select, on_context)
        }),
    )
}

pub fn windowed_file_selector<A: Clone + 'static>(
    id: impl Into<ElementId>,
    handle: &ScrollHandle,
    files: &[FileEntry],
    selected: Option<usize>,
    id_for: fn(usize) -> SharedString,
    action_for: fn(usize) -> A,
    on_select: &ActionHandler<A>,
    on_context: Option<&RowContext>,
) -> Stateful<Div> {
    let total = files.len();
    let window = scrolled_rows(handle, total, theme::ROW_H_DENSE_PX);
    let rows = files[window.clone()]
        .iter()
        .enumerate()
        .map(|(offset, file)| {
            file_row(
                window.start + offset,
                file,
                selected,
                id_for,
                action_for,
                on_select,
                on_context,
            )
            .into_any_element()
        })
        .collect();
    virtual_list(id, handle, total, window, theme::ROW_H_DENSE_PX, rows)
}
