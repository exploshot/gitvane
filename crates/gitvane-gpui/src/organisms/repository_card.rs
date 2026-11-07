use gpui::prelude::*;
use gpui::{App, ClickEvent, Div, SharedString, Window, div, px, rgb};

use workspace_runtime::dashboard_actions::RecentAction;

use crate::atoms::{BadgeTone, action_button, badge, muted_text, section_title, status_dot};
use crate::copy;
use crate::element_ids::{
    repository_action_id, repository_action_selector, repository_card_selector,
    unavailable_state_selector,
};
use crate::model::{ReadySummary, RowBody, RowView, StatusTone};
use crate::molecules::row_columns;
use crate::theme;

pub type CardActionHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

fn ready_element(summary: &ReadySummary) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(row_columns(&summary.head, &summary.changes(), &summary.sync))
        .child(muted_text(SharedString::from(copy::checked_at(&summary.checked_at))))
}

fn opened_line(opened_at: Option<&str>) -> String {
    match opened_at {
        Some(date) => copy::opened_at(date),
        None => copy::OPENED_UNAVAILABLE.to_owned(),
    }
}

fn status_color(tone: StatusTone) -> u32 {
    match tone {
        StatusTone::Clean => theme::SUCCESS,
        StatusTone::Dirty | StatusTone::Stale => theme::WARNING,
        StatusTone::Conflict | StatusTone::Unavailable => theme::DANGER,
        StatusTone::Loading => theme::TEXT_MUTED,
    }
}

fn body_element(body: &RowBody, path: &str) -> Div {
    match body {
        RowBody::Loading => div().child(muted_text(copy::LOADING)),
        RowBody::Ready(summary) => ready_element(summary),
        RowBody::Stale(summary) => div()
            .flex()
            .flex_col()
            .gap_1()
            .child(muted_text(copy::STALE))
            .child(ready_element(summary)),
        RowBody::Unavailable(message) => {
            let selector = unavailable_state_selector(path);
            div()
                .debug_selector(move || selector)
                .flex()
                .flex_col()
                .gap_1()
                .child(badge(copy::UNAVAILABLE_BADGE, BadgeTone::Danger))
                .child(muted_text(*message))
        }
        RowBody::RemoteClosed => {
            let selector = unavailable_state_selector(path);
            div()
                .debug_selector(move || selector)
                .flex()
                .flex_col()
                .gap_1()
                .child(badge(copy::UNAVAILABLE_BADGE, BadgeTone::Warning))
                .child(muted_text(copy::REMOTE_CLOSED))
        }
    }
}

fn action_label(action: RecentAction, reopening: bool) -> &'static str {
    match action {
        RecentAction::Open => copy::OPEN,
        RecentAction::Regrant => copy::REOPEN,
        RecentAction::ReopenRemote if reopening => copy::REOPENING,
        RecentAction::ReopenRemote => copy::REOPEN,
        RecentAction::Remove => copy::REMOVE_RECENT,
    }
}

fn action_element(
    path: &str,
    action: RecentAction,
    reopening: bool,
    handler: CardActionHandler,
) -> Div {
    let selector = repository_action_selector(path, action);
    let enabled = !(reopening && action == RecentAction::ReopenRemote);
    div().debug_selector(move || selector).child(action_button(
        repository_action_id(path, action),
        action_label(action, reopening),
        enabled,
        move |event, window, cx| handler(event, window, cx),
    ))
}

pub fn repository_card(
    row: &RowView,
    reopening: bool,
    on_action: impl Fn(RecentAction) -> CardActionHandler,
) -> Div {
    let card_selector = repository_card_selector(&row.path);
    let actions = div().flex().gap_2().children(
        row.actions
            .all()
            .map(|action| action_element(&row.path, action, reopening, on_action(action))),
    );
    div()
        .debug_selector(move || card_selector)
        .flex()
        .flex_col()
        .gap_2()
        .min_w(px(theme::CARD_MIN_WIDTH_PX))
        .p_4()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::BORDER))
        .bg(rgb(theme::SURFACE))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(status_dot(status_color(row.status)))
                        .child(section_title(SharedString::from(row.title.clone()))),
                )
                .children(
                    row.needs_attention.then(|| badge(copy::ATTENTION_BADGE, BadgeTone::Warning)),
                ),
        )
        .child(muted_text(SharedString::from(row.display_path.clone())))
        .child(muted_text(SharedString::from(opened_line(row.opened_at.as_deref()))))
        .child(body_element(&row.body, &row.path))
        .child(actions)
}
