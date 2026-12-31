use crate::molecules::content_layout as layout;
use gpui::prelude::*;
use gpui::{Div, Stateful};
use shared_types::{ChangelogEntry, ChangelogReport};
use texts::Caption;

use crate::atoms::{
    ActionHandler, ButtonKind, IconName, action_press, action_press_if, button, muted_text,
    section_title, text_action, toggle,
};
use crate::copy;
use crate::element_ids::{
    RELEASE_BUILD_ID, RELEASE_CLOSE_ID, RELEASE_COPY_ID, RELEASE_EMPTY_SELECTOR, RELEASE_EXPORT_ID,
    RELEASE_NO_TAGS_SELECTOR, RELEASE_PANEL_SELECTOR, RELEASE_SLUG_BREAKING, RELEASE_SLUG_GROUP,
    release_key_id, release_pick_id,
};
use crate::model::{RELEASE_MINIMUM_TAGS, ReleaseAction, ReleaseEnd, ReleaseModel};
use crate::molecules::{icon_empty_state, option_row, panel_frame};
use gpui_base::v_flex;

pub type ReleaseHandler = ActionHandler<ReleaseAction>;

fn tag_picker(
    model: &ReleaseModel,
    end: ReleaseEnd,
    title: impl Into<Caption>,
    tags: &[String],
    on_action: &ReleaseHandler,
) -> Div {
    let title: Caption = title.into();
    layout::column(layout::COMPACT).child(section_title(title)).children(
        tags.iter().enumerate().map(|(index, tag)| {
            option_row(
                tag.clone(),
                toggle(
                    release_pick_id(end.slug(), index),
                    model.selected(end) == Some(tag.as_str()),
                    action_press(on_action, ReleaseAction::Pick(end, tag.clone())),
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
    layout::inline(layout::NORMAL).flex_wrap().child(muted_text(entry.subject.clone())).children(
        entry.ticket_keys.iter().map(|key| {
            text_action(
                release_key_id(section_slug, &entry.oid, key),
                key.clone(),
                action_press(on_action, ReleaseAction::OpenKey(key.clone())),
            )
        }),
    )
}

fn report_sections(report: &ChangelogReport, linking: bool, on_action: &ReleaseHandler) -> Div {
    layout::column(layout::NORMAL)
        .children(report.groups.is_empty().then(|| {
            icon_empty_state(IconName::Clock, copy::RELEASE_EMPTY, RELEASE_EMPTY_SELECTOR)
        }))
        .children((!report.breaking_changes.is_empty()).then(|| {
            v_flex().child(section_title(copy::RELEASE_BREAKING)).children(
                report
                    .breaking_changes
                    .iter()
                    .map(|entry| entry_row(RELEASE_SLUG_BREAKING, entry, on_action)),
            )
        }))
        .children(report.groups.iter().map(|group| {
            v_flex()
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
            layout::row(layout::NORMAL)
                .child(button(
                    ButtonKind::Secondary,
                    RELEASE_COPY_ID,
                    copy::RELEASE_COPY,
                    action_press_if(!linking, on_action, ReleaseAction::Copy),
                ))
                .child(button(
                    ButtonKind::Secondary,
                    RELEASE_EXPORT_ID,
                    copy::RELEASE_EXPORT,
                    action_press_if(!linking, on_action, ReleaseAction::Export),
                ))
                .children(linking.then(|| muted_text(copy::RELEASE_LINKING))),
        )
}

pub fn release_panel(
    model: &ReleaseModel,
    linking: bool,
    on_action: &ReleaseHandler,
) -> Stateful<Div> {
    let range = model.tags().filter(|tags| tags.len() >= RELEASE_MINIMUM_TAGS);
    panel_frame(RELEASE_PANEL_SELECTOR)
        .id(RELEASE_PANEL_SELECTOR)
        .child(
            gpui_base::h_flex()
                .justify_between()
                .child(section_title(copy::RELEASE_TITLE.as_str()))
                .child(text_action(
                    RELEASE_CLOSE_ID,
                    copy::RELEASE_CLOSE,
                    action_press(on_action, ReleaseAction::Close),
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
        .child(button(
            ButtonKind::Secondary,
            RELEASE_BUILD_ID,
            copy::RELEASE_BUILD,
            action_press_if(range.is_some() && !model.building(), on_action, ReleaseAction::Build),
        ))
        .children(model.report().map(|report| report_sections(report, linking, on_action)))
}
