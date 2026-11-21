use gpui::prelude::*;
use std::rc::Rc;

use gpui::{
    Div, MouseButton, MouseDownEvent, Pixels, Point, ScrollHandle, SharedString, Stateful, div, px,
    rgb,
};
use shared_types::{JiraTransition, TrackerIssuePreview};

use super::commit_graph::CardHover;
use super::pull_request_states::skeleton_rows;
use crate::atoms::{ActionHandler, IconName, action_click, muted_text, section_title, text_action};
use crate::copy;
use crate::element_ids::{
    ISSUE_DETAIL_CLOSE_ID, ISSUE_DETAIL_OPEN_ID, ISSUE_DETAIL_SELECTOR, ISSUE_DETAIL_START_ID,
    ISSUES_CONNECT_ID, ISSUES_HINT_SELECTOR, ISSUES_MORE_ID, ISSUES_NOTICE_SELECTOR,
    ISSUES_PANEL_SELECTOR, ISSUES_REFRESH_ID, ISSUES_RETRY_ID, ISSUES_ROWS_ID, ISSUES_SCOPE_ID,
    ISSUES_SORT_ID, ISSUES_SOURCE_ID, ISSUES_STATE_ID, JIRA_COMMENT_ID, JIRA_LINK_PR_ID,
    JIRA_PREPARE_FLOW_ID, JIRA_TRANSITIONS_ID, issue_action_id, issue_row_id, jira_transition_id,
};
use crate::model::{
    CardView, IssueEntry, IssueRow, IssueSort, IssueStateFilter, IssueView, IssuesAction,
    IssuesBody,
};
use crate::molecules::{
    IssueMenu, action_row, card_sections, centred_empty_state, empty_state, hovercard_host,
    issue_headings, issue_hovercard, issue_row, panel_frame,
};
use crate::theme;

pub type IssuesHandler = ActionHandler<IssuesAction>;
pub type IssueContext = IssueMenu;

pub struct IssueCard<'a> {
    pub index: usize,
    pub view: &'a IssueView,
    pub issue: &'a TrackerIssuePreview,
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
    pub issue: &'a TrackerIssuePreview,
    pub transitions: &'a [JiraTransition],
    pub jira: JiraInputs,
}

pub struct IssuesPanel<'a> {
    pub body: &'a IssuesBody,
    pub previews: &'a [&'a TrackerIssuePreview],
    pub now: i64,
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

struct IssueTable<'a> {
    rows: &'a [IssueEntry],
    previews: &'a [&'a TrackerIssuePreview],
    now: i64,
    card: Option<&'a IssueCard<'a>>,
}

fn connection_rows(rows: &[IssueRow], on_action: &IssuesHandler) -> Div {
    div().flex().flex_col().gap_1().children(rows.iter().enumerate().map(|(index, entry)| {
        action_row(
            issue_row_id(index),
            &entry.label,
            &entry.detail,
            &entry.actions,
            |label| issue_action_id(index, label),
            on_action,
            true,
        )
    }))
}

fn issue_table(
    table: IssueTable,
    on_action: &IssuesHandler,
    on_hover: &CardHover,
    on_context: &IssueContext,
    scroll: &ScrollHandle,
) -> Div {
    let IssueTable { rows, previews, now, card } = table;
    div().flex().flex_col().gap_1().child(issue_headings()).child(
        div()
            .id(ISSUES_ROWS_ID)
            .flex()
            .flex_col()
            .gap_1()
            .max_h(px(theme::ISSUES_LIST_MAX_HEIGHT_PX))
            .overflow_y_scroll()
            .track_scroll(scroll)
            .children(rows.iter().zip(previews).enumerate().map(|(index, (entry, issue))| {
                let context = Rc::clone(on_context);
                let row = issue_row(index, issue, entry.source, now, on_action, on_context)
                    .id(SharedString::from(issue_row_id(index)))
                    .when(entry.cursor, |row| row.bg(theme::palette().accent_bg.rgba()))
                    .on_mouse_down(MouseButton::Right, move |event: &MouseDownEvent, _, cx| {
                        context(index, event.position, cx)
                    })
                    .on_hover({
                        let hover = Rc::clone(on_hover);
                        let key = entry.hover_key.clone();
                        move |hovered, window, cx| {
                            hover(&key, *hovered, window.mouse_position(), cx)
                        }
                    });
                let panel = card.filter(|card| card.index == index).map(|card| {
                    let hover = Rc::clone(on_hover);
                    let key = entry.hover_key.clone();
                    let content = issue_hovercard(&CardView::tracker(card.view, card.issue));
                    hovercard_host(
                        content.into_any_element(),
                        theme::COMMIT_CARD_WIDTH_PX,
                        card.anchor,
                        Box::new(move |hovered, window, cx| {
                            hover(&key, *hovered, window.mouse_position(), cx)
                        }),
                        None,
                    )
                });
                div().child(row).children(panel)
            })),
    )
}

