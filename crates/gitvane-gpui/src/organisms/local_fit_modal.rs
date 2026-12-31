use gpui::{AnyElement, FocusHandle, ScrollHandle, div, prelude::*};

use crate::atoms::{ActionHandler, muted_text};
use crate::copy;
use crate::element_ids::{LOCAL_FIT_CLOSE_ID, LOCAL_FIT_MODAL_SELECTOR};
use crate::model::Constellation;
use crate::organisms::{CanvasHandler, ReviewFitList, modal, review_fit_list};
use crate::theme;

pub enum LocalFitBody<'a> {
    Loading,
    Empty,
    Ready(&'a Constellation),
}

pub fn local_fit_modal(
    title: &'static str,
    body: LocalFitBody<'_>,
    scroll: &ScrollHandle,
    focus: &FocusHandle,
    on_canvas: &CanvasHandler,
    on_close: &ActionHandler<()>,
) -> AnyElement {
    let note = |text: &'static str| div().p_3().child(muted_text(text));
    let content = match body {
        LocalFitBody::Loading => note(copy::FIT_LOADING),
        LocalFitBody::Empty => note(copy::FIT_NO_CHANGES),
        LocalFitBody::Ready(constellation) => {
            let list = ReviewFitList { constellation, selected: None, scroll };
            review_fit_list(&list, on_canvas).flex_1()
        }
    };
    modal(LOCAL_FIT_MODAL_SELECTOR, focus)
        .size(theme::FIT_MODAL_WIDTH_PX, theme::FIT_MODAL_HEIGHT_PX)
        .title(title)
        .close(on_close, [LOCAL_FIT_CLOSE_ID, copy::FIT_CLOSE], ())
        .body(div().flex().flex_col().flex_1().min_h_0().child(content))
        .escape(on_close, ())
        .show()
}
