use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, Div, ScrollHandle, SharedString, div, px, rgb};

use crate::atoms::{muted_text, panel, scrolled_rows, text_action, virtual_list};
use crate::copy;
use crate::element_ids::{
    WORKING_EMPTY_SELECTOR, WORKING_LIST_ID, WORKING_LIST_SELECTOR, working_action_id,
    working_action_selector, working_row_id, working_row_selector,
};
use crate::model::{WorkingItem, WorkingStatus, WorkingTreeModel, unavailable_line};
use crate::molecules::{changed_file_row, empty_state, panel_header};
use crate::theme;

pub type WorkingRowAction = Rc<dyn Fn(usize, &mut App)>;

pub struct WorkingTree<'a> {
    pub model: &'a WorkingTreeModel,
    pub scroll: &'a ScrollHandle,
}

fn notice(line: &'static str, detail: Option<&'static str>) -> AnyElement {
    empty_state(line, detail, WORKING_EMPTY_SELECTOR).p_3().into_any_element()
}

fn header_row(label: &'static str, count: usize) -> AnyElement {
    div()
        .flex()
        .size_full()
        .items_center()
        .px(px(theme::PANEL_PADDING_X_PX))
        .border_b_1()
        .border_color(rgb(theme::BORDER))
        .child(muted_text(SharedString::from(copy::group_count(label, count))))
        .into_any_element()
}

fn list(
    props: &WorkingTree,
    on_select: &WorkingRowAction,
    on_toggle: &WorkingRowAction,
) -> AnyElement {
    let model = props.model;
    let items = model.items();
    let window = scrolled_rows(props.scroll, items.len());
    let rows = items[window.clone()]
        .iter()
        .map(|item| match *item {
            WorkingItem::Header { group, count } => header_row(group.label(), count),
            WorkingItem::File(index) => {
                let select = Rc::clone(on_select);
                let toggle = Rc::clone(on_toggle);
                match model.row(index) {
                    Some(row) => div()
                        .debug_selector(move || working_row_selector(index))
                        .size_full()
                        .child(
                            div()
                                .debug_selector(move || working_action_selector(index))
                                .size_full()
                                .child(
                                    div()
                                        .flex()
                                        .size_full()
                                        .items_center()
                                        .child(div().flex_1().min_w_0().h_full().child(
                                            changed_file_row(
                                                working_row_id(index),
                                                &row.entry,
                                                model.is_selected(index),
                                                move |_, _, cx| select(index, cx),
                                            ),
                                        ))
                                        .children(row.group.action_label().map(|label| {
                                            div()
                                                .flex_none()
                                                .px(px(theme::PANEL_PADDING_X_PX))
                                                .child(text_action(
                                                    working_action_id(index),
                                                    label,
                                                    true,
                                                    move |_, _, cx| toggle(index, cx),
                                                ))
                                        })),
                                ),
                        )
                        .into_any_element(),
                    None => div().into_any_element(),
                }
            }
        })
        .collect();
    virtual_list(WORKING_LIST_ID, props.scroll, items.len(), window, rows)
        .debug_selector(|| WORKING_LIST_SELECTOR.to_owned())
        .into_any_element()
}

pub fn working_tree(
    props: &WorkingTree,
    on_select: &WorkingRowAction,
    on_toggle: &WorkingRowAction,
) -> Div {
    let body = match props.model.status() {
        WorkingStatus::Loading => notice(copy::WORKING_LOADING, None),
        WorkingStatus::Failed => notice(copy::WORKING_LOAD_FAILED, None),
        WorkingStatus::Unavailable(reason) => {
            notice(copy::WORKING_UNAVAILABLE, Some(unavailable_line(reason)))
        }
        WorkingStatus::Ready if props.model.is_empty() => notice(copy::WORKING_CLEAN, None),
        WorkingStatus::Ready => list(props, on_select, on_toggle),
    };
    panel()
        .flex_1()
        .min_h_0()
        .child(panel_header(copy::WORKING_TITLE))
        .child(div().flex().flex_col().flex_1().min_h_0().child(body))
}
