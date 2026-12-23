use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use std::rc::Rc;

use gpui::{
    Div, MouseButton, MouseDownEvent, Pixels, Point, ScrollHandle, SharedString, Stateful, div, px,
    rgb,
};
use shared_types::{IssueTransition, TrackerIssuePreview};

use super::commit_graph::CardHover;
use crate::atoms::{
    ActionHandler, ButtonKind, IconButtonKind, IconName, ScrollRegion, action_click, button,
    icon_button, muted_text, press, press_if, refresh_button, scrolled_rows, secondary_button,
    section_title, text_action, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    ISSUE_DESCRIPTION_ID, ISSUE_DETAIL_BACK_ID, ISSUE_DETAIL_BROWSER_ID, ISSUE_DETAIL_CLOSE_ID,
    ISSUE_DETAIL_OPEN_ID, ISSUE_DETAIL_OVERFLOW_ID, ISSUE_DETAIL_SCROLL_ID, ISSUE_DETAIL_SELECTOR,
    ISSUE_DETAIL_START_ID, ISSUES_CONNECT_ID, ISSUES_HINT_SELECTOR, ISSUES_NOTICE_SELECTOR,
    ISSUES_PANEL_SELECTOR, ISSUES_REFRESH_ID, ISSUES_ROWS_ID, JIRA_APPLY_TRANSITION_ID,
    JIRA_COMMENT_ID, JIRA_LINK_PR_ID, JIRA_PREPARE_FLOW_ID, JIRA_TRANSITIONS_ID, issue_action_id,
    issue_row_id, issues_scope_id, issues_sort_id, issues_source_id, issues_state_id,
    jira_transition_id,
};
use crate::model::{
    CardView, IssueEntry, IssueFilter, IssueOrigin, IssueRow, IssueSort, IssueStateFilter,
    IssueView, IssuesAction, IssuesBody, times::absolute_label,
};
use crate::molecules::{
    IssueMenu, IssueRowStyle, OverflowItem, OverflowMenu, StatusOptions, action_row, card_sections,
    centred_empty_state, choice_segments, empty_state, filter_tabs, hovercard_host, issue_headings,
    issue_hovercard, issue_row, keyed_hover, overflow_menu, panel_frame, plain_comment_body,
    state_pill,
};
use crate::organisms::pull_request_states::skeleton_rows;
use crate::theme::{self, ThemeStyle};
use gpui_base::{h_flex, v_flex};
use gpui_component::scroll::Scrollable;

pub type IssuesHandler = ActionHandler<IssuesAction>;
pub type IssueContext = IssueMenu;

pub struct IssueCard<'a> {
    pub index: usize,
    pub view: &'a IssueView,
    pub issue: &'a TrackerIssuePreview,
    pub anchor: Point<Pixels>,
}

pub struct JiraInputs {
    pub comment: Div,
    pub pull_request_url: Div,
    pub pull_request_title: Div,
    pub busy: bool,
    pub can_comment: bool,
    pub can_link: bool,
}

pub struct IssueDetail<'a> {
    pub index: usize,
    pub view: &'a IssueView,
    pub issue: &'a TrackerIssuePreview,
    pub transitions: &'a [IssueTransition],
    pub chosen_transition: usize,
    pub jira: JiraInputs,
    pub rich: Option<Div>,
    pub menu_open: bool,
    pub expanded: bool,
    pub back_to: Option<SharedString>,
}

pub struct IssuesPanel<'a> {
    pub body: &'a IssuesBody,
    pub states: &'static [IssueStateFilter],
    pub previews: &'a [&'a TrackerIssuePreview],
    pub now: i64,
    pub state: IssueStateFilter,
    pub sort: IssueSort,
    pub hide_reviewed: bool,
    pub status_menu: bool,
    pub cached: bool,
    pub review: Option<bool>,
    pub scope: IssueFilter,
    pub input: Div,
    pub list: Stateful<Div>,
    pub scroll: &'a ScrollHandle,
    pub show_source: bool,
    pub card: Option<IssueCard<'a>>,
    pub detail: Option<IssueDetail<'a>>,
}

