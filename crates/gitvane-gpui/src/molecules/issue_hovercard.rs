use crate::molecules::content_layout as layout;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{AnyElement, App, Div, SharedString, div, px, rgb};

use crate::atoms::{
    ActionHandler, BadgeTone, ClickHandler, action_click, avatar, badge, muted_text, press,
    pressable, section_title, skeleton_block, skeleton_line, status_dot, text_action,
};
use crate::copy::{self, TRIAGE_PARTIAL, TRIAGE_SUBTASKS};
use crate::element_ids::{
    ISSUE_CARD_OPEN_ID, ISSUE_CARD_SECTIONS_SELECTOR, ISSUE_CARD_SELECTOR,
    ISSUE_RICH_CONTENT_SELECTOR, issue_source_row_id,
};
use crate::model::{
    CardTarget, CardValue, CardView, CommentOrder, IssuesAction, initials, is_parent_for_relation,
    is_subtask_of_relation, triage::story_points,
};
use crate::molecules::{
    CommentCard, CommentFold, CommentTime, comment_card, hovercard_frame, hovercard_header,
    menu_row,
};
use crate::theme;
use gpui_base::{h_flex, v_flex};
use shared_types::{IssueRelation, TrackerIssuePreview, TrackerLinkedIssue};

pub type LinkedIssueOpen = Rc<dyn Fn(&str, &mut App)>;

fn value_row(value: &CardValue) -> Div {
    let palette = theme::palette();
    let text = if value.chip {
        badge(SharedString::from(value.text.clone()), BadgeTone::Neutral)
            .text_color(rgb(palette.text_secondary))
            .into_any_element()
    } else {
        layout::flexible().truncate().child(value.text.clone()).into_any_element()
    };
    layout::inline(layout::COMPACT)
        .min_w_0()
        .children(
            value.avatar.as_ref().map(|login| avatar(initials(login), theme::ISSUE_AVATAR_PX)),
        )
        .children(value.color.map(status_dot))
        .child(text)
        .children(value.tag.as_ref().map(|tag| {
            div().flex_none().child(badge(SharedString::from(tag.clone()), BadgeTone::Neutral))
        }))
}

fn list_field(label: &'static str, items: &[CardValue]) -> Div {
    let body = layout::row(layout::COMPACT).children(items.iter().map(value_row));
    let body = if items.iter().all(|item| item.chip) { body.flex_wrap() } else { body.flex_col() };
    v_flex().child(muted_text(label)).child(body)
}

pub fn card_sections(card: &CardView) -> Div {
    layout::column(px(theme::SPACE_12_PX))
        .debug_selector(|| ISSUE_CARD_SECTIONS_SELECTOR.to_owned())
        .children(
            card.sections
                .iter()
                .filter(|(_, lines)| !lines.is_empty())
                .map(|(label, lines)| list_field(label, lines)),
        )
}

pub type SourcePick = Rc<dyn Fn(usize, &mut App)>;

pub struct SourcePicker {
    pub items: Vec<(String, bool)>,
    pub on_pick: SourcePick,
}

fn source_picker(picker: &SourcePicker) -> Div {
    v_flex().children(picker.items.iter().enumerate().map(|(index, (label, chosen))| {
        let on_pick = Rc::clone(&picker.on_pick);
        let shown = if *chosen { copy::issue_source_chosen(label) } else { label.clone() };
        menu_row(
            SharedString::from(issue_source_row_id(index)),
            shown,
            false,
            Some(Box::new(move |_, _, cx| on_pick(index, cx))),
        )
    }))
}

