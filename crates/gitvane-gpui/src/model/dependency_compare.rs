use crate::symbols;
use std::cmp::Ordering;
use std::ops::Range;

use gitvane_core::dependency_policy::{
    RiskGroup, UpdateKind, change_update_kind, compare_versions,
};
use shared_types::{
    AdvisoryIdentifier, DependencyDelta, DependencyIdentity, DependencyInventoryDiff, PolicyKind,
};

use super::dependency_facets::{
    DELTA_FACET_GROUPS, FacetGroupView, FacetSelection, FacetSubject, FacetValue, NeedGroup,
    PackageId, RelationFacet, StatusFacet,
};
use super::dependency_insights::{
    DependencyColumn, DependencyGroupView, DependencyInventoryBody, DependencyLineView,
    DependencyStatus, Line, NOT_CHECKED_STATUS, compare_optional_versions, ecosystem_tag,
    ecosystem_tone, licence_label, package_state,
};
use super::dependency_policy_form::PackageFactsView;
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

    pub fn label(self) -> ::texts::Text {
        match self {
            Self::Added => copy::COMMON_ADDED,
            Self::Removed => copy::COMMON_REMOVED,
            Self::Upgraded => copy::DEPENDENCY_DELTA_UPGRADED,
            Self::Downgraded => copy::DEPENDENCY_DELTA_DOWNGRADED,
            Self::Changed => copy::COMMON_CHANGED,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeltaStatus {
    pub status: DependencyStatus,
    pub unreported: bool,
}

#[derive(Debug, Clone)]
pub struct DeltaProfile {
    pub need: NeedGroup,
    pub risk: RiskGroup,
    pub status: StatusFacet,
    pub relation: RelationFacet,
    pub cell: DeltaStatus,
    pub known: Vec<String>,
}

#[derive(Debug)]
pub struct ClassifiedDelta {
    pub kind: DeltaKind,
    pub update: Option<UpdateKind>,
    pub delta: DependencyDelta,
}

impl ClassifiedDelta {
    pub(super) fn compare_by(&self, column: DependencyColumn, other: &Self) -> Ordering {
        let (left, right) = (&self.delta, &other.delta);
        match column {
            DependencyColumn::Package => left.identity.name.cmp(&right.identity.name),
            DependencyColumn::Manifest => {
                left.identity.manifest_path.cmp(&right.identity.manifest_path)
            }
            DependencyColumn::Current => compare_optional_versions(
                left.to.as_deref().or(left.from.as_deref()),
                right.to.as_deref().or(right.from.as_deref()),
            ),
            DependencyColumn::Update => self.kind.cmp(&other.kind),
            DependencyColumn::Advisories => (left.introduced.len(), left.fixed.len())
                .cmp(&(right.introduced.len(), right.fixed.len())),
            DependencyColumn::Status
            | DependencyColumn::Wanted
            | DependencyColumn::Latest
            | DependencyColumn::Age => Ordering::Equal,
        }
    }
}

#[derive(Debug)]
pub struct CompareResult {
    pub partial: bool,
    pub licenses_unread: Option<String>,
    pub deny_toml_changed: bool,
    pub deltas: Vec<ClassifiedDelta>,
}

impl CompareResult {
    pub fn new(diff: DependencyInventoryDiff) -> Self {
        let mut result = Self {
            partial: diff.comparison.incomplete.is_some(),
            licenses_unread: diff.licenses_unread,
            deny_toml_changed: diff.deny_toml_changed,
            deltas: diff
                .changed
                .into_iter()
                .map(|delta| ClassifiedDelta {
                    kind: DeltaKind::of(&delta),
                    update: delta
                        .from
                        .as_deref()
                        .zip(delta.to.as_deref())
                        .and_then(|(from, to)| change_update_kind(from, to)),
                    delta,
                })
                .collect(),
        };
        result.deltas.sort_by(|a, b| a.delta.identity.name.cmp(&b.delta.identity.name));
        result
    }

    pub fn manifests(&self) -> Vec<String> {
        let mut manifests: Vec<String> =
            self.deltas.iter().map(|entry| entry.delta.identity.manifest_path.clone()).collect();
        manifests.sort();
        manifests.dedup();
        manifests
    }
}

fn delta_state(
    need: NeedGroup,
    status: DependencyStatus,
    delta: &DependencyDelta,
) -> (NeedGroup, DependencyStatus) {
    let concern = delta.license.as_ref().and_then(|license| license.concern.as_ref());
    package_state(need, status, concern)
}

fn rank_of(profile: Option<DeltaProfile>, delta: &DependencyDelta) -> (NeedGroup, RiskGroup) {
    if delta.to.is_none() {
        return (NeedGroup::Removed, RiskGroup::Unassessed);
    }
    let (need, risk, status) = profile
        .map_or((NeedGroup::NotChecked, RiskGroup::Unassessed, NOT_CHECKED_STATUS), |profile| {
            (profile.need, profile.risk, profile.cell.status)
        });
    let need = match delta_state(need, status, delta).0 {
        NeedGroup::Fine if delta.from.is_none() => NeedGroup::Added,
        need => need,
    };
    (need, risk)
}

fn licence_change(delta: &DependencyDelta) -> Option<String> {
    let license = delta.license.as_ref().filter(|license| license.is_noteworthy())?;
    let after = license.after.as_deref()?;
    match license.before.as_deref().filter(|before| *before != after) {
        Some(before) => Some(format!("{before} {} {after}", symbols::ARROW)),
        None => license
            .concern
            .as_ref()
            .filter(|concern| concern.does_not_fit())
            .map(|_| after.to_owned()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyDeltaRowView {
    pub key: PackageId,
    pub name: String,
    pub ecosystem: &'static str,
    pub ecosystem_tone: BadgeTone,
    pub manifest: String,
    pub kind: DeltaKind,
    pub from: Option<String>,
    pub to: Option<String>,
    pub status: Option<DeltaStatus>,
    pub licence: Option<String>,
    pub introduced: Vec<String>,
    pub fixed: Vec<String>,
    pub known: Vec<String>,
    pub selected: bool,
    pub menu_open: bool,
    pub policy_actions: Vec<(PolicyKind, String)>,
    pub stay_allowed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyCompareSummary {
    pub licenses_unread: Option<String>,
    pub deny_toml_changed: bool,
    pub kinds: Vec<(DeltaKind, usize)>,
    pub introduced: usize,
    pub fixed: usize,
    pub unchecked: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyDeltaDetailView {
    pub name: String,
    pub version: Option<String>,
    pub kind: DeltaKind,
    pub blocks: Vec<(&'static str, Vec<String>)>,
    pub facts: Option<PackageFactsView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyRefsView {
    pub base: Option<String>,
    pub head: String,
    pub menu: Option<RefSide>,
    pub highlighted: Option<usize>,
    pub choices: Vec<(usize, String)>,
}

pub struct DeltaFilter<'a> {
    pub profile: &'a dyn Fn(&DependencyDelta) -> Option<DeltaProfile>,
    pub selected: &'a [FacetValue],
    pub query: &'a str,
    pub manifests: &'a [String],
}

impl DeltaFilter<'_> {
    fn selection(&self) -> FacetSelection<'_> {
        FacetSelection {
            selected: self.selected,
            manifests: self.manifests,
            groups: DELTA_FACET_GROUPS,
        }
    }

    fn subject<'a>(&self, package: usize, entry: &'a ClassifiedDelta) -> FacetSubject<'a> {
        let identity = &entry.delta.identity;
        let profile = (self.profile)(&entry.delta);
        let held = profile.as_ref();
        let status = match rank_of(profile.clone(), &entry.delta).0 {
            NeedGroup::Removed => None,
            NeedGroup::Licence => Some(StatusFacet::Licence),
            NeedGroup::NotChecked => Some(StatusFacet::Unassessed),
            _ => held.map(|profile| profile.status),
        };
        FacetSubject {
            package,
            ecosystem: identity.ecosystem,
            used_in: std::slice::from_ref(&identity.manifest_path),
            status,
            update: entry.update,
            relation: held.map(|profile| profile.relation),
            change: Some(entry.kind),
            in_query: self.query.is_empty() || identity.name.to_lowercase().contains(self.query),
        }
    }

    fn visible<'a>(
        &'a self,
        result: &'a CompareResult,
    ) -> impl Iterator<Item = (usize, &'a ClassifiedDelta)> + 'a {
        let selection = self.selection();
        result
            .deltas
            .iter()
            .enumerate()
            .filter(move |(key, entry)| selection.passes(&self.subject(*key, entry), None))
    }

    fn unchecked(&self, result: &CompareResult) -> usize {
        let unassessed = Some(StatusFacet::Unassessed);
        let subjects = result.deltas.iter().enumerate();
        subjects.filter(|&(key, entry)| self.subject(key, entry).status == unassessed).count()
    }

    pub fn keys(&self, result: &CompareResult) -> Vec<usize> {
        self.visible(result).map(|(key, _)| key).collect()
    }

    pub fn risks<'a>(
        &'a self,
        result: &'a CompareResult,
    ) -> impl Iterator<Item = (usize, (NeedGroup, RiskGroup), &'a ClassifiedDelta)> + 'a {
        self.visible(result)
            .map(|(key, entry)| (key, rank_of((self.profile)(&entry.delta), &entry.delta), entry))
    }

    pub fn groups(&self, deltas: &[ClassifiedDelta]) -> Vec<FacetGroupView> {
        let subjects: Vec<FacetSubject> =
            deltas.iter().enumerate().map(|(key, entry)| self.subject(key, entry)).collect();
        self.selection().views(&subjects)
    }
}

fn advisory_lines(advisories: &[AdvisoryIdentifier]) -> Vec<String> {
    advisories.iter().map(|advisory| advisory.primary.clone()).collect()
}

fn version_lines(version: Option<&str>) -> Vec<String> {
    vec![version.map_or_else(|| symbols::DEPENDENCY_CELL_EMPTY.to_owned(), str::to_owned)]
}

pub fn delta_detail(
    entry: &ClassifiedDelta,
    relation: Option<RelationFacet>,
) -> DependencyDeltaDetailView {
    let delta = &entry.delta;
    let mut blocks = if entry.kind == DeltaKind::Added {
        arrival_blocks(delta, relation)
    } else {
        vec![
            (copy::COMMON_BASE.as_str(), version_lines(delta.from.as_deref())),
            (copy::COMMON_HEAD.as_str(), version_lines(delta.to.as_deref())),
        ]
    };
    if !delta.introduced.is_empty() {
        blocks.push((
            copy::DEPENDENCY_DELTA_INTRODUCED_TITLE.as_str(),
            advisory_lines(&delta.introduced),
        ));
    }
    if !delta.fixed.is_empty() {
        blocks.push((copy::DEPENDENCY_DELTA_FIXED_TITLE.as_str(), advisory_lines(&delta.fixed)));
    }
    if entry.kind != DeltaKind::Added {
        let changelog = match (entry.kind, delta.from.as_deref()) {
            (DeltaKind::Removed, Some(from)) => copy::dependency_delta_base_had(from),
            _ => copy::DEPENDENCY_CHANGELOG_UNAVAILABLE.to_owned(),
        };
        blocks.push((copy::DEPENDENCY_DELTA_CHANGELOG_TITLE.as_str(), vec![changelog]));
    }
    let version = delta.to.clone().or_else(|| delta.from.clone());
    DependencyDeltaDetailView {
        name: delta.identity.name.clone(),
        version,
        kind: entry.kind,
        blocks,
        facts: None,
    }
}

fn arrival_blocks(
    delta: &DependencyDelta,
    relation: Option<RelationFacet>,
) -> Vec<(&'static str, Vec<String>)> {
    let license = delta.license.as_ref();
    let after = license.and_then(|license| license.after.as_deref());
    let named = licence_label(after, None).or_else(|| after.map(str::to_owned));
    let manifest = &delta.identity.manifest_path;
    let hops: Vec<&str> =
        license.into_iter().flat_map(|license| &license.through).map(|hop| &*hop.name).collect();
    let way = if hops.is_empty() {
        (relation == Some(RelationFacet::Direct)).then(|| copy::dependency_why_direct(manifest))
    } else {
        let arrow = format!(" {} ", symbols::ARROW);
        Some(format!("{manifest}{arrow}{}", hops.join(&arrow)))
    };
    vec![
        (copy::COMMON_LICENCE.as_str(), named.into_iter().collect()),
        (copy::DEPENDENCY_WHY_TITLE.as_str(), way.into_iter().collect()),
    ]
}

fn declared_in(delta: &DependencyDelta) -> String {
    let manifest = &delta.identity.manifest_path;
    match &delta.section {
        Some(section) => copy::dependency_manifest_section(manifest, section),
        None => manifest.clone(),
    }
}

pub fn delta_body(
    result: &CompareResult,
    filter: &DeltaFilter,
    lines: &[Line],
    selected: Option<usize>,
    menu: Option<usize>,
    header: impl Fn(NeedGroup, usize, bool) -> DependencyGroupView,
    window: impl FnOnce(usize) -> Range<usize>,
) -> (DependencyInventoryBody, Option<DependencyCompareSummary>) {
    if result.deltas.is_empty() {
        return (DependencyInventoryBody::Identical, None);
    }
    let summary = DependencyCompareSummary {
        licenses_unread: result.licenses_unread.clone(),
        deny_toml_changed: result.deny_toml_changed,
        kinds: DeltaKind::ALL
            .into_iter()
            .map(|kind| (kind, result.deltas.iter().filter(|entry| entry.kind == kind).count()))
            .filter(|(_, count)| *count > 0)
            .collect(),
        introduced: result.deltas.iter().map(|entry| entry.delta.introduced.len()).sum(),
        fixed: result.deltas.iter().map(|entry| entry.delta.fixed.len()).sum(),
        unchecked: filter.unchecked(result),
    };
    if lines.is_empty() {
        return (DependencyInventoryBody::NoMatches, Some(summary));
    }
    let total = lines.len();
    let range = window(total);
    let first = range.start;
    let shown = filter.keys(result).len();
    let lines = lines
        .iter()
        .skip(range.start)
        .take(range.len())
        .filter_map(|line| delta_line(result, filter.profile, *line, (selected, menu), &header))
        .collect();
    (DependencyInventoryBody::Delta { lines, total, first, shown }, Some(summary))
}

pub fn delta_line(
    result: &CompareResult,
    profile: &dyn Fn(&DependencyDelta) -> Option<DeltaProfile>,
    line: Line,
    (selected, menu): (Option<usize>, Option<usize>),
    header: impl Fn(NeedGroup, usize, bool) -> DependencyGroupView,
) -> Option<DependencyLineView> {
    let key = match line {
        Line::Group { group, count, collapsed } => {
            return Some(DependencyLineView::Group(header(group, count, collapsed)));
        }
        Line::Row(key) => key,
    };
    let entry = result.deltas.get(key)?;
    let held = profile(&entry.delta);
    let introduced = advisory_lines(&entry.delta.introduced);
    let known = held.iter().flat_map(|profile| &profile.known);
    let known = known.filter(|known| !introduced.contains(known)).cloned().collect();
    let row = DependencyDeltaRowView {
        key: PackageId::of_delta(&entry.delta),
        name: entry.delta.identity.name.clone(),
        ecosystem: ecosystem_tag(entry.delta.identity.ecosystem).as_str(),
        ecosystem_tone: ecosystem_tone(entry.delta.identity.ecosystem),
        manifest: declared_in(&entry.delta),
        kind: entry.kind,
        from: entry.delta.from.clone(),
        to: entry.delta.to.clone(),
        status: held.map(|profile| {
            let (_, status) = delta_state(profile.need, profile.cell.status, &entry.delta);
            DeltaStatus { status, ..profile.cell }
        }),
        licence: licence_change(&entry.delta),
        introduced,
        known,
        fixed: advisory_lines(&entry.delta.fixed),
        selected: selected == Some(key),
        menu_open: menu == Some(key),
        policy_actions: Vec::new(),
        stay_allowed: false,
    };
    Some(DependencyLineView::Delta(Box::new(row)))
}
