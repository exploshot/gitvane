use gpui::prelude::*;
use gpui::{Div, div};

use crate::atoms::{ActionHandler, ButtonKind, action_click, button, muted_text, section_title};
use crate::copy;
use crate::element_ids::{CI_PANEL_SELECTOR, CI_REFRESH_ID};
use crate::model::{CiInsightsBody, RepositoryPullRequestsAction, ci_attempts};
use crate::molecules::{ci_check_table, ci_slow_table, ruled_section};
use gpui_base::{h_flex, v_flex};
use shared_types::CiInsightsReport;

fn report(view: &CiInsightsReport) -> Div {
    v_flex()
        .gap_3()
        .child(muted_text(ci_attempts(view)))
        .child(ci_check_table(&view.checks))
        .child(ci_slow_table(&view.slowest_jobs))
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
    ruled_section(CI_PANEL_SELECTOR)
        .child(h_flex().justify_between().child(section_title(copy::CI_TITLE)).child(button(
            ButtonKind::Secondary,
            CI_REFRESH_ID,
            copy::CI_REFRESH,
            !matches!(body, CiInsightsBody::Loading),
            action_click(on_action, RepositoryPullRequestsAction::RefreshCi),
        )))
        .child(ci_insights_content(body))
}
