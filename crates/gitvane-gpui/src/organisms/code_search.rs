use crate::molecules::content_layout as layout;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, Div, ElementId, ScrollHandle, div, px, rgb};

use crate::atoms::{BadgeTone, badge, muted_text, scrollbar_frame};
use crate::element_ids::{
    CODE_SEARCH_HITS_ID, CODE_SEARCH_PANEL_SELECTOR, CODE_SEARCH_STATUS_SELECTOR,
    SCROLL_FRAME_SUFFIX,
};
use crate::model::CodeSearchModel;
use crate::molecules::{code_file_header, code_line_hit, code_search_hit};
use crate::theme;

pub type CodeSearchReveal = Rc<dyn Fn(&str, &mut App)>;
pub type CodeSearchOpen = Rc<dyn Fn(usize, &mut App)>;

pub fn code_search_panel(
    model: &CodeSearchModel,
    reveal: &CodeSearchReveal,
    open: &CodeSearchOpen,
    scroll: &ScrollHandle,
) -> Div {
    let hits = model.hits().iter().map(|hit| {
        let reveal = Rc::clone(reveal);
        let sha = hit.sha.clone();
        code_search_hit(hit, move |_, _, cx| reveal(&sha, cx)).into_any_element()
    });
    let mut lines: Vec<AnyElement> = Vec::new();
    let mut path = None;
    for (position, found) in model.files().iter().enumerate() {
        if path != Some(&found.path) {
            path = Some(&found.path);
            lines.push(code_file_header(&found.path).into_any_element());
        }
        let open = Rc::clone(open);
        let selected = position == model.selected();
        lines.push(
            code_line_hit(position, found, selected, move |_, _, cx| open(position, cx))
                .into_any_element(),
        );
    }
    layout::column(layout::COMPACT)
        .debug_selector(|| CODE_SEARCH_PANEL_SELECTOR.to_owned())
        .flex_none()
        .h(px(theme::CODE_SEARCH_PANEL_HEIGHT_PX))
        .p_2()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(
            layout::inline(layout::COMPACT)
                .flex_wrap()
                .children(model.chips().iter().map(|chip| badge(chip.clone(), BadgeTone::Neutral))),
        )
        .children(model.line().map(|line| {
            div().debug_selector(|| CODE_SEARCH_STATUS_SELECTOR.to_owned()).child(muted_text(line))
        }))
        .child(
            scrollbar_frame(
                (ElementId::from(CODE_SEARCH_HITS_ID), SCROLL_FRAME_SUFFIX),
                scroll,
                gpui_base::v_flex().id(CODE_SEARCH_HITS_ID).children(hits).children(lines),
            )
            .flex_1()
            .min_h_0()
            .flex_none(),
        )
}
