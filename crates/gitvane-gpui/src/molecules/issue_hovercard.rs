use std::rc::Rc;

use gpui::prelude::*;
use gpui::{App, Div, SharedString, div, px, rgb};

use crate::atoms::{
    BadgeTone, ClickHandler, avatar, badge, muted_text, section_title, skeleton_line, status_dot,
};
use crate::copy;
use crate::description_images::DescriptionImages;
use crate::element_ids::{
    ISSUE_CARD_OPEN_ID, ISSUE_CARD_SELECTOR, ISSUE_DESCRIPTION_ID, issue_source_row_id,
};
use crate::model::{
    CardTarget, CardValue, CardView, IssueView, initials, times::absolute_label,
    triage::story_points,
};
use crate::molecules::{
    hovercard_frame, hovercard_header, inspector_field_row, menu_row, state_pill,
};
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
        div().flex_1().min_w_0().truncate().child(value.text.clone()).into_any_element()
    };
    div()
        .flex()
        .items_center()
        .gap_1()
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
    let body = div().flex().gap_1().children(items.iter().map(value_row));
    let body = if items.iter().all(|item| item.chip) { body.flex_wrap() } else { body.flex_col() };
    v_flex().child(muted_text(label)).child(body)
}

pub fn card_sections(card: &CardView) -> Div {
    v_flex().gap(px(theme::SPACE_12_PX)).children(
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
        CardTarget::Issue | CardTarget::PullRequest(_) => copy::ISSUE_OPEN,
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
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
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
    images: DescriptionImages,
    attachments: Option<Div>,
    pull_requests: Option<Div>,
    development: Div,
    mut section: impl FnMut(&'static str, Div) -> Div,
) -> Div {
    let details = issue.details.as_ref();
    let jira = details.and_then(|details| details.jira.as_ref());
    let mut card = CardView::tracker(&IssueView::previewed(issue), issue);
    card.sections.retain(|(label, _)| {
        ![copy::ISSUE_COMMENTS, copy::ISSUE_LINKED_PULL_REQUESTS, copy::ISSUE_BRANCHES]
            .contains(label)
    });
    let fields = card_sections(&card).child(inspector_field_row(
        copy::TRIAGE_POINTS,
        story_points(issue).to_owned(),
        None,
    ));
    let description = details
        .and_then(|details| details.description.as_ref())
        .or(issue.description_excerpt.as_ref());
    let comments = details
        .and_then(|details| details.comments.as_ref())
        .filter(|comments| !comments.is_empty());
    let sections = [
        (
            copy::TRIAGE_DESCRIPTION,
            description
                .map(|text| div().child(images.clone().wrap(ISSUE_DESCRIPTION_ID, text.clone()))),
        ),
        (copy::TRIAGE_FILES, attachments),
        (copy::ISSUE_LINKED_PULL_REQUESTS, pull_requests),
        (
            copy::ISSUE_LINKED_PULL_REQUESTS,
            details.and_then(|details| details.linked_pull_requests.as_ref()).map(|links| {
                v_flex().gap_1().children(
                    links.iter().map(|link| muted_text(format!("{} {}", link.id, link.title))),
                )
            }),
        ),
        (
            copy::TRIAGE_COMMENTS,
            comments.map(|comments| {
                v_flex().gap_3().children(comments.iter().enumerate().map(|(i, comment)| {
                    v_flex()
                        .gap_1()
                        .child(
                            h_flex()
                                .flex_wrap()
                                .gap_2()
                                .children(comment.author.clone().map(section_title))
                                .children(
                                    absolute_label(comment.created_at_millis).map(muted_text),
                                ),
                        )
                        .child(
                            images
                                .clone()
                                .wrap(format!("triage-comment-{i}"), comment.body.clone()),
                        )
                }))
            }),
        ),
        (copy::TRIAGE_DETAILS, Some(fields)),
        (
            copy::TRIAGE_MORE,
            jira.filter(|data| !data.more_fields.is_empty()).map(|data| {
                v_flex().gap_2().children(data.more_fields.iter().map(|(kind, value)| {
                    inspector_field_row(copy::jira_field_label(*kind), value.clone(), None)
                }))
            }),
        ),
        (copy::JIRA_DEVELOPMENT, Some(development)),
    ];
    let header = v_flex()
        .gap_2()
        .px_3()
        .py_2()
        .child(div().text_lg().font_weight(gpui::FontWeight::SEMIBOLD).child(issue.summary.clone()))
        .child(
            h_flex().flex_wrap().gap_2().child(state_pill(issue)).children(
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
            details.filter(|details| details.partial).map(|_| muted_text(copy::TRIAGE_PARTIAL)),
        )
        .children(issue.subtask_progress.as_ref().filter(|progress| progress.total > 0).map(
            |progress| {
                inspector_field_row(
                    copy::TRIAGE_SUBTASKS,
                    format!("{} / {}", progress.resolved, progress.total),
                    None,
                )
            },
        ));
    sections
        .into_iter()
        .fold(header, |pane, (label, body)| pane.children(body.map(|body| section(label, body))))
}