pub fn issue_hovercard(
    card: &CardView,
    sources: Option<&SourcePicker>,
    on_open: ClickHandler,
) -> impl IntoElement + use<> {
    let palette = theme::palette();
    let open_label = match &card.target {
        CardTarget::Issue
        | CardTarget::PullRequest(_)
        | CardTarget::Reference(_)
        | CardTarget::Commit { .. } => copy::ISSUE_OPEN,
        CardTarget::Link(_) => copy::REPO_PR_OPEN_BROWSER,
    };
    hovercard_frame(
        ISSUE_CARD_SELECTOR,
        hovercard_header().child(card.heading.clone()),
        v_flex()
            .children(card.description.as_ref().map(|text| {
                div()
                    .max_h(px(theme::COMMIT_CARD_BODY_MAX_HEIGHT_PX))
                    .overflow_hidden()
                    .text_color(rgb(palette.text_secondary))
                    .child(text.clone())
            }))
            .children((!card.badges.is_empty()).then(|| {
                layout::wrap(layout::COMPACT)
                    .children(card.badges.iter().map(|(label, tone)| badge(*label, *tone)))
            }))
            .children(sources.map(source_picker))
            .child(card_sections(card)),
        [(ISSUE_CARD_OPEN_ID, open_label, Some(on_open))],
        None,
    )
}

pub fn issue_hovercard_loading() -> impl IntoElement + use<> {
    hovercard_frame(
        ISSUE_CARD_SELECTOR,
        hovercard_header().child(copy::ISSUE_PILL_JOB),
        v_flex()
            .child(skeleton_line(theme::ISSUE_CARD_SKELETON_LONG))
            .child(skeleton_line(theme::ISSUE_CARD_SKELETON_SHORT)),
        [],
        None,
    )
}

fn property(label: &'static str, value: impl Into<SharedString>) -> Div {
    let value: SharedString = value.into();
    let selector = format!("{label}:{value}");
    h_flex()
        .debug_selector(move || selector.clone())
        .items_start()
        .gap_2()
        .child(muted_text(label).w(gpui::relative(theme::ISSUE_PROPERTY_LABEL_FRACTION)))
        .child(div().min_w_0().flex_1().child(value))
}

fn progress_bar(resolved: u32, total: u32) -> Div {
    let ratio = if total == 0 { 0.0 } else { resolved as f32 / total as f32 };
    let palette = theme::palette();
    div()
        .w_full()
        .h(px(theme::DETAIL_PROGRESS_BAR_PX))
        .rounded_full()
        .bg(rgb(palette.border))
        .child(div().h_full().rounded_full().bg(rgb(palette.success)).w(gpui::relative(ratio)))
}

fn pull_request_relation_row(
    id: impl Into<gpui::ElementId>,
    link: &IssueRelation,
    on_pull_request: Option<&LinkedIssueOpen>,
) -> AnyElement {
    let label = copy::issue_linked_line(&link.relationship, &link.id, &link.title);
    let row =
        layout::inline(layout::COMPACT).min_w_0().child(layout::flexible().truncate().child(label));
    match on_pull_request {
        Some(on_pull_request) => {
            let key = link.id.clone();
            let on_pull_request = Rc::clone(on_pull_request);
            pressable(row, id, press(move |_, _, cx| on_pull_request(&key, cx))).into_any_element()
        }
        None => row.into_any_element(),
    }
}

fn linked_issue_row(
    id: impl Into<gpui::ElementId>,
    link: &TrackerLinkedIssue,
    on_issue: Option<&LinkedIssueOpen>,
) -> AnyElement {
    let label = copy::issue_linked_line(&link.link_type, &link.issue_id, &link.summary);
    let row = layout::inline(layout::COMPACT)
        .min_w_0()
        .child(layout::flexible().truncate().child(label))
        .children(
            link.state
                .as_ref()
                .map(|state| badge(SharedString::from(state.name.clone()), BadgeTone::Neutral)),
        );
    match on_issue {
        Some(on_issue) => {
            let key = link.issue_id.clone();
            let on_issue = Rc::clone(on_issue);
            pressable(row, id, press(move |_, _, cx| on_issue(&key, cx))).into_any_element()
        }
        None => row.into_any_element(),
    }
}

