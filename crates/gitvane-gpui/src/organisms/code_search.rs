use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, div, px, rgb};
use shared_types::HistorySearchMode;

use crate::atoms::{
    ButtonKind, IconButtonKind, IconName, button, icon_button, muted_text, press, press_if,
};
use crate::copy;
use crate::element_ids::{
    CODE_SEARCH_BAR_SELECTOR, CODE_SEARCH_CLEAR_ID, CODE_SEARCH_HITS_ID, CODE_SEARCH_MODE_REGEX_ID,
    CODE_SEARCH_MODE_STRING_ID, CODE_SEARCH_PANEL_SELECTOR, CODE_SEARCH_RUN_ID,
    CODE_SEARCH_STATUS_SELECTOR,
};
use crate::model::CodeSearchModel;
use crate::molecules::{code_search_hit, mode_pill};
use crate::theme;

pub type CodeSearchMode = Rc<dyn Fn(HistorySearchMode, &mut App)>;
pub type CodeSearchRun = Rc<dyn Fn(&mut App)>;
pub type CodeSearchClear = Rc<dyn Fn(&mut App)>;
pub type CodeSearchReveal = Rc<dyn Fn(&str, &mut App)>;

pub struct CodeSearchHandlers {
    pub mode: CodeSearchMode,
    pub run: CodeSearchRun,
    pub clear: CodeSearchClear,
    pub reveal: CodeSearchReveal,
}

pub fn code_search_bar(
    input: Div,
    path_input: Div,
    history_ready: bool,
    model: &CodeSearchModel,
    handlers: &CodeSearchHandlers,
) -> Div {
    let run = Rc::clone(&handlers.run);
    let clear = Rc::clone(&handlers.clear);
    div()
        .debug_selector(|| CODE_SEARCH_BAR_SELECTOR.to_owned())
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap_2()
        .child(div().flex_1().min_w_0().child(input))
        .child(div().flex_1().min_w_0().child(path_input))
        .child({
            let on_mode = Rc::clone(&handlers.mode);
            mode_pill(
                CODE_SEARCH_MODE_STRING_ID,
                copy::CODE_SEARCH_MODE_STRING,
                model.mode() == HistorySearchMode::Occurrences,
                move |_, _, cx| on_mode(HistorySearchMode::Occurrences, cx),
            )
        })
        .child({
            let on_mode = Rc::clone(&handlers.mode);
            mode_pill(
                CODE_SEARCH_MODE_REGEX_ID,
                copy::CODE_SEARCH_MODE_REGEX,
                model.mode() == HistorySearchMode::ChangedLines,
                move |_, _, cx| on_mode(HistorySearchMode::ChangedLines, cx),
            )
        })
        .child(button(
            ButtonKind::Secondary,
            CODE_SEARCH_RUN_ID,
            copy::CODE_SEARCH_RUN,
            press_if(model.can_search(history_ready), move |_, _, cx| run(cx)),
        ))
        .child(icon_button(
            CODE_SEARCH_CLEAR_ID,
            IconName::X,
            copy::CODE_SEARCH_CLEAR,
            IconButtonKind::Compact,
            press(move |_, _, cx| clear(cx)),
        ))
}

pub fn code_search_panel(model: &CodeSearchModel, handlers: &CodeSearchHandlers) -> Div {
    let hits = model.hits().iter().map(|hit| {
        let reveal = Rc::clone(&handlers.reveal);
        let sha = hit.sha.clone();
        code_search_hit(hit, move |_, _, cx| reveal(&sha, cx))
    });
    div()
        .debug_selector(|| CODE_SEARCH_PANEL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .flex_none()
        .gap_1()
        .p_2()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(
            div()
                .debug_selector(|| CODE_SEARCH_STATUS_SELECTOR.to_owned())
                .children(model.status().line().map(muted_text)),
        )
        .child(
            div()
                .id(CODE_SEARCH_HITS_ID)
                .max_h(px(theme::CODE_SEARCH_PANEL_MAX_HEIGHT_PX))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .children(hits),
        )
}
