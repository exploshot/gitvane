use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, Div, ScrollHandle, SharedString, div, px, rgb};

use crate::atoms::{muted_text, panel, scrolled_rows, virtual_list};
use crate::copy;
use crate::element_ids::{
    DETAIL_EMPTY_SELECTOR, DETAIL_LIST_ID, DETAIL_LIST_SELECTOR, detail_file_id,
    detail_file_selector,
};
use crate::model::{DetailModel, DetailStatus};
use crate::molecules::{changed_file_row, commit_header, empty_state, panel_header};
use crate::theme;

pub type FileAction = Rc<dyn Fn(usize, &mut App)>;

pub struct CommitDetail<'a> {
    pub model: &'a DetailModel,
    pub scroll: &'a ScrollHandle,
}

fn notice(line: &'static str, detail: Option<&'static str>) -> AnyElement {
    empty_state(line, detail, DETAIL_EMPTY_SELECTOR).p_3().into_any_element()
}

fn files(props: &CommitDetail, on_file: &FileAction) -> Div {
    let model = props.model;
    let list = if model.is_empty() {
        notice(copy::DETAIL_NO_FILES, None)
    } else {
        let total = model.len();
        let window = scrolled_rows(props.scroll, total);
        let rows = model
            .visible(window.clone())
            .iter()
            .enumerate()
            .map(|(offset, file)| {
                let index = window.start + offset;
                let action = Rc::clone(on_file);
                div()
                    .debug_selector(move || detail_file_selector(index))
                    .size_full()
                    .child(changed_file_row(
                        detail_file_id(index),
                        file,
                        model.selected() == Some(index),
                        move |_, _, cx| action(index, cx),
                    ))
                    .into_any_element()
            })
            .collect();
        virtual_list(DETAIL_LIST_ID, props.scroll, total, window, rows)
            .debug_selector(|| DETAIL_LIST_SELECTOR.to_owned())
            .into_any_element()
    };
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .child(
            div()
                .px(px(theme::PANEL_PADDING_X_PX))
                .py_1()
                .border_b_1()
                .border_color(rgb(theme::BORDER))
                .child(muted_text(SharedString::from(copy::detail_files(model.len())))),
        )
        .child(list)
}

pub fn commit_detail(props: &CommitDetail, on_file: &FileAction) -> Div {
    let body = match props.model.status() {
        DetailStatus::Idle => notice(copy::DETAIL_IDLE, None),
        DetailStatus::Loading => notice(copy::DETAIL_LOADING, None),
        DetailStatus::Failed => notice(copy::DETAIL_LOAD_FAILED, None),
        DetailStatus::Unavailable(reason) => notice(reason.line(), Some(reason.detail())),
        DetailStatus::Ready => div()
            .flex()
            .flex_1()
            .min_h_0()
            .children(props.model.header().map(commit_header))
            .child(files(props, on_file))
            .into_any_element(),
    };
    panel()
        .flex_1()
        .h(px(theme::DETAIL_HEIGHT_PX))
        .child(panel_header(copy::DETAIL_TITLE))
        .child(div().flex().flex_col().flex_1().min_h_0().child(body))
}
