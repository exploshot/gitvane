use crate::molecules::content_layout as layout;
use crate::symbols;
use gpui::prelude::*;
use gpui::{AnyElement, Div, SharedString, div, px, rgb};

use super::dependency_explore::{
    dependency_brings_section, dependency_declared_section, dependency_help_section,
    dependency_usage_section,
};
use super::dependency_policy_form::{PolicyHost, dependency_policy_form, kind_segments};
use crate::atoms::{
    ActionHandler, BadgeTone, ChipSize, action_press, caps_title, info_hint, meta_text, mono_text,
    muted_text, outline_chip, pressable, ring_dot,
};
use crate::copy;
use crate::element_ids::dependencies_part_id;
use crate::model::{
    AdvisoryCardView, ChangelogLineView, DependencyAction, PackageFactsView, TimelineEntryView,
    VersionRowView,
};
use crate::molecules::{
    dependency_policy_card, outlined_card, section_frame, segmented_control, severity_badge,
    timeline_row,
};
use crate::theme;
use gpui_base::v_flex;

const DEPENDENCY_ADVISORY_PART: &str = "advisory";
const DEPENDENCY_CHANGELOG_ABOUT_ID: &str = "dependencies-changelog-about";
const DEPENDENCY_MANIFESTS_MORE_ID: &str = "dependencies-manifests-more";

pub(super) fn section(title: &str, body: Vec<AnyElement>, empty: Option<&'static str>) -> Div {
    let palette = theme::palette();
    let selector = title.to_owned();
    let fallback =
        empty.filter(|_| body.is_empty()).map(|text| muted_text(text).into_any_element());
    section_frame(
        caps_title(title).text_color(rgb(palette.text_faint)),
        None::<Div>,
        [layout::column(layout::COMPACT).children(body).children(fallback)],
    )
    .mt(px(theme::SPACE_16_PX))
    .pt(px(theme::SPACE_12_PX))
    .border_t_1()
    .border_color(rgb(palette.panel_border))
    .debug_selector(move || selector)
}

pub(super) fn listed_section(title: &str, body: Vec<AnyElement>) -> Option<Div> {
    (!body.is_empty()).then(|| section(title, body, None))
}

fn line(entry: &str) -> AnyElement {
    muted_text(SharedString::from(entry.to_owned())).into_any_element()
}

pub(super) fn lines(title: &'static str, entries: &[String]) -> Option<Div> {
    listed_section(title, entries.iter().map(|entry| line(entry)).collect())
}

