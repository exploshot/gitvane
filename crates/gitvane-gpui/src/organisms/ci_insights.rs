use gpui::prelude::*;
use gpui::{Div, SharedString, div, rgb};

use crate::atoms::{ActionHandler, ButtonKind, action_click, button, muted_text, section_title};
use crate::copy;
use crate::element_ids::{CI_PANEL_SELECTOR, CI_REFRESH_ID};
use crate::model::{CiInsightsBody, CiReadyView, RepositoryPullRequestsAction};
use crate::molecules::{ci_check_table, ci_slow_table};
use crate::theme;
use gpui_base::v_flex;

fn report(view: &CiReadyView) -> Div {
    v_flex()
        .gap_3()
        .child(muted_text(SharedString::from(view.sample.clone())))
        .child(ci_check_table(&view.checks))
        .child(ci_slow_table(&view.slowest))
}

pub fn ci_insights_content(body: &CiInsightsBody) -> Div {
    match body {
        CiInsightsBody::Loading | CiInsightsBody::Unavailable => div(),
        CiInsightsBody::Ready(view) => report(view),
    }
}

pub fn ci_insights_panel(
    body: &CiInsightsBody,
    on_action: &ActionHandler<RepositoryPullRequestsAction>,
) -> Div {
    div()
        .debug_selector(|| CI_PANEL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .pt_2()
        .border_t_1()
        .border_color(rgb(theme::palette().border))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_title(copy::CI_TITLE))
                .child(button(
                    ButtonKind::Secondary,
                    CI_REFRESH_ID,
                    copy::CI_REFRESH,
                    !matches!(body, CiInsightsBody::Loading),
                    action_click(on_action, RepositoryPullRequestsAction::RefreshCi),
                )),
        )
        .child(ci_insights_content(body))
}
