use std::cmp::Ordering;
use std::ops::Range;

use gitvane_core::dependency_policy::{RiskGroup, compare_versions};
use shared_types::{
    AdvisoryIdentifier, DependencyDelta, DependencyIdentity, DependencyInventoryDiff, Ecosystem,
};

use super::dependency_facets::{
    FacetGroup, FacetGroupView, FacetRowView, FacetValue, PackageId, RELATION_FACETS,
    RelationFacet, STATUS_FACETS, StatusFacet,
};
use super::dependency_insights::{DependencyInventoryBody, ecosystem_label, ecosystem_tag};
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

    fn of(delta: &DependencyDelta) -> Self {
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

#[derive(Debug, Clone, Copy)]
pub struct DeltaProfile {
    pub risk: RiskGroup,
    pub vulnerable: bool,
    pub outdated: bool,
    pub current: bool,
    pub direct: bool,
}

#[derive(Debug)]
pub struct ClassifiedDelta {
    pub kind: DeltaKind,
    pub delta: DependencyDelta,
}

#[derive(Debug)]
pub struct CompareResult {
    pub partial: bool,
    pub deltas: Vec<ClassifiedDelta>,
}

impl CompareResult {
    pub fn new(
        diff: DependencyInventoryDiff,
        grouped: bool,
        profile: &impl Fn(&DependencyIdentity) -> Option<DeltaProfile>,
    ) -> Self {
        let mut result = Self {
            partial: diff.comparison.incomplete.is_some(),
            deltas: diff
                .changed
                .into_iter()
                .map(|delta| ClassifiedDelta { kind: DeltaKind::of(&delta), delta })
                .collect(),
        };
        result.order(grouped, profile);
        result
    }

    pub fn manifests(&self) -> Vec<String> {
        let mut manifests: Vec<String> =
            self.deltas.iter().map(|entry| entry.delta.identity.manifest_path.clone()).collect();
        manifests.sort();
        manifests.dedup();
        manifests
    }

    pub fn order(
        &mut self,
        grouped: bool,
        profile: &impl Fn(&DependencyIdentity) -> Option<DeltaProfile>,
    ) {
        self.deltas.sort_by_cached_key(|entry| {
            let identity = &entry.delta.identity;
            let risk = profile(identity).map(|profile| profile.risk);
            (grouped.then_some((risk.is_none(), risk)), identity.name.clone())
        });
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyDeltaRowView {
    pub key: PackageId,
    pub name: String,
    pub ecosystem: &'static str,
    pub manifest: String,
    pub kind: DeltaKind,
    pub from: Option<String>,
    pub to: Option<String>,
    pub introduced: Vec<String>,
    pub fixed: Vec<String>,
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
    pub choices: Vec<String>,
}

pub struct DeltaFilter<'a> {
    pub profile: &'a dyn Fn(&DependencyIdentity) -> Option<DeltaProfile>,
    pub selected: &'a [FacetValue],
    pub query: &'a str,
    pub manifests: &'a [String],
}

const DELTA_FACET_GROUPS: [FacetGroup; 5] = [
    FacetGroup::Change,
    FacetGroup::Status,
    FacetGroup::Ecosystem,
    FacetGroup::Manifest,
    FacetGroup::Relation,
];

impl DeltaFilter<'_> {
    fn matches(&self, value: FacetValue, entry: &ClassifiedDelta) -> bool {
        let identity = &entry.delta.identity;
        match value {
            FacetValue::Change(kind) => entry.kind == kind,
            FacetValue::Ecosystem(ecosystem) => identity.ecosystem == ecosystem,
            FacetValue::Manifest(index) => {
                self.manifests.get(index) == Some(&identity.manifest_path)
            }
            FacetValue::Status(status) => {
                (self.profile)(identity).is_some_and(|profile| match status {
                    StatusFacet::Vulnerable => profile.vulnerable,
                    StatusFacet::Outdated => profile.outdated,
                    StatusFacet::UpToDate => profile.current && !profile.vulnerable,
                })
            }
            FacetValue::Relation(relation) => (self.profile)(identity)
                .is_some_and(|profile| (relation == RelationFacet::Direct) == profile.direct),
        }
    }

    fn passes(&self, entry: &ClassifiedDelta, except: Option<FacetGroup>) -> bool {
        (self.query.is_empty() || entry.delta.identity.name.to_lowercase().contains(self.query))
            && DELTA_FACET_GROUPS.iter().filter(|group| Some(**group) != except).all(|group| {
                let mut chosen = self.selected.iter().filter(|value| value.group() == *group);
                chosen.clone().next().is_none() || chosen.any(|value| self.matches(*value, entry))
            })
    }

    fn visible<'a>(
        &'a self,
        result: &'a CompareResult,
    ) -> impl Iterator<Item = (usize, &'a ClassifiedDelta)> + 'a {
        result.deltas.iter().enumerate().filter(move |(_, entry)| self.passes(entry, None))
    }

    pub fn keys(&self, result: &CompareResult) -> Vec<usize> {
        self.visible(result).map(|(key, _)| key).collect()
    }

    pub fn groups(&self, deltas: &[ClassifiedDelta]) -> Vec<FacetGroupView> {
        let mut ecosystems: Vec<Ecosystem> = Vec::new();
        for entry in deltas {
            if !ecosystems.contains(&entry.delta.identity.ecosystem) {
                ecosystems.push(entry.delta.identity.ecosystem);
            }
        }
        let sections = [
            (
                FacetGroup::Change,
                DeltaKind::ALL
                    .into_iter()
                    .map(|kind| (FacetValue::Change(kind), kind.label().to_owned()))
                    .collect::<Vec<_>>(),
            ),
            (
                FacetGroup::Status,
                STATUS_FACETS
                    .iter()
                    .map(|&(value, label)| (FacetValue::Status(value), label.to_owned()))
                    .collect(),
            ),
            (
                FacetGroup::Ecosystem,
                ecosystems
                    .iter()
                    .map(|&value| (FacetValue::Ecosystem(value), ecosystem_label(value).to_owned()))
                    .collect(),
            ),
            (
                FacetGroup::Manifest,
                self.manifests
                    .iter()
                    .enumerate()
                    .map(|(index, manifest)| (FacetValue::Manifest(index), manifest.clone()))
                    .collect(),
            ),
            (
                FacetGroup::Relation,
                RELATION_FACETS
                    .iter()
                    .map(|&(value, label)| (FacetValue::Relation(value), label.to_owned()))
                    .collect(),
            ),
        ];
        sections
            .into_iter()
            .map(|(group, values)| {
                let rows = values
                    .into_iter()
                    .map(|(value, label)| FacetRowView {
                        value,
                        label,
                        count: deltas
                            .iter()
                            .filter(|entry| {
                                self.matches(value, entry) && self.passes(entry, Some(group))
                            })
                            .count(),
                        selected: self.selected.contains(&value),
                    })
                    .collect();
                FacetGroupView { group, rows }
            })
            .collect()
    }
}

fn advisory_lines(advisories: &[AdvisoryIdentifier]) -> Vec<String> {
    advisories.iter().map(|advisory| advisory.primary.clone()).collect()
}

fn version_lines(version: Option<&str>) -> Vec<String> {
    vec![version.map_or_else(|| copy::DEPENDENCY_CELL_EMPTY.to_owned(), str::to_owned)]
}

pub fn delta_detail(entry: &ClassifiedDelta) -> DependencyDeltaDetailView {
    let delta = &entry.delta;
    let mut blocks = vec![
        (copy::DEPENDENCY_REF_BASE_LABEL, version_lines(delta.from.as_deref())),
        (copy::DEPENDENCY_REF_HEAD_LABEL, version_lines(delta.to.as_deref())),
    ];
    if !delta.introduced.is_empty() {
        blocks.push((copy::DEPENDENCY_DELTA_INTRODUCED_TITLE, advisory_lines(&delta.introduced)));
    }
    if !delta.fixed.is_empty() {
        blocks.push((copy::DEPENDENCY_DELTA_FIXED_TITLE, advisory_lines(&delta.fixed)));
    }
    let changelog = match (entry.kind, delta.from.as_deref()) {
        (DeltaKind::Added, _) => copy::DEPENDENCY_DELTA_NO_BASE.to_owned(),
        (DeltaKind::Removed, Some(from)) => copy::dependency_delta_base_had(from),
        _ => copy::DEPENDENCY_CHANGELOG_UNAVAILABLE.to_owned(),
    };
    blocks.push((copy::DEPENDENCY_DELTA_CHANGELOG_TITLE, vec![changelog]));
    DependencyDeltaDetailView { name: delta.identity.name.clone(), kind: entry.kind, blocks }
}

pub fn delta_body(
    result: &CompareResult,
    filter: &DeltaFilter,
    selected: Option<usize>,
    window: impl FnOnce(usize) -> Range<usize>,
) -> (DependencyInventoryBody, Option<DependencyCompareSummary>) {
    if result.deltas.is_empty() {
        return (DependencyInventoryBody::Identical, None);
    }
    let summary = DependencyCompareSummary {
        kinds: DeltaKind::ALL
            .into_iter()
            .map(|kind| (kind, result.deltas.iter().filter(|entry| entry.kind == kind).count()))
            .filter(|(_, count)| *count > 0)
            .collect(),
        introduced: result.deltas.iter().map(|entry| entry.delta.introduced.len()).sum(),
        fixed: result.deltas.iter().map(|entry| entry.delta.fixed.len()).sum(),
    };
    let visible: Vec<(usize, &ClassifiedDelta)> = filter.visible(result).collect();
    if visible.is_empty() {
        return (DependencyInventoryBody::NoMatches, Some(summary));
    }
    let total = visible.len();
    let range = window(total);
    let first = range.start;
    let rows = visible
        .iter()
        .skip(range.start)
        .take(range.len())
        .map(|&(key, entry)| DependencyDeltaRowView {
            key: PackageId::of(&entry.delta.identity),
            name: entry.delta.identity.name.clone(),
            ecosystem: ecosystem_tag(entry.delta.identity.ecosystem),
            manifest: entry.delta.identity.manifest_path.clone(),
            kind: entry.kind,
            from: entry.delta.from.clone(),
            to: entry.delta.to.clone(),
            introduced: advisory_lines(&entry.delta.introduced),
            fixed: advisory_lines(&entry.delta.fixed),
            selected: selected == Some(key),
        })
        .collect();
    (DependencyInventoryBody::Delta { rows, total, first }, Some(summary))
}
