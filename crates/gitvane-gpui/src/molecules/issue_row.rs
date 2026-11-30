use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, Pixels, Point, SharedString, div, px, rgb};
use shared_types::{TrackerIssuePreview, TrackerStateCategory};

use crate::atoms::{
    ActionHandler, BadgeTone, IconButtonKind, IconName, TooltipExt, action_click, avatar, badge,
    icon_badge, icon_button, muted_text, pressable, status_dot,
};
use crate::copy;
use crate::element_ids::{
    ISSUE_ASSIGNEE_SLUG, ISSUE_MENU_SLUG, ISSUE_UPDATED_SLUG, ISSUES_HEADINGS_SELECTOR,
    issue_action_id, issue_row_id,
};
use crate::model::times::{absolute_label, relative_short};
use crate::model::{IssueOrigin, IssuesAction, assignee_label, colour_code, initials, source_name};
use crate::theme;

const MILLIS_PER_SECOND: i64 = 1000;
const ROW_GROUP: &str = "issue-row";

#[derive(Clone, Copy)]
pub struct IssueRowStyle {
    pub now: i64,
    pub show_source: bool,
    pub revealed: bool,
}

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

pub fn issue_headings(show_source: bool) -> Div {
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
                .children(
                    show_source.then(|| {
                        cell(theme::ISSUE_SOURCE_WIDTH_PX).child(copy::ISSUES_COLUMN_SOURCE)
                    }),
                )
                .child(cell(theme::ISSUE_UPDATED_WIDTH_PX).child(copy::ISSUES_COLUMN_UPDATED)),
        )
        .child(cell(theme::ISSUE_ACTIONS_WIDTH_PX))
}

fn state_tone(category: TrackerStateCategory) -> BadgeTone {
    match category {
        TrackerStateCategory::Open => BadgeTone::Info,
        TrackerStateCategory::InProgress => BadgeTone::Accent,
        TrackerStateCategory::Closed => BadgeTone::Neutral,
    }
}

pub fn state_pill(issue: &TrackerIssuePreview) -> Div {
    match &issue.state {
        Some(state) => {
            badge(SharedString::from(state.name.clone()), state_tone(issue.state_category))
        }
        None => badge(copy::ISSUE_NO_STATE, BadgeTone::Neutral),
    }
}

pub fn priority_pill(issue: &TrackerIssuePreview) -> Div {
    match &issue.priority {
        Some(priority) => div()
            .flex()
            .items_center()
            .gap_1()
            .children(priority.color.map(|color| status_dot(colour_code(color))))
            .child(badge(SharedString::from(priority.name.clone()), BadgeTone::Neutral)),
        None => div().child(muted_text(copy::ISSUE_NO_PRIORITY)),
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

fn assignee_cell(index: usize, issue: &TrackerIssuePreview) -> Div {
    let content = match issue.assignees.first() {
        Some(assignee) => {
            let label = assignee_label(assignee);
            div()
                .id(SharedString::from(issue_action_id(index, ISSUE_ASSIGNEE_SLUG)))
                .child(avatar(initials(label), theme::ISSUE_AVATAR_PX))
                .hint(SharedString::from(label.to_owned()))
                .into_any_element()
        }
        None => muted_text(copy::ISSUE_UNASSIGNED).into_any_element(),
    };
    cell(theme::ISSUE_ASSIGNEE_WIDTH_PX).child(content)
}

pub fn issue_row(
    index: usize,
    issue: &TrackerIssuePreview,
    source: Option<IssueOrigin>,
    style: &IssueRowStyle,
    on_action: &ActionHandler<IssuesAction>,
    on_menu: &IssueMenu,
) -> Div {
    let updated = issue.updated_at_millis.map(|millis| millis / MILLIS_PER_SECOND);
    let updated_label = match updated {
        Some(seconds) => relative_short(seconds, style.now),
        None => copy::ISSUE_NO_UPDATED.to_owned(),
    };
    let updated_cell = cell(theme::ISSUE_UPDATED_WIDTH_PX)
        .id(SharedString::from(issue_action_id(index, ISSUE_UPDATED_SLUG)))
        .child(muted_text(updated_label));
    let updated_cell = match issue.updated_at_millis.and_then(absolute_label) {
        Some(absolute) => updated_cell.hint(SharedString::from(absolute)).into_any_element(),
        None => updated_cell.into_any_element(),
    };
    let menu = Rc::clone(on_menu);
    let palette = theme::palette();
    let select = pressable(
        leading_columns()
            .child(
                cell(theme::ISSUE_ID_WIDTH_PX)
                    .font_family(theme::MONO_FONT_FAMILY)
                    .child(SharedString::from(issue.issue_id.clone())),
            )
            .child(title_cell().child(SharedString::from(issue.summary.clone())))
            .child(cell(theme::ISSUE_STATE_WIDTH_PX).child(state_pill(issue)))
            .child(cell(theme::ISSUE_PRIORITY_WIDTH_PX).child(priority_pill(issue)))
            .child(assignee_cell(index, issue))
            .children(style.show_source.then(|| source_cell(source)))
            .child(updated_cell),
        issue_action_id(index, copy::DEPENDENCY_DETAILS),
        true,
        action_click(on_action, IssuesAction::SelectIssue(index)),
    )
    .flex_1()
    .min_w_0();
    let revealed = style.revealed;
    columns()
        .group(ROW_GROUP)
        .debug_selector(move || issue_row_id(index))
        .hover(|hover| hover.bg(rgb(palette.wash_hover)))
        .text_sm()
        .child(select)
        .child(
            cell(theme::ISSUE_ACTIONS_WIDTH_PX)
                .flex()
                .items_center()
                .opacity(theme::REVEAL_HIDDEN_OPACITY)
                .group_hover(ROW_GROUP, |shown| shown.opacity(theme::REVEAL_VISIBLE_OPACITY))
                .when(revealed, |shown| shown.opacity(theme::REVEAL_VISIBLE_OPACITY))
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
