use std::cmp::Ordering;
use std::ops::Range;

use gitvane_core::dependency_policy::compare_versions;
use shared_types::{AdvisoryIdentifier, DependencyDelta, DependencyInventoryDiff};

use super::dependency_insights::{DependencyInventoryBody, ecosystem_tag};
use crate::atoms::BadgeTone;
use crate::copy;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefSide {
    Base,
    Head,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DeltaKind {
    Added,
    Removed,
    Upgraded,
    Downgraded,
    Changed,
}

impl DeltaKind {
    pub const ALL: [Self; 5] =
        [Self::Added, Self::Removed, Self::Upgraded, Self::Downgraded, Self::Changed];

    pub fn of(delta: &DependencyDelta) -> Self {
        match (delta.from.as_deref(), delta.to.as_deref()) {
            (None, _) => Self::Added,
            (_, None) => Self::Removed,
            (Some(from), Some(to)) => match compare_versions(from, to) {
                Ordering::Less => Self::Upgraded,
                Ordering::Greater => Self::Downgraded,
                Ordering::Equal => Self::Changed,
            },
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Added => copy::DEPENDENCY_DELTA_ADDED,
            Self::Removed => copy::DEPENDENCY_DELTA_REMOVED,
            Self::Upgraded => copy::DEPENDENCY_DELTA_UPGRADED,
            Self::Downgraded => copy::DEPENDENCY_DELTA_DOWNGRADED,
            Self::Changed => copy::DEPENDENCY_DELTA_CHANGED,
        }
    }

    pub fn tone(self) -> BadgeTone {
        match self {
            Self::Added => BadgeTone::Success,
            Self::Removed => BadgeTone::Danger,
            Self::Upgraded => BadgeTone::Info,
            Self::Downgraded => BadgeTone::Warning,
            Self::Changed => BadgeTone::Neutral,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyDeltaRowView {
    pub key: usize,
    pub name: String,
    pub ecosystem: &'static str,
    pub manifest: String,
    pub kind: DeltaKind,
    pub from: Option<String>,
    pub to: Option<String>,
    pub introduced: usize,
    pub fixed: usize,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyCompareSummary {
    pub kinds: Vec<(DeltaKind, usize)>,
    pub introduced: usize,
    pub fixed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyDeltaDetailView {
    pub name: String,
    pub kind: DeltaKind,
    pub blocks: Vec<(&'static str, Vec<String>)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyRefsView {
    pub base: Option<String>,
    pub head: String,
    pub menu: Option<RefSide>,
    pub swappable: bool,
}

pub fn sort_deltas(diff: &mut DependencyInventoryDiff) {
    diff.changed.sort_by_cached_key(|delta| (DeltaKind::of(delta), delta.identity.name.clone()));
}

pub fn visible_deltas<'a>(
    diff: &'a DependencyInventoryDiff,
    query: &'a str,
) -> impl Iterator<Item = (usize, &'a DependencyDelta)> + 'a {
    diff.changed.iter().enumerate().filter(move |(_, delta)| {
        query.is_empty() || delta.identity.name.to_lowercase().contains(query)
    })
}

fn advisory_lines(advisories: &[AdvisoryIdentifier]) -> Vec<String> {
    advisories.iter().map(|advisory| advisory.primary.clone()).collect()
}

fn version_lines(version: Option<&str>) -> Vec<String> {
    vec![version.map_or_else(|| copy::DEPENDENCY_CELL_EMPTY.to_owned(), str::to_owned)]
}

pub fn delta_detail(delta: &DependencyDelta) -> DependencyDeltaDetailView {
    let mut blocks = vec![
        (copy::DEPENDENCY_DELTA_BASE_TITLE, version_lines(delta.from.as_deref())),
        (copy::DEPENDENCY_DELTA_HEAD_TITLE, version_lines(delta.to.as_deref())),
    ];
    if !delta.introduced.is_empty() {
        blocks.push((copy::DEPENDENCY_DELTA_INTRODUCED_TITLE, advisory_lines(&delta.introduced)));
    }
    if !delta.fixed.is_empty() {
        blocks.push((copy::DEPENDENCY_DELTA_FIXED_TITLE, advisory_lines(&delta.fixed)));
    }
    blocks.push((
        copy::DEPENDENCY_CHANGELOG_TITLE,
        vec![copy::DEPENDENCY_CHANGELOG_UNAVAILABLE.to_owned()],
    ));
    DependencyDeltaDetailView {
        name: delta.identity.name.clone(),
        kind: DeltaKind::of(delta),
        blocks,
    }
}

pub fn delta_body(
    diff: &DependencyInventoryDiff,
    query: &str,
    selected: Option<usize>,
    window: Option<impl FnOnce(usize) -> Range<usize>>,
) -> (DependencyInventoryBody, Option<DependencyCompareSummary>) {
    if diff.changed.is_empty() {
        return (DependencyInventoryBody::Identical, None);
    }
    let summary = DependencyCompareSummary {
        kinds: DeltaKind::ALL
            .into_iter()
            .map(|kind| {
                (kind, diff.changed.iter().filter(|delta| DeltaKind::of(delta) == kind).count())
            })
            .filter(|(_, count)| *count > 0)
            .collect(),
        introduced: diff.changed.iter().map(|delta| delta.introduced.len()).sum(),
        fixed: diff.changed.iter().map(|delta| delta.fixed.len()).sum(),
    };
    let visible: Vec<(usize, &DependencyDelta)> = visible_deltas(diff, query).collect();
    if visible.is_empty() {
        return (DependencyInventoryBody::NoMatches, Some(summary));
    }
    let range = window.map_or(0..0, |window| window(visible.len()));
    let first = range.start;
    let rows = visible
        .iter()
        .skip(range.start)
        .take(range.len())
        .map(|&(key, delta)| DependencyDeltaRowView {
            key,
            name: delta.identity.name.clone(),
            ecosystem: ecosystem_tag(delta.identity.ecosystem),
            manifest: delta.identity.manifest_path.clone(),
            kind: DeltaKind::of(delta),
            from: delta.from.clone(),
            to: delta.to.clone(),
            introduced: delta.introduced.len(),
            fixed: delta.fixed.len(),
            selected: selected == Some(key),
        })
        .collect();
    let total = visible.len();
    (DependencyInventoryBody::Delta { rows, total, first, shown: total }, Some(summary))
}
