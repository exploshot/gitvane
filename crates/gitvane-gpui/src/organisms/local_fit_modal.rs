use gpui::{AnyElement, Div, FocusHandle, ScrollHandle, div, prelude::*, px};

use gitvane_core::fit_suggestions::FitSuggestion;

use crate::atoms::{ActionHandler, action_press, muted_text, scroll_column, text_action};
use crate::copy;
use crate::element_ids::{
    LOCAL_FIT_ASK_ID, LOCAL_FIT_CLOSE_ID, LOCAL_FIT_CONFIRM_ID, LOCAL_FIT_FIRST_ID,
    LOCAL_FIT_MODAL_SELECTOR, LOCAL_FIT_REMOVE_ID, LOCAL_FIT_SECOND_ID, LOCAL_FIT_SUGGESTIONS_ID,
};
use crate::model::Constellation;
use crate::organisms::{CanvasHandler, ReviewFitList, modal, review_fit_list};
use crate::theme;

pub enum LocalFitBody<'a> {
    Loading,
    Empty,
    Ready(&'a Constellation),
}

#[derive(Debug, Clone, Copy)]
pub enum LocalFitAction {
    Close,
    Ask,
    Allow,
    NotNow,
    Open { index: usize, second: bool },
    Confirm(usize),
    Remove(usize),
}

pub struct FitSuggested {
    pub suggestion: FitSuggestion,
    pub confirmed: bool,
}

pub struct FitHelp<'a> {
    pub offered: bool,
    pub asking: bool,
    pub answered: Option<(&'a [FitSuggested], usize)>,
}

pub struct LocalFitModal<'a> {
    pub title: &'static str,
    pub body: LocalFitBody<'a>,
    pub help: FitHelp<'a>,
    pub scroll: &'a ScrollHandle,
    pub focus: &'a FocusHandle,
}

fn suggestion_row(
    index: usize,
    found: &FitSuggested,
    on_action: &ActionHandler<LocalFitAction>,
) -> Div {
    let FitSuggestion { from, to, agreement } = &found.suggestion;
    let place = |path: &str, line: u32| copy::constellation_location(path, Some((line, line)));
    let text = copy::fit_suggestion(
        found.confirmed,
        &place(&from.path, from.line),
        &place(&to.path, to.line),
        agreement,
    );
    let button = |id: &'static str, label: &'static str, action| {
        text_action((id, index), label, action_press(on_action, action))
    };
    let open = |second| LocalFitAction::Open { index, second };
    div().flex().flex_col().child(muted_text(text)).child(
        div()
            .flex()
            .gap_2()
            .child(button(LOCAL_FIT_FIRST_ID, copy::FIT_OPEN_FIRST, open(false)))
            .child(button(LOCAL_FIT_SECOND_ID, copy::FIT_OPEN_SECOND, open(true)))
            .children((!found.confirmed).then(|| {
                button(LOCAL_FIT_CONFIRM_ID, copy::FIT_CONFIRM, LocalFitAction::Confirm(index))
            }))
            .child(button(LOCAL_FIT_REMOVE_ID, copy::FIT_REMOVE, LocalFitAction::Remove(index))),
    )
}

fn suggestions(
    found: &[FitSuggested],
    dropped: usize,
    on_action: &ActionHandler<LocalFitAction>,
) -> Div {
    let rows = found.iter().enumerate().map(|(index, one)| suggestion_row(index, one, on_action));
    let column = scroll_column(LOCAL_FIT_SUGGESTIONS_ID)
        .gap_2()
        .p_3()
        .children(found.is_empty().then(|| muted_text(copy::FIT_NONE_SUGGESTED)))
        .children(rows)
        .children((dropped > 0).then(|| muted_text(copy::fit_dropped(dropped))));
    div().flex().flex_col().h(px(theme::FIT_SUGGESTIONS_HEIGHT_PX)).child(column)
}

pub fn local_fit_modal(
    props: LocalFitModal<'_>,
    on_canvas: &CanvasHandler,
    on_action: &ActionHandler<LocalFitAction>,
) -> AnyElement {
    let LocalFitModal { title, body, help, scroll, focus } = props;
    let note = |text: &'static str| div().p_3().child(muted_text(text));
    let ready = matches!(body, LocalFitBody::Ready(_));
    let content = match body {
        LocalFitBody::Loading => note(copy::FIT_LOADING),
        LocalFitBody::Empty => note(copy::FIT_NO_CHANGES),
        LocalFitBody::Ready(constellation) => {
            let list = ReviewFitList { constellation, selected: None, scroll };
            review_fit_list(&list, on_canvas).flex_1()
        }
    };
    let ask = (ready && help.offered).then(|| {
        let label = if help.asking { copy::FIT_ASKING } else { copy::FIT_ASK };
        let click = (!help.asking).then(|| action_press(on_action, LocalFitAction::Ask)).flatten();
        div().p_3().child(text_action(LOCAL_FIT_ASK_ID, label, click))
    });
    modal(LOCAL_FIT_MODAL_SELECTOR, focus)
        .size(theme::FIT_MODAL_WIDTH_PX, theme::FIT_MODAL_HEIGHT_PX)
        .title(title)
        .close(on_action, [LOCAL_FIT_CLOSE_ID, copy::FIT_CLOSE], LocalFitAction::Close)
        .body(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .child(content)
                .children(
                    help.answered.map(|(found, dropped)| suggestions(found, dropped, on_action)),
                )
                .children(ask),
        )
        .escape(on_action, LocalFitAction::Close)
        .show()
}
