use crate::symbols;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, Div, Pixels, Point, SharedString, div, px, rgb};
use gpui_base::v_flex;
use shared_types::{IssueTransition, TrackerIssuePreview, TrackerStateCategory};

use crate::atoms::{
    ActionHandler, BadgeTone, IconButtonKind, IconName, ScrollRegion, TooltipExt, action_click,
    avatar, badge, chip_overflow, hover_reveal, icon, icon_badge, icon_button, muted_text, press,
    pressable, ref_chip,
};
use crate::copy;
use crate::element_ids::{
    ISSUE_ASSIGNEE_SLUG, ISSUE_MENU_SLUG, ISSUE_STATUS_MENU_ID, ISSUE_STATUS_OPTION_ID,
    ISSUE_STATUS_SLUG, ISSUE_TAGS_MENU_ID, ISSUE_TAGS_SLUG, ISSUE_UPDATED_SLUG, issue_action_id,
    issue_row_id,
};
use crate::model::times::{absolute_label, relative_short};
use crate::model::triage::{field, story_points};
use crate::model::{IssueOrigin, IssuesAction, RefRowKind, assignee_label, initials, source_name};
use crate::molecules::{DropdownAlign, dropdown_host, menu_row, open_on_arrows};
use crate::theme::{self, ThemeStyle};

const MILLIS_PER_SECOND: i64 = 1000;
const ROW_GROUP: &str = "issue-row";
const ISSUE_ACTIONS_SLUG: &str = "actions";

#[derive(Clone, Copy)]
pub struct IssueRowStyle {
    pub now: i64,
    pub show_source: bool,
    pub revealed: bool,
    pub reviewed: Option<bool>,
    pub tags_open: bool,
}

pub type IssueMenu = Rc<dyn Fn(usize, Point<Pixels>, &mut App)>;

fn cell(width: f32) -> Div {
    div().w(px(width)).flex_none().min_w_0().truncate()
}

fn title_cell(title: &str, tags: Option<Div>) -> Div {
    let text = div().flex_1().truncate().child(SharedString::from(title.to_owned()));
    match tags {
        None => text.min_w_0(),
        Some(tags) => columns()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .child(text.min_w(px(theme::sized(theme::ISSUE_TITLE_MIN_WIDTH_PX))))
            .child(tags.min_w_0().overflow_hidden()),
    }
}

fn tag_chip(name: &str) -> Div {
    ref_chip(SharedString::from(name.to_owned()), None, RefRowKind::Tag)
}

fn tag_card(issue: &TrackerIssuePreview) -> AnyElement {
    v_flex()
        .items_start()
        .gap_1()
        .p_2()
        .max_h(px(theme::GRAPH_MENU_MAX_HEIGHT_PX))
        .scroll_y_fit(ISSUE_TAGS_MENU_ID)
        .children(issue.labels.iter().map(|name| tag_chip(name)))
        .children(issue.more_labels.then(|| muted_text(copy::ISSUE_MORE_NOT_SHOWN)))
        .into_any_element()
}

fn tags_overflow(
    index: usize,
    issue: &TrackerIssuePreview,
    open: bool,
    on_action: &ActionHandler<IssuesAction>,
) -> Div {
    let toggle = Rc::clone(on_action);
    let dismiss = Rc::clone(on_action);
    let trigger = pressable(
        chip_overflow(symbols::ISSUE_TAGS_OVERFLOW),
        issue_action_id(index, ISSUE_TAGS_SLUG),
        press(move |_, _, cx| {
            cx.stop_propagation();
            toggle(IssuesAction::ToggleTags(index), cx);
        }),
    )
    .hint(copy::ISSUE_ALL_TAGS);
    let opener = action_click(on_action, IssuesAction::ToggleTags(index));
    dropdown_host(
        (ISSUE_TAGS_MENU_ID, index),
        open_on_arrows(trigger, open, opener),
        open.then(|| tag_card(issue)),
        theme::TAB_MENU_WIDTH_PX,
        DropdownAlign::Start,
        move |_, _, cx| dismiss(IssuesAction::CloseTags, cx),
    )
}

fn tag_pills(
    index: usize,
    issue: &TrackerIssuePreview,
    open: bool,
    on_action: &ActionHandler<IssuesAction>,
) -> Option<Div> {
    let shown = issue
        .labels
        .iter()
        .take(theme::ISSUE_TAG_LIMIT)
        .map(|name| tag_chip(name).max_w(px(theme::sized(theme::ISSUE_TAG_MAX_WIDTH_PX))));
    let overflow = issue.more_labels || issue.labels.len() > theme::ISSUE_TAG_LIMIT;
    (!issue.labels.is_empty()).then(|| {
        div()
            .flex()
            .items_center()
            .gap(px(theme::SPACE_4_PX))
            .children(shown)
            .children(overflow.then(|| tags_overflow(index, issue, open, on_action)))
    })
}

fn columns() -> Div {
    div().flex().items_center().gap(px(theme::SPACE_12_PX))
}

fn leading_columns() -> Div {
    columns().flex_1().min_w_0()
}

