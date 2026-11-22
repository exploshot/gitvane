use gpui::prelude::*;
use gpui::{Div, SharedString, Stateful, div};

use super::dependency_policy_form::{dependency_policy_form, kind_label};
use crate::atoms::{
    ActionHandler, BadgeTone, ButtonKind, action_click, badge, button, muted_text, section_title,
};
use crate::copy;
use crate::element_ids::dependency_policy_kind_id;
use crate::model::{DependencyAction, POLICY_KINDS, PackageFactsView, VersionRowView};
use crate::molecules::dependency_policy_card;

fn section(title: &'static str) -> Div {
    div().flex().flex_col().gap_1().child(section_title(title))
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

fn setters(on_action: &ActionHandler<DependencyAction>) -> Div {
    div().flex().items_center().gap_2().children(POLICY_KINDS.iter().enumerate().map(
        |(index, kind)| {
            button(
                ButtonKind::Secondary,
                dependency_policy_kind_id(index),
                kind_label(*kind),
                true,
                action_click(on_action, DependencyAction::OpenPolicyForm(*kind)),
            )
        },
    ))
}

fn policy_editor(
    facts: &PackageFactsView,
    host: Stateful<Div>,
    on_action: &ActionHandler<DependencyAction>,
) -> gpui::AnyElement {
    match (&facts.form, facts.can_set) {
        (Some(form), _) => dependency_policy_form(form, host, on_action).into_any_element(),
        (None, true) => setters(on_action).into_any_element(),
        (None, false) => muted_text(copy::DEPENDENCY_POLICY_SET_UNAVAILABLE).into_any_element(),
    }
}

pub fn dependency_package_facts(
    facts: &PackageFactsView,
    host: Stateful<Div>,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let advisories = if facts.advisories.is_empty() {
        vec![muted_text(copy::DEPENDENCY_ADVISORIES_NONE)]
    } else {
        facts.advisories.iter().map(|id| muted_text(SharedString::from(id.clone()))).collect()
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
    let versions =
        section(copy::DEPENDENCY_VERSIONS_TITLE).children(facts.versions.iter().map(version_row));
    let timeline = section(copy::DEPENDENCY_TIMELINE_TITLE)
        .child(muted_text(copy::DEPENDENCY_TIMELINE_UNAVAILABLE));
    let changelog = section(copy::DEPENDENCY_CHANGELOG_TITLE)
        .child(muted_text(copy::DEPENDENCY_CHANGELOG_UNAVAILABLE));
    let why = section(copy::DEPENDENCY_WHY_TITLE)
        .children(facts.why.iter().map(|line| muted_text(SharedString::from(line.clone()))));
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(versions)
        .child(timeline)
        .child(section(copy::DEPENDENCY_ADVISORIES_TITLE).children(advisories))
        .child(changelog)
        .child(why)
        .child(
            section(copy::DEPENDENCY_POLICY_CARDS_TITLE)
                .children(cards)
                .child(policy_editor(facts, host, on_action)),
        )
}
