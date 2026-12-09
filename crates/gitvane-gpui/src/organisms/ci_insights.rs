use gpui::prelude::*;
use gpui::{Div, div};
use shared_types::repository_insights::CI_INSIGHT_TREND_LIMIT;

use crate::atoms::{
    ActionHandler, ButtonKind, action_click, button, meta_text, press_if, section_title,
};
use crate::copy;
use crate::element_ids::{CI_PANEL_SELECTOR, CI_REFRESH_ID};
use crate::model::{CiCard, CiInsightsBody, RepositoryPullRequestsAction};
use crate::molecules::{ci_check_rows, ci_slow_table, ruled_section};
use gpui_base::{h_flex, v_flex};

fn legend(card: &CiCard) -> Div {
    h_flex().gap_3().children(card.head.clone().map(meta_text)).child(meta_text(card.runs.clone()))
}

fn report(card: &CiCard) -> Div {
    v_flex()
        .gap_2()
        .child(legend(card))
        .child(ci_check_rows(&card.checks, CI_INSIGHT_TREND_LIMIT))
        .child(ci_slow_table(card))
}

pub fn ci_insights_content(body: &CiInsightsBody) -> Div {
    match body {
        CiInsightsBody::Loading | CiInsightsBody::Unavailable => div(),
        CiInsightsBody::Ready(card) => report(card),
    }
}

pub fn ci_insights_panel(
    body: &CiInsightsBody,
    on_action: &ActionHandler<RepositoryPullRequestsAction>,
) -> Div {
    ruled_section(CI_PANEL_SELECTOR)
        .child(h_flex().justify_between().child(section_title(copy::CI_TITLE)).child(button(
            ButtonKind::Ghost,
            CI_REFRESH_ID,
            copy::CI_REFRESH,
            press_if(
                !matches!(body, CiInsightsBody::Loading),
                action_click(on_action, RepositoryPullRequestsAction::RefreshCi),
            ),
        )))
        .child(ci_insights_content(body))
}
