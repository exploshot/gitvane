use gpui::prelude::*;
use std::rc::Rc;

use gpui::{
    App, Div, MouseButton, MouseDownEvent, Pixels, Point, ScrollHandle, SharedString, Stateful,
    div, px, rgb,
};
use shared_types::JiraTransition;

use super::commit_graph::CardHover;
use crate::atoms::{ActionHandler, action_click, muted_text, section_title, text_action};
use crate::copy;
use crate::element_ids::{
    ISSUE_DETAIL_CLOSE_ID, ISSUE_DETAIL_OPEN_ID, ISSUE_DETAIL_SELECTOR, ISSUE_DETAIL_START_ID,
    ISSUES_MORE_ID, ISSUES_NOTICE_SELECTOR, ISSUES_PANEL_SELECTOR, ISSUES_REFRESH_ID,
    ISSUES_ROWS_ID, ISSUES_SCOPE_ID, ISSUES_SORT_ID, ISSUES_SOURCE_ID, ISSUES_STATE_ID,
    JIRA_COMMENT_ID, JIRA_LINK_PR_ID, JIRA_TRANSITIONS_ID, issue_action_id, issue_row_id,
    jira_transition_id,
};
use crate::model::{IssueRow, IssueSort, IssueStateFilter, IssueView, IssuesAction, IssuesBody};
use crate::molecules::{action_row, empty_state, hovercard_host, issue_fields, issue_hovercard};
use crate::theme;

pub type IssuesHandler = ActionHandler<IssuesAction>;
pub type IssueContext = Rc<dyn Fn(usize, Point<Pixels>, &mut App)>;

pub struct IssueCard<'a> {
    pub index: usize,
    pub view: &'a IssueView,
    pub anchor: Point<Pixels>,
}

pub struct JiraInputs {
    pub comment: Stateful<Div>,
    pub pull_request_url: Stateful<Div>,
    pub pull_request_title: Stateful<Div>,
    pub busy: bool,
    pub can_comment: bool,
    pub can_link: bool,
}

pub struct IssueDetail<'a> {
    pub index: usize,
    pub view: &'a IssueView,
    pub transitions: &'a [JiraTransition],
    pub jira: JiraInputs,
}

pub struct IssuesPanel<'a> {
    pub body: &'a IssuesBody,
    pub state: IssueStateFilter,
    pub sort: IssueSort,
    pub source: &'static str,
    pub scope: &'static str,
    pub input: Stateful<Div>,
    pub list: Stateful<Div>,
    pub scroll: &'a ScrollHandle,
    pub more: bool,
    pub card: Option<IssueCard<'a>>,
    pub detail: Option<IssueDetail<'a>>,
}

fn issue_rows(
    rows: &[IssueRow],
    card: Option<&IssueCard>,
    on_action: &IssuesHandler,
    on_hover: &CardHover,
    on_context: Option<&IssueContext>,
    scroll: &ScrollHandle,
) -> Stateful<Div> {
    div()
        .id(ISSUES_ROWS_ID)
        .flex()
        .flex_col()
        .gap_1()
        .max_h(px(theme::ISSUES_LIST_MAX_HEIGHT_PX))
        .overflow_y_scroll()
        .track_scroll(scroll)
        .children(rows.iter().enumerate().map(|(index, entry)| {
            let row = action_row(
                issue_row_id(index),
                &entry.label,
                &entry.detail,
                &entry.actions,
                |label| issue_action_id(index, label),
                on_action,
                false,
            )
            .id(SharedString::from(issue_row_id(index)))
            .when(entry.cursor, |row| row.bg(rgb(theme::palette().surface_raised)))
            .when_some(on_context.map(Rc::clone), |row, context| {
                row.on_mouse_down(MouseButton::Right, move |event: &MouseDownEvent, _, cx| {
                    context(index, event.position, cx)
                })
            })
            .when_some(entry.hover_key.clone(), |row, key| {
                let hover = Rc::clone(on_hover);
                row.on_hover(move |hovered, window, cx| {
                    hover(&key, *hovered, window.mouse_position(), cx)
                })
            });
            let panel = card.filter(|card| card.index == index).zip(entry.hover_key.clone()).map(
                |(card, key)| {
                    let hover = Rc::clone(on_hover);
                    let content = issue_hovercard(
                        card.view,
                        Box::new(move |hovered, window, cx| {
                            hover(&key, *hovered, window.mouse_position(), cx)
                        }),
                    );
                    hovercard_host(
                        content.into_any_element(),
                        theme::COMMIT_CARD_WIDTH_PX,
                        card.anchor,
                    )
                },
            );
            div().child(row).children(panel)
        }))
}

fn list_field(label: &'static str, items: &[String], empty: &'static str) -> Div {
    let body = if items.is_empty() {
        muted_text(empty)
    } else {
        div().flex().flex_col().children(items.iter().map(|item| div().child(item.clone())))
    };
    div().flex().flex_col().child(muted_text(label)).child(body)
}

