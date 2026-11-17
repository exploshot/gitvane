use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};
use shared_types::{TrackerAssignee, TrackerField, TrackerIssuePreview};

use super::commit_hovercard::field;
use crate::atoms::{BadgeTone, HoverHandler, action_button, avatar, badge, muted_text, status_dot};
use crate::copy;
use crate::element_ids::{ISSUE_CARD_OPEN_ID, ISSUE_CARD_SELECTOR};
use crate::model::{IssueView, ProviderCardView, initials};
use crate::molecules::{hovercard_frame, hovercard_header};
use crate::theme;

fn field_value() -> Div {
    div().flex().items_center().gap_1()
}

fn colour_code(red: u8, green: u8, blue: u8) -> u32 {
    (u32::from(red) << 16) | (u32::from(green) << 8) | u32::from(blue)
}

fn tracker_field(value: &TrackerField) -> Div {
    field_value()
        .children(value.color.map(|c| status_dot(colour_code(c.red, c.green, c.blue))))
        .child(SharedString::from(value.name.clone()))
}

fn person(user: &TrackerAssignee) -> Div {
    field_value()
        .child(avatar(initials(&user.login), theme::ISSUE_AVATAR_PX))
        .child(SharedString::from(user.login.clone()))
}

pub fn issue_fields(issue: &TrackerIssuePreview) -> Div {
    let palette = theme::palette();
    div()
        .flex()
        .flex_col()
        .gap(px(theme::COMMIT_CARD_SECTION_GAP_PX))
        .child(
            field(copy::ISSUE_FIELD_PROJECT).child(SharedString::from(issue.project.name.clone())),
        )
        .children(
            issue
                .issue_type
                .as_ref()
                .map(|value| field(copy::ISSUE_FIELD_TYPE).child(tracker_field(value))),
        )
        .children(
            issue
                .state
                .as_ref()
                .map(|value| field(copy::ISSUE_FIELD_STATE).child(tracker_field(value))),
        )
        .children(
            issue
                .priority
                .as_ref()
                .map(|value| field(copy::ISSUES_COLUMN_PRIORITY).child(tracker_field(value))),
        )
        .children(
            issue
                .reporter
                .as_ref()
                .map(|user| field(copy::ISSUE_FIELD_REPORTER).child(person(user))),
        )
        .children((!issue.assignees.is_empty()).then(|| {
            field(copy::ISSUE_FIELD_ASSIGNEES)
                .child(div().flex().flex_col().gap_1().children(issue.assignees.iter().map(person)))
        }))
        .children((!issue.labels.is_empty()).then(|| {
            field(copy::ISSUE_LABELS).child(div().flex().flex_wrap().gap_1().children(
                issue.labels.iter().map(|label| {
                    badge(SharedString::from(label.clone()), BadgeTone::Neutral)
                        .text_color(rgb(palette.text_secondary))
                }),
            ))
        }))
}

pub fn list_field(label: &'static str, items: &[String], empty: &'static str) -> Div {
    let body = if items.is_empty() {
        muted_text(empty)
    } else {
        div().flex().flex_col().children(items.iter().map(|item| div().child(item.clone())))
    };
    div().flex().flex_col().child(muted_text(label)).child(body)
}

pub fn linked_field(issue: &TrackerIssuePreview) -> Div {
    let body = if issue.linked_issues.is_empty() {
        muted_text(copy::ISSUE_NO_LINKED_ISSUES)
    } else {
        div().flex().flex_col().gap_1().children(issue.linked_issues.iter().map(|linked| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .child(div().flex_none().child(muted_text(linked.link_type.clone())))
                .child(div().flex_none().child(linked.issue_id.clone()))
                .child(div().flex_1().min_w_0().truncate().child(linked.summary.clone()))
                .children(linked.state.as_ref().map(|state| {
                    div()
                        .flex_none()
                        .child(badge(SharedString::from(state.name.clone()), BadgeTone::Neutral))
                }))
        }))
    };
    div().flex().flex_col().child(muted_text(copy::ISSUE_LINKED_ISSUES)).child(body)
}

pub fn issue_hovercard(
    view: &IssueView,
    issue: &TrackerIssuePreview,
    on_hover: HoverHandler,
) -> impl IntoElement {
    let palette = theme::palette();
    let header =
        hovercard_header().child(format!("{}{}{}", view.id, copy::DETAIL_SEPARATOR, view.summary));
    let description = view.description.as_ref().map(|text| {
        div()
            .max_h(px(theme::COMMIT_CARD_BODY_MAX_HEIGHT_PX))
            .overflow_hidden()
            .text_color(rgb(palette.text_secondary))
            .child(text.clone())
    });
    hovercard_frame(ISSUE_CARD_SELECTOR, on_hover).child(header).child(
        div()
            .flex()
            .flex_col()
            .gap(px(theme::COMMIT_CARD_SECTION_GAP_PX))
            .p(px(theme::COMMIT_CARD_BODY_PADDING_PX))
            .children(description)
            .child(issue_fields(issue))
            .children(
                (!view.branches.is_empty()).then(|| {
                    list_field(copy::ISSUE_BRANCHES, &view.branches, copy::ISSUE_NO_BRANCHES)
                }),
            )
            .children((!issue.linked_issues.is_empty()).then(|| linked_field(issue))),
    )
}

pub fn provider_hovercard(
    key: &str,
    card: &ProviderCardView,
    on_hover: HoverHandler,
) -> impl IntoElement {
    let url = card.web_url.clone();
    let heading = match &card.title {
        Some(title) => copy::provider_card_link(key, title),
        None => key.to_owned(),
    };
    hovercard_frame(ISSUE_CARD_SELECTOR, on_hover).child(hovercard_header().child(heading)).child(
        div()
            .flex()
            .flex_col()
            .gap(px(theme::COMMIT_CARD_SECTION_GAP_PX))
            .p(px(theme::COMMIT_CARD_BODY_PADDING_PX))
            .children((!card.badges.is_empty()).then(|| {
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .children(card.badges.iter().map(|(label, tone)| badge(*label, *tone)))
            }))
            .children(
                card.sections
                    .iter()
                    .map(|(label, lines)| list_field(*label, lines, copy::ISSUE_CARD_NONE)),
            )
            .child(action_button(
                ISSUE_CARD_OPEN_ID,
                copy::PROVIDER_CARD_OPEN,
                true,
                move |_, _, cx| cx.open_url(&url),
            )),
    )
}