fn jira_section(
    index: usize,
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
            JIRA_PREPARE_FLOW_ID,
            copy::JIRA_PREPARE_FLOW,
            true,
            action_click(on_action, IssuesAction::PrepareFlow(index)),
        ))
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
    let IssueDetail { index, view, issue, transitions, jira } = detail;
    let palette = theme::palette();
    div()
        .debug_selector(|| ISSUE_DETAIL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .flex_none()
        .w(px(theme::ISSUE_DETAIL_WIDTH_PX))
        .gap_2()
        .pl_2()
        .border_l_1()
        .border_color(rgb(palette.border))
        .child(
            div()
                .flex()
                .items_start()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(palette.accent))
                                .child(SharedString::from(view.id.clone())),
                        )
                        .child(section_title(view.summary.clone())),
                )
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
        .child(card_sections(&CardView::tracker(view, issue)))
        .children(view.jira.then(|| jira_section(index, transitions, jira, on_action)))
}

pub fn issues_panel(
    props: IssuesPanel,
    on_action: &IssuesHandler,
    on_hover: &CardHover,
    on_context: &IssueContext,
) -> Div {
    let IssuesPanel {
        body,
        previews,
        now,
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
        IssuesBody::Loading => skeleton_rows(theme::PR_SKELETON_ROWS).into_any_element(),
        IssuesBody::Withheld => div().into_any_element(),
        IssuesBody::Unavailable => centred_empty_state(
            IconName::TriangleAlert,
            copy::ISSUES_UNAVAILABLE,
            copy::REMOTE_REPOSITORY_UNSUPPORTED,
            ISSUES_NOTICE_SELECTOR,
        )
        .into_any_element(),
        IssuesBody::NoIssues => centred_empty_state(
            IconName::Search,
            copy::ISSUES_NO_ISSUES,
            copy::ISSUES_NO_ISSUES_DETAIL,
            ISSUES_NOTICE_SELECTOR,
        )
        .into_any_element(),
        IssuesBody::Filtered(total) => centred_empty_state(
            IconName::Search,
            copy::ISSUES_NO_RESULTS,
            copy::issues_filtered_detail(*total),
            ISSUES_NOTICE_SELECTOR,
        )
        .into_any_element(),
        IssuesBody::ProviderUnavailable => div()
            .child(centred_empty_state(
                IconName::TriangleAlert,
                copy::ISSUES_PROVIDER_UNAVAILABLE,
                copy::ISSUES_PROVIDER_UNAVAILABLE_DETAIL,
                ISSUES_NOTICE_SELECTOR,
            ))
            .child(div().flex().justify_center().child(text_action(
                ISSUES_RETRY_ID,
                copy::ISSUES_RETRY,
                true,
                action_click(on_action, IssuesAction::Refresh),
            )))
            .into_any_element(),
        IssuesBody::Unconnected => div()
            .child(empty_state(copy::ISSUES_NO_CONNECTION, None, ISSUES_NOTICE_SELECTOR))
            .child(text_action(
                ISSUES_CONNECT_ID,
                copy::ISSUES_CONNECT,
                true,
                action_click(on_action, IssuesAction::OpenAccounts),
            ))
            .into_any_element(),
        IssuesBody::Rows(rows) => {
            let table = IssueTable { rows, previews, now, card: card.as_ref() };
            issue_table(table, on_action, on_hover, on_context, scroll).into_any_element()
        }
        IssuesBody::Unlinked(rows) => div()
            .child(empty_state(copy::ISSUES_LINK_HINT, None, ISSUES_NOTICE_SELECTOR))
            .child(connection_rows(rows, on_action))
            .into_any_element(),
    };
    panel_frame(ISSUES_PANEL_SELECTOR)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_title(copy::ISSUES_HEADING))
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
        .child(
            div()
                .flex()
                .gap_2()
                .child(div().flex_1().min_w_0().child(list_shell.child(list)))
                .children(detail.map(|detail| issue_detail(detail, on_action))),
        )
        .children(matches!(body, IssuesBody::Rows(_)).then(|| {
            div()
                .debug_selector(|| ISSUES_HINT_SELECTOR.to_owned())
                .child(muted_text(copy::ISSUES_SHORTCUT_HINT))
        }))
        .children(more.then(|| {
            text_action(
                ISSUES_MORE_ID,
                copy::ISSUES_LOAD_MORE,
                true,
                action_click(on_action, IssuesAction::LoadMore),
            )
        }))
}
