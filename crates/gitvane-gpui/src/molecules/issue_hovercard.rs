use gpui::prelude::*;
use gpui::{Div, SharedString, div, px, rgb};
use shared_types::{TrackerAssignee, TrackerField, TrackerIssuePreview};

use super::commit_hovercard::field;
use super::issue_row::issue_initials;
use crate::atoms::{BadgeTone, HoverHandler, avatar, badge, status_dot};
use crate::copy;
use crate::element_ids::ISSUE_CARD_SELECTOR;
use crate::model::IssueView;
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
        .child(avatar(issue_initials(&user.login), theme::ISSUE_AVATAR_PX))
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
                .map(|value| field(copy::ISSUE_FIELD_PRIORITY).child(tracker_field(value))),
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

pub fn issue_hovercard(
    view: &IssueView,
    issue: &TrackerIssuePreview,
    on_hover: HoverHandler,
) -> impl IntoElement {
    let palette = theme::palette();
    let header = hovercard_header().child(format!(
        "{}{}{}",
        view.id,
        copy::ISSUE_DETAIL_SEPARATOR,
        view.summary
    ));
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
            .child(issue_fields(issue)),
    )
}
