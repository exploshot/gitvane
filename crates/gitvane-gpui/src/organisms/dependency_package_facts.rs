use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div};

use super::dependency_policy_form::{PolicyHost, dependency_policy_form, kind_segments};
use crate::atoms::{ActionHandler, BadgeTone, badge, muted_text, section_title};
use crate::copy;
use crate::model::{DependencyAction, PackageFactsView, VersionRowView};
use crate::molecules::{dependency_policy_card, segmented_control};

pub(super) fn lines(title: &'static str, entries: &[String]) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(section_title(title))
        .children(entries.iter().map(|entry| muted_text(SharedString::from(entry.clone()))))
}

fn version_row(row: &VersionRowView) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .text_sm()
        .child(SharedString::from(row.version.clone()))
        .children(row.tags.iter().map(|tag| badge(*tag, BadgeTone::Neutral)))
}

fn lines_or(title: &'static str, entries: &[String], unavailable: &'static str) -> Div {
    if entries.is_empty() { lines(title, &[unavailable.to_owned()]) } else { lines(title, entries) }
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
    let advisories = if facts.advisories.is_empty() {
        lines(copy::DEPENDENCY_ADVISORIES_TITLE, &[copy::DEPENDENCY_ADVISORIES_NONE.to_owned()])
    } else {
        lines(copy::DEPENDENCY_ADVISORIES_TITLE, &facts.advisories)
    };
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
                .child(section_title(copy::DEPENDENCY_VERSIONS_TITLE))
                .children(facts.versions.iter().map(version_row)),
        )
        .child(lines_or(
            copy::DEPENDENCY_TIMELINE_TITLE,
            &facts.timeline,
            copy::DEPENDENCY_TIMELINE_UNAVAILABLE,
        ))
        .child(advisories)
        .child(lines_or(
            copy::DEPENDENCY_CHANGELOG_TITLE,
            &facts.changelog,
            copy::DEPENDENCY_CHANGELOG_UNAVAILABLE,
        ))
        .child(lines(copy::DEPENDENCY_WHY_TITLE, &facts.why))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(section_title(copy::DEPENDENCY_POLICY_CARDS_TITLE))
                .children(cards)
                .child(policy_editor(facts, host, on_action)),
        )
}