fn subtasks_section(
    issue: &TrackerIssuePreview,
    on_issue: Option<&LinkedIssueOpen>,
    show_all: bool,
    on_action: &ActionHandler<IssuesAction>,
) -> Option<Div> {
    let rows: Vec<&TrackerLinkedIssue> =
        issue.linked_issues.iter().filter(|link| is_parent_for_relation(&link.link_type)).collect();
    if rows.is_empty() {
        return None;
    }
    let progress = issue.subtask_progress.as_ref().filter(|count| count.total > 0)?;
    let visible =
        if show_all { rows.len() } else { rows.len().min(theme::DETAIL_SUBTASKS_VISIBLE_ROWS) };
    let mut block = layout::column(layout::COMPACT)
        .debug_selector(|| TRIAGE_SUBTASKS.to_owned())
        .child(section_title(TRIAGE_SUBTASKS))
        .child(muted_text(copy::issue_subtasks_progress(progress.resolved, progress.total)))
        .child(progress_bar(progress.resolved, progress.total));
    for (index, link) in rows.iter().take(visible).enumerate() {
        block = block.child(linked_issue_row(("subtask-row", index), link, on_issue));
    }
    if rows.len() > visible {
        block = block.child(text_action(
            "subtasks-show-all",
            copy::show_all(rows.len()),
            press(action_click(on_action, IssuesAction::ToggleSubtasksAll)),
        ));
    }
    Some(block)
}

struct RelationRow<'a> {
    key: &'a str,
    label: String,
    state: Option<&'a str>,
    resolved: bool,
}

fn relation_row_element(
    id: impl Into<gpui::ElementId>,
    row: &RelationRow<'_>,
    on_issue: Option<&LinkedIssueOpen>,
) -> AnyElement {
    let display = layout::inline(layout::COMPACT)
        .min_w_0()
        .child(layout::flexible().truncate().child(row.label.clone()))
        .children(
            row.state.map(|state| badge(SharedString::from(state.to_owned()), BadgeTone::Neutral)),
        );
    match on_issue {
        Some(on_issue) => {
            let key = row.key.to_owned();
            let on_issue = Rc::clone(on_issue);
            pressable(display, id, press(move |_, _, cx| on_issue(&key, cx))).into_any_element()
        }
        None => display.into_any_element(),
    }
}

fn relation_groups(issue: &TrackerIssuePreview) -> BTreeMap<String, Vec<RelationRow<'_>>> {
    let mut groups: BTreeMap<String, Vec<RelationRow<'_>>> = BTreeMap::new();
    for link in issue.linked_issues.iter().filter(|link| {
        !is_parent_for_relation(&link.link_type) && !is_subtask_of_relation(&link.link_type)
    }) {
        groups.entry(link.link_type.clone()).or_default().push(RelationRow {
            key: link.issue_id.as_str(),
            label: copy::issue_linked_item(&link.issue_id, &link.summary),
            state: link.state.as_ref().map(|field| field.name.as_str()),
            resolved: link.resolved_at_millis.is_some(),
        });
    }
    let relations =
        issue.details.as_ref().and_then(|details| details.linked_issues.as_deref()).into_iter();
    for link in relations.flatten() {
        groups.entry(link.relationship.clone()).or_default().push(RelationRow {
            key: link.id.as_str(),
            label: copy::issue_linked_item(&link.id, &link.title),
            state: None,
            resolved: false,
        });
    }
    groups
}

fn linked_issues_section(
    issue: &TrackerIssuePreview,
    on_issue: Option<&LinkedIssueOpen>,
    resolved_expanded: &BTreeSet<usize>,
    on_action: &ActionHandler<IssuesAction>,
) -> Option<Div> {
    let groups = relation_groups(issue);
    if groups.is_empty() {
        return None;
    }
    let mut block = layout::column(layout::NORMAL);
    for (group_index, (relation, rows)) in groups.into_iter().enumerate() {
        let (active, resolved): (Vec<_>, Vec<_>) = rows.into_iter().partition(|row| !row.resolved);
        let expanded = resolved_expanded.contains(&group_index);
        let group_id = format!("linked-group-{group_index}");
        let mut group = layout::column(layout::COMPACT).child(section_title(relation));
        for (index, row) in active.iter().enumerate() {
            group = group.child(relation_row_element(
                (SharedString::from(format!("{group_id}-row")), index),
                row,
                on_issue,
            ));
        }
        if !resolved.is_empty() {
            if expanded {
                for (index, row) in resolved.iter().enumerate() {
                    group = group.child(relation_row_element(
                        (SharedString::from(format!("{group_id}-resolved-row")), index),
                        row,
                        on_issue,
                    ));
                }
            }
            let label = if expanded {
                copy::SHOW_FEWER.to_owned()
            } else {
                copy::issue_linked_folded(resolved.len(), copy::ISSUE_LINKED_RESOLVED)
            };
            group = group.child(text_action(
                SharedString::from(format!("{group_id}-toggle")),
                label,
                press(action_click(on_action, IssuesAction::ToggleLinkedResolved(group_index))),
            ));
        }
        block = block.child(group);
    }
    Some(block)
}

