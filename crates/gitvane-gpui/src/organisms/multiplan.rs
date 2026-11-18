use gpui::prelude::*;
use gpui::{Div, div};

use crate::atoms::{ClickHandler, action_button, meta_text, muted_text, section_title};
use crate::copy;
use crate::element_ids::{
    MULTIPLAN_BOARD_SELECTOR, MULTIPLAN_EMPTY_SELECTOR, MULTIPLAN_GUIDE_ID,
    MULTIPLAN_GUIDE_SELECTOR, MULTIPLAN_NEXT_SELECTOR, MULTIPLAN_TOTALS_SELECTOR,
    MULTIPLAN_VIEW_SELECTOR, multiplan_switch_id,
};
use crate::model::{MultiplanAnalysisView, MultiplanLoad, MultiplanTab};
use crate::molecules::{empty_state, multiplan_row};

pub struct MultiplanHandlers<'a> {
    pub on_select: &'a dyn Fn(&str) -> ClickHandler,
    pub on_guide: ClickHandler,
}

fn guide() -> Div {
    div()
        .debug_selector(|| MULTIPLAN_GUIDE_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_1()
        .child(section_title(copy::MULTIPLAN_GUIDE_TITLE))
        .children(
            copy::MULTIPLAN_GUIDE_STEPS
                .iter()
                .map(|(title, detail)| div().child(meta_text(*title)).child(muted_text(*detail))),
        )
}

fn analysis(view: &MultiplanAnalysisView) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .debug_selector(|| MULTIPLAN_TOTALS_SELECTOR.to_owned())
                .child(muted_text(view.totals.clone())),
        )
        .child(
            div()
                .debug_selector(|| MULTIPLAN_BOARD_SELECTOR.to_owned())
                .flex()
                .flex_col()
                .gap_1()
                .child(section_title(copy::MULTIPLAN_BOARD))
                .children(view.board.is_empty().then(|| muted_text(copy::MULTIPLAN_NO_PRS)))
                .children(view.board.iter().map(|group| {
                    div()
                        .flex()
                        .flex_col()
                        .child(meta_text(group.title.clone()))
                        .children(group.rows.iter().map(multiplan_row))
                })),
        )
        .child(
            div()
                .debug_selector(|| MULTIPLAN_NEXT_SELECTOR.to_owned())
                .flex()
                .flex_col()
                .gap_1()
                .child(section_title(copy::MULTIPLAN_NEXT))
                .children(view.next.is_empty().then(|| muted_text(copy::MULTIPLAN_NO_RANKED)))
                .children(view.next.iter().map(|next| {
                    div()
                        .flex()
                        .flex_col()
                        .child(meta_text(copy::multiplan_rank(next.rank, next.bucket)))
                        .child(multiplan_row(&next.row))
                        .child(muted_text(next.reasons.join(" · ")))
                })),
        )
}

pub fn multiplan(tab: &MultiplanTab, handlers: MultiplanHandlers<'_>) -> Div {
    let on_guide = handlers.on_guide;
    let body = match tab.load {
        MultiplanLoad::Idle | MultiplanLoad::Failed => div(),
        MultiplanLoad::Loading => div().child(muted_text(copy::MULTIPLAN_LOADING)),
        MultiplanLoad::Loaded => div()
            .flex()
            .flex_col()
            .gap_3()
            .children(
                tab.is_empty()
                    .then(|| empty_state(copy::MULTIPLAN_EMPTY, None, MULTIPLAN_EMPTY_SELECTOR)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .children(tab.choices().into_iter().map(|choice| {
                        let handler = (handlers.on_select)(&choice.id);
                        action_button(
                            multiplan_switch_id(&choice.id),
                            choice.title,
                            !choice.active,
                            move |event, window, cx| handler(event, window, cx),
                        )
                    }))
                    .child(action_button(
                        MULTIPLAN_GUIDE_ID,
                        if tab.guide_visible {
                            copy::MULTIPLAN_GUIDE_HIDE
                        } else {
                            copy::MULTIPLAN_GUIDE_SHOW
                        },
                        true,
                        move |event, window, cx| on_guide(event, window, cx),
                    )),
            )
            .children(tab.guide_visible.then(guide))
            .children(tab.analysis().map(analysis)),
    };
    div()
        .debug_selector(|| MULTIPLAN_VIEW_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_3()
        .child(body)
}
