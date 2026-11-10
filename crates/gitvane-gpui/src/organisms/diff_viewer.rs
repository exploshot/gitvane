use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, Div, ScrollHandle, SharedString, div, px, rgb};
use shared_types::DiffLineOrigin;

use crate::atoms::{diff_line, muted_text, scrolled_rows, text_action, virtual_list};
use crate::copy;
use crate::element_ids::{
    DIFF_EMPTY_SELECTOR, DIFF_HEADER_SELECTOR, DIFF_LAYOUT_TOGGLE_ID, DIFF_LIST_ID,
    DIFF_LIST_SELECTOR,
};
use crate::model::{
    DiffLayout, DiffLineView, DiffModel, DiffRow, DiffStatus, FileHeader, ImagePreview,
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

fn file_row(file: &FileHeader) -> Div {
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .items_center()
        .gap_2()
        .px(px(theme::PANEL_PADDING_X_PX))
        .bg(rgb(theme::palette().surface_raised))
        .text_sm()
        .child(div().truncate().child(file.title.clone()))
        .child(muted_text(file.status))
}

fn image_slice(slice: usize, before: Option<&ImagePreview>, after: Option<&ImagePreview>) -> Div {
    div().relative().flex_1().h_full().overflow_hidden().child(
        div()
            .absolute()
            .left_0()
            .right_0()
            .top(px(-(slice as f32) * theme::COMMIT_ROW_HEIGHT_PX))
            .child(image_compare(before, after)),
    )
}

fn line(view: &DiffLineView, old: bool) -> Div {
    let number = if old { view.old_lineno } else { view.new_lineno };
    let origin = match view.origin {
        DiffLineOrigin::Context => None,
        other => Some(other),
    };
    diff_line(&[number], origin, view.text.clone())
}

fn side(view: &Option<DiffLineView>, old: bool) -> Div {
    match view {
        Some(view) => line(view, old),
        None => diff_line(&[None], None, SharedString::default()),
    }
}

fn row(model: &DiffModel, view: &DiffRow, props: &DiffViewer) -> AnyElement {
    match view {
        DiffRow::File(file) => file_row(file).into_any_element(),
        DiffRow::Hunk { file, hunk, header } => {
            let action = props.hunk_action.and_then(|build| build(*file, *hunk));
            hunk_header(header.clone(), action).into_any_element()
        }
        DiffRow::Unified(body) => {
            diff_line(&[body.old_lineno, body.new_lineno], Some(body.origin), body.text.clone())
                .into_any_element()
        }
        DiffRow::Split { old, new } => div()
            .flex()
            .flex_1()
            .h_full()
            .child(side(old, true))
            .child(side(new, false))
            .into_any_element(),
        DiffRow::Binary => div()
            .px(px(theme::PANEL_PADDING_X_PX))
            .child(muted_text(copy::DIFF_BINARY))
            .into_any_element(),
        DiffRow::ImageSlice { slice, before, after } => {
            image_slice(*slice, model.preview(before.as_deref()), model.preview(after.as_deref()))
                .into_any_element()
        }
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
        .border_color(rgb(theme::palette().border))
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
        DiffStatus::Failed => Some(copy::DIFF_LOAD_FAILED),
        DiffStatus::Ready if model.is_empty() => Some(copy::DIFF_NO_CHANGES),
        DiffStatus::Ready => None,
    };
    let body = match notice {
        Some(line) => empty_state(line, None, DIFF_EMPTY_SELECTOR).p_3().into_any_element(),
        None => {
            let total = model.len();
            let window = scrolled_rows(props.scroll, total);
            let rows =
                model.visible(window.clone()).iter().map(|view| row(model, view, props)).collect();
            virtual_list(DIFF_LIST_ID, props.scroll, total, window, rows)
                .debug_selector(|| DIFF_LIST_SELECTOR.to_owned())
                .into_any_element()
        }
    };
    div().flex().flex_col().flex_1().min_w_0().min_h_0().child(header(model, on_layout)).child(body)
}
