use gpui::prelude::*;
use gpui::{Div, SharedString, div, rgb};

use crate::atoms::{ActionHandler, action_button, action_click, muted_text, section_title};
use crate::copy;
use crate::element_ids::{
    CI_CHECKS_SELECTOR, CI_CLOSE_ID, CI_NOTICE_SELECTOR, CI_PANEL_SELECTOR, CI_REFRESH_ID,
    CI_SLOWEST_SELECTOR,
};
use crate::model::{CiAction, CiBody, CiPanelView};
use crate::molecules::{ci_check_table, ci_slow_table, empty_state};
use crate::theme;

pub type CiInsightsHandler = ActionHandler<CiAction>;

fn body(body: &CiBody) -> Option<Div> {
    match body {
        CiBody::Waiting => None,
        CiBody::Notice(line) => Some(div().child(empty_state(line, None, CI_NOTICE_SELECTOR))),
        CiBody::Ready(ready) => Some(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(muted_text(SharedString::from(ready.attempts.clone())))
                .child(
                    div()
                        .debug_selector(|| CI_CHECKS_SELECTOR.to_owned())
                        .child(ci_check_table(&ready.checks)),
                )
                .child(
                    div()
                        .debug_selector(|| CI_SLOWEST_SELECTOR.to_owned())
                        .child(ci_slow_table(&ready.slowest)),
                ),
        ),
    }
}

pub fn ci_insights_panel(view: &CiPanelView, on_action: &CiInsightsHandler) -> Div {
    div()
        .debug_selector(|| CI_PANEL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .p_4()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::palette().border))
        .bg(rgb(theme::palette().surface))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(section_title(copy::CI_TITLE))
                .child(muted_text(SharedString::from(view.subtitle.clone())))
                .child(div().ml_auto().child(action_button(
                    CI_REFRESH_ID,
                    copy::CI_REFRESH,
                    !view.loading,
                    action_click(on_action, CiAction::Refresh),
                )))
                .child(action_button(
                    CI_CLOSE_ID,
                    copy::CI_CLOSE,
                    true,
                    action_click(on_action, CiAction::Close),
                )),
        )
        .children(body(&view.body))
}
