use gpui::{AnyElement, FocusHandle, ScrollHandle, div, prelude::*};

use crate::atoms::{ActionHandler, muted_text};
use crate::copy;
use crate::element_ids::{LOCAL_FIT_CLOSE_ID, LOCAL_FIT_MODAL_SELECTOR};
use crate::model::Constellation;
use crate::organisms::{
    CanvasHandler, FitAction, FitHelp, ReviewFitList, fit_help, modal, review_fit_list,
};
use crate::theme;

pub enum LocalFitBody<'a> {
    Loading,
    Empty,
    Ready(&'a Constellation),
}

pub struct LocalFitModal<'a> {
    pub title: &'static str,
    pub body: LocalFitBody<'a>,
    pub help: FitHelp<'a>,
    pub scroll: &'a ScrollHandle,
    pub focus: &'a FocusHandle,
}

pub fn local_fit_modal(
    props: LocalFitModal<'_>,
    on_canvas: &CanvasHandler,
    on_action: &ActionHandler<FitAction>,
) -> AnyElement {
    let LocalFitModal { title, body, help, scroll, focus } = props;
    let note = |text: ::texts::Text| div().p_3().child(muted_text(text));
    let ready = matches!(body, LocalFitBody::Ready(_));
    let content = match body {
        LocalFitBody::Loading => note(copy::FIT_LOADING),
        LocalFitBody::Empty => note(copy::FIT_NO_CHANGES),
        LocalFitBody::Ready(constellation) => {
            let list = ReviewFitList { constellation, selected: None, scroll };
            review_fit_list(&list, on_canvas).flex_1()
        }
    };
    let help = FitHelp { offered: ready && help.offered, ..help };
    modal(LOCAL_FIT_MODAL_SELECTOR, focus)
        .size(theme::FIT_MODAL_WIDTH_PX, theme::FIT_MODAL_HEIGHT_PX)
        .title(title)
        .close(on_action, [LOCAL_FIT_CLOSE_ID, copy::FIT_CLOSE.as_str()], FitAction::Close)
        .body(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(content)
                .child(fit_help(&help, on_action)),
        )
        .escape(on_action, FitAction::Close)
        .show()
}