fn comments_section(
    issue: &TrackerIssuePreview,
    now: i64,
    order: CommentOrder,
    expanded: &BTreeSet<usize>,
    markdown: &mut impl FnMut(SharedString, SharedString) -> AnyElement,
    on_action: &ActionHandler<IssuesAction>,
) -> Option<Div> {
    let comments = issue
        .details
        .as_ref()
        .and_then(|details| details.comments.as_ref())
        .filter(|comments| !comments.is_empty())?;
    let mut ordered: Vec<(usize, &shared_types::IssueComment)> =
        comments.iter().enumerate().collect();
    if order == CommentOrder::Newest {
        ordered.reverse();
    }
    let mut block = layout::column(layout::LOOSE).child(text_action(
        "comment-order",
        order.label(),
        press(action_click(on_action, IssuesAction::ToggleCommentOrder)),
    ));
    for (index, comment) in ordered {
        let long = comment.body.chars().count() > theme::COMMENT_LONG_CHARS_THRESHOLD;
        let folded = long && !expanded.contains(&index);
        let author = match comment.author.as_deref() {
            Some(name) => name,
            None => copy::ISSUE_COMMENT_NO_AUTHOR,
        };
        let body = markdown(format!("detail-comment-{index}").into(), comment.body.clone().into());
        block = block.child(comment_card(CommentCard {
            id: ("issue-comment", index).into(),
            author: SharedString::from(author.to_owned()),
            time: Some(CommentTime::Millis { created_at_millis: comment.created_at_millis, now }),
            body,
            fold: Some(CommentFold {
                long,
                folded,
                on_toggle: Box::new(action_click(on_action, IssuesAction::ToggleComment(index))),
            }),
        }));
    }
    Some(block)
}

pub struct IssueDetailSections {
    pub read: Div,
    pub side: Div,
}

impl IssueDetailSections {
    pub fn stacked(self) -> Div {
        layout::column(layout::NORMAL).child(self.side).child(self.read)
    }
}

pub fn compact_issue_summary(issue: &TrackerIssuePreview) -> Div {
    let people =
        issue.assignees.iter().map(crate::model::assignee_label).collect::<Vec<_>>().join(", ");
    layout::column(layout::NORMAL)
        .child(property(
            copy::ISSUES_COLUMN_ASSIGNEE,
            if people.is_empty() { copy::ISSUE_UNASSIGNED.to_owned() } else { people },
        ))
        .child(property(
            copy::ISSUES_COLUMN_PRIORITY,
            crate::model::triage::field(&issue.priority).to_owned(),
        ))
        .children(
            issue
                .details
                .as_ref()
                .and_then(|details| details.description.as_ref())
                .or(issue.description_excerpt.as_ref())
                .map(|text| muted_text(text.clone())),
        )
}

pub struct IssueDetailProps<'a> {
    pub issue: &'a TrackerIssuePreview,
    pub now: i64,
    pub attachments: Option<Div>,
    pub pull_requests: Option<Div>,
    pub development: Div,
    pub on_issue: Option<&'a LinkedIssueOpen>,
    pub on_pull_request: Option<&'a LinkedIssueOpen>,
    pub comment_order: CommentOrder,
    pub comment_expanded: &'a BTreeSet<usize>,
    pub subtasks_show_all: bool,
    pub linked_resolved_expanded: &'a BTreeSet<usize>,
    pub description_loading: bool,
}

