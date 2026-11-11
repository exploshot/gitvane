use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::{ActionHandler, action_button, action_click, muted_text, section_title};
use crate::copy;
use crate::element_ids::{CI_NOTICE_SELECTOR, CI_PANEL_SELECTOR, CI_REFRESH_ID};
use crate::model::{CiInsightsBody, CiReadyView, RepositoryPullRequestsAction};
use crate::molecules::{ci_check_table, ci_slow_table, empty_state};
use crate::theme;

fn report(view: &CiReadyView) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(muted_text(SharedString::from(view.sample.clone())))
        .child(ci_check_table(&view.checks))
        .child(ci_slow_table(&view.slowest))
}

pub fn ci_insights_panel(
    body: &CiInsightsBody,
    on_action: &ActionHandler<RepositoryPullRequestsAction>,
) -> Div {
    let content = match body {
        CiInsightsBody::Loading => empty_state(copy::CI_LOADING, None, CI_NOTICE_SELECTOR),
        CiInsightsBody::Notice(line) => empty_state(line, None, CI_NOTICE_SELECTOR),
        CiInsightsBody::Ready(view) => report(view),
    };
    div()
        .debug_selector(|| CI_PANEL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .max_h(px(theme::MANAGEMENT_LIST_MAX_HEIGHT_PX))
        .overflow_hidden()
        .pt_2()
        .border_t_1()
        .border_color(rgb(theme::palette().border))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_title(copy::CI_TITLE))
                .child(action_button(
                    CI_REFRESH_ID,
                    copy::CI_REFRESH,
                    !matches!(body, CiInsightsBody::Loading),
                    action_click(on_action, RepositoryPullRequestsAction::RefreshCi),
                )),
        )
        .child(content)
}
