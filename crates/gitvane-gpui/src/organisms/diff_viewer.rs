use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, Div, ScrollHandle, SharedString, div, px, rgb};
use shared_types::DiffLineOrigin;

use crate::atoms::{diff_line, muted_text, text_action, virtual_list};
use crate::copy;
use crate::element_ids::{
    DIFF_EMPTY_SELECTOR, DIFF_HEADER_SELECTOR, DIFF_LAYOUT_TOGGLE_ID, DIFF_LIST_ID,
    DIFF_LIST_SELECTOR,
};
use crate::model::{
    DiffLayout, DiffModel, DiffRow, DiffStatus, file_title, line_text, status_label,
};
use crate::molecules::{empty_state, hunk_header, image_compare};
use crate::theme;

pub type LayoutAction = Rc<dyn Fn(DiffLayout, &mut App)>;
pub type HunkAction = Rc<dyn Fn(usize, usize) -> Option<AnyElement>>;

pub struct DiffViewer<'a> {
    pub model: &'a DiffModel,
    pub scroll: &'a ScrollHandle,
    pub hunk_action: Option<&'a HunkAction>,
}

fn file_row(model: &DiffModel, file: usize) -> Div {
    let Some(entry) = model.file(file) else {
        return div();
    };
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .items_center()
        .gap_2()
        .px(px(theme::PANEL_PADDING_X_PX))
        .bg(rgb(theme::SURFACE_RAISED))
        .text_sm()
        .child(div().truncate().child(SharedString::from(file_title(entry))))
        .child(muted_text(status_label(entry.status)))
}

fn image_slice(model: &DiffModel, file: usize, slice: usize) -> Div {
    let Some(entry) = model.file(file) else {
        return div();
    };
    let before = model.preview(entry.old_blob.as_ref());
    let after = model.preview(entry.new_blob.as_ref());
    div().relative().flex_1().h_full().overflow_hidden().child(
        div()
            .absolute()
            .left_0()
            .right_0()
            .top(px(-(slice as f32) * theme::COMMIT_ROW_HEIGHT_PX))
            .child(image_compare(before, after)),
    )
}

fn side(model: &DiffModel, file: usize, hunk: usize, index: Option<usize>, old: bool) -> Div {
    let Some(line) = index.and_then(|index| model.line(file, hunk, index)) else {
        return diff_line(&[None], None, "");
    };
    let number = if old { line.old_lineno } else { line.new_lineno };
    let origin = match line.origin {
        DiffLineOrigin::Context => None,
        other => Some(other),
    };
    diff_line(&[number], origin, line_text(line))
}

fn row(model: &DiffModel, index: usize, props: &DiffViewer) -> AnyElement {
    let Some(entry) = model.row(index) else {
        return div().into_any_element();
    };
    match entry {
        DiffRow::File(file) => file_row(model, file).into_any_element(),
        DiffRow::Hunk { file, hunk } => {
            let action = props.hunk_action.and_then(|build| build(file, hunk));
            match model.hunk(file, hunk) {
                Some(body) => hunk_header(body.header.trim_end(), action).into_any_element(),
                None => div().into_any_element(),
            }
        }
        DiffRow::Unified { file, hunk, line } => match model.line(file, hunk, line) {
            Some(body) => {
                diff_line(&[body.old_lineno, body.new_lineno], Some(body.origin), line_text(body))
                    .into_any_element()
            }
            None => div().into_any_element(),
        },
        DiffRow::Split { file, hunk, old, new } => div()
            .flex()
            .flex_1()
            .h_full()
            .child(side(model, file, hunk, old, true))
            .child(side(model, file, hunk, new, false))
            .into_any_element(),
        DiffRow::Binary(_) => div()
            .px(px(theme::PANEL_PADDING_X_PX))
            .child(muted_text(copy::DIFF_BINARY))
            .into_any_element(),
        DiffRow::ImageSlice { file, slice } => image_slice(model, file, slice).into_any_element(),
    }
}

fn header(model: &DiffModel, on_layout: &LayoutAction) -> Div {
    let target = model.layout().other();
    let action = Rc::clone(on_layout);
    div()
        .debug_selector(|| DIFF_HEADER_SELECTOR.to_owned())
        .flex()
        .items_center()
        .justify_between()
        .px(px(theme::PANEL_PADDING_X_PX))
        .py_1()
        .border_b_1()
        .border_color(rgb(theme::BORDER))
        .child(div().children(model.subject().map(|short| {
            muted_text(SharedString::from(copy::diff_summary(short, model.file_count())))
        })))
        .child(text_action(DIFF_LAYOUT_TOGGLE_ID, target.label(), true, move |_, _, cx| {
            action(target, cx)
        }))
}

pub fn diff_viewer(props: &DiffViewer, on_layout: &LayoutAction) -> Div {
    let model = props.model;
    let notice = match model.status() {
        DiffStatus::Idle => Some(copy::DIFF_IDLE),
        DiffStatus::Loading => Some(copy::DIFF_LOADING),
        DiffStatus::Ready if model.is_empty() => Some(copy::DIFF_NO_CHANGES),
        DiffStatus::Ready => None,
    };
    let body = match notice {
        Some(line) => empty_state(line, None, DIFF_EMPTY_SELECTOR).p_3().into_any_element(),
        None => {
            virtual_list(DIFF_LIST_ID, props.scroll, model.len(), |index| row(model, index, props))
                .debug_selector(|| DIFF_LIST_SELECTOR.to_owned())
                .into_any_element()
        }
    };
    div().flex().flex_col().flex_1().min_w_0().min_h_0().child(header(model, on_layout)).child(body)
}
