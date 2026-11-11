use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};

use crate::atoms::{ActionHandler, action_button, action_click, muted_text, section_title};
use crate::copy;
use crate::element_ids::{
    CI_CHECK_SELECTOR, CI_NOTICE_SELECTOR, CI_PANEL_SELECTOR, CI_REFRESH_ID, CI_SLOW_SELECTOR,
};
use crate::model::{
    CiCheckView, CiInsightsBody, CiReportView, CiSlowJobView, RepositoryPullRequestsAction,
};
use crate::molecules::empty_state;
use crate::theme;

fn check_row(check: &CiCheckView) -> Div {
    div()
        .debug_selector(|| CI_CHECK_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_1()
        .child(div().child(SharedString::from(check.name.clone())))
        .child(muted_text(SharedString::from(format!(
            "{}{}{}",
            check.flake_rate,
            copy::CI_FIELD_SEPARATOR,
            check.heads
        ))))
        .children(check.trend.iter().map(|point| muted_text(SharedString::from(point.clone()))))
}

fn slow_row(job: &CiSlowJobView) -> Div {
    div()
        .debug_selector(|| CI_SLOW_SELECTOR.to_owned())
        .flex()
        .items_center()
        .justify_between()
        .child(div().child(SharedString::from(job.name.clone())))
        .child(muted_text(SharedString::from(job.duration.clone())))
}

fn report(view: &CiReportView) -> Div {
    let has_durations = view.checks.iter().any(|check| !check.trend.is_empty());
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(muted_text(SharedString::from(view.sample.clone())))
        .child(section_title(copy::CI_FLAKY_CHECKS))
        .children(view.checks.iter().map(check_row))
        .child(section_title(copy::CI_SLOWEST_JOBS))
        .children(view.slowest.iter().map(slow_row))
        .children((!has_durations).then(|| muted_text(copy::CI_NO_DURATIONS)))
}

pub fn ci_insights_panel(
    body: &CiInsightsBody,
    on_action: &ActionHandler<RepositoryPullRequestsAction>,
) -> Div {
    let content = match body {
        CiInsightsBody::Loading => empty_state(copy::CI_LOADING, None, CI_NOTICE_SELECTOR),
        CiInsightsBody::Notice(line) => empty_state(*line, None, CI_NOTICE_SELECTOR),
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
