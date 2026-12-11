use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, div, px, rgb};

use crate::atoms::muted_text;
use crate::element_ids::{
    CODE_SEARCH_HITS_ID, CODE_SEARCH_PANEL_SELECTOR, CODE_SEARCH_STATUS_SELECTOR,
};
use crate::model::CodeSearchModel;
use crate::molecules::code_search_hit;
use crate::theme;

pub type CodeSearchReveal = Rc<dyn Fn(&str, &mut App)>;

pub fn code_search_panel(model: &CodeSearchModel, reveal: &CodeSearchReveal) -> Div {
    let hits = model.hits().iter().map(|hit| {
        let reveal = Rc::clone(reveal);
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
        .children(model.status().line().map(|line| {
            div().debug_selector(|| CODE_SEARCH_STATUS_SELECTOR.to_owned()).child(muted_text(line))
        }))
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