pub fn issue_detail_content(
    props: IssueDetailProps,
    mut markdown: impl FnMut(SharedString, SharedString) -> AnyElement,
    mut section: impl FnMut(&'static str, Div) -> Div,
    on_action: &ActionHandler<IssuesAction>,
) -> IssueDetailSections {
    let IssueDetailProps {
        issue,
        now,
        attachments,
        pull_requests,
        development,
        on_issue,
        on_pull_request,
        comment_order,
        comment_expanded,
        subtasks_show_all,
        linked_resolved_expanded,
        description_loading,
    } = props;
    let details = issue.details.as_ref();
    let jira = details.and_then(|details| details.jira.as_ref());
    let people =
        issue.assignees.iter().map(crate::model::assignee_label).collect::<Vec<_>>().join(", ");
    let mut fields = layout::column(layout::NORMAL).children(
        [
            (
                copy::ISSUES_COLUMN_ASSIGNEE,
                if people.is_empty() { copy::ISSUE_UNASSIGNED.to_owned() } else { people },
            ),
            (
                copy::ISSUE_FIELD_REPORTER,
                issue
                    .reporter
                    .as_ref()
                    .map_or(copy::ISSUE_NO_REPORTER, crate::model::assignee_label)
                    .to_owned(),
            ),
            (copy::ISSUES_COLUMN_PRIORITY, crate::model::triage::field(&issue.priority).to_owned()),
            (copy::TRIAGE_POINTS, story_points(issue).to_owned()),
        ]
        .into_iter()
        .map(|(label, value)| property(label, value)),
    );
    if !issue.labels.is_empty() {
        fields = fields.child(property(copy::ISSUE_LABELS, issue.labels.join(", ")));
    }
    let description = details
        .and_then(|details| details.description.as_ref())
        .or(issue.description_excerpt.as_ref());
    let merged_pull_requests =
        match (pull_requests, details.and_then(|details| details.linked_pull_requests.as_ref())) {
            (None, None) => None,
            (prs, relations) => Some(layout::column(layout::COMPACT).children(prs).children(
                relations.into_iter().flatten().enumerate().map(|(index, link)| {
                    pull_request_relation_row(("issue-pr", index), link, on_pull_request)
                }),
            )),
        };
    let description_section = match description {
        Some(text) => Some(section(
            copy::TRIAGE_DESCRIPTION,
            div().child(markdown("detail-description".into(), text.clone().into())),
        )),
        None if description_loading => Some(section(
            copy::TRIAGE_DESCRIPTION,
            skeleton_block(&[
                theme::ISSUE_CARD_SKELETON_LONG,
                theme::ISSUE_CARD_SKELETON_LONG,
                theme::ISSUE_CARD_SKELETON_SHORT,
            ]),
        )),
        None => None,
    };
    let read = layout::column(layout::NORMAL)
        .debug_selector(|| ISSUE_RICH_CONTENT_SELECTOR.to_owned())
        .children(description_section)
        .children(attachments.map(|body| section(copy::TRIAGE_FILES, body)))
        .children(
            comments_section(issue, now, comment_order, comment_expanded, &mut markdown, on_action)
                .map(|body| section(copy::TRIAGE_COMMENTS, body)),
        )
        .children(details.filter(|details| details.partial).map(|_| {
            muted_text(copy::TRIAGE_PARTIAL).debug_selector(|| TRIAGE_PARTIAL.to_owned())
        }));
    let side = layout::column(layout::NORMAL)
        .child(section(copy::TRIAGE_DETAILS, fields))
        .children(subtasks_section(issue, on_issue, subtasks_show_all, on_action))
        .children(
            linked_issues_section(issue, on_issue, linked_resolved_expanded, on_action)
                .map(|body| section(copy::ISSUE_LINKED_ISSUES, body)),
        )
        .children(merged_pull_requests.map(|body| section(copy::ISSUE_LINKED_PULL_REQUESTS, body)))
        .children({
            let more_fields: Vec<_> = match jira {
                Some(data) => data
                    .more_fields
                    .iter()
                    .filter(|(kind, _)| *kind != shared_types::JiraFieldKind::Parent)
                    .collect(),
                None => Vec::new(),
            };
            (!more_fields.is_empty()).then(|| {
                section(
                    copy::TRIAGE_MORE,
                    layout::column(layout::NORMAL).children(more_fields.into_iter().map(
                        |(kind, value)| property(copy::jira_field_label(*kind), value.clone()),
                    )),
                )
            })
        })
        .child(section(copy::JIRA_DEVELOPMENT, development));
    IssueDetailSections { read, side }
}
