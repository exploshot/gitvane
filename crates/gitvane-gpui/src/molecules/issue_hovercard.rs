use crate::molecules::content_layout as layout;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, SharedString, div, px, rgb};

use crate::atoms::{
    BadgeTone, ClickHandler, avatar, badge, muted_text, section_title, skeleton_line, status_dot,
};
use crate::copy::{self, TRIAGE_PARTIAL, TRIAGE_SUBTASKS};
use crate::element_ids::{
    ISSUE_CARD_OPEN_ID, ISSUE_CARD_SECTIONS_SELECTOR, ISSUE_CARD_SELECTOR,
    ISSUE_RICH_CONTENT_SELECTOR, issue_source_row_id,
};
use crate::model::{
    CardTarget, CardValue, CardView, initials, times::absolute_label, triage::story_points,
};
use crate::molecules::{hovercard_frame, hovercard_header, menu_row, state_pill};
use crate::theme;
use gpui_base::{h_flex, v_flex};
use shared_types::TrackerIssuePreview;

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
        .debug_selector(|| value.text.clone())
        .children(
            value.avatar.as_ref().map(|login| avatar(initials(login), theme::ISSUE_AVATAR_PX)),
        )
        .children(value.color.map(status_dot))
        .child(text)
        .children(value.tag.as_ref().map(|tag| {
            div().flex_none().child(
                badge(SharedString::from(tag.clone()), BadgeTone::Neutral)
                    .debug_selector(|| tag.clone()),
            )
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

pub fn issue_detail_content(
    issue: &TrackerIssuePreview,
    mut markdown: impl FnMut(SharedString, SharedString) -> gpui::AnyElement,
    attachments: Option<Div>,
    pull_requests: Option<Div>,
    development: Div,
    mut section: impl FnMut(&'static str, Div) -> Div,
) -> Div {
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
    let comments = details
        .and_then(|details| details.comments.as_ref())
        .filter(|comments| !comments.is_empty());
    let sections = [
        (
            copy::TRIAGE_DESCRIPTION,
            description.map(|text| {
                div().child(markdown("triage-description".into(), text.clone().into()))
            }),
        ),
        (copy::TRIAGE_FILES, attachments),
        (
            copy::TRIAGE_SUBTASKS,
            issue.subtask_progress.as_ref().filter(|count| count.total > 0).map(|count| {
                property(copy::TRIAGE_SUBTASKS, format!("{} / {}", count.resolved, count.total))
            }),
        ),
        (
            copy::TRIAGE_LINKS,
            (!issue.linked_issues.is_empty()).then(|| {
                layout::column(layout::COMPACT).children(
                    issue.linked_issues.iter().map(|link| value_row(&CardValue::from(link))),
                )
            }),
        ),
        (copy::ISSUE_LINKED_PULL_REQUESTS, pull_requests),
        (
            copy::ISSUE_LINKED_PULL_REQUESTS,
            details.and_then(|details| details.linked_pull_requests.as_ref()).map(|links| {
                layout::column(layout::COMPACT).children(
                    links.iter().map(|link| muted_text(format!("{} {}", link.id, link.title))),
                )
            }),
        ),
        (
            copy::TRIAGE_PARTIAL,
            details.filter(|details| details.partial).map(|_| muted_text(copy::TRIAGE_PARTIAL)),
        ),
        (
            copy::TRIAGE_COMMENTS,
            comments.map(|comments| {
                layout::column(layout::LOOSE).children(comments.iter().enumerate().map(
                    |(i, comment)| {
                        layout::column(layout::COMPACT)
                            .child(
                                layout::wrap(layout::NORMAL)
                                    .items_center()
                                    .children(comment.author.clone().map(section_title))
                                    .children(
                                        absolute_label(comment.created_at_millis).map(muted_text),
                                    ),
                            )
                            .child(markdown(
                                format!("triage-comment-{i}").into(),
                                comment.body.clone().into(),
                            ))
                    },
                ))
            }),
        ),
        (copy::TRIAGE_DETAILS, Some(fields)),
        (
            copy::TRIAGE_MORE,
            jira.filter(|data| !data.more_fields.is_empty()).map(|data| {
                layout::column(layout::NORMAL).children(
                    data.more_fields.iter().map(|(kind, value)| {
                        property(copy::jira_field_label(*kind), value.clone())
                    }),
                )
            }),
        ),
        (copy::JIRA_DEVELOPMENT, Some(development)),
    ];
    let header = layout::column(layout::NORMAL)
        .debug_selector(|| ISSUE_RICH_CONTENT_SELECTOR.to_owned())
        .px_3()
        .py_2()
        .child(div().text_lg().font_weight(gpui::FontWeight::SEMIBOLD).child(issue.summary.clone()))
        .child(
            layout::wrap(layout::NORMAL)
                .items_center()
                .child(state_pill(issue))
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
        );
    sections.into_iter().fold(header, |pane, (key, body)| {
        pane.children(body.map(|body| match key {
            TRIAGE_SUBTASKS | TRIAGE_PARTIAL => body.debug_selector(move || key.to_owned()),
            _ => section(key, body),
        }))
    })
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
