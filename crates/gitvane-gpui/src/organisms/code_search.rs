use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, SharedString, div, px, rgb};
use shared_types::HistorySearchMode;

use crate::atoms::{action_button, muted_text, pressable, tab_pill};
use crate::copy;
use crate::element_ids::{
    CODE_SEARCH_HITS_ID, CODE_SEARCH_MODE_REGEX_ID, CODE_SEARCH_MODE_STRING_ID,
    CODE_SEARCH_PANEL_SELECTOR, CODE_SEARCH_RUN_ID, CODE_SEARCH_STATUS_SELECTOR,
    code_search_hit_id, code_search_hit_selector,
};
use crate::model::CodeSearchModel;
use crate::theme;

pub type CodeSearchMode = Rc<dyn Fn(HistorySearchMode, &mut App)>;
pub type CodeSearchRun = Rc<dyn Fn(&mut App)>;
pub type CodeSearchReveal = Rc<dyn Fn(&str, &mut App)>;

pub struct CodeSearchHandlers {
    pub mode: CodeSearchMode,
    pub run: CodeSearchRun,
    pub reveal: CodeSearchReveal,
}

fn mode_pill(
    id: &'static str,
    label: &'static str,
    mode: HistorySearchMode,
    model: &CodeSearchModel,
    on_mode: &CodeSearchMode,
) -> impl IntoElement {
    let on_mode = Rc::clone(on_mode);
    pressable(
        tab_pill(div().text_xs().child(SharedString::from(label)), model.mode() == mode),
        id,
        true,
        move |_, _, cx| on_mode(mode, cx),
    )
}

pub fn code_search_panel(
    input: Div,
    model: &CodeSearchModel,
    handlers: &CodeSearchHandlers,
) -> Div {
    let run = Rc::clone(&handlers.run);
    let hits = model.hits().iter().map(|hit| {
        let reveal = Rc::clone(&handlers.reveal);
        let sha = hit.sha.clone();
        let selector = code_search_hit_selector(&hit.sha);
        let short: String = hit.sha.chars().take(theme::SHORT_SHA_LEN).collect();
        pressable(
            div()
                .debug_selector(move || selector)
                .flex()
                .gap_2()
                .px_2()
                .py_0p5()
                .text_sm()
                .child(
                    div()
                        .flex_none()
                        .font_family(theme::MONO_FONT_FAMILY)
                        .text_color(rgb(theme::palette().text_muted))
                        .child(SharedString::from(short)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(hit.summary.clone())),
                ),
            code_search_hit_id(&hit.sha),
            true,
            move |_, _, cx| reveal(&sha, cx),
        )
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
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().child(input))
                .child(mode_pill(
                    CODE_SEARCH_MODE_STRING_ID,
                    copy::CODE_SEARCH_MODE_STRING,
                    HistorySearchMode::Occurrences,
                    model,
                    &handlers.mode,
                ))
                .child(mode_pill(
                    CODE_SEARCH_MODE_REGEX_ID,
                    copy::CODE_SEARCH_MODE_REGEX,
                    HistorySearchMode::ChangedLines,
                    model,
                    &handlers.mode,
                ))
                .child(action_button(
                    CODE_SEARCH_RUN_ID,
                    copy::CODE_SEARCH_RUN,
                    model.can_search(),
                    move |_, _, cx| run(cx),
                )),
        )
        .child(
            div()
                .debug_selector(|| CODE_SEARCH_STATUS_SELECTOR.to_owned())
                .child(muted_text(model.status().line())),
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
