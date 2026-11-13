use gitvane_core::dashboard_pull_requests::DashboardPullRequestFilter;
use gpui::prelude::*;
use gpui::{Div, SharedString, div, rgb};

use crate::atoms::ClickHandler;
use crate::atoms::{BadgeTone, action_button, badge, muted_text, section_title};
use crate::copy;
use crate::element_ids::{
    PR_CARD_SELECTOR, PR_SHOW_ALL_ID, PR_SHOW_ALL_SELECTOR, PR_SYNC_ACTION_ID,
    PR_SYNC_ACTION_SELECTOR, pull_request_filter_id, pull_request_filter_selector,
};
use crate::model::{
    PullRequestCardState, PullRequestCardView, PullRequestGroupView, PullRequestRowView,
    filter_label,
};
use crate::molecules::pull_request_row;
use crate::theme;

pub struct PullRequestCardHandlers<'a> {
    pub on_filter: &'a dyn Fn(DashboardPullRequestFilter) -> ClickHandler,
    pub on_sync: ClickHandler,
    pub on_row: &'a dyn Fn(&PullRequestRowView) -> ClickHandler,
}

fn group(
    group: &PullRequestGroupView,
    on_row: &dyn Fn(&PullRequestRowView) -> ClickHandler,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(section_title(group.heading))
        .children(group.notice.map(|notice| badge(notice, BadgeTone::Warning)))
        .children(
            group
                .account_notices
                .iter()
                .map(|notice| muted_text(SharedString::from(notice.clone()))),
        )
        .children(group.shows_empty_line.then(|| muted_text(copy::PR_GROUP_EMPTY)))
        .children(group.rows.iter().map(|row| {
            let handler = on_row(row);
            pull_request_row(row, row.web_url.is_some(), move |event, window, cx| {
                handler(event, window, cx)
            })
        }))
}

fn filter_tabs(
    active: DashboardPullRequestFilter,
    on_filter: &dyn Fn(DashboardPullRequestFilter) -> ClickHandler,
) -> Div {
    div().flex().gap_2().children(DashboardPullRequestFilter::ORDERED.into_iter().map(|filter| {
        let selector = pull_request_filter_selector(filter);
        let handler = on_filter(filter);
        div().debug_selector(move || selector).child(action_button(
            pull_request_filter_id(filter),
            filter_label(filter),
            filter != active,
            move |event, window, cx| handler(event, window, cx),
        ))
    }))
}

fn ready(view: &PullRequestCardView, handlers: &PullRequestCardHandlers<'_>) -> Div {
    let filtered_empty = view.filter != DashboardPullRequestFilter::All
        && view.groups.iter().all(|group| group.rows.is_empty());
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(filter_tabs(view.filter, handlers.on_filter))
        .children(view.groups.iter().map(|view| group(view, handlers.on_row)))
        .children(filtered_empty.then(|| {
            div().debug_selector(|| PR_SHOW_ALL_SELECTOR.to_owned()).child(action_button(
                PR_SHOW_ALL_ID,
                copy::PR_SHOW_ALL,
                true,
                (handlers.on_filter)(DashboardPullRequestFilter::All),
            ))
        }))
}

pub fn pull_request_card(
    state: &PullRequestCardState,
    syncing: bool,
    handlers: PullRequestCardHandlers<'_>,
) -> Option<Div> {
    let body = match state {
        PullRequestCardState::Hidden => return None,
        PullRequestCardState::Loading => muted_text(copy::PR_LOADING),
        PullRequestCardState::Unavailable => muted_text(copy::PR_UNAVAILABLE),
        PullRequestCardState::Ready(view) => ready(view, &handlers),
    };
    let on_sync = handlers.on_sync;
    Some(
        div()
            .debug_selector(|| PR_CARD_SELECTOR.to_owned())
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
                    .justify_between()
                    .child(section_title(copy::PR_CARD_TITLE))
                    .child(div().debug_selector(|| PR_SYNC_ACTION_SELECTOR.to_owned()).child(
                        action_button(
                            PR_SYNC_ACTION_ID,
                            if syncing { copy::PR_SYNCING } else { copy::PR_REFRESH },
                            !syncing,
                            move |event, window, cx| on_sync(event, window, cx),
                        ),
                    )),
            )
            .child(body),
    )
}