pub(super) fn comparison_section(blocks: &[(&'static str, Vec<String>)]) -> Option<Div> {
    listed_section(
        copy::DEPENDENCY_COMPARE_TITLE.as_str(),
        blocks
            .iter()
            .map(|(label, entries)| {
                layout::column(layout::COMPACT)
                    .child(meta_text(*label))
                    .children(entries.iter().map(|entry| div().pl_2().child(line(entry))))
                    .into_any_element()
            })
            .collect(),
    )
}

fn chain_row(hops: &[String]) -> Option<AnyElement> {
    let end = hops.len().checked_sub(1)?;
    let links = hops.iter().enumerate().flat_map(|(index, hop)| {
        let arrow =
            (index > 0).then(|| meta_text(symbols::DEPENDENCY_CHAIN_ARROW).into_any_element());
        let tone = if index == end { BadgeTone::Accent } else { BadgeTone::Neutral };
        let chip = outline_chip(SharedString::from(hop.clone()), tone, ChipSize::Compact);
        arrow.into_iter().chain([chip.into_any_element()])
    });
    Some(layout::inline(layout::COMPACT).flex_wrap().children(links).into_any_element())
}

fn version_row(row: &VersionRowView) -> AnyElement {
    let palette = theme::palette();
    layout::inline(layout::NORMAL)
        .text_size(px(theme::sized(theme::TYPE_ROW_SECONDARY_PX)))
        .child(
            div()
                .w(px(theme::DEPENDENCY_DETAIL_KEY_PX))
                .flex_none()
                .text_color(rgb(palette.text_faint))
                .child(row.tag),
        )
        .child(
            mono_text(SharedString::from(row.version.clone()), palette.text)
                .text_size(px(theme::sized(theme::TEXT_DETAIL_PX))),
        )
        .children(row.age_days.map(|days| {
            div().text_color(rgb(palette.text_faint)).child(copy::dependency_age_ago(days))
        }))
        .children(row.requirement.clone().map(meta_text))
        .into_any_element()
}

fn timeline_entry(entry: &TimelineEntryView) -> AnyElement {
    let palette = theme::palette();
    let dot = if entry.current {
        ring_dot(palette.accent, true)
    } else {
        ring_dot(palette.text_faint, false)
    };
    let facts = layout::inline(layout::NORMAL)
        .flex_wrap()
        .child(mono_text(SharedString::from(entry.version.clone()), palette.text_secondary))
        .children(entry.released.clone().map(|date| mono_text(date, palette.text_faint)))
        .children(entry.age_days.map(|days| meta_text(copy::dependency_age_ago(days))))
        .children(entry.tags.iter().map(|(label, tone)| {
            outline_chip(SharedString::from(label.clone()), *tone, ChipSize::Compact)
        }));
    timeline_row(None, dot, facts).into_any_element()
}

fn advisory_card(
    index: usize,
    card: &AdvisoryCardView,
    on_action: &ActionHandler<DependencyAction>,
) -> AnyElement {
    let palette = theme::palette();
    let body = outlined_card()
        .gap(layout::COMPACT)
        .px_2()
        .py_1()
        .bg(rgb(palette.surface_sunken))
        .child(layout::inline(layout::NORMAL).children(severity_badge(card.band, None)).child(
            mono_text(
                SharedString::from(shared_types::text_safety::bounded_line(
                    &card.id,
                    shared_types::MAX_ADVISORY_SUMMARY_BYTES,
                )),
                palette.text,
            ),
        ))
        .children(
            (!card.summary.is_empty())
                .then(|| muted_text(SharedString::from(card.summary.clone()))),
        )
        .children((!card.fixed_in.is_empty()).then(|| {
            layout::inline(layout::COMPACT)
                .child(muted_text(copy::DEPENDENCY_ADVISORY_FIXED_IN))
                .child(mono_text(
                    SharedString::from(shared_types::text_safety::bounded_line(
                        &card.fixed_in.join(", "),
                        shared_types::MAX_ADVISORY_SUMMARY_BYTES,
                    )),
                    palette.success,
                ))
        }))
        .children(card.link.as_ref().map(|link| meta_text(SharedString::from(link.host.clone()))));
    match &card.link {
        Some(_) => pressable(
            body,
            dependencies_part_id(DEPENDENCY_ADVISORY_PART, index),
            action_press(on_action, DependencyAction::OpenAdvisory(index)),
        )
        .into_any_element(),
        None => body.into_any_element(),
    }
}

fn changelog_line(line: &ChangelogLineView) -> AnyElement {
    let palette = theme::palette();
    let color = if line.security { palette.danger } else { palette.text_secondary };
    mono_text(SharedString::from(line.text.clone()), color).into_any_element()
}

fn manifest_section(
    facts: &PackageFactsView,
    on_action: &ActionHandler<DependencyAction>,
) -> Option<Div> {
    if facts.manifests.len() <= 1 {
        return None;
    }
    let more = (facts.hidden_manifests > 0).then(|| {
        pressable(
            muted_text(copy::common_and_more(facts.hidden_manifests)),
            DEPENDENCY_MANIFESTS_MORE_ID,
            action_press(on_action, DependencyAction::ShowManifests),
        )
        .into_any_element()
    });
    listed_section(
        copy::DEPENDENCY_DATA_MANIFESTS.as_str(),
        facts.manifests.iter().map(|manifest| line(manifest)).chain(more).collect(),
    )
}

fn licence_section(facts: &PackageFactsView) -> Option<Div> {
    let named = facts.licence_problem.as_ref().or(facts.license.as_ref());
    let note = facts
        .licence_note
        .iter()
        .map(|note| muted_text(SharedString::from(note.clone())).into_any_element());
    listed_section(
        copy::COMMON_LICENCE.as_str(),
        named.into_iter().map(|named| line(named)).chain(note).collect(),
    )
}

fn policy_editor(
    facts: &PackageFactsView,
    host: PolicyHost<'_>,
    on_action: &ActionHandler<DependencyAction>,
) -> Option<AnyElement> {
    if let Some(form) = &facts.form {
        return Some(dependency_policy_form(form, host, on_action).into_any_element());
    }
    (!facts.actions.is_empty()).then(|| {
        let stay = facts.stay_enabled;
        segmented_control(kind_segments(None, stay, &facts.actions, host.focus, on_action))
            .into_any_element()
    })
}

pub(super) fn timeline_section(entries: &[TimelineEntryView]) -> Option<Div> {
    listed_section(
        copy::DEPENDENCY_TIMELINE_TITLE.as_str(),
        entries.iter().map(timeline_entry).collect(),
    )
}

pub(super) fn changelog_section(title: &str, facts: &PackageFactsView) -> Option<Div> {
    let note = facts.changelog_incomplete.then(|| {
        let title = copy::DEPENDENCY_CHANGELOG_INCOMPLETE;
        let about = copy::DEPENDENCY_CHANGELOG_INCOMPLETE_ABOUT;
        layout::inline(layout::COMPACT)
            .child(meta_text(title))
            .child(info_hint(DEPENDENCY_CHANGELOG_ABOUT_ID, title, about))
            .into_any_element()
    });
    let lines = facts.changelog.iter().map(changelog_line);
    let listed = (!facts.changelog.is_empty()).then_some(note);
    listed.map(|note| section(title, note.into_iter().chain(lines).collect(), None))
}

pub(super) fn policy_section(
    facts: &PackageFactsView,
    host: PolicyHost<'_>,
    on_action: &ActionHandler<DependencyAction>,
) -> Option<Div> {
    let cards: Vec<_> = facts
        .cards
        .iter()
        .map(|card| dependency_policy_card(card, on_action).into_any_element())
        .collect();
    let editor = policy_editor(facts, host, on_action);
    (!cards.is_empty() || editor.is_some()).then(|| {
        section(copy::DEPENDENCY_POLICY_CARDS_TITLE.as_str(), cards, None).children(editor)
    })
}

pub(super) fn advisory_section(
    facts: &PackageFactsView,
    on_action: &ActionHandler<DependencyAction>,
) -> Option<Div> {
    let advisories = facts
        .advisories
        .iter()
        .enumerate()
        .map(|(index, card)| advisory_card(index, card, on_action));
    listed_section(
        &copy::dependency_advisories_heading(facts.advisories.len()),
        advisories.collect(),
    )
}

pub fn dependency_package_facts(
    facts: &PackageFactsView,
    origin: Option<AnyElement>,
    host: PolicyHost<'_>,
    on_action: &ActionHandler<DependencyAction>,
) -> Div {
    let versions = (facts.versions.len() > 1).then(|| facts.versions.iter().map(version_row));
    let chain = chain_row(&facts.chain)
        .into_iter()
        .chain(facts.why.iter().map(|entry| line(entry)))
        .chain(origin);
    let (wrong, plain) = match facts.licence_problem {
        Some(_) => (licence_section(facts), None),
        None => (None, licence_section(facts)),
    };
    v_flex()
        .children(advisory_section(facts, on_action))
        .children(wrong)
        .children(dependency_help_section(&facts.help, &facts.explore.fix, on_action))
        .children(listed_section(
            copy::DEPENDENCY_VERSIONS_TITLE.as_str(),
            versions.into_iter().flatten().collect(),
        ))
        .children(listed_section(copy::DEPENDENCY_WHY_TITLE.as_str(), chain.collect()))
        .children(dependency_usage_section(&facts.explore.usages, on_action))
        .children(dependency_brings_section(&facts.explore, on_action))
        .children(plain)
        .children(dependency_declared_section(&facts.explore, on_action))
        .children(manifest_section(facts, on_action))
        .children(timeline_section(&facts.timeline))
        .children(changelog_section(copy::DEPENDENCY_CHANGELOG_TITLE.as_str(), facts))
        .children(policy_section(facts, host, on_action))
}