struct IssueTable<'a> {
    rows: &'a [IssueEntry],
    previews: &'a [&'a TrackerIssuePreview],
    style: IssueRowStyle,
    selected: Option<usize>,
    status_menu: Option<(usize, StatusOptions<'a>)>,
    card: Option<&'a IssueCard<'a>>,
}

fn notice(icon: IconName, title: &'static str, detail: impl Into<SharedString>) -> Div {
    centred_empty_state(icon, title, detail, ISSUES_NOTICE_SELECTOR)
}

fn connection_rows(rows: &[IssueRow], on_action: &IssuesHandler) -> Div {
    layout::column(layout::COMPACT).children(rows.iter().enumerate().map(|(index, entry)| {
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
    let IssueTable { rows, previews, style, selected, status_menu, card } = table;
    let total = rows.len().min(previews.len());
    let window = scrolled_rows(scroll, total, theme::ROW_H_PX);
    let start = window.start;
    let shown = rows[window.clone()]
        .iter()
        .zip(&previews[window.clone()])
        .enumerate()
        .map(|(offset, (entry, issue))| {
            let index = start + offset;
            let context = Rc::clone(on_context);
            let row_style = IssueRowStyle {
                reviewed: entry.reviewed,
                revealed: entry.cursor || selected == Some(index),
                ..style
            };
            let options =
                status_menu.filter(|(open, _)| *open == index).map(|(_, options)| options);
            let row =
                issue_row(index, issue, entry.source, &row_style, options, on_action, on_context)
                    .id(SharedString::from(issue_row_id(index)))
                    .when(entry.cursor, |row| row.bg(theme::palette().accent_bg.rgba()))
                    .when(!entry.cursor, |row| {
                        row.hover(|hover| hover.bg(rgb(theme::palette().wash_hover)))
                    })
                    .on_mouse_down(MouseButton::Right, move |event: &MouseDownEvent, _, cx| {
                        context(index, event.position, cx)
                    })
                    .on_hover(keyed_hover(on_hover, &entry.hover_key));
            let panel = card.filter(|card| card.index == index).map(|card| {
                let content = issue_hovercard(
                    &CardView::tracker(card.view, card.issue),
                    None,
                    Box::new(action_click(on_action, IssuesAction::OpenIssue(index))),
                );
                hovercard_host(
                    content.into_any_element(),
                    theme::COMMIT_CARD_WIDTH_PX,
                    card.anchor,
                    keyed_hover(on_hover, &entry.hover_key),
                    None,
                )
            });
            div().child(row).children(panel).into_any_element()
        })
        .collect();
    layout::column(layout::COMPACT)
        .flex_1()
        .min_h_0()
        .child(issue_headings(style.show_source))
        .child(virtual_list(ISSUES_ROWS_ID, scroll, total, window, theme::ROW_H_PX, shown))
}

fn jira_section(
    index: usize,
    transitions: &[IssueTransition],
    chosen: usize,
    inputs: JiraInputs,
    on_action: &IssuesHandler,
) -> Div {
    let JiraInputs { comment, pull_request_url, pull_request_title, busy, can_comment, can_link } =
        inputs;
    layout::column(layout::COMPACT)
        .child(section_title(copy::JIRA_ACTIONS))
        .child(text_action(
            JIRA_PREPARE_FLOW_ID,
            copy::JIRA_PREPARE_FLOW,
            press(action_click(on_action, IssuesAction::PrepareFlow(index))),
        ))
        .child(text_action(
            JIRA_TRANSITIONS_ID,
            copy::JIRA_LOAD_TRANSITIONS,
            press_if(!busy, action_click(on_action, IssuesAction::LoadTransitions)),
        ))
        .child(
            layout::wrap(layout::COMPACT)
                .items_center()
                .children(filter_tabs(
                    transitions.iter().enumerate(),
                    |(position, _)| position == chosen,
                    jira_transition_id,
                    |(_, transition)| transition.name.clone(),
                    on_action,
                    |(position, _)| IssuesAction::ChooseTransition(position),
                    &[],
                ))
                .children((!transitions.is_empty()).then(|| {
                    button(
                        ButtonKind::Secondary,
                        JIRA_APPLY_TRANSITION_ID,
                        copy::JIRA_APPLY_TRANSITION,
                        press_if(!busy, action_click(on_action, IssuesAction::ApplyTransition)),
                    )
                })),
        )
        .child(comment)
        .child(text_action(
            JIRA_COMMENT_ID,
            copy::JIRA_COMMENT,
            press_if(!busy && can_comment, action_click(on_action, IssuesAction::PostComment)),
        ))
        .child(pull_request_url)
        .child(pull_request_title)
        .child(text_action(
            JIRA_LINK_PR_ID,
            copy::JIRA_LINK_PR,
            press_if(!busy && can_link, action_click(on_action, IssuesAction::LinkPullRequest)),
        ))
}

fn issue_detail(detail: IssueDetail, on_action: &IssuesHandler) -> Scrollable<Div> {
    let IssueDetail {
        index,
        view,
        issue,
        transitions,
        chosen_transition,
        jira,
        rich,
        menu_open,
        expanded,
        back_to,
    } = detail;
    let palette = theme::palette();
    let card = CardView::tracker(view, issue);
    v_flex()
        .debug_selector(|| ISSUE_DETAIL_SELECTOR.to_owned())
        .when(expanded, |pane| pane.flex_1().min_w_0())
        .when(!expanded, |pane| pane.flex_none().h_auto().w(px(theme::PANE_ASIDE_DEFAULT_PX)))
        .min_h_0()
        .scroll_y(ISSUE_DETAIL_SCROLL_ID)
        .gap_2()
        .pl_2()
        .border_l_1()
        .border_color(rgb(palette.border))
        .children(back_to.map(|key| {
            text_action(
                ISSUE_DETAIL_BACK_ID,
                copy::issue_back_to(&key),
                press(action_click(on_action, IssuesAction::GoBack)),
            )
        }))
        .child(
            h_flex()
                .items_start()
                .justify_between()
                .gap_2()
                .child(
                    layout::wrap(layout::NORMAL)
                        .items_center()
                        .min_w_0()
                        .child(
                            div()
                                .type_secondary()
                                .text_color(rgb(palette.accent))
                                .child(SharedString::from(view.id.clone())),
                        )
                        .child(section_title(view.summary.clone()))
                        .child(state_pill(issue))
                        .child(button(
                            ButtonKind::Primary,
                            ISSUE_DETAIL_START_ID,
                            copy::ISSUE_START_WORK,
                            press(action_click(on_action, IssuesAction::StartWork(index))),
                        ))
                        .children((!expanded).then(|| {
                            secondary_button(
                                ISSUE_DETAIL_OPEN_ID,
                                copy::ISSUE_OPEN,
                                action_click(on_action, IssuesAction::OpenIssue(index)),
                            )
                        }))
                        .child(overflow_menu(
                            OverflowMenu {
                                trigger_id: ISSUE_DETAIL_OVERFLOW_ID,
                                tooltip: copy::ISSUE_MORE_ACTIONS,
                                items: vec![OverflowItem {
                                    id: ISSUE_DETAIL_BROWSER_ID.into(),
                                    label: copy::REPO_PR_OPEN_BROWSER.into(),
                                    selected: None,
                                    on_click: Box::new(action_click(
                                        on_action,
                                        IssuesAction::OpenInBrowser(index),
                                    )),
                                }],
                                open: menu_open,
                                focus: None,
                            },
                            Box::new(action_click(
                                on_action,
                                IssuesAction::SetDetailMenu(!menu_open),
                            )),
                            {
                                let on_action = Rc::clone(on_action);
                                move |_, _, cx| on_action(IssuesAction::SetDetailMenu(false), cx)
                            },
                        )),
                )
                .child(icon_button(
                    ISSUE_DETAIL_CLOSE_ID,
                    IconName::X,
                    copy::ISSUE_DETAILS_CLOSE,
                    IconButtonKind::Compact,
                    press(action_click(on_action, IssuesAction::CloseDetail)),
                )),
        )
        .child(
            layout::wrap(layout::COMPACT)
                .items_center()
                .child(muted_text(crate::model::triage::field(&issue.issue_type).to_owned()))
                .children(
                    [
                        (copy::TRIAGE_CREATED, issue.created_at_millis),
                        (copy::TRIAGE_UPDATED, issue.updated_at_millis),
                    ]
                    .into_iter()
                    .filter_map(|(label, stamp)| {
                        Some(muted_text(format!("{label} {}", absolute_label(stamp?)?)))
                    }),
                ),
        )
        .children(
            view.description
                .as_ref()
                .filter(|_| rich.is_none())
                .map(|text| plain_comment_body(ISSUE_DESCRIPTION_ID.into(), text)),
        )
        .child(match rich {
            Some(rich) => rich,
            None => card_sections(&card),
        })
        .children(
            view.jira.then(|| jira_section(index, transitions, chosen_transition, jira, on_action)),
        )
}

pub fn issue_sources(
    source: Option<IssueOrigin>,
    saved: bool,
    on_action: &IssuesHandler,
    results: Div,
) -> Div {
    let choices = IssueOrigin::CHOICES
        .into_iter()
        .map(IssuesAction::SetSource)
        .chain([IssuesAction::SavedQueries]);
    let current = if saved { IssuesAction::SavedQueries } else { IssuesAction::SetSource(source) };
    let bar = layout::inline(layout::NORMAL)
        .flex_wrap()
        .child(muted_text(copy::ISSUES_SOURCE_HEADING))
        .child(choice_segments(
            choices,
            current,
            issues_source_id,
            |choice| match choice {
                IssuesAction::SetSource(origin) => IssueOrigin::label(origin),
                _ => copy::ISSUES_SAVED_QUERIES,
            },
            std::convert::identity,
            on_action,
        ));
    panel_frame(ISSUES_PANEL_SELECTOR).child(bar).child(results)
}

fn toolbar(props: &IssuesPanel, count: Option<usize>, on_action: &IssuesHandler) -> Div {
    let IssuesPanel { states, state, sort, scope, .. } = *props;
    layout::inline(layout::NORMAL)
        .flex_wrap()
        .children(count.map(|total| muted_text(copy::issues_shown(total))))
        .child(choice_segments(
            states.iter().copied(),
            state,
            issues_state_id,
            IssueStateFilter::label,
            IssuesAction::SetState,
            on_action,
        ))
        .child(muted_text(copy::ISSUES_SCOPE_HEADING))
        .child(choice_segments(
            IssueFilter::CHOICES,
            scope,
            issues_scope_id,
            IssueFilter::label,
            IssuesAction::SetScope,
            on_action,
        ))
        .child(muted_text(copy::ISSUES_SORT_HEADING))
        .child(choice_segments(
            IssueSort::CHOICES,
            sort,
            issues_sort_id,
            IssueSort::label,
            IssuesAction::SetSort,
            on_action,
        ))
        .child(secondary_button(
            "issues-hide-reviewed",
            if props.hide_reviewed { copy::TRIAGE_ALL } else { copy::TRIAGE_HIDE },
            action_click(on_action, IssuesAction::ToggleReviewed),
        ))
        .children(props.review.map(|done| {
            secondary_button(
                "issues-mark",
                if done { copy::TRIAGE_UNMARK } else { copy::TRIAGE_MARK },
                action_click(on_action, IssuesAction::Review(!done)),
            )
        }))
        .when(props.cached, |row| row.child(muted_text(copy::ISSUES_CACHED)))
        .child(div().ml_auto().child(refresh_button(
            ISSUES_REFRESH_ID,
            action_click(on_action, IssuesAction::Refresh),
        )))
}

pub fn issues_panel(
    mut props: IssuesPanel,
    on_action: &IssuesHandler,
    on_hover: &CardHover,
    on_context: &IssueContext,
) -> Div {
    if props.detail.as_ref().is_some_and(|detail| detail.expanded)
        && let Some(detail) = props.detail.take()
    {
        return v_flex().flex_1().min_h_0().child(issue_detail(detail, on_action));
    }
    let rows_shown = matches!(props.body, IssuesBody::Rows(_));
    let toolbar = toolbar(&props, rows_shown.then_some(props.previews.len()), on_action);
    let IssuesPanel {
        body,
        previews,
        now,
        input,
        list: list_shell,
        scroll,
        show_source,
        card,
        detail,
        status_menu,
        ..
    } = props;
    let selected = detail.as_ref().map(|detail| detail.index);
    let status_menu = detail.as_ref().filter(|_| status_menu).map(|detail| {
        let options = match detail.transitions {
            [] if detail.jira.busy => StatusOptions::Loading,
            transitions => StatusOptions::Ready(transitions),
        };
        (detail.index, options)
    });
    let list = match body {
        IssuesBody::Loading => skeleton_rows(theme::PR_SKELETON_ROWS).into_any_element(),
        IssuesBody::Withheld => div().into_any_element(),
        IssuesBody::Unavailable => notice(
            IconName::TriangleAlert,
            copy::ISSUES_UNAVAILABLE,
            copy::REMOTE_REPOSITORY_UNSUPPORTED,
        )
        .into_any_element(),
        IssuesBody::NoIssues => {
            notice(IconName::Search, copy::ISSUES_NO_ISSUES, copy::ISSUES_NO_ISSUES_DETAIL)
                .into_any_element()
        }
        IssuesBody::Filtered(total) => {
            notice(IconName::Search, copy::ISSUES_NO_RESULTS, copy::issues_filtered_detail(*total))
                .into_any_element()
        }
        IssuesBody::Unconnected => div()
            .child(empty_state(copy::ISSUES_NO_CONNECTION, None, ISSUES_NOTICE_SELECTOR))
            .child(text_action(
                ISSUES_CONNECT_ID,
                copy::ISSUES_CONNECT,
                press(action_click(on_action, IssuesAction::OpenAccounts)),
            ))
            .into_any_element(),
        IssuesBody::Rows(rows) => {
            let style = IssueRowStyle { now, show_source, revealed: false, reviewed: None };
            let table =
                IssueTable { rows, previews, style, selected, status_menu, card: card.as_ref() };
            issue_table(table, on_action, on_hover, on_context, scroll).into_any_element()
        }
        IssuesBody::Unlinked(rows) => div()
            .child(empty_state(copy::ISSUES_LINK_HINT, None, ISSUES_NOTICE_SELECTOR))
            .child(connection_rows(rows, on_action))
            .into_any_element(),
    };
    v_flex()
        .flex_1()
        .min_h_0()
        .gap_2()
        .child(toolbar)
        .child(input)
        .child(
            layout::row(layout::NORMAL)
                .flex_1()
                .min_h_0()
                .child(
                    gpui_base::v_flex()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .child(list_shell.flex().flex_col().flex_1().min_h_0().child(list)),
                )
                .children(detail.map(|detail| issue_detail(detail, on_action))),
        )
        .children(rows_shown.then(|| {
            div()
                .debug_selector(|| ISSUES_HINT_SELECTOR.to_owned())
                .child(muted_text(copy::ISSUES_SHORTCUT_HINT))
        }))
}
