use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, px, rgb};

use super::dependency_policy_form::{PolicyHost, dependency_policy_form, kind_segments};
use crate::atoms::{
    ActionHandler, caps_title, hollow_dot, meta_text, mono_text, muted_text, status_dot,
};
use crate::copy;
use crate::model::{DependencyAction, PackageFactsView, VersionRowView};
use crate::molecules::{dependency_policy_card, segmented_control};
use crate::theme;

pub(super) fn lines(title: &'static str, entries: &[String]) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(caps_title(title))
        .children(entries.iter().map(|entry| muted_text(SharedString::from(entry.clone()))))
}

fn version_row(row: &VersionRowView) -> Div {
    let palette = theme::palette();
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .w(px(theme::DEPENDENCY_DETAIL_KEY_PX))
                .flex_none()
                .child(meta_text(SharedString::from(row.tags.join(copy::DEPENDENCY_TAG_JOIN)))),
        )
        .child(mono_text(SharedString::from(row.version.clone()), palette.text))
}

fn timeline(entries: &[String]) -> Div {
    let palette = theme::palette();
    let last = entries.len().saturating_sub(1);
    div().flex().flex_col().gap_1().child(caps_title(copy::DEPENDENCY_TIMELINE_TITLE)).children(
        entries.iter().enumerate().map(|(index, entry)| {
            let dot = if index == last {
                status_dot(palette.accent)
            } else {
                hollow_dot(palette.text_faint)
            };
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(dot.flex_none())
                .child(mono_text(SharedString::from(entry.clone()), palette.text_secondary))
        }),
    )
}

fn advisory_cards(ids: &[String]) -> Div {
    let palette = theme::palette();
    let body = if ids.is_empty() {
        vec![muted_text(copy::DEPENDENCY_ADVISORIES_NONE).into_any_element()]
    } else {
        ids.iter()
            .map(|id| {
                div()
                    .px_2()
                    .py_1()
                    .rounded(px(theme::RADIUS_MD_PX))
                    .border_1()
                    .border_color(rgb(palette.border))
                    .bg(rgb(palette.surface_sunken))
                    .child(mono_text(SharedString::from(id.clone()), palette.text))
                    .into_any_element()
            })
            .collect()
    };
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(caps_title(copy::DEPENDENCY_ADVISORIES_TITLE))
        .children(body)
}

fn changelog(entries: &[String]) -> Div {
    let palette = theme::palette();
    let body = if entries.is_empty() {
        vec![muted_text(copy::DEPENDENCY_CHANGELOG_UNAVAILABLE).into_any_element()]
    } else {
        entries
            .iter()
            .map(|entry| {
                mono_text(SharedString::from(entry.clone()), palette.text_secondary)
                    .into_any_element()
            })
            .collect()
    };
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(caps_title(copy::DEPENDENCY_CHANGELOG_TITLE))
        .children(body)
}

fn timeline_or_unavailable(entries: &[String]) -> Div {
    if entries.is_empty() {
        lines(copy::DEPENDENCY_TIMELINE_TITLE, &[copy::DEPENDENCY_TIMELINE_UNAVAILABLE.to_owned()])
    } else {
        timeline(entries)
    }
}

fn policy_editor(
    facts: &PackageFactsView,
    host: PolicyHost<'_>,
    on_action: &ActionHandler<DependencyAction>,
) -> AnyElement {
    match (&facts.form, facts.can_set) {
        (Some(form), _) => dependency_policy_form(form, host, on_action).into_any_element(),
        (None, true) => {
            segmented_control(kind_segments(None, facts.stay_enabled, host.focus, on_action))
                .into_any_element()
        }
        (None, false) => muted_text(copy::DEPENDENCY_POLICY_SET_UNAVAILABLE).into_any_element(),
    }
}

pub fn dependency_package_facts(
    facts: &PackageFactsView,
    host: PolicyHost<'_>,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let cards = if facts.cards.is_empty() {
        vec![muted_text(copy::DEPENDENCY_POLICY_CARDS_NONE).into_any_element()]
    } else {
        facts
            .cards
            .iter()
            .map(|card| dependency_policy_card(card, on_action).into_any_element())
            .collect()
    };
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(caps_title(copy::DEPENDENCY_VERSIONS_TITLE))
                .children(facts.versions.iter().map(version_row)),
        )
        .child(timeline_or_unavailable(&facts.timeline))
        .child(advisory_cards(&facts.advisories))
        .child(changelog(&facts.changelog))
        .child(lines(copy::DEPENDENCY_WHY_TITLE, &facts.why))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(caps_title(copy::DEPENDENCY_POLICY_CARDS_TITLE))
                .children(cards)
                .child(policy_editor(facts, host, on_action)),
        )
}
