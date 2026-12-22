use gpui::prelude::*;
use gpui::{AnyElement, Div, div, px, rgb};

use crate::atoms::{
    ClickHandler, progress_bar_indeterminate, secondary_button, section_title, skeleton_line,
};
use crate::copy;
use crate::element_ids::{
    PR_LOADING_SELECTOR, PR_NO_ACCOUNT_SELECTOR, PR_OPEN_ACCOUNTS_ID,
    REPO_PR_DETAIL_LOADING_SELECTOR, REPOSITORY_LOADING_SELECTOR,
};
use crate::molecules::empty_state;
use crate::theme::{self, ThemeStyle};
use gpui_base::v_flex;

pub fn skeleton_rows(rows: usize) -> Div {
    (0..rows).fold(v_flex().gap_3(), |column, index| {
        column.child(skeleton_line(
            theme::PR_SKELETON_ROW_WIDTHS[index % theme::PR_SKELETON_ROW_WIDTHS.len()],
        ))
    })
}

pub fn repository_loading_body(summary: Option<String>) -> Div {
    let palette = theme::palette();
    let pane = |width: Option<f32>, rows: usize| {
        let column = v_flex()
            .min_h_0()
            .p_3()
            .rounded(px(theme::RADIUS_LG_PX))
            .bg(rgb(theme::composite(palette.background, palette.island_background)))
            .child(skeleton_rows(rows));
        match width {
            Some(width) => column.flex_none().w(px(width)),
            None => column.flex_1().min_w_0(),
        }
    };
    let panes = div()
        .debug_selector(|| REPOSITORY_LOADING_SELECTOR.to_owned())
        .flex()
        .flex_1()
        .min_h_0()
        .gap(px(theme::ISLAND_GAP_PX))
        .child(pane(Some(theme::PANE_NAV_DEFAULT_PX), theme::REPOSITORY_SKELETON_SIDEBAR_ROWS))
        .child(pane(None, theme::REPOSITORY_SKELETON_GRAPH_ROWS))
        .child(pane(Some(theme::PANE_ASIDE_DEFAULT_PX), theme::PR_DETAIL_SKELETON_LINES));
    v_flex()
        .flex_1()
        .min_h_0()
        .gap(px(theme::ISLAND_GAP_PX))
        .children(summary.map(|text| div().text_color(rgb(palette.text_muted)).child(text)))
        .child(panes)
}

pub fn pull_request_loading_card() -> Div {
    div()
        .debug_selector(|| PR_LOADING_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap_3()
        .p_4()
        .radius_md()
        .border_1()
        .border_color(rgb(theme::palette().border))
        .bg(rgb(theme::palette().surface))
        .child(section_title(copy::PR_CARD_TITLE))
        .child(progress_bar_indeterminate())
        .child(skeleton_rows(theme::PR_SKELETON_ROWS))
}

pub fn pull_request_detail_loading() -> AnyElement {
    div()
        .debug_selector(|| REPO_PR_DETAIL_LOADING_SELECTOR.to_owned())
        .p(px(theme::SPACE_16_PX))
        .child(skeleton_rows(theme::PR_DETAIL_SKELETON_LINES))
        .into_any_element()
}

pub fn pull_request_no_account(on_open: ClickHandler) -> Div {
    v_flex()
        .flex_1()
        .min_h_0()
        .gap_2()
        .p_4()
        .child(empty_state(
            copy::PR_NO_ACCOUNT,
            Some(copy::PR_NO_ACCOUNT_DETAIL),
            PR_NO_ACCOUNT_SELECTOR,
        ))
        .child(div().flex().child(secondary_button(
            PR_OPEN_ACCOUNTS_ID,
            copy::PR_OPEN_ACCOUNTS,
            move |event, window, cx| on_open(event, window, cx),
        )))
}
