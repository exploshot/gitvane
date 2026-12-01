use gpui::prelude::*;
use gpui::{Div, div};

use crate::atoms::{ActionHandler, ButtonKind, action_click, button, meta_text, section_title};
use crate::copy;
use crate::element_ids::{CI_PANEL_SELECTOR, CI_REFRESH_ID};
use crate::model::{CiCard, CiInsightsBody, CiInsightsReady, RepositoryPullRequestsAction};
use crate::molecules::{ci_check_rows, ci_slow_table, ruled_section};
use gpui_base::{h_flex, v_flex};

fn legend(card: &CiCard) -> Div {
    h_flex().gap_3().children(card.head.clone().map(meta_text)).child(meta_text(card.runs.clone()))
}

fn report(view: &CiInsightsReady) -> Div {
    v_flex()
        .gap_2()
        .child(legend(&view.card))
        .child(ci_check_rows(&view.card.checks))
        .child(ci_slow_table(&view.card))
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
        .child(
            h_flex().justify_between().items_center().child(section_title(copy::CI_TITLE)).child(
                button(
                    ButtonKind::Ghost,
                    CI_REFRESH_ID,
                    copy::CI_REFRESH,
                    !matches!(body, CiInsightsBody::Loading),
                    action_click(on_action, RepositoryPullRequestsAction::RefreshCi),
                ),
            ),
        )
        .child(ci_insights_content(body))
}