pub fn issue_headings(show_source: bool) -> Div {
    columns()
        .type_secondary()
        .text_color(rgb(theme::palette().text_muted))
        .child(
            leading_columns()
                .child(cell(theme::ICON_MD_PX))
                .child(cell(theme::ICON_MD_PX))
                .child(cell(theme::ISSUE_ID_WIDTH_PX).child(copy::ISSUES_COLUMN_ID))
                .child(title_cell(copy::ISSUES_COLUMN_TITLE.as_str(), None))
                .child(cell(theme::ISSUE_STATE_WIDTH_PX).child(copy::ISSUES_COLUMN_STATE))
                .child(cell(theme::sized(theme::CONTROL_H_PX)).child(copy::ISSUES_POINTS_SHORT))
                .child(cell(theme::sized(theme::CONTROL_H_PX)).child(copy::ISSUES_PRIORITY_SHORT))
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

#[derive(Clone, Copy)]
pub enum StatusOptions<'a> {
    Loading,
    Ready(&'a [IssueTransition]),
}

fn status_note(text: impl Into<SharedString>) -> AnyElement {
    div().px_3().py_2().child(muted_text(text)).into_any_element()
}

fn status_dropdown(
    index: usize,
    issue: &TrackerIssuePreview,
    options: Option<StatusOptions>,
    on_action: &ActionHandler<IssuesAction>,
) -> Div {
    let toggle = Rc::clone(on_action);
    let dismiss = Rc::clone(on_action);
    let trigger = pressable(
        state_pill(issue),
        issue_action_id(index, ISSUE_STATUS_SLUG),
        press(move |_, _, cx| {
            cx.stop_propagation();
            toggle(IssuesAction::OpenStatusMenu(index), cx);
        }),
    );
    let opener = action_click(on_action, IssuesAction::OpenStatusMenu(index));
    let trigger = open_on_arrows(trigger, options.is_some(), opener);
    let current_state = issue.state.as_ref().map(|state| state.name.as_str());
    let panel = options.map(|options| match options {
        StatusOptions::Loading => status_note(copy::ISSUE_STATUS_LOADING),
        StatusOptions::Ready([]) => status_note(copy::ISSUE_STATUS_EMPTY),
        StatusOptions::Ready(transitions) => v_flex()
            .children(transitions.iter().enumerate().map(|(position, transition)| {
                menu_row(
                    (ISSUE_STATUS_OPTION_ID, position),
                    SharedString::from(transition.name.clone()),
                    current_state.is_some_and(|name| name == transition.name),
                    press(action_click(on_action, IssuesAction::PickStatus(position))),
                )
            }))
            .into_any_element(),
    });
    dropdown_host(
        (ISSUE_STATUS_MENU_ID, index),
        trigger,
        panel,
        theme::TAB_MENU_WIDTH_PX,
        DropdownAlign::Start,
        move |_, _, cx| dismiss(IssuesAction::CloseStatusMenu, cx),
    )
}

fn source_cell(source: Option<IssueOrigin>) -> Div {
    let content = match source {
        Some(source) => {
            let glyph = match source {
                IssueOrigin::GitHub => IconName::Github,
                IssueOrigin::GitLab => IconName::Gitlab,
                IssueOrigin::Forgejo | IssueOrigin::YouTrack => IconName::Server,
                IssueOrigin::Jira => IconName::Globe,
            };
            icon_badge(glyph, source_name(source), BadgeTone::Neutral).into_any_element()
        }
        None => muted_text(copy::ISSUES_SOURCE_UNKNOWN).into_any_element(),
    };
    cell(theme::ISSUE_SOURCE_WIDTH_PX).child(content)
}

pub fn issue_icon(issue: &TrackerIssuePreview, index: usize) -> gpui::Stateful<Div> {
    let palette = theme::palette();
    let name = field(&issue.issue_type);
    let (glyph, color) = match name.to_ascii_lowercase().as_str() {
        "bug" | "defect" => (IconName::Bug, palette.danger),
        "task" => (IconName::SquareCheck, palette.blue),
        "story" | "user story" => (IconName::Bookmark, palette.success),
        "epic" => (IconName::Zap, palette.accent),
        "subtask" | "sub-task" => (IconName::ListTree, palette.teal),
        _ => (IconName::CircleDot, palette.text_muted),
    };
    div().id(("triage-type", index)).child(icon(glyph, color)).hint(name.to_owned())
}

fn priority_icon(issue: &TrackerIssuePreview, index: usize) -> gpui::Stateful<Div> {
    let palette = theme::palette();
    let name = field(&issue.priority);
    let (glyph, color) = match name.to_ascii_lowercase().as_str() {
        "highest" | "blocker" | "critical" => (IconName::ChevronsUp, palette.danger),
        "high" | "major" => (IconName::ChevronUp, palette.danger),
        "medium" | "normal" => (IconName::Equal, palette.warning),
        "low" | "minor" => (IconName::ChevronDown, palette.blue),
        "lowest" | "trivial" => (IconName::ChevronsDown, palette.blue),
        _ => (IconName::Minus, palette.text_muted),
    };
    div().id(("triage-priority", index)).child(icon(glyph, color)).hint(name.to_owned())
}

fn assignee_icon(issue: &TrackerIssuePreview, index: usize) -> gpui::Stateful<Div> {
    let cell = div().id(issue_action_id(index, ISSUE_ASSIGNEE_SLUG)).w(px(theme::ISSUE_AVATAR_PX));
    if let Some(person) = issue.assignees.first() {
        let name = assignee_label(person);
        let hint = match issue.more_assignees {
            true => copy::and_more_not_shown(name),
            false => name.to_owned(),
        };
        cell.child(avatar(initials(name), theme::ISSUE_AVATAR_PX)).hint(hint)
    } else {
        cell.child(icon(IconName::UserRound, theme::palette().text_muted))
            .hint(copy::ISSUE_UNASSIGNED)
    }
}

pub fn issue_cells(
    index: usize,
    issue: &TrackerIssuePreview,
    reviewed: Option<bool>,
    pending: bool,
    state: Div,
    tags: Option<Div>,
) -> Div {
    leading_columns()
        .child(cell(theme::ICON_MD_PX).children(reviewed.map(|done| {
            if done {
                icon(IconName::CheckCheck, theme::palette().success)
            } else {
                icon(IconName::RefreshCw, theme::palette().warning)
            }
        })))
        .when(pending, |row| row.child(icon(IconName::Clock, theme::palette().warning)))
        .child(issue_icon(issue, index))
        .child(
            cell(theme::ISSUE_ID_WIDTH_PX)
                .font_family(theme::MONO_FONT_FAMILY)
                .child(SharedString::from(issue.issue_id.clone())),
        )
        .child(title_cell(&issue.summary, tags))
        .child(cell(theme::ISSUE_STATE_WIDTH_PX).child(state))
        .child(
            cell(theme::sized(theme::CONTROL_H_PX))
                .child(muted_text(story_points(issue).to_owned())),
        )
        .child(cell(theme::sized(theme::CONTROL_H_PX)).child(priority_icon(issue, index)))
        .child(cell(theme::ISSUE_ASSIGNEE_WIDTH_PX).child(assignee_icon(issue, index)))
}

pub fn issue_row(
    index: usize,
    issue: &TrackerIssuePreview,
    source: Option<IssueOrigin>,
    style: &IssueRowStyle,
    status_options: Option<StatusOptions>,
    on_action: &ActionHandler<IssuesAction>,
    on_menu: &IssueMenu,
) -> Div {
    let updated = issue.updated_at_millis.map(|millis| millis / MILLIS_PER_SECOND);
    let updated_label = match updated {
        Some(seconds) => relative_short(seconds, style.now),
        None => symbols::ISSUE_NO_UPDATED.to_owned(),
    };
    let updated_cell = cell(theme::ISSUE_UPDATED_WIDTH_PX)
        .id(issue_action_id(index, ISSUE_UPDATED_SLUG))
        .child(muted_text(updated_label));
    let updated_cell = match issue.updated_at_millis.and_then(absolute_label) {
        Some(absolute) => updated_cell.hint(absolute).into_any_element(),
        None => updated_cell.into_any_element(),
    };
    let menu = Rc::clone(on_menu);
    let state = status_dropdown(index, issue, status_options, on_action);
    let tags = tag_pills(index, issue, style.tags_open, on_action);
    let select = pressable(
        issue_cells(index, issue, style.reviewed, false, state, tags)
            .children(style.show_source.then(|| source_cell(source)))
            .child(updated_cell),
        issue_action_id(index, copy::DEPENDENCY_DETAILS),
        press(action_click(on_action, IssuesAction::SelectIssue(index))),
    )
    .flex_1()
    .min_w_0();
    let revealed = style.revealed;
    columns()
        .group(ROW_GROUP)
        .debug_selector(move || issue_row_id(index))
        .type_primary()
        .child(select)
        .child(hover_reveal(
            issue_action_id(index, ISSUE_ACTIONS_SLUG),
            cell(theme::ISSUE_ACTIONS_WIDTH_PX)
                .flex()
                .items_center()
                .child(icon_button(
                    issue_action_id(index, copy::ISSUE_OPEN.as_str()),
                    IconName::ExternalLink,
                    copy::ISSUE_OPEN.as_str(),
                    IconButtonKind::Compact,
                    press(action_click(on_action, IssuesAction::OpenIssue(index))),
                ))
                .child(icon_button(
                    issue_action_id(index, copy::ISSUE_START_WORK.as_str()),
                    IconName::GitBranch,
                    copy::ISSUE_START_WORK.as_str(),
                    IconButtonKind::Compact,
                    press(action_click(on_action, IssuesAction::StartWork(index))),
                ))
                .child(icon_button(
                    issue_action_id(index, ISSUE_MENU_SLUG),
                    IconName::Ellipsis,
                    copy::ISSUE_MORE_ACTIONS.as_str(),
                    IconButtonKind::Compact,
                    press(move |event, _, cx| menu(index, event.position(), cx)),
                )),
            ROW_GROUP,
            revealed,
        ))
}
