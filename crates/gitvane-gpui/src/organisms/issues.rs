use crate::model::RepositoryKind;
use crate::molecules::content_layout as layout;
use crate::symbols;
use gpui::prelude::*;
use std::rc::Rc;

use gpui::{
    Div, ElementId, MouseButton, MouseDownEvent, Pixels, Point, Role, ScrollHandle, SharedString,
    Stateful, div, px, rgb,
};
use shared_types::{IssueTransition, TrackerIssuePreview};

use super::commit_graph::CardHover;
use crate::atoms::{
    ActionHandler, ButtonKind, IconButtonKind, IconName, TextInput, TooltipExt, action_click,
    button, icon_button, muted_text, named, press, press_if, refresh_button, scrollbar_frame,
    scrolled_rows, secondary_button, section_title, text_action, virtual_list,
};
use crate::copy;
use crate::element_ids::{
    ISSUE_COMMENT_POST_ID, ISSUE_DETAIL_AGENT_ID, ISSUE_DETAIL_BACK_ID, ISSUE_DETAIL_BROWSER_ID,
    ISSUE_DETAIL_CLOSE_ID, ISSUE_DETAIL_MORE_ID, ISSUE_DETAIL_OPEN_ID, ISSUE_DETAIL_PARENT_ID,
    ISSUE_DETAIL_SCROLL_ID, ISSUE_DETAIL_START_ID, ISSUES_CONNECT_ID, ISSUES_CONNECT_TRACKER_ID,
    ISSUES_NOTICE_SELECTOR, ISSUES_PANEL_SELECTOR, ISSUES_REFRESH_ID, ISSUES_ROWS_ID,
    JIRA_APPLY_TRANSITION_ID, JIRA_LINK_PR_ID, JIRA_TRANSITIONS_ID, SCROLL_FRAME_SUFFIX,
    issue_action_id, issue_row_id, issues_scope_id, issues_sort_id, issues_source_id,
    issues_state_id, jira_transition_id,
};
use crate::model::{
    CardView, IssueEntry, IssueFilter, IssueOrigin, IssueRow, IssueSort, IssueStateFilter,
    IssueView, IssuesAction, IssuesBody, times::absolute_label,
};
use crate::molecules::{
    DetailHeader, IssueMenu, IssueRowStyle, StatusOptions, action_row, centred_empty_state,
    choice_segments, detail_header, empty_state, filter_tabs, hovercard_host, issue_headings,
    issue_hovercard, issue_row, keyed_hover, panel_frame, state_pill,
};
use crate::organisms::pull_request_states::skeleton_rows;
use crate::theme::{self, ThemeStyle};
use gpui_base::{h_flex, v_flex};

pub type IssuesHandler = ActionHandler<IssuesAction>;
pub type IssueContext = IssueMenu;

pub struct IssueCard<'a> {
    pub index: usize,
    pub view: &'a IssueView,
    pub issue: &'a TrackerIssuePreview,
    pub anchor: Point<Pixels>,
}

pub struct JiraInputs {
    pub pull_request_url: Div,
    pub pull_request_title: Div,
    pub busy: bool,
    pub can_link: bool,
}

pub struct IssueDetail<'a> {
    pub kind: RepositoryKind,
    pub index: usize,
    pub view: &'a IssueView,
    pub issue: &'a TrackerIssuePreview,
    pub transitions: &'a [IssueTransition],
    pub chosen_transition: usize,
    pub jira: JiraInputs,
    pub rich: Div,
    pub runs: Vec<Stateful<Div>>,
    pub detail_scroll: &'a ScrollHandle,
    pub expanded: bool,
    pub back_to: Option<SharedString>,
    pub parent: Option<String>,
}