fn jira_section(
    transitions: &[JiraTransition],
    inputs: JiraInputs,
    on_action: &IssuesHandler,
) -> Div {
    let JiraInputs { comment, pull_request_url, pull_request_title, busy, can_comment, can_link } =
        inputs;
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(section_title(copy::JIRA_ACTIONS))
        .child(text_action(
            JIRA_TRANSITIONS_ID,
            copy::JIRA_LOAD_TRANSITIONS,
            !busy,
            action_click(on_action, IssuesAction::LoadTransitions),
        ))
        .child(div().flex().flex_wrap().gap_2().children(transitions.iter().enumerate().map(
            |(index, transition)| {
                text_action(
                    jira_transition_id(index),
                    transition.name.clone(),
                    !busy,
                    action_click(on_action, IssuesAction::ApplyTransition(index)),
                )
            },
        )))
        .child(comment)
        .child(text_action(
            JIRA_COMMENT_ID,
            copy::JIRA_COMMENT,
            !busy && can_comment,
            action_click(on_action, IssuesAction::PostComment),
        ))
        .child(pull_request_url)
        .child(pull_request_title)
        .child(text_action(
            JIRA_LINK_PR_ID,
            copy::JIRA_LINK_PR,
            !busy && can_link,
            action_click(on_action, IssuesAction::LinkPullRequest),
        ))
}

fn issue_detail(detail: IssueDetail, on_action: &IssuesHandler) -> Div {
    let IssueDetail { index, view, transitions, jira } = detail;
    div()
        .debug_selector(|| ISSUE_DETAIL_SELECTOR.to_owned())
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
                .child(section_title(format!(
                    "{}{}{}",
                    view.id,
                    copy::ISSUE_DETAIL_SEPARATOR,
                    view.summary
                )))
                .child(text_action(
                    ISSUE_DETAIL_CLOSE_ID,
                    copy::ISSUE_DETAILS_CLOSE,
                    true,
                    action_click(on_action, IssuesAction::CloseDetail),
                )),
        )
        .child(
            div()
                .flex()
                .gap_2()
                .child(text_action(
                    ISSUE_DETAIL_OPEN_ID,
                    copy::ISSUE_OPEN,
                    true,
                    action_click(on_action, IssuesAction::OpenIssue(index)),
                ))
                .child(text_action(
                    ISSUE_DETAIL_START_ID,
                    copy::ISSUE_START_WORK,
                    true,
                    action_click(on_action, IssuesAction::StartWork(index)),
                )),
        )
        .children(view.description.as_ref().map(|text| muted_text(text.clone())))
        .child(issue_fields(view))
        .child(list_field(copy::ISSUE_BRANCHES, &view.branches, copy::ISSUE_NO_BRANCHES))
        .child(list_field(copy::ISSUE_LINKED_ISSUES, &view.linked, copy::ISSUE_NO_LINKED_ISSUES))
        .children(view.jira.then(|| jira_section(transitions, jira, on_action)))
}

pub fn issues_panel(
    props: IssuesPanel,
    on_action: &IssuesHandler,
    on_hover: &CardHover,
    on_context: &IssueContext,
) -> Div {
    let IssuesPanel {
        body,
        state,
        sort,
        source,
        scope,
        input,
        list: list_shell,
        scroll,
        more,
        card,
        detail,
    } = props;
    let list = match body {
        IssuesBody::Loading => div()
            .child(empty_state(copy::ISSUES_LOADING, None, ISSUES_NOTICE_SELECTOR))
            .into_any_element(),
        IssuesBody::Notice(line) => {
            div().child(empty_state(line, None, ISSUES_NOTICE_SELECTOR)).into_any_element()
        }
        IssuesBody::Rows(rows) => {
            issue_rows(rows, card.as_ref(), on_action, on_hover, Some(on_context), scroll)
                .into_any_element()
        }
        IssuesBody::Unlinked(rows) => div()
            .child(empty_state(copy::ISSUES_LINK_HINT, None, ISSUES_NOTICE_SELECTOR))
            .child(issue_rows(rows, None, on_action, on_hover, None, scroll))
            .into_any_element(),
    };
    div()
        .debug_selector(|| ISSUES_PANEL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .px(px(theme::PANEL_PADDING_X_PX))
        .py_2()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_title(copy::ISSUES_TITLE))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(text_action(
                            ISSUES_STATE_ID,
                            state.label(),
                            true,
                            action_click(on_action, IssuesAction::CycleState),
                        ))
                        .child(text_action(
                            ISSUES_SCOPE_ID,
                            scope,
                            true,
                            action_click(on_action, IssuesAction::CycleScope),
                        ))
                        .child(text_action(
                            ISSUES_SOURCE_ID,
                            source,
                            true,
                            action_click(on_action, IssuesAction::CycleSource),
                        ))
                        .child(text_action(
                            ISSUES_SORT_ID,
                            sort.label(),
                            true,
                            action_click(on_action, IssuesAction::CycleSort),
                        ))
                        .child(text_action(
                            ISSUES_REFRESH_ID,
                            copy::ISSUES_REFRESH,
                            true,
                            action_click(on_action, IssuesAction::Refresh),
                        )),
                ),
        )
        .child(input)
        .child(list_shell.child(list))
        .children(detail.map(|detail| issue_detail(detail, on_action)))
        .children(more.then(|| {
            text_action(
                ISSUES_MORE_ID,
                copy::ISSUES_LOAD_MORE,
                true,
                action_click(on_action, IssuesAction::LoadMore),
            )
        }))
}
