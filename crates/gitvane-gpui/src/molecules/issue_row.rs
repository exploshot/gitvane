use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, Pixels, Point, SharedString, div, px, rgb};
use shared_types::{TrackerIssuePreview, TrackerStateCategory};

use crate::atoms::{
    ActionHandler, BadgeTone, IconButtonKind, IconName, action_click, avatar, badge, icon_badge,
    icon_button, muted_text, pressable,
};
use crate::copy;
use crate::element_ids::{
    ISSUE_MENU_SLUG, ISSUES_HEADINGS_SELECTOR, issue_action_id, issue_row_id,
};
use crate::model::times::relative_short;
use crate::model::{IssueOrigin, IssuesAction, initials, source_name};
use crate::theme;

const MILLIS_PER_SECOND: i64 = 1000;

pub type IssueMenu = Rc<dyn Fn(usize, Point<Pixels>, &mut App)>;

fn cell(width: f32) -> Div {
    div().w(px(width)).flex_none().min_w_0().truncate()
}

fn title_cell() -> Div {
    div().flex_1().min_w_0().truncate()
}

fn columns() -> Div {
    div().flex().items_center().gap(px(theme::CELL_GAP_PX))
}

fn leading_columns() -> Div {
    columns().flex_1().min_w_0()
}

pub fn issue_headings() -> Div {
    columns()
        .debug_selector(|| ISSUES_HEADINGS_SELECTOR.to_owned())
        .text_xs()
        .text_color(rgb(theme::palette().text_muted))
        .child(
            leading_columns()
                .child(cell(theme::ISSUE_ID_WIDTH_PX).child(copy::ISSUES_COLUMN_ID))
                .child(title_cell().child(copy::ISSUES_COLUMN_TITLE))
                .child(cell(theme::ISSUE_STATE_WIDTH_PX).child(copy::ISSUES_COLUMN_STATE))
                .child(cell(theme::ISSUE_PRIORITY_WIDTH_PX).child(copy::ISSUES_COLUMN_PRIORITY))
                .child(cell(theme::ISSUE_ASSIGNEE_WIDTH_PX).child(copy::ISSUES_COLUMN_ASSIGNEE))
                .child(cell(theme::ISSUE_SOURCE_WIDTH_PX).child(copy::ISSUES_COLUMN_SOURCE))
                .child(cell(theme::ISSUE_UPDATED_WIDTH_PX).child(copy::ISSUES_COLUMN_UPDATED)),
        )
        .child(cell(theme::ISSUE_ACTIONS_WIDTH_PX).child(copy::ISSUES_COLUMN_ACTIONS))
}

fn state_tone(category: TrackerStateCategory) -> BadgeTone {
    match category {
        TrackerStateCategory::InProgress => BadgeTone::Accent,
        TrackerStateCategory::Open | TrackerStateCategory::Closed => BadgeTone::Neutral,
    }
}

fn source_cell(source: Option<IssueOrigin>) -> Div {
    let content = match source {
        Some(source) => {
            let glyph = match source {
                IssueOrigin::GitHub => IconName::Github,
                IssueOrigin::GitLab => IconName::Gitlab,
                IssueOrigin::YouTrack => IconName::Server,
                IssueOrigin::Jira => IconName::Globe,
            };
            icon_badge(glyph, source_name(source), BadgeTone::Neutral).into_any_element()
        }
        None => muted_text(copy::ISSUES_SOURCE_UNKNOWN).into_any_element(),
    };
    cell(theme::ISSUE_SOURCE_WIDTH_PX).child(content)
}

fn assignee_cell(issue: &TrackerIssuePreview) -> Div {
    let content = match issue.assignees.first() {
        Some(assignee) => {
            avatar(initials(&assignee.login), theme::ISSUE_AVATAR_PX).into_any_element()
        }
        None => muted_text(copy::ISSUE_UNASSIGNED).into_any_element(),
    };
    cell(theme::ISSUE_ASSIGNEE_WIDTH_PX).child(content)
}

pub fn issue_row(
    index: usize,
    issue: &TrackerIssuePreview,
    source: Option<IssueOrigin>,
    now: i64,
    on_action: &ActionHandler<IssuesAction>,
    on_menu: &IssueMenu,
) -> Div {
    let state = match &issue.state {
        Some(state) => state.name.as_str(),
        None => copy::ISSUE_NO_STATE,
    };
    let priority = match &issue.priority {
        Some(priority) => priority.name.as_str(),
        None => copy::ISSUE_NO_PRIORITY,
    };
    let updated = match issue.updated_at_millis {
        Some(millis) => relative_short(millis / MILLIS_PER_SECOND, now),
        None => copy::ISSUE_NO_UPDATED.to_owned(),
    };
    let menu = Rc::clone(on_menu);
    let select = pressable(
        leading_columns()
            .child(cell(theme::ISSUE_ID_WIDTH_PX).child(SharedString::from(issue.issue_id.clone())))
            .child(title_cell().child(SharedString::from(issue.summary.clone())))
            .child(cell(theme::ISSUE_STATE_WIDTH_PX).child(badge(
                SharedString::from(state.to_owned()),
                state_tone(issue.state_category),
            )))
            .child(
                cell(theme::ISSUE_PRIORITY_WIDTH_PX)
                    .child(muted_text(SharedString::from(priority.to_owned()))),
            )
            .child(assignee_cell(issue))
            .child(source_cell(source))
            .child(cell(theme::ISSUE_UPDATED_WIDTH_PX).child(muted_text(updated))),
        issue_action_id(index, copy::DEPENDENCY_DETAILS),
        true,
        action_click(on_action, IssuesAction::SelectIssue(index)),
    )
    .flex_1()
    .min_w_0();
    columns().debug_selector(move || issue_row_id(index)).text_sm().child(select).child(
        cell(theme::ISSUE_ACTIONS_WIDTH_PX)
            .flex()
            .items_center()
            .child(icon_button(
                issue_action_id(index, copy::ISSUE_OPEN),
                IconName::ExternalLink,
                copy::ISSUE_OPEN,
                IconButtonKind::Compact { enabled: true },
                action_click(on_action, IssuesAction::OpenIssue(index)),
            ))
            .child(icon_button(
                issue_action_id(index, copy::ISSUE_START_WORK),
                IconName::GitBranch,
                copy::ISSUE_START_WORK,
                IconButtonKind::Compact { enabled: true },
                action_click(on_action, IssuesAction::StartWork(index)),
            ))
            .child(icon_button(
                issue_action_id(index, ISSUE_MENU_SLUG),
                IconName::Ellipsis,
                copy::ISSUE_MORE_ACTIONS,
                IconButtonKind::Compact { enabled: true },
                move |event, _, cx| menu(index, event.position(), cx),
            )),
    )
}