pub struct IssuesPanel<'a> {
    pub body: &'a IssuesBody,
    pub provider_connect: bool,
    pub states: &'static [IssueStateFilter],
    pub previews: &'a [&'a TrackerIssuePreview],
    pub now: i64,
    pub state: IssueStateFilter,
    pub sort: IssueSort,
    pub hide_reviewed: bool,
    pub status_menu: bool,
    pub tags_card: Option<&'a str>,
    pub notice: Option<String>,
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
    tags_card: Option<&'a str>,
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
            |_| None,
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
    let IssueTable { rows, previews, style, selected, status_menu, tags_card, card } = table;
    let total = rows.len().min(previews.len());
    let window = scrolled_rows(scroll, total, theme::sized(theme::ROW_H_PX));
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
                tags_open: tags_card == Some(entry.hover_key.as_str()),
                ..style
            };
            let options =
                status_menu.filter(|(open, _)| *open == index).map(|(_, options)| options);
            let row =
                issue_row(index, issue, entry.source, &row_style, options, on_action, on_context)
                    .id(SharedString::from(issue_row_id(index)))
                    .when(entry.cursor, |row| {
                        named(row, Role::ListItem, issue.summary.clone())
                            .aria_active_descendant()
                            .bg(theme::palette().accent_bg.rgba())
                    })
                    .when(!entry.cursor, |row| {
                        row.hover(|hover| hover.bg(rgb(theme::palette().wash_hover)))
                    })
                    .on_mouse_down(MouseButton::Right, move |event: &MouseDownEvent, _, cx| {
                        context(index, event.position, cx)
                    })
                    .on_hover(keyed_hover(on_hover, &entry.hover_key));
            let hovered = card.filter(|card| card.index == index && tags_card.is_none());
            let panel = hovered.map(|card| {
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
        .child(virtual_list(
            ISSUES_ROWS_ID,
            scroll,
            total,
            window,
            theme::sized(theme::ROW_H_PX),
            shown,
        ))
}

pub fn issue_comment_box(field: TextInput, ready: bool, on_action: &IssuesHandler) -> Div {
    layout::column(layout::NORMAL).child(field).child(layout::row(layout::NORMAL).child(button(
        ButtonKind::Secondary,
        ISSUE_COMMENT_POST_ID,
        copy::COMMON_COMMENT_KOMMENTIEREN,
        press_if(ready, action_click(on_action, IssuesAction::PostComment)),
    )))
}

fn jira_section(
    transitions: &[IssueTransition],
    chosen: usize,
    inputs: JiraInputs,
    on_action: &IssuesHandler,
) -> Div {
    let JiraInputs { pull_request_url, pull_request_title, busy, can_link } = inputs;
    layout::column(layout::COMPACT)
        .child(section_title(copy::JIRA_ACTIONS))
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
        .child(pull_request_url)
        .child(pull_request_title)
        .child(text_action(
            JIRA_LINK_PR_ID,
            copy::COMMON_LINK_PULL_REQUEST,
            press_if(!busy && can_link, action_click(on_action, IssuesAction::LinkPullRequest)),
        ))
}

fn issue_detail(detail: IssueDetail, on_action: &IssuesHandler, on_context: &IssueContext) -> Div {
    let on_menu = Rc::clone(on_context);
    let IssueDetail {
        kind: repository,
        index,
        view,
        issue,
        transitions,
        chosen_transition,
        jira,
        rich,
        runs,
        detail_scroll,
        expanded,
        back_to,
        parent,
    } = detail;
    let palette = theme::palette();
    let dates = [
        (copy::COMMON_CREATED, issue.created_at_millis),
        (copy::TRIAGE_UPDATED, issue.updated_at_millis),
    ]
    .into_iter()
    .filter_map(|(label, stamp)| Some(format!("{label} {}", absolute_label(stamp?)?)));
    let meta: Vec<String> =
        issue.issue_type.iter().map(|kind| kind.name.clone()).chain(dates).collect();
    let header = v_flex()
        .flex_1()
        .min_w_0()
        .max_w(px(theme::DETAIL_PAGE_WIDTH_PX))
        .gap_1()
        .children((back_to.is_some() || parent.is_some()).then(|| {
            layout::wrap(layout::WIDE)
                .items_center()
                .children(back_to.map(|label| {
                    text_action(
                        ISSUE_DETAIL_BACK_ID,
                        label,
                        press(action_click(on_action, IssuesAction::GoBack)),
                    )
                }))
                .children(parent.map(|parent| {
                    text_action(
                        ISSUE_DETAIL_PARENT_ID,
                        copy::issue_parent_of(&parent),
                        press(action_click(on_action, IssuesAction::OpenParent)),
                    )
                }))
        }))
        .child(detail_header(DetailHeader {
            key: Some(
                div()
                    .type_secondary()
                    .text_color(rgb(palette.accent))
                    .child(SharedString::from(view.id.clone()))
                    .into_any_element(),
            ),
            title: SharedString::from(view.summary.clone()).into_any_element(),
            state: Some(state_pill(issue).into_any_element()),
            actions: layout::wrap(layout::NORMAL)
                .items_center()
                .min_w_0()
                .children(
                    [
                        (
                            ButtonKind::Primary,
                            ISSUE_DETAIL_START_ID,
                            copy::ISSUE_START_WORK,
                            IssuesAction::StartWork(index),
                        ),
                        (
                            ButtonKind::Secondary,
                            ISSUE_DETAIL_AGENT_ID,
                            copy::ISSUE_GIVE_TO_AGENT,
                            IssuesAction::GiveToAgent(index),
                        ),
                    ]
                    .map(|(kind, id, label, action)| {
                        let refused = repository.refusal_for(action.write_action());
                        let click = action_click(on_action, action);
                        button(kind, id, label.as_str(), press_if(refused.is_none(), click))
                            .when_some(refused, |button, reason| button.hint(reason.as_str()))
                    }),
                )
                .children((!expanded).then(|| {
                    secondary_button(
                        ISSUE_DETAIL_OPEN_ID,
                        copy::COMMON_OPEN_OEFFNEN.as_str(),
                        action_click(on_action, IssuesAction::OpenIssue(index)),
                    )
                }))
                .child(secondary_button(
                    ISSUE_DETAIL_BROWSER_ID,
                    copy::COMMON_OPEN_IN_BROWSER,
                    action_click(on_action, IssuesAction::OpenInBrowser(index)),
                ))
                .child(icon_button(
                    ISSUE_DETAIL_MORE_ID,
                    IconName::Ellipsis,
                    copy::ISSUE_MORE_ACTIONS.as_str(),
                    IconButtonKind::Compact,
                    press(move |_, window, cx| on_menu(index, window.mouse_position(), cx)),
                ))
                .into_any_element(),
            close: Some(
                icon_button(
                    ISSUE_DETAIL_CLOSE_ID,
                    IconName::X,
                    copy::ISSUE_DETAILS_CLOSE,
                    IconButtonKind::Compact,
                    press(action_click(on_action, IssuesAction::CloseDetail)),
                )
                .into_any_element(),
            ),
            page: expanded,
        }))
        .child(muted_text(meta.join(symbols::DETAIL_SEPARATOR)));
    let scroll_id = ElementId::from(ISSUE_DETAIL_SCROLL_ID);
    let content = scrollbar_frame(
        (scroll_id.clone(), SCROLL_FRAME_SUFFIX),
        detail_scroll,
        div()
            .id(scroll_id)
            .children(
                (!runs.is_empty())
                    .then(|| v_flex().child(section_title(copy::COMMON_AGENTS)).children(runs)),
            )
            .child(rich)
            .children(
                view.jira.then(|| jira_section(transitions, chosen_transition, jira, on_action)),
            ),
    );
    v_flex()
        .when(expanded, |pane| pane.flex_1().min_w_0())
        .when(!expanded, |pane| pane.flex_none().min_h_0().w(px(theme::PANE_ASIDE_DEFAULT_PX)))
        .min_h_0()
        .gap_2()
        .pl_2()
        .border_l_1()
        .border_color(rgb(palette.border))
        .child(h_flex().flex_none().justify_center().child(header))
        .child(content)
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
        .child(muted_text(copy::COMMON_SOURCE))
        .child(choice_segments(
            choices,
            current,
            issues_source_id,
            |choice| match choice {
                IssuesAction::SetSource(origin) => IssueOrigin::label(origin),
                _ => copy::ISSUES_SAVED_QUERIES.as_str(),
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
        .children(props.notice.clone().map(muted_text))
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
        return v_flex().flex_1().min_h_0().child(issue_detail(detail, on_action, on_context));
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
        tags_card,
        provider_connect,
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
            copy::ISSUES_UNAVAILABLE.as_str(),
            copy::REMOTE_REPOSITORY_UNSUPPORTED,
        )
        .into_any_element(),
        IssuesBody::NoIssues => {
            notice(IconName::Search, copy::ISSUES_NO_ISSUES.as_str(), copy::ISSUES_NO_ISSUES_DETAIL)
                .into_any_element()
        }
        IssuesBody::Filtered(total) => notice(
            IconName::Search,
            copy::ISSUES_NO_RESULTS.as_str(),
            copy::issues_filtered_detail(*total),
        )
        .into_any_element(),
        IssuesBody::Unconnected => div()
            .child(empty_state(copy::ISSUES_NO_CONNECTION, None, ISSUES_NOTICE_SELECTOR))
            .child(
                layout::row(layout::LOOSE)
                    .child(text_action(
                        ISSUES_CONNECT_ID,
                        copy::COMMON_CONNECT,
                        press(action_click(on_action, IssuesAction::OpenAccounts)),
                    ))
                    .children(provider_connect.then(|| {
                        text_action(
                            ISSUES_CONNECT_TRACKER_ID,
                            copy::ACCOUNT_CONNECT_TRACKER,
                            press(action_click(on_action, IssuesAction::ConnectTracker)),
                        )
                    })),
            )
            .into_any_element(),
        IssuesBody::Rows(rows) => {
            let style = IssueRowStyle {
                now,
                show_source,
                revealed: false,
                reviewed: None,
                tags_open: false,
            };
            let table = IssueTable {
                rows,
                previews,
                style,
                selected,
                status_menu,
                tags_card,
                card: card.as_ref(),
            };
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
                .children(detail.map(|detail| issue_detail(detail, on_action, on_context))),
        )
        .children(rows_shown.then(|| div().child(muted_text(copy::ISSUES_SHORTCUT_HINT))))
}
