use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, px, rgb};

use super::dependency_policy_form::{PolicyHost, dependency_policy_form, kind_segments};
use crate::atoms::{
    ActionHandler, caps_title, hollow_dot, meta_text, mono_text, muted_text, outline_chip,
    status_dot,
};
use crate::copy;
use crate::model::{
    AdvisoryCardView, ChangelogLineView, DependencyAction, PackageFactsView, TimelineEntryView,
    VersionRowView,
};
use crate::molecules::{dependency_policy_card, segmented_control, severity_badge};
use crate::theme;
use gpui_base::v_flex;

fn section(title: &'static str, body: Vec<AnyElement>, empty: Option<&'static str>) -> Div {
    let fallback =
        empty.filter(|_| body.is_empty()).map(|text| muted_text(text).into_any_element());
    v_flex().gap_1().child(caps_title(title)).children(body).children(fallback)
}

pub(super) fn lines(title: &'static str, entries: &[String]) -> Div {
    section(
        title,
        entries
            .iter()
            .map(|entry| muted_text(SharedString::from(entry.clone())).into_any_element())
            .collect(),
        None,
    )
}

pub(super) fn comparison_section(blocks: &[(&'static str, Vec<String>)]) -> Option<Div> {
    (!blocks.is_empty()).then(|| {
        v_flex().gap_1().child(caps_title(copy::DEPENDENCY_COMPARE_TITLE)).children(
            blocks.iter().map(|(label, entries)| {
                v_flex().gap_1().child(meta_text(*label)).children(
                    entries.iter().map(|entry| {
                        div().pl_2().child(muted_text(SharedString::from(entry.clone())))
                    }),
                )
            }),
        )
    })
}

fn version_row(row: &VersionRowView) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(div().w(px(theme::DEPENDENCY_DETAIL_KEY_PX)).flex_none().child(meta_text(row.tag)))
        .child(mono_text(SharedString::from(row.version.clone()), theme::palette().text))
        .children(row.age_days.map(|days| meta_text(copy::dependency_age_ago(days))))
        .into_any_element()
}

fn timeline_entry(entry: &TimelineEntryView) -> AnyElement {
    let palette = theme::palette();
    let dot =
        if entry.current { status_dot(palette.accent) } else { hollow_dot(palette.text_faint) };
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(dot.flex_none())
        .child(mono_text(SharedString::from(entry.version.clone()), palette.text_secondary))
        .children(entry.released.clone().map(|date| mono_text(date, palette.text_faint)))
        .children(entry.age_days.map(|days| meta_text(copy::dependency_age_ago(days))))
        .children(
            entry
                .tags
                .iter()
                .map(|(label, tone)| outline_chip(SharedString::from(label.clone()), *tone)),
        )
        .into_any_element()
}

fn advisory_card(card: &AdvisoryCardView) -> AnyElement {
    let palette = theme::palette();
    v_flex()
        .gap_1()
        .px_2()
        .py_1()
        .rounded(px(theme::RADIUS_MD_PX))
        .border_1()
        .border_color(rgb(palette.border))
        .bg(rgb(palette.surface_sunken))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .children(severity_badge(card.band, None))
                .child(mono_text(SharedString::from(card.id.clone()), palette.text)),
        )
        .child(muted_text(SharedString::from(copy::dependency_advisory_meta(
            &card.summary,
            &card.fixed_in,
        ))))
        .into_any_element()
}

fn changelog_line(line: &ChangelogLineView) -> AnyElement {
    let palette = theme::palette();
    let color = if line.security { palette.danger } else { palette.text_secondary };
    mono_text(SharedString::from(line.text.clone()), color).into_any_element()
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
    v_flex()
        .gap_2()
        .child(section(
            copy::DEPENDENCY_VERSIONS_TITLE,
            facts.versions.iter().map(version_row).collect(),
            None,
        ))
        .child(section(
            copy::DEPENDENCY_TIMELINE_TITLE,
            facts.timeline.iter().map(timeline_entry).collect(),
            None,
        ))
        .child(section(
            copy::DEPENDENCY_ADVISORIES_TITLE,
            facts.advisories.iter().map(advisory_card).collect(),
            Some(copy::DEPENDENCY_ADVISORIES_NONE),
        ))
        .child(section(
            copy::DEPENDENCY_CHANGELOG_TITLE,
            facts.changelog.iter().map(changelog_line).collect(),
            Some(copy::DEPENDENCY_CHANGELOG_UNAVAILABLE),
        ))
        .child(lines(copy::DEPENDENCY_WHY_TITLE, &facts.why))
        .child(
            v_flex()
                .gap_1()
                .child(caps_title(copy::DEPENDENCY_POLICY_CARDS_TITLE))
                .children(cards)
                .child(policy_editor(facts, host, on_action)),
        )
}
