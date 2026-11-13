use gpui::prelude::*;
use gpui::{Div, Stateful, div, px, rgb};
use shared_types::{ChangelogEntry, ChangelogReport};

use crate::atoms::{
    ActionHandler, IconName, action_button, action_click, muted_text, section_title, text_action,
    toggle,
};
use crate::copy;
use crate::element_ids::{
    RELEASE_BUILD_ID, RELEASE_CLOSE_ID, RELEASE_COPY_ID, RELEASE_EMPTY_SELECTOR, RELEASE_EXPORT_ID,
    RELEASE_NO_TAGS_SELECTOR, RELEASE_PANEL_SELECTOR, RELEASE_SLUG_BREAKING, RELEASE_SLUG_GROUP,
    release_key_id, release_pick_id,
};
use crate::model::{RELEASE_MINIMUM_TAGS, ReleaseAction, ReleaseEnd, ReleaseModel};
use crate::molecules::{icon_empty_state, option_row};
use crate::theme;

pub type ReleaseHandler = ActionHandler<ReleaseAction>;

fn tag_picker(
    model: &ReleaseModel,
    end: ReleaseEnd,
    title: &'static str,
    tags: &[String],
    on_action: &ReleaseHandler,
) -> Div {
    div().flex().flex_col().gap_1().child(section_title(title)).children(
        tags.iter().enumerate().map(|(index, tag)| {
            option_row(
                tag.clone(),
                toggle(
                    release_pick_id(end.slug(), index),
                    model.selected(end) == Some(tag.as_str()),
                    true,
                    action_click(on_action, ReleaseAction::Pick(end, tag.clone())),
                ),
            )
        }),
    )
}

fn entry_row(
    section_slug: &'static str,
    entry: &ChangelogEntry,
    on_action: &ReleaseHandler,
) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(muted_text(entry.subject.clone()))
        .children(entry.ticket_keys.iter().map(|key| {
            text_action(
                release_key_id(section_slug, &entry.oid, key),
                key.clone(),
                true,
                action_click(on_action, ReleaseAction::OpenKey(key.clone())),
            )
        }))
}

fn report_sections(report: &ChangelogReport, on_action: &ReleaseHandler) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .children(report.groups.is_empty().then(|| {
            icon_empty_state(IconName::Clock, copy::RELEASE_EMPTY, RELEASE_EMPTY_SELECTOR)
        }))
        .children((!report.breaking_changes.is_empty()).then(|| {
            div().flex().flex_col().child(section_title(copy::RELEASE_BREAKING)).children(
                report
                    .breaking_changes
                    .iter()
                    .map(|entry| entry_row(RELEASE_SLUG_BREAKING, entry, on_action)),
            )
        }))
        .children(report.groups.iter().map(|group| {
            div()
                .flex()
                .flex_col()
                .child(section_title(copy::release_group_title(
                    &group.kind,
                    group.scope.as_deref(),
                )))
                .children(
                    group
                        .commits
                        .iter()
                        .map(|entry| entry_row(RELEASE_SLUG_GROUP, entry, on_action)),
                )
        }))
        .child(
            div()
                .flex()
                .gap_2()
                .child(action_button(
                    RELEASE_COPY_ID,
                    copy::RELEASE_COPY,
                    true,
                    action_click(on_action, ReleaseAction::Copy),
                ))
                .child(action_button(
                    RELEASE_EXPORT_ID,
                    copy::RELEASE_EXPORT,
                    true,
                    action_click(on_action, ReleaseAction::Export),
                )),
        )
}

pub fn release_panel(model: &ReleaseModel, on_action: &ReleaseHandler) -> Stateful<Div> {
    let range = model.tags().filter(|tags| tags.len() >= RELEASE_MINIMUM_TAGS);
    div()
        .id(RELEASE_PANEL_SELECTOR)
        .debug_selector(|| RELEASE_PANEL_SELECTOR.to_owned())
        .flex()
        .flex_col()
        .gap_2()
        .px(px(theme::PANEL_PADDING_X_PX))
        .py_2()
        .border_b_1()
        .border_color(rgb(theme::palette().border))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(section_title(copy::RELEASE_TITLE))
                .child(text_action(
                    RELEASE_CLOSE_ID,
                    copy::RELEASE_CLOSE,
                    true,
                    action_click(on_action, ReleaseAction::Close),
                )),
        )
        .children(model.tags().filter(|tags| tags.len() < RELEASE_MINIMUM_TAGS).map(|_| {
            icon_empty_state(
                IconName::TriangleAlert,
                copy::RELEASE_NO_TAGS,
                RELEASE_NO_TAGS_SELECTOR,
            )
        }))
        .children(
            range.map(|tags| {
                tag_picker(model, ReleaseEnd::From, copy::RELEASE_FROM, tags, on_action)
            }),
        )
        .children(
            range.map(|tags| tag_picker(model, ReleaseEnd::To, copy::RELEASE_TO, tags, on_action)),
        )
        .child(action_button(
            RELEASE_BUILD_ID,
            copy::RELEASE_BUILD,
            range.is_some() && !model.building(),
            action_click(on_action, ReleaseAction::Build),
        ))
        .children(model.report().map(|report| report_sections(report, on_action)))
}
