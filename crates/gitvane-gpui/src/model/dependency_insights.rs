mod forest;

use crate::symbols;
use forest::ForestState;

use std::cell::{Cell, RefCell};
use std::cmp::Ordering as Compare;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::SystemTime;

use gitvane_core::dependency_config;
pub use gitvane_core::dependency_local::DependencyCompareOutcome;
use gitvane_core::dependency_local::{
    DependencyDetail, DependencyDiffSummary, DependencyFileSummary, InstalledLicense, LoadedRows,
    MatchedInventory, ReleaseFetch, ReleaseStatus, is_dependency_source, summarize_file,
};
pub use gitvane_core::dependency_policy::{RiskGroup, SeverityBand};
use gitvane_core::dependency_policy::{
    UpdateKind, UpdateStatus, admits_bump_target, change_update_kind, clears_advisory,
    compare_versions, first_clear_version, is_wanted_update, severity_band,
};
use shared_errors::{Error, Result};
use shared_types::endpoint::secure_web_url;
use shared_types::text_safety::{bounded_line, bounded_passage};
use shared_types::{
    AdvisoryBundleProvenance, AdvisoryCorpusStatus, AdvisoryFinding, AdvisoryFreshness,
    AdvisoryIdentifier, AdvisoryNotice, AdvisoryRangeKind, AdvisorySeverity, AdvisorySeverityScale,
    AdvisoryVersionRange, COOLDOWN_MAX_DAYS, DependencyComparison, DependencyCooldown,
    DependencyDelta, DependencyIdentity, DependencyInsight, DependencyInsightFailureReason,
    DependencyInsightStatus, DependencyInventoryOutcome, DependencyInventoryRead, DependencyNode,
    DependencyNotice, DependencyOrigin, DependencyOriginOutcome, DependencyPolicy,
    DependencyPolicyDraft, DependencyPolicyState, DependencyReadLimit, DependencyRelation,
    DependencyTreeView, DependencyUnavailable, Ecosystem, LicenseConcern, PolicyGroup, PolicyKind,
    PolicyScope, ReleaseAvailability, ReleaseState, waiver_cap,
};

use super::dependency_compare::{
    CompareResult, DeltaFilter, DeltaProfile, DeltaStatus, DependencyCompareSummary,
    DependencyDeltaDetailView, DependencyDeltaRowView, DependencyRefsView, RefSide, delta_body,
    delta_detail, delta_line,
};
use super::dependency_explore::{ExploreData, ExploreState, ExploreView, LocationKind, NodeState};
use super::dependency_facets::{
    DependencyPolicyView, FacetFilter, FacetGroup, FacetGroupView, FacetSubject, FacetValue,
    NeedGroup, PackageId, Packages, RelationFacet, StatusFacet, policy_applies, policy_views,
};
use super::dependency_policy_form::{
    AdvisoryCardView, AdvisoryLink, ChangelogLineView, POLICY_KINDS, PackageFactsView, PolicyDraft,
    PolicyField, PolicyTarget, TimelineEntryView, VersionRowView, policy_card,
};
use super::dependency_tokens::{
    DependencyCardView, DependencyTokens, LineToken, TokenPointer, TokenReleases,
};
use super::{CommandPalette, HighlightStep, LoadGate, Notice, invalid};
use crate::atoms::{BadgeTone, IconName};
use crate::copy;
use crate::model::insights::day_label;
use crate::model::times::{epoch_seconds, fetched_label, relative_short};

const MILLIS_PER_SECOND: i64 = 1000;
const MANIFEST_PREVIEW_COUNT: usize = 5;
const CHANGELOG_PREVIEW_COUNT: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DependencyStatus {
    pub text: ::texts::Text,
    pub label: ::texts::Text,
    pub tone: BadgeTone,
    pub icon: IconName,
}

impl DependencyStatus {
    pub fn is_fine(self) -> bool {
        self.tone == BadgeTone::Success && self.icon == IconName::Check
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum StatusNote {
    #[default]
    None,
    Inline(String),
    Marker(String, BadgeTone),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyRowView {
    pub path: String,
    pub status: DependencyStatus,
    pub summary: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DependencyAction {
    CloseDetail,
    Scan,
    SyncCorpus,
    OpenSettings,
    ToggleFacet(FacetValue),
    ClearFilters,
    RevealRow(PackageId),
    ToggleCompare,
    SetRefMenu(Option<RefSide>),
    PickRef(usize),
    SwapRefs,
    ToggleSidebar,
    SetTreeMode(bool),
    ToggleOnlyProblems,
    ToggleInventoryTree(usize),
    SelectInventoryTree(usize),
    OpenInventoryTreeMenu(usize),
    TreeHorizontal(bool),
    ToggleGroupByRisk,
    ScanManifests,
    StepCooldown(CooldownField, i32),
    ToggleSecurityBypass,
    ToggleCooldownOverrides,
    SelectRow(PackageId),
    OpenOrigin,
    OpenConfig,
    CloseConfig,
    PickConfigTab(usize),
    WriteConfig,
    SortBy(DependencyColumn),
    ToggleGroup(NeedGroup),
    MoveSelection(DependencyStep),
    OpenRowMenu(PackageId),
    CloseRowMenu,
    ShowPlaces(PackageId),
    CopyPackageUrl(PackageId),
    RowPolicy(PackageId, PolicyKind),
    OpenPolicyForm(PolicyKind),
    CancelPolicyForm,
    SetPolicyScope(PolicyScope),
    SetPolicyDays(i64),
    TogglePolicyAcknowledged,
    SavePolicy,
    ExtendPolicy(usize),
    RemovePolicy(usize),
    ToggleTreeNode(usize),
    OpenLocation(LocationKind),
    OpenUsage(usize),
    OpenAdvisory(usize),
    ShowManifests,
    ShowAllUsages,
    PlanBump,
    PlanWantedBump,
    ChooseFixedBump,
    PlanFixedBump(usize),
    ConfirmBump,
    DismissBump,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CooldownField {
    Hold,
    Cargo,
    Npm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DependencyStep {
    Previous,
    Next,
    Open,
}

fn stepped_index(current: Option<usize>, step: DependencyStep, len: usize) -> usize {
    match (current, step) {
        (None, _) => 0,
        (Some(at), DependencyStep::Previous) => at.saturating_sub(1),
        (Some(at), DependencyStep::Open) => at,
        (Some(at), DependencyStep::Next) => (at + 1).min(len.saturating_sub(1)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DependencyColumn {
    Package,
    Manifest,
    Current,
    Wanted,
    Latest,
    Age,
    Update,
    Advisories,
    Status,
}

impl DependencyColumn {
    fn compare(
        self,
        a: (&DependencyNode, &NodeFacts),
        b: (&DependencyNode, &NodeFacts),
    ) -> Compare {
        let (left, right) = (a.1, b.1);
        match self {
            Self::Package => a.0.identity.name.cmp(&b.0.identity.name),
            Self::Manifest => a.0.manifest.cmp(&b.0.manifest),
            Self::Current => compare_versions(&a.0.resolved_version, &b.0.resolved_version),
            Self::Wanted => compare_optional_versions(left.wanted(), right.wanted()),
            Self::Latest => compare_optional_versions(left.latest(), right.latest()),
            Self::Age => left.age().cmp(&right.age()),
            Self::Update => right.update().cmp(&left.update()),
            Self::Advisories => left.findings.len().cmp(&right.findings.len()),
            Self::Status => left.risk.cmp(&right.risk),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DependencySort {
    pub column: Option<DependencyColumn>,
    pub ascending: bool,
}

impl Default for DependencySort {
    fn default() -> Self {
        Self { column: None, ascending: true }
    }
}

impl DependencySort {
    fn order(
        self,
        grouped: bool,
        rank: Compare,
        by_column: impl FnOnce(DependencyColumn) -> Compare,
    ) -> Compare {
        let rank = if grouped || self.column.is_none() { rank } else { Compare::Equal };
        let column = self.column.map_or(Compare::Equal, by_column);
        rank.then(if self.ascending { column } else { column.reverse() })
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) enum Line {
    Group { group: NeedGroup, count: usize, collapsed: bool },
    Row(usize),
}

fn risk_lines(
    rows: impl Iterator<Item = (usize, NeedGroup)>,
    toggles: &BTreeSet<NeedGroup>,
    fold_quiet: bool,
) -> Vec<Line> {
    let mut groups: Vec<(NeedGroup, Vec<usize>)> = Vec::new();
    for (key, need) in rows {
        match groups.last_mut() {
            Some((group, keys)) if *group == need => keys.push(key),
            _ => groups.push((need, vec![key])),
        }
    }
    let several = fold_quiet && groups.len() > 1;
    let mut lines = Vec::new();
    for (group, keys) in groups {
        let collapsed = (several && group == NeedGroup::Fine) != toggles.contains(&group);
        lines.push(Line::Group { group, count: keys.len(), collapsed });
        if !collapsed {
            lines.extend(keys.into_iter().map(Line::Row));
        }
    }
    lines
}

fn row_positions(lines: &[Line]) -> Vec<(usize, usize)> {
    lines
        .iter()
        .enumerate()
        .filter_map(|(line, entry)| match entry {
            Line::Row(key) => Some((line, *key)),
            Line::Group { .. } => None,
        })
        .collect()
}

#[derive(Debug, PartialEq)]
struct ShapeKey {
    facets: Vec<FacetValue>,
    query: String,
    sort: DependencySort,
    flat: bool,
    toggles: BTreeSet<NeedGroup>,
}

#[derive(Debug)]
struct InventoryShape {
    key: ShapeKey,
    facets: Vec<FacetGroupView>,
    lines: Vec<Line>,
}

type ShapeMemo = RefCell<Option<Arc<InventoryShape>>>;

fn memoized(
    memo: Option<&ShapeMemo>,
    key: ShapeKey,
    build: impl FnOnce(&ShapeKey) -> (Vec<FacetGroupView>, Vec<Line>),
) -> Arc<InventoryShape> {
    let held = memo.and_then(|memo| memo.borrow().clone());
    if let Some(shape) = held.filter(|shape| shape.key == key) {
        return shape;
    }
    let (facets, lines) = build(&key);
    let shape = Arc::new(InventoryShape { key, facets, lines });
    if let Some(memo) = memo {
        memo.replace(Some(Arc::clone(&shape)));
    }
    shape
}

pub(super) fn compare_optional_versions(left: Option<&str>, right: Option<&str>) -> Compare {
    match (left, right) {
        (Some(left), Some(right)) => compare_versions(left, right),
        (left, right) => left.is_some().cmp(&right.is_some()),
    }
}

pub fn ecosystem_tag(ecosystem: Ecosystem) -> ::texts::Text {
    match ecosystem {
        Ecosystem::Npm => copy::COMMON_NPM,
        Ecosystem::CratesIo => copy::DEPENDENCY_TAG_CARGO,
        Ecosystem::NuGet => copy::DEPENDENCY_TAG_NUGET,
        Ecosystem::PyPi => copy::DEPENDENCY_TAG_PYPI,
        Ecosystem::Go => copy::DEPENDENCY_TAG_GO,
        Ecosystem::Maven => copy::DEPENDENCY_TAG_MAVEN,
        Ecosystem::Conan => copy::DEPENDENCY_TAG_CONAN,
        Ecosystem::Vcpkg => copy::DEPENDENCY_TAG_VCPKG,
        Ecosystem::Other => copy::DEPENDENCY_TAG_OTHER,
    }
}

pub fn ecosystem_tone(ecosystem: Ecosystem) -> BadgeTone {
    match ecosystem {
        Ecosystem::Npm => BadgeTone::Teal,
        Ecosystem::CratesIo => BadgeTone::Warning,
        Ecosystem::NuGet | Ecosystem::Maven => BadgeTone::Info,
        Ecosystem::PyPi => BadgeTone::Accent,
        Ecosystem::Go => BadgeTone::Pink,
        Ecosystem::Conan | Ecosystem::Vcpkg => BadgeTone::Success,
        Ecosystem::Other => BadgeTone::Neutral,
    }
}

pub fn severity_style(band: Option<SeverityBand>) -> Option<(&'static str, BadgeTone)> {
    match band? {
        SeverityBand::None => None,
        SeverityBand::Low => Some((copy::DEPENDENCY_SEVERITY_LOW.as_str(), BadgeTone::Info)),
        SeverityBand::Medium => {
            Some((copy::DEPENDENCY_SEVERITY_MEDIUM.as_str(), BadgeTone::Warning))
        }
        SeverityBand::High => Some((copy::DEPENDENCY_SEVERITY_HIGH.as_str(), BadgeTone::Danger)),
        SeverityBand::Critical => {
            Some((copy::DEPENDENCY_SEVERITY_CRITICAL.as_str(), BadgeTone::Critical))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyFindingView {
    pub title: String,
    pub severity: String,
    pub summary: String,
    pub fixed: String,
    pub affected_versions: String,
    pub ranges: Vec<String>,
    pub licence: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyDetailRowView {
    pub name: String,
    pub versions: String,
    pub release: String,
    pub major_upgrade: bool,
    pub findings: Vec<DependencyFindingView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DependencyOriginView {
    Loading,
    Openable(String),
    Unavailable(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyDetailView {
    pub name: String,
    pub row: Option<DependencyInventoryRowView>,
    pub origin: Option<DependencyOriginView>,
    pub status: DependencyStatus,
    pub rows: Vec<DependencyDetailRowView>,
    pub comparison: Vec<(&'static str, Vec<String>)>,
    pub evidence: Vec<String>,
    pub corpus: Vec<String>,
    pub facts: Option<PackageFactsView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyDetailLoad {
    pub generation: u64,
    pub head: String,
    pub base: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyLoad {
    pub generation: u64,
    pub head: String,
    pub base: Option<String>,
    pub paths: Vec<String>,
}

#[derive(Debug)]
pub struct TokenReleaseLoad {
    pub generation: u64,
    pub latest: Arc<AtomicU64>,
    pub rows: Vec<DependencyInsight>,
    pub offline: bool,
}

#[derive(Debug)]
struct DetailSlot {
    generation: u64,
    scanned: bool,
    pending: bool,
    detail: Option<DependencyDetail>,
}

#[derive(Debug)]
pub enum DependencySettled {
    Quiet,
    Applied(Option<Vec<String>>),
    Failed(Error),
}

#[derive(Debug, Default)]
pub struct DependencyInsightsModel {
    scope: Option<(String, Option<String>)>,
    working: bool,
    generation: u64,
    summary: Option<DependencyDiffSummary>,
    summary_failure_reported: bool,
    detail_failure_reported: bool,
    detail_generation: u64,
    detail_for: Option<(String, String)>,
    slots: HashMap<String, DetailSlot>,
    tokens: DependencyTokens,
    released: TokenReleases,
    token_releases: LoadGate,
    inventory: InventoryState,
}

pub(super) fn status_copy(state: Option<DependencyInsightStatus>) -> DependencyStatus {
    use DependencyInsightStatus as S;
    match state {
        Some(S::Clear) => NO_KNOWN_PROBLEM_STATUS,
        Some(S::Vulnerable) => status_badge(
            copy::DEPENDENCY_STATUS_VULNERABLE,
            BadgeTone::Critical,
            IconName::TriangleAlert,
        ),
        Some(S::Unknown) => short_status(
            copy::DEPENDENCY_STATUS_UNKNOWN,
            copy::COMMON_NOT_CHECKED,
            BadgeTone::Neutral,
            IconName::Search,
        ),
        Some(S::Unsupported) => short_status(
            copy::DEPENDENCY_STATUS_UNSUPPORTED,
            copy::DEPENDENCY_LABEL_UNSUPPORTED,
            BadgeTone::Neutral,
            IconName::EyeOff,
        ),
        Some(S::Stale) => short_status(
            copy::DEPENDENCY_STATUS_STALE,
            copy::COMMON_STALE,
            BadgeTone::Warning,
            IconName::Clock,
        ),
        Some(S::Offline) => NOT_CHECKED_STATUS,
        Some(S::Failed) => short_status(
            copy::DEPENDENCY_FAILED,
            copy::COMMON_FAILED,
            BadgeTone::Danger,
            IconName::CircleX,
        ),
        None => short_status(
            copy::DEPENDENCY_STATUS_ABSENT,
            copy::COMMON_UNAVAILABLE,
            BadgeTone::Neutral,
            IconName::FileMinus,
        ),
    }
}

const fn short_status(
    text: ::texts::Text,
    label: ::texts::Text,
    tone: BadgeTone,
    icon: IconName,
) -> DependencyStatus {
    DependencyStatus { text, label, tone, icon }
}

const fn status_badge(text: ::texts::Text, tone: BadgeTone, icon: IconName) -> DependencyStatus {
    short_status(text, text, tone, icon)
}

const VULNERABLE_STATUS: DependencyStatus =
    status_badge(copy::DEPENDENCY_FILTER_VULNERABLE, BadgeTone::Critical, IconName::TriangleAlert);

pub(super) fn insight_state(
    state: DependencyInsightStatus,
    freshness: AdvisoryFreshness,
) -> DependencyStatus {
    match (state, freshness) {
        (DependencyInsightStatus::Clear, AdvisoryFreshness::Stale) => {
            status_copy(Some(DependencyInsightStatus::Stale))
        }
        (DependencyInsightStatus::Clear, AdvisoryFreshness::Absent) => status_copy(None),
        (DependencyInsightStatus::Clear, AdvisoryFreshness::Invalid) => short_status(
            copy::DEPENDENCY_STATUS_INVALID,
            copy::DEPENDENCY_LABEL_INVALID,
            BadgeTone::Danger,
            IconName::CircleDot,
        ),
        (state, _) => status_copy(Some(state)),
    }
}

fn file_state(file: &DependencyFileSummary) -> (DependencyStatus, String) {
    let state =
        file.status.map_or_else(|| status_copy(None), |state| insight_state(state, file.freshness));
    let clear = file.status == Some(DependencyInsightStatus::Clear)
        && file.freshness == AdvisoryFreshness::Fresh;
    (state, copy::dependency_summary_line(file.dependencies, file.advisories, clear))
}

fn unavailable_status(reason: DependencyUnavailable) -> DependencyStatus {
    let label = match reason {
        DependencyUnavailable::Revision => copy::DEPENDENCY_LABEL_REVISION_MISSING,
        DependencyUnavailable::Path | DependencyUnavailable::Repository => copy::COMMON_UNAVAILABLE,
    };
    let text = match reason {
        DependencyUnavailable::Path => copy::DEPENDENCY_STATUS_PATH_UNAVAILABLE,
        DependencyUnavailable::Repository => copy::COMMON_REPOSITORY_UNAVAILABLE,
        DependencyUnavailable::Revision => copy::DEPENDENCY_STATUS_REVISION_UNAVAILABLE,
    };
    short_status(text, label, BadgeTone::Neutral, IconName::GitBranch)
}

fn unreadable_manifest<'a>(
    summary: &'a DependencyDiffSummary,
    path: &str,
) -> Option<&'a DependencyNotice> {
    summary.notices.iter().find(|notice| {
        matches!(notice, DependencyNotice::UnreadableManifest { manifest, .. } if manifest == path)
    })
}

fn row_view(file: &DependencyFileSummary, summary: &DependencyDiffSummary) -> DependencyRowView {
    let (status, line) = match (summary.unavailable, unreadable_manifest(summary, &file.path)) {
        (Some(reason), _) => (unavailable_status(reason), unavailable_line(reason).to_owned()),
        (None, Some(notice)) => (
            short_status(
                copy::DEPENDENCY_STATUS_MANIFEST_UNREADABLE,
                copy::COMMON_UNREADABLE,
                BadgeTone::Neutral,
                IconName::FileMinus,
            ),
            copy::dependency_notice_line(notice),
        ),
        (None, None) => file_state(file),
    };
    DependencyRowView { path: file.path.clone(), status, summary: line }
}

pub fn summary_rows(summary: &DependencyDiffSummary) -> Vec<DependencyRowView> {
    summary.files.iter().map(|file| row_view(file, summary)).collect()
}

pub fn failure_report(summary: &DependencyDiffSummary) -> Option<Vec<String>> {
    let omitted: Vec<String> = summary
        .notices
        .iter()
        .map(copy::dependency_notice_line)
        .chain(summary.incomplete.map(|limit| limit_omission(limit).to_owned()))
        .collect();
    match failure_lines(&summary.insights) {
        Some(mut lines) => {
            lines.extend(omitted);
            Some(lines)
        }
        None => (!omitted.is_empty()).then_some(omitted),
    }
}

fn release_text(releases: &ReleaseAvailability) -> String {
    match releases.state {
        ReleaseState::Known => copy::dependency_release(
            releases.latest_within_constraint.as_deref(),
            releases.latest_stable_overall.as_deref(),
        ),
        ReleaseState::Unknown => copy::DEPENDENCY_RELEASE_UNKNOWN.to_owned(),
        ReleaseState::Offline => copy::DEPENDENCY_RELEASE_OFFLINE.to_owned(),
        ReleaseState::Unsupported => copy::DEPENDENCY_RELEASE_UNSUPPORTED.to_owned(),
    }
}

fn severity_text(severity: &AdvisorySeverity) -> String {
    match severity {
        AdvisorySeverity::Known { scale, vector } => {
            let scale = match scale {
                AdvisorySeverityScale::Cvss3 => copy::DEPENDENCY_SCALE_CVSS3,
                AdvisorySeverityScale::Cvss4 => copy::DEPENDENCY_SCALE_CVSS4,
                AdvisorySeverityScale::EcosystemSpecific => copy::DEPENDENCY_SCALE_ECOSYSTEM,
            };
            format!("{scale} {vector}")
        }
        AdvisorySeverity::Unavailable => copy::DEPENDENCY_SEVERITY_UNAVAILABLE.to_owned(),
    }
}

fn range_text(range: &AdvisoryVersionRange) -> String {
    let kind = match range.kind {
        AdvisoryRangeKind::Semver => copy::DEPENDENCY_RANGE_SEMVER,
        AdvisoryRangeKind::Ecosystem => copy::DEPENDENCY_RANGE_ECOSYSTEM,
    };
    copy::dependency_range(
        kind.as_str(),
        &range.introduced,
        range.fixed.as_deref(),
        range.last_affected.as_deref(),
        range.limit.as_deref(),
    )
}

fn finding_view(finding: &AdvisoryFinding) -> DependencyFindingView {
    let mut names = vec![finding.identifier.primary.clone()];
    names.extend(finding.identifier.aliases.iter().cloned());
    let mut title = names.join(", ");
    if finding.withdrawn {
        title = format!("{title} ({})", copy::DEPENDENCY_WITHDRAWN);
    }
    DependencyFindingView {
        title: bounded_line(&title, shared_types::MAX_ADVISORY_SUMMARY_BYTES),
        severity: severity_text(&finding.severity),
        summary: advisory_passage(&finding.summary),
        fixed: copy::dependency_named_line(
            copy::DEPENDENCY_FIXED_IN.as_str(),
            &finding.fixed_versions,
        ),
        affected_versions: copy::dependency_named_line(
            copy::DEPENDENCY_AFFECTED_VERSIONS.as_str(),
            &finding.affected_versions,
        ),
        ranges: finding.affected_ranges.iter().map(range_text).collect(),
        licence: bounded_line(&finding.source_licence, shared_types::MAX_DEPENDENCY_LICENSE_BYTES),
    }
}

pub(super) fn detail_row(row: &DependencyInsight) -> DependencyDetailRowView {
    DependencyDetailRowView {
        name: row.identity.name.clone(),
        versions: copy::dependency_versions(
            &row.declared.raw,
            row.resolved.as_ref().map(|resolved| resolved.version.as_str()),
        ),
        release: release_text(&row.releases),
        major_upgrade: row.releases.major_upgrade,
        findings: row.findings.iter().map(finding_view).collect(),
    }
}

fn identifier_items(identifiers: &[AdvisoryIdentifier]) -> Vec<String> {
    identifiers.iter().map(|id| id.primary.clone()).collect()
}

fn identity_items(identities: &[DependencyIdentity]) -> Vec<String> {
    identities
        .iter()
        .map(|identity| {
            copy::dependency_identity(
                &identity.name,
                &identity.manifest_path,
                copy::package_source_label(identity.source).as_str(),
            )
        })
        .collect()
}

fn comparison_lines(comparison: &DependencyComparison) -> Vec<(&'static str, Vec<String>)> {
    [
        (copy::COMMON_INTRODUCED_ADVISORIES.as_str(), identifier_items(&comparison.introduced)),
        (copy::COMMON_FIXED_ADVISORIES.as_str(), identifier_items(&comparison.fixed)),
        (copy::COMMON_UNCHANGED_ADVISORIES.as_str(), identifier_items(&comparison.unchanged)),
        (copy::DEPENDENCY_ADDED.as_str(), identity_items(&comparison.added)),
        (copy::DEPENDENCY_REMOVED.as_str(), identity_items(&comparison.removed)),
        (copy::DEPENDENCY_INCOMPARABLE.as_str(), identity_items(&comparison.incomparable)),
    ]
    .into_iter()
    .filter(|(_, items)| !items.is_empty())
    .collect()
}

fn freshness_label(freshness: AdvisoryFreshness) -> ::texts::Text {
    match freshness {
        AdvisoryFreshness::Fresh => copy::DEPENDENCY_FRESH,
        AdvisoryFreshness::Stale => copy::DEPENDENCY_STALE,
        AdvisoryFreshness::Absent => copy::COMMON_ABSENT,
        AdvisoryFreshness::Invalid => copy::DEPENDENCY_INVALID,
    }
}

fn evidence_lines(side: &str, bundles: &[AdvisoryBundleProvenance]) -> Vec<String> {
    if bundles.is_empty() {
        return vec![copy::dependency_named_line(side, std::iter::empty::<&str>())];
    }
    bundles
        .iter()
        .map(|bundle| {
            let provenance = &bundle.provenance;
            copy::dependency_named_line(
                &copy::dependency_evidence_label(side, copy::ecosystem_label(bundle.ecosystem)),
                [
                    copy::dependency_corpus_state(
                        freshness_label(provenance.freshness).as_str(),
                        provenance.bundle_revision_sha256.as_deref(),
                    ),
                    copy::dependency_corpus_fetched(fetched_label(provenance.fetched_at_millis)),
                ],
            )
        })
        .collect()
}

fn corpus_lines(corpus: &AdvisoryCorpusStatus) -> Vec<String> {
    let freshness = freshness_label(corpus.provenance.freshness);
    let mut lines = vec![
        copy::dependency_corpus_records(
            corpus.record_count,
            corpus.occupied_bytes,
            corpus.budget_bytes,
        ),
        copy::dependency_corpus_state(
            freshness.as_str(),
            corpus.provenance.bundle_revision_sha256.as_deref(),
        ),
        copy::dependency_corpus_fetched(fetched_label(corpus.provenance.fetched_at_millis)),
    ];
    lines.extend(corpus.counts_by_ecosystem.iter().map(|entry| {
        copy::dependency_named_line(
            copy::ecosystem_label(entry.ecosystem),
            [entry.count.to_string()],
        )
    }));
    lines
}

fn detail_view(
    detail: &DependencyDetail,
    name: &str,
    version: Option<&str>,
) -> DependencyDetailView {
    let own: Vec<&DependencyInsight> = detail
        .insights
        .iter()
        .filter(|insight| {
            insight.identity.name == name
                && version
                    .is_none_or(|version| insight.identity.version.as_deref() == Some(version))
        })
        .collect();
    let status = file_state(&summarize_file(&detail.path, own.iter().copied())).0;
    let unknown = status_copy(Some(DependencyInsightStatus::Unknown));
    DependencyDetailView {
        name: name.to_owned(),
        row: None,
        origin: None,
        status: if own.is_empty() { unknown } else { status },
        rows: own.into_iter().map(detail_row).collect(),
        comparison: comparison_lines(&detail.comparison),
        evidence: evidence_lines(
            copy::DEPENDENCY_BASE_EVIDENCE.as_str(),
            &detail.comparison.base_provenance,
        )
        .into_iter()
        .chain(evidence_lines(
            copy::DEPENDENCY_HEAD_EVIDENCE.as_str(),
            &detail.comparison.head_provenance,
        ))
        .collect(),
        corpus: corpus_lines(&detail.corpus),
        facts: None,
    }
}

fn failure_lines(insights: &[DependencyInsight]) -> Option<Vec<String>> {
    insights.iter().any(|insight| insight.status == DependencyInsightStatus::Failed).then(|| {
        insights
            .iter()
            .filter_map(|insight| insight.failure_reason.as_ref())
            .map(|reason| match reason {
                DependencyInsightFailureReason::RejectedAdvisoryRecords { identifiers } => {
                    copy::dependency_named_line(
                        copy::DEPENDENCY_REJECTED_RECORDS.as_str(),
                        identifiers,
                    )
                }
            })
            .collect()
    })
}

impl DependencyInsightsModel {
    pub fn set_commit(&mut self, head: &str, parents: &[String]) {
        self.reset(Some((head.to_owned(), parents.first().cloned())));
    }

    pub fn clear(&mut self) {
        self.reset(None);
    }

    pub fn working(&self) -> bool {
        self.working
    }

    pub fn set_working(&mut self) {
        self.reset(None);
        self.working = true;
    }

    fn reset(&mut self, scope: Option<(String, Option<String>)>) {
        self.generation += 1;
        self.scope = scope;
        self.working = false;
        self.summary = None;
        self.summary_failure_reported = false;
        self.reset_detail();
    }

    fn reset_detail(&mut self) {
        self.detail_generation += 1;
        self.detail_failure_reported = false;
        self.detail_for = None;
        self.slots.clear();
        self.tokens = DependencyTokens::default();
        self.released = TokenReleases::default();
        self.token_releases.begin();
    }

    pub fn dismiss_detail(&mut self) {
        self.detail_for = None;
    }

    pub fn scanned(&self, selected: &str) -> bool {
        self.slots.get(selected).is_some_and(|slot| slot.scanned)
    }

    pub fn tracked(&self, selected: &str) -> bool {
        self.slots.contains_key(selected)
    }

    pub fn focus_tokens(&mut self, selected: &str) {
        let Some(insights) = self
            .slots
            .get(selected)
            .and_then(|slot| slot.detail.as_ref())
            .map(|detail| &detail.insights)
            .or_else(|| self.summary.as_ref().map(|summary| &summary.insights))
        else {
            return;
        };
        let summary = self.summary.as_ref();
        let concerns = self
            .slots
            .get(selected)
            .and_then(|slot| slot.detail.as_ref())
            .map(|detail| &detail.license_concerns)
            .or_else(|| summary.map(|summary| &summary.license_concerns));
        self.tokens =
            DependencyTokens::build(selected, insights, &self.released, summary, concerns);
    }

    pub fn begin_token_releases(&mut self) -> Option<TokenReleaseLoad> {
        let rows: Vec<DependencyInsight> = self
            .summary
            .iter()
            .flat_map(|summary| &summary.insights)
            .filter(|insight| insight.resolved.is_some())
            .cloned()
            .collect();
        if rows.is_empty() {
            return None;
        }
        let generation = self.token_releases.begin();
        let offline = self.summary.as_ref().is_some_and(|summary| summary.offline);
        let latest = self.token_releases.latest_handle();
        Some(TokenReleaseLoad { generation, latest, rows, offline })
    }

    pub fn token_releases_admit(&self, generation: u64) -> bool {
        self.token_releases.admits(generation)
    }

    pub fn apply_token_releases(&mut self, generation: u64, fetch: ReleaseFetch) -> Option<Error> {
        if !self.token_releases.admits(generation) {
            return None;
        }
        let ReleaseFetch::Fetched(fetched) = fetch else {
            return None;
        };
        let incident = fetched.incident();
        self.released =
            TokenReleases { rows: fetched.rows, license_concerns: fetched.license_concerns };
        let path = self.tokens.path().to_owned();
        self.focus_tokens(&path);
        incident
    }

    pub fn open_detail(&mut self, selected: &str, name: &str) -> bool {
        self.detail_for = Some((selected.to_owned(), name.to_owned()));
        !self.slots.contains_key(selected)
    }

    pub fn retain_slot(&mut self, selected: Option<&str>) {
        self.slots.retain(|path, _| Some(path.as_str()) == selected);
    }

    pub fn begin_detail(&mut self, path: &str) -> Option<DependencyDetailLoad> {
        let (head, base) = self.scope.clone()?;
        self.detail_failure_reported = false;
        self.detail_generation += 1;
        let generation = self.detail_generation;
        self.slots
            .entry(path.to_owned())
            .and_modify(|slot| {
                slot.generation = generation;
                slot.pending = true;
            })
            .or_insert(DetailSlot { generation, scanned: false, pending: true, detail: None });
        Some(DependencyDetailLoad { generation, head, base })
    }

    pub fn apply_detail(
        &mut self,
        generation: u64,
        scan: bool,
        detail: DependencyDetail,
    ) -> Option<Vec<String>> {
        let slot = self.slots.get_mut(&detail.path)?;
        if slot.generation != generation {
            return None;
        }
        if self.tokens.path() == detail.path {
            let summary = self.summary.as_ref();
            self.tokens = DependencyTokens::build(
                &detail.path,
                &detail.insights,
                &self.released,
                summary,
                Some(&detail.license_concerns),
            );
        }
        if let Some(file) = self
            .summary
            .as_mut()
            .and_then(|summary| summary.files.iter_mut().find(|file| file.path == detail.path))
        {
            *file = summarize_file(&detail.path, &detail.insights);
        }
        let report = detail_report(scan, &detail);
        slot.scanned = scan;
        slot.pending = false;
        slot.detail = Some(detail);
        report
    }

    pub fn line_tokens(&self, path: &str, new_lineno: Option<u32>, text: &str) -> Vec<LineToken> {
        self.tokens.line_tokens(path, new_lineno, text)
    }

    pub fn token_card(&self, key: &str) -> Option<&DependencyCardView> {
        self.tokens.card(key)
    }

    pub fn pointer(&mut self, pointer: TokenPointer) -> Option<(String, bool)> {
        self.tokens.pointer(pointer)
    }

    pub fn clear_token_hover(&mut self) {
        self.tokens.clear_hover();
    }

    pub fn fail_detail(&mut self, path: &str, generation: u64) -> bool {
        let Some(slot) = self.slots.get_mut(path).filter(|slot| slot.generation == generation)
        else {
            return false;
        };
        slot.pending = false;
        if slot.detail.is_none() {
            self.slots.remove(path);
        }
        !std::mem::replace(&mut self.detail_failure_reported, true)
    }

    pub fn begin(&mut self, changed: &[String]) -> Option<DependencyLoad> {
        let (head, base) = self.scope.clone()?;
        let (generation, paths) = self.begin_paths(changed)?;
        Some(DependencyLoad { generation, head, base, paths })
    }

    pub fn begin_working(&mut self, changed: &[String]) -> Option<(u64, Vec<String>)> {
        if self.working { self.begin_paths(changed) } else { None }
    }

    fn begin_paths(&mut self, changed: &[String]) -> Option<(u64, Vec<String>)> {
        self.summary = None;
        self.summary_failure_reported = false;
        self.generation += 1;
        let mut paths: Vec<String> =
            changed.iter().filter(|path| is_dependency_source(path)).cloned().collect();
        paths.sort_unstable();
        paths.dedup();
        if paths.is_empty() {
            return None;
        }
        Some((self.generation, paths))
    }

    pub fn apply(&mut self, generation: u64, summary: DependencyDiffSummary) -> bool {
        if generation != self.generation {
            return false;
        }
        self.summary = Some(summary);
        true
    }

    pub fn fail(&mut self, generation: u64) -> bool {
        if generation != self.generation {
            return false;
        }
        self.summary = None;
        !std::mem::replace(&mut self.summary_failure_reported, true)
    }

    pub fn settle(
        &mut self,
        generation: u64,
        outcome: Result<DependencyDiffSummary>,
    ) -> DependencySettled {
        match outcome {
            Ok(summary) => {
                if self.apply(generation, summary) {
                    DependencySettled::Applied(self.take_failure_report())
                } else {
                    DependencySettled::Quiet
                }
            }
            Err(error) => {
                if self.fail(generation) {
                    DependencySettled::Failed(error)
                } else {
                    DependencySettled::Quiet
                }
            }
        }
    }

    pub fn take_failure_report(&mut self) -> Option<Vec<String>> {
        let summary = self.summary.as_ref()?;
        if self.summary_failure_reported {
            return None;
        }
        let lines = failure_report(summary)?;
        self.summary_failure_reported = true;
        Some(lines)
    }

    pub fn detail_view(&self, selected: &str) -> Option<DependencyDetailView> {
        let (_, name) = self.detail_for.as_ref().filter(|(path, _)| path == selected)?;
        let detail = self.slots.get(selected)?.detail.as_ref()?;
        Some(detail_view(detail, name, None))
    }
}

#[derive(Debug, Clone)]
struct ReleaseFacts {
    latest: String,
    wanted: Option<String>,
    update: Option<UpdateKind>,
    age_days: Option<i64>,
    release_days: BTreeMap<String, i64>,
    today: i64,
    cooldown_ends_day: Option<i64>,
}

#[derive(Debug, Clone)]
pub(super) struct NodeFacts {
    fetched_license: Option<String>,
    facet: StatusFacet,
    status: DependencyStatus,
    unchecked: bool,
    unreported: bool,
    note: StatusNote,
    risk: RiskGroup,
    matched: (StatusFacet, RiskGroup, DependencyStatus),
    severity: Option<SeverityBand>,
    release: Option<ReleaseFacts>,
    findings: Vec<AdvisoryCardView>,
    fixed_from: Option<String>,
    licence: Option<LicenseConcern>,
    declared: Option<String>,
    pub(super) search: String,
}

fn explore_view(state: &InventoryState, node: &DependencyNode, facts: &NodeFacts) -> ExploreView {
    let mut view = state
        .explore
        .view(matches!(node.relation, DependencyRelation::Direct) && node.identity.rewritable());
    view.fix.latest_offered = facts
        .latest()
        .is_some_and(|latest| compare_versions(latest, &node.resolved_version).is_gt());
    view.fix.wanted_offered =
        facts.declared.as_deref().zip(facts.wanted()).is_some_and(|(declared, wanted)| {
            Some(wanted) != facts.latest()
                && is_wanted_update(declared, &node.resolved_version, wanted)
        });
    if view.fix.versions.is_empty() {
        view.fix.versions = facts
            .findings
            .iter()
            .flat_map(|card| card.fixed_in.iter())
            .filter(|version| admits_bump_target(&node.resolved_version, version))
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
    }
    view
}

fn fix_versions(ecosystem: Ecosystem, card: &AdvisoryCardView) -> impl Iterator<Item = &String> {
    card.fixed_in.iter().filter(move |version| {
        clears_advisory(ecosystem, &card.record, version).is_ok_and(|clears| clears)
    })
}

fn release_timeline(
    ecosystem: Ecosystem,
    current: &str,
    facts: &NodeFacts,
) -> Vec<TimelineEntryView> {
    let neutral = |version: &'static str| (version.to_owned(), BadgeTone::Neutral);
    let tagged = facts
        .latest()
        .map(|version| (version, neutral(copy::COMMON_LATEST.as_str())))
        .into_iter()
        .chain(facts.wanted().map(|version| (version, neutral(copy::COMMON_WANTED.as_str()))))
        .chain(facts.findings.iter().flat_map(|card| {
            fix_versions(ecosystem, card)
                .filter(|version| compare_versions(version, current) == Compare::Greater)
                .map(move |version| {
                    (
                        version.as_str(),
                        (copy::dependency_timeline_fixes(&card.id), BadgeTone::Success),
                    )
                })
        }))
        .chain([(current, neutral(copy::COMMON_CURRENT_DERZEIT.as_str()))]);
    let mut entries: Vec<TimelineEntryView> = Vec::new();
    let cooldown = facts
        .release
        .as_ref()
        .and_then(|release| release.cooldown_ends_day)
        .zip(facts.latest())
        .and_then(|(day, latest)| {
            day_label(day).map(|date| {
                (latest, (copy::dependency_timeline_cooldown_ends(&date), BadgeTone::Teal))
            })
        });
    for (version, tag) in tagged.chain(cooldown) {
        match entries.iter_mut().find(|entry| entry.version == version) {
            Some(entry) => entry.tags.push(tag),
            None => entries.push(TimelineEntryView {
                version: version.to_owned(),
                released: facts.release_day(version).and_then(day_label),
                age_days: facts.release_age(version),
                tags: vec![tag],
                current: version == current,
            }),
        }
    }
    entries.sort_by(|left, right| compare_versions(&right.version, &left.version));
    entries
}

fn update_name(kind: UpdateKind) -> ::texts::Text {
    match kind {
        UpdateKind::Major => copy::DEPENDENCY_UPDATE_MAJOR,
        UpdateKind::Minor => copy::DEPENDENCY_UPDATE_MINOR,
        UpdateKind::Patch => copy::DEPENDENCY_UPDATE_PATCH,
    }
}

fn release_changelog(
    from: &str,
    to: Option<&str>,
    ecosystem: Ecosystem,
    facts: &NodeFacts,
) -> (Vec<ChangelogLineView>, bool) {
    let reverted = to.is_some_and(|to| compare_versions(to, from).is_lt());
    let (low, high) = match to {
        Some(to) if reverted => (to, Some(from)),
        _ => (from, to),
    };
    let within = |version: &str| {
        compare_versions(version, low).is_gt()
            && high.is_none_or(|high| compare_versions(version, high).is_le())
    };
    let fixes: Vec<(&str, String)> = facts
        .findings
        .iter()
        .filter(|card| {
            to.is_some_and(|to| {
                clears_advisory(ecosystem, &card.record, to).is_ok_and(|clears| clears)
            })
        })
        .filter_map(|card| {
            let fixed = fix_versions(ecosystem, card)
                .filter(|version| within(version))
                .min_by(|left, right| compare_versions(left, right))?;
            let severity = severity_style(card.band).map(|(label, _)| label);
            Some((fixed.as_str(), copy::dependency_changelog_security(&card.id, severity)))
        })
        .collect();
    let mut versions: Vec<&str> = facts
        .release
        .iter()
        .flat_map(|release| release.release_days.keys().map(String::as_str))
        .chain(fixes.iter().map(|(version, _)| *version))
        .chain(high)
        .filter(|version| within(version))
        .collect();
    versions.sort_by(|left, right| compare_versions(left, right));
    versions.dedup();
    let undated = std::iter::once(low)
        .chain(versions.iter().copied())
        .any(|version| facts.release_day(version).is_none());
    let line = |text, security| ChangelogLineView { text, security };
    let header = to.and_then(|to| {
        let kind = update_name(change_update_kind(from, to)?);
        let text = if reverted {
            copy::dependency_changelog_downgrade(from, to, kind)
        } else {
            copy::dependency_changelog_update(from, to, kind)
        };
        Some(line(text, false))
    });
    let hidden = versions.len().saturating_sub(CHANGELOG_PREVIEW_COUNT);
    let more = (hidden > 0).then(|| line(copy::dependency_changelog_hidden(hidden), false));
    let older = std::iter::once(low).chain(versions.iter().copied());
    let releases = versions.iter().copied().zip(older).skip(hidden).map(|(version, older)| {
        let kind = change_update_kind(older, version);
        let marks: Vec<&str> = fixes
            .iter()
            .filter(|(fixed, _)| *fixed == version)
            .map(|(_, mark)| mark.as_str())
            .collect();
        let shown = bounded_line(version, shared_types::MAX_DEPENDENCY_VERSION_BYTES);
        let day = facts.release_day(version).and_then(day_label);
        let text =
            [Some(shown.as_str()), day.as_deref(), kind.map(update_name).map(|text| text.as_str())]
                .into_iter()
                .flatten()
                .chain(marks.iter().copied())
                .collect::<Vec<_>>()
                .join(symbols::DEPENDENCY_CHANGELOG_SEPARATOR);
        line(text, !marks.is_empty())
    });
    (header.into_iter().chain(more).chain(releases).collect(), undated)
}

pub(super) const NOT_CHECKED_STATUS: DependencyStatus = short_status(
    copy::DEPENDENCY_STATUS_NOT_CHECKED,
    copy::COMMON_NOT_CHECKED,
    BadgeTone::Neutral,
    IconName::Search,
);

const UNMAINTAINED_STATUS: DependencyStatus =
    status_badge(copy::DEPENDENCY_GROUP_UNMAINTAINED, BadgeTone::Info, IconName::TriangleAlert);

const LICENCE_STATUS: DependencyStatus =
    status_badge(copy::COMMON_LICENCE, BadgeTone::Warning, IconName::Scale);

const UP_TO_DATE_STATUS: DependencyStatus =
    status_badge(copy::COMMON_UP_TO_DATE, BadgeTone::Success, IconName::Check);

pub(super) const NO_KNOWN_PROBLEM_STATUS: DependencyStatus =
    status_badge(copy::DEPENDENCY_STATUS_CLEAR, BadgeTone::Success, IconName::Check);

const POLICY_FAILED_STATUS: DependencyStatus = status_badge(
    copy::DEPENDENCY_STATUS_POLICY_FAILED,
    BadgeTone::Warning,
    IconName::TriangleAlert,
);

pub(super) fn package_state(
    need: NeedGroup,
    status: DependencyStatus,
    licence: Option<&LicenseConcern>,
) -> (NeedGroup, DependencyStatus) {
    match licence {
        Some(concern) if need != NeedGroup::Problem && concern.does_not_fit() => {
            (NeedGroup::Licence, LICENCE_STATUS)
        }
        Some(LicenseConcern::RulesUnread) if need == NeedGroup::Fine => {
            (NeedGroup::NotChecked, NOT_CHECKED_STATUS)
        }
        _ => (need, status),
    }
}

impl NodeFacts {
    fn license<'a>(&'a self, node: &'a DependencyNode) -> Option<&'a str> {
        node.license.as_deref().or(self.fetched_license.as_deref())
    }

    fn state(&self) -> (NeedGroup, DependencyStatus) {
        let need = match NeedGroup::of(self.risk) {
            NeedGroup::Fine if self.facet == StatusFacet::Unmaintained => NeedGroup::Unmaintained,
            need => need,
        };
        package_state(need, self.status, self.licence.as_ref())
    }

    fn need(&self) -> NeedGroup {
        self.state().0
    }

    fn shown(&self) -> DependencyStatus {
        self.state().1
    }

    fn node_state(
        &self,
        node: &DependencyNode,
        version: &str,
    ) -> std::result::Result<NodeState, std::num::TryFromIntError> {
        let (need, status) = self.state();
        let advisories = u32::try_from(self.findings.len())?;
        let licence_gap = match self.licence {
            Some(LicenseConcern::Unknown) => Some(&LicenseConcern::Unknown),
            Some(LicenseConcern::RulesUnread) => Some(&LicenseConcern::RulesUnread),
            _ => None,
        };
        let troubled = need.is_problem();
        let held = self.license(node).filter(|_| node.resolved_version == version);
        let license = held.map(str::to_owned);
        Ok(NodeState { status, advisories, troubled, licence_gap, license })
    }

    fn help_lines(&self, ecosystem: Ecosystem, direct: bool, chain: &[String]) -> Vec<String> {
        let need = self.need();
        let fix = match need {
            NeedGroup::Unmaintained => Some(copy::DEPENDENCY_HELP_UNMAINTAINED.to_string()),
            NeedGroup::Problem => Some(match &self.fixed_from {
                Some(version) if direct => copy::dependency_help_update(version),
                Some(version) => copy::dependency_help_fixed(version),
                None => copy::DEPENDENCY_HELP_NO_FIX.to_string(),
            }),
            _ => None,
        };
        let stays = self.fixed_from.as_deref().and_then(|chosen| self.staying(ecosystem, chosen));
        let licence = self
            .licence
            .as_ref()
            .filter(|concern| concern.does_not_fit())
            .map(|_| copy::DEPENDENCY_HELP_LICENCE.to_string());
        let through = chain
            .get(1)
            .filter(|_| !direct && need.is_problem())
            .map(copy::dependency_help_through);
        fix.into_iter().chain(stays).chain(licence).chain(through).collect()
    }

    fn staying(&self, ecosystem: Ecosystem, chosen: &str) -> Option<String> {
        let mut open = self
            .findings
            .iter()
            .map(|card| &card.record)
            .filter(|record| !clears_advisory(ecosystem, record, chosen).is_ok_and(|clears| clears))
            .peekable();
        open.peek()?;
        let unmaintained = open.all(|record| record.notice == Some(AdvisoryNotice::Unmaintained));
        Some(
            match unmaintained {
                true => copy::DEPENDENCY_HELP_STAYS_UNMAINTAINED,
                false => copy::DEPENDENCY_HELP_STAYS_UNFIXED,
            }
            .to_string(),
        )
    }

    fn forget_release_status(&mut self) {
        (self.facet, self.risk, self.status) = self.matched;
        self.note = StatusNote::None;
        if let Some(release) = &mut self.release {
            release.cooldown_ends_day = None;
        }
    }

    fn status_unreported(&self) -> bool {
        self.unreported && matches!(self.risk, RiskGroup::Unassessed | RiskGroup::UpToDate)
    }

    fn latest(&self) -> Option<&str> {
        self.release.as_ref().map(|release| release.latest.as_str())
    }

    fn wanted(&self) -> Option<&str> {
        self.release.as_ref().and_then(|release| release.wanted.as_deref())
    }

    fn update(&self) -> Option<UpdateKind> {
        self.release.as_ref().and_then(|release| release.update)
    }

    fn release_day(&self, version: &str) -> Option<i64> {
        self.release.as_ref().and_then(|release| release.release_days.get(version).copied())
    }

    fn release_age(&self, version: &str) -> Option<i64> {
        self.release.as_ref().and_then(|release| {
            release.release_days.get(version).map(|day| release.today.saturating_sub(*day))
        })
    }

    fn age(&self) -> Option<i64> {
        self.release.as_ref().and_then(|release| release.age_days)
    }

    pub(super) fn subject<'a>(
        &self,
        package: usize,
        node: &'a DependencyNode,
        used_in: &'a [String],
        query: &str,
    ) -> FacetSubject<'a> {
        FacetSubject {
            package,
            ecosystem: node.identity.ecosystem,
            used_in,
            status: Some(match self.need() {
                NeedGroup::Licence => StatusFacet::Licence,
                NeedGroup::NotChecked => StatusFacet::Unassessed,
                _ => self.facet,
            }),
            update: self.update(),
            relation: Some(RelationFacet::of(&node.relation)),
            change: None,
            in_query: query.is_empty() || self.search.contains(query),
        }
    }

    fn apply_status(&mut self, status: &ReleaseStatus, today: i64) {
        if self.facet == StatusFacet::Unmaintained {
            return;
        }
        match status {
            ReleaseStatus::PolicyEvaluationFailed => {
                self.facet = StatusFacet::Unassessed;
                self.status = POLICY_FAILED_STATUS;
                self.note = StatusNote::None;
                self.risk = RiskGroup::EvaluationFailed;
            }
            ReleaseStatus::Evaluated { status: UpdateStatus::UpToDate, .. } => {
                if self.facet != StatusFacet::Vulnerable
                    && self.matched.0 == StatusFacet::NoKnownProblem
                {
                    self.facet = StatusFacet::UpToDate;
                    self.status = UP_TO_DATE_STATUS;
                    self.risk = RiskGroup::UpToDate;
                }
            }
            ReleaseStatus::Evaluated { status, risk } => {
                self.facet = StatusFacet::of(status);
                (self.status, self.note) = update_status_parts(status, today);
                self.risk = *risk;
            }
        }
    }
}

fn update_status_parts(status: &UpdateStatus, today: i64) -> (DependencyStatus, StatusNote) {
    let marker = |text: &str, tone| StatusNote::Marker(text.to_owned(), tone);
    let version = |version: &str| marker(version, BadgeTone::Neutral);
    let days = |days: i64| StatusNote::Inline(copy::common_d_left(days));
    let waived = |expires: Option<i64>| {
        expires.map_or(StatusNote::None, |day| {
            marker(&copy::common_d_left(day.saturating_sub(today)), BadgeTone::Neutral)
        })
    };
    match status {
        UpdateStatus::UpToDate => (UP_TO_DATE_STATUS, StatusNote::None),
        UpdateStatus::Vulnerable { cooldown_bypassed } => (
            VULNERABLE_STATUS,
            if *cooldown_bypassed {
                marker(copy::DEPENDENCY_STATUS_COOLDOWN_BYPASSED.as_str(), BadgeTone::Warning)
            } else {
                StatusNote::None
            },
        ),
        UpdateStatus::Waived { expires_day } => (
            status_badge(copy::DEPENDENCY_STATUS_WAIVED, BadgeTone::Accent, IconName::EyeOff),
            waived(*expires_day),
        ),
        UpdateStatus::Accepted { until_day } => (
            status_badge(
                copy::DEPENDENCY_STATUS_RISK_ACCEPTED,
                BadgeTone::Accent,
                IconName::EyeOff,
            ),
            day_label(*until_day).map_or(StatusNote::None, |date| {
                StatusNote::Inline(copy::dependency_status_until(&date))
            }),
        ),
        UpdateStatus::Cooling { days_left } => (
            status_badge(copy::DEPENDENCY_STATUS_COOLING, BadgeTone::Teal, IconName::Clock),
            days_left.map_or_else(
                || StatusNote::Inline(copy::DEPENDENCY_STATUS_RELEASE_DATE_UNKNOWN.to_owned()),
                days,
            ),
        ),
        UpdateStatus::Deferred { days_left } => (
            status_badge(copy::DEPENDENCY_STATUS_DEFERRED, BadgeTone::Info, IconName::Clock),
            days_left.map_or(StatusNote::None, days),
        ),
        UpdateStatus::Skipped { version: skipped, .. } => (
            status_badge(copy::COMMON_SKIPPED, BadgeTone::Accent, IconName::EyeOff),
            version(skipped),
        ),
        UpdateStatus::Stayed { version: stayed, .. } => (
            status_badge(copy::DEPENDENCY_STATUS_STAYED, BadgeTone::Accent, IconName::EyeOff),
            version(stayed),
        ),
        UpdateStatus::Outdated { lapsed } => (
            status_badge(copy::COMMON_OUTDATED, BadgeTone::Warning, IconName::CircleDot),
            lapsed.map_or(StatusNote::None, |_| {
                marker(copy::DEPENDENCY_STATUS_LAPSED.as_str(), BadgeTone::Warning)
            }),
        ),
    }
}

fn head_profile(load: &InventoryLoad, delta: &DependencyDelta) -> Option<DeltaProfile> {
    match load {
        InventoryLoad::Ready(data) => data.profile(delta),
        _ => None,
    }
}

#[derive(Debug)]
struct InventoryData {
    nodes: Arc<Vec<DependencyNode>>,
    by_identity: Arc<HashMap<DependencyIdentity, usize>>,
    facts: Arc<Vec<NodeFacts>>,
    manifests: Vec<String>,
    advisories_matched: bool,
    releases_offline: bool,
    advisories_missing: bool,
    licence_rules_unread: bool,
    releases_checked_millis: Option<i64>,
    releases_unchecked: usize,
    advisory_npm_packages: BTreeSet<String>,
    shape: ShapeMemo,
    compared: ShapeMemo,
    menu_node: Cell<Option<(usize, Option<usize>)>>,
    loaded: LoadedRows,
    transitive: Vec<DependencyInsight>,
    risk: BTreeMap<NeedGroup, usize>,
    packages: Packages,
}

impl InventoryData {
    fn release_rows(&self) -> Vec<DependencyInsight> {
        self.loaded.direct.iter().chain(&self.transitive).cloned().collect()
    }

    fn profile(&self, delta: &DependencyDelta) -> Option<DeltaProfile> {
        let (node, facts) = self.node_at(self.head_index(delta)?)?;
        Some(DeltaProfile {
            need: facts.need(),
            risk: facts.risk,
            status: facts.facet,
            relation: RelationFacet::of(&node.relation),
            cell: DeltaStatus { status: facts.shown(), unreported: facts.status_unreported() },
            known: facts.findings.iter().map(|card| card.id.clone()).collect(),
        })
    }

    fn node_state(&self, identity: &DependencyIdentity, version: &str) -> Result<NodeState> {
        use shared_errors::DependencyInsightsRejection as Rejection;
        let missing = || Error::DependencyInsights {
            reason: Rejection::InventoryIdentityMissing { package: identity.name.clone() },
        };
        let invalid = || Error::DependencyInsights {
            reason: Rejection::InventoryStatusInvalid { package: identity.name.clone() },
        };
        let key = self.key_of(identity, version).ok_or_else(missing)?;
        let node = self.nodes.get(key).ok_or_else(invalid)?;
        let facts = self.facts.get(key).ok_or_else(invalid)?;
        facts.node_state(node, version).map_err(|_| invalid())
    }

    fn key_of(&self, identity: &DependencyIdentity, version: &str) -> Option<usize> {
        let first = *self.by_identity.get(identity)?;
        if self.nodes.get(first)?.resolved_version == version {
            return Some(first);
        }
        self.nodes
            .iter()
            .position(|node| node.identity == *identity && node.resolved_version == version)
    }

    fn head_index(&self, delta: &DependencyDelta) -> Option<usize> {
        self.key_of(&delta.identity, delta.to.as_deref()?)
    }

    fn node_at(&self, key: usize) -> Option<(&DependencyNode, &NodeFacts)> {
        Some((self.nodes.get(key)?, self.facts.get(key)?))
    }

    fn refresh_risk(&mut self) {
        let mut worst: BTreeMap<usize, NeedGroup> = BTreeMap::new();
        for (key, facts) in self.facts.iter().enumerate() {
            let need = facts.need();
            let entry = worst.entry(self.packages.of(key)).or_insert(need);
            *entry = need.min(*entry);
        }
        self.risk.clear();
        for need in worst.into_values() {
            *self.risk.entry(need).or_default() += 1;
        }
    }

    fn describe(&self, view: &mut DependencyInventoryView, state: &InventoryState) {
        view.policies = policy_views(&state.policies, state.today, &self.nodes);
        view.cooldown = state.cooldown;
        view.overrides_open = state.overrides_open;
        view.syncing = state.syncing;
        view.licence_rules_unread = self.licence_rules_unread;
        view.manifests = self.manifests.len();
        view.packages = self.packages.count();
        view.versions = self.facts.iter().any(|facts| facts.release.is_some());
        view.risk = self
            .risk
            .iter()
            .map(|(&risk, &count)| {
                let syncing = state.syncing || state.reevaluating || state.releases_pending;
                (risk_label(risk, syncing).as_str(), count, risk_tone(risk))
            })
            .collect();
        view.unchecked_reason = self.unchecked_reason(state).map(|text| text.as_str());
        self.blank_unknown_counts(view, state);
        view.advisories_status = if state.syncing || state.matching {
            Some(copy::DEPENDENCY_DATA_SYNCING.to_owned())
        } else if self.advisories_missing || !self.advisories_matched {
            Some(copy::COMMON_NOT_CHECKED_NICHT_GEPRUEFT.to_owned())
        } else if self.releases_offline {
            let local = self.data_millis().map_or_else(
                || copy::DEPENDENCY_DATA_LOCAL.to_owned(),
                |millis| format!("{}, {}", copy::DEPENDENCY_DATA_LOCAL, age_of(millis)),
            );
            Some(format!("{local}, {}", copy::DEPENDENCY_VERSIONS_UNKNOWN))
        } else {
            self.releases_checked_millis.map(|millis| {
                let checked = age_of(millis);
                match self.releases_unchecked {
                    0 => checked,
                    count => {
                        format!(
                            "{checked}, {count} {}",
                            copy::COMMON_NOT_CHECKED_NICHT_GEPRUEFT.as_str()
                        )
                    }
                }
            })
        };
    }

    fn data_millis(&self) -> Option<i64> {
        self.releases_checked_millis.or_else(|| {
            self.loaded
                .direct
                .iter()
                .chain(&self.transitive)
                .filter_map(|insight| insight.provenance.fetched_at_millis)
                .max()
        })
    }

    fn unchecked_reason(&self, state: &InventoryState) -> Option<::texts::Text> {
        let settled =
            !(state.syncing || state.matching || state.reevaluating || state.releases_pending);
        (settled && self.risk.contains_key(&NeedGroup::NotChecked)).then(|| {
            let mut unchecked =
                self.facts.iter().filter(|facts| facts.need() == NeedGroup::NotChecked);
            if unchecked.all(|facts| matches!(facts.licence, Some(LicenseConcern::RulesUnread))) {
                return copy::DEPENDENCY_LICENCE_RULES_UNREAD;
            }
            match (self.advisories_missing, self.releases_offline) {
                (true, true) => copy::DEPENDENCY_UNCHECKED_OFFLINE,
                (true, false) => copy::DEPENDENCY_UNCHECKED_DOWNLOAD,
                (false, _) => copy::DEPENDENCY_UNCHECKED_OTHER,
            }
        })
    }

    fn blank_unknown_counts(&self, view: &mut DependencyInventoryView, state: &InventoryState) {
        let looked_up = self.releases_checked_millis.is_some()
            && self.releases_unchecked == 0
            && !self.releases_offline
            || self.facts.iter().any(|facts| facts.release.is_some());
        let versions_known = looked_up && !state.reevaluating;
        let unmatched = self.advisories_missing;
        view.facets
            .iter_mut()
            .flat_map(|group| &mut group.rows)
            .filter(|row| {
                let advisory = matches!(
                    row.value,
                    FacetValue::Status(StatusFacet::Vulnerable | StatusFacet::Unmaintained)
                );
                row.count == Some(0)
                    && (!versions_known && row.value.needs_versions(state.compare)
                        || unmatched && advisory)
            })
            .for_each(|row| row.count = None);
    }

    fn forget_release_statuses(&mut self) {
        self.shape.take();
        self.compared.take();
        Arc::make_mut(&mut self.facts).iter_mut().for_each(NodeFacts::forget_release_status);
        self.refresh_risk();
    }

    fn apply_releases(&mut self, fetch: ReleaseFetch) {
        self.shape.take();
        self.compared.take();
        match fetch {
            ReleaseFetch::Offline => self.releases_offline = true,
            ReleaseFetch::Fetched(fetched) => {
                self.releases_checked_millis = Some(fetched.fetched_at_millis);
                self.releases_unchecked = fetched.unchecked;
                let by_node: std::collections::HashMap<_, _> = fetched
                    .rows
                    .iter()
                    .map(|row| ((&row.identity, row.resolved_version.as_str()), row))
                    .collect();
                let concerns: HashMap<_, _> = fetched
                    .license_concerns
                    .iter()
                    .map(|known| ((&known.identity, known.version.as_str()), &known.concern))
                    .collect();
                for (node, facts) in self.nodes.iter().zip(Arc::make_mut(&mut self.facts)) {
                    let Some(row) = by_node.get(&(&node.identity, node.resolved_version.as_str()))
                    else {
                        continue;
                    };
                    facts.release = Some(ReleaseFacts {
                        latest: row.latest.clone(),
                        wanted: row.wanted.clone(),
                        update: row.update,
                        age_days: row
                            .latest_release_day
                            .map(|day| fetched.today.saturating_sub(day)),
                        release_days: row.release_days.clone(),
                        today: fetched.today,
                        cooldown_ends_day: match &row.status {
                            ReleaseStatus::Evaluated {
                                status: UpdateStatus::Cooling { days_left: Some(days_left) },
                                ..
                            } => Some(fetched.today.saturating_add(*days_left)),
                            _ => None,
                        },
                    });
                    facts.apply_status(&row.status, fetched.today);
                    if node.license.is_none() && row.license.is_some() {
                        facts.fetched_license.clone_from(&row.license);
                        let key = (&node.identity, node.resolved_version.as_str());
                        facts.licence = concerns.get(&key).map(|concern| (*concern).clone());
                    }
                }
            }
        }
        self.refresh_risk();
    }
}

#[derive(Debug, Default)]
enum InventoryLoad {
    #[default]
    Idle,
    Loading,
    Ready(Box<InventoryData>),
    Unavailable(DependencyUnavailable),
    Failed,
}

#[derive(Debug, Default)]
enum CompareLoad {
    #[default]
    Idle,
    Loading,
    Ready(Box<CompareResult>),
    Unavailable(DependencyUnavailable),
}

#[derive(Debug, Default)]
enum OriginLoad {
    #[default]
    Idle,
    Loading,
    Found(DependencyOrigin),
    Absent,
    Unknown,
    Unavailable,
}

#[derive(Debug)]
struct TabDetail {
    key: usize,
    identity: DependencyIdentity,
    generation: u64,
    revisions: (u64, u64, String),
    detail: Option<DependencyDetail>,
}

#[derive(Debug, Default)]
struct InventoryState {
    forest: ForestState,
    loads: LoadGate,
    matching: bool,
    stored: bool,
    reevaluating: bool,
    releases_pending: bool,
    listed: Option<MatchedInventory>,
    policy_loads: LoadGate,
    compares: LoadGate,
    details: LoadGate,
    origins: LoadGate,
    explore: ExploreState,
    loaded_head: String,
    load: InventoryLoad,
    compare_load: CompareLoad,
    origin: OriginLoad,
    facets: Vec<FacetValue>,
    policies: Vec<DependencyPolicy>,
    cooldown: DependencyCooldown,
    overrides_open: bool,
    manifests_open: bool,
    syncing: bool,
    cooldown_saving: bool,
    today: i64,
    query: String,
    compare: bool,
    sidebar_hidden: bool,
    flat: bool,
    sort: DependencySort,
    group_toggles: BTreeSet<NeedGroup>,
    menu: Option<usize>,
    places: Option<usize>,
    ref_menu: Option<(RefSide, Vec<String>)>,
    ref_search: CommandPalette,
    compare_selected: Option<usize>,
    base: String,
    head: String,
    selected: Option<TabDetail>,
    reopening: Option<DependencyIdentity>,
    selection_refused: bool,
    form: Option<PolicyDraft>,
}

impl InventoryState {
    fn data(&self) -> Option<&InventoryData> {
        match &self.load {
            InventoryLoad::Ready(data) => Some(data),
            _ => None,
        }
    }

    fn result(&self) -> Option<&CompareResult> {
        match &self.compare_load {
            CompareLoad::Ready(result) => Some(result),
            _ => None,
        }
    }

    fn normalised_query(&self) -> String {
        self.query.trim().to_lowercase()
    }

    fn filtered(&self) -> bool {
        !self.facets.is_empty() || !self.query.trim().is_empty()
    }

    fn checking(&self) -> bool {
        self.matching && !self.stored
    }

    fn group_view(&self, group: NeedGroup, count: usize, collapsed: bool) -> DependencyGroupView {
        let syncing = self.syncing || self.reevaluating || self.releases_pending;
        let label =
            if self.checking() { copy::COMMON_CHECKING } else { risk_label(group, syncing) };
        DependencyGroupView { group, label: label.as_str(), count, collapsed }
    }

    fn drop_selection(&mut self) {
        self.details.begin();
        self.origins.begin();
        self.explore.reset();
        self.selected = None;
        self.form = None;
        self.origin = OriginLoad::Idle;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyInventoryLoad {
    pub generation: u64,
    pub head: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyCompareLoad {
    pub generation: u64,
    pub base: String,
    pub head: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencySelection {
    pub generation: u64,
    pub origin_generation: u64,
    pub explore_generation: u64,
    pub manifest: String,
    pub identity: DependencyIdentity,
    pub head: String,
    pub base: Option<String>,
    pub detail_ready: bool,
    pub loaded: Option<LoadedRows>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyInventoryRowView {
    pub key: PackageId,
    pub name: String,
    pub version: String,
    pub ecosystem: &'static str,
    pub manifest: String,
    pub direct: bool,
    pub wanted: Option<String>,
    pub latest: Option<String>,
    pub age_days: Option<i64>,
    pub update: Option<(&'static str, BadgeTone, bool)>,
    pub advisories: usize,
    pub severity: Option<SeverityBand>,
    pub stay_allowed: bool,
    pub policy_actions: Vec<(PolicyKind, String)>,
    pub status: DependencyStatus,
    pub advisories_unchecked: bool,
    pub status_unreported: bool,
    pub ecosystem_tone: BadgeTone,
    pub status_note: StatusNote,
    pub selected: bool,
    pub menu_open: bool,
    pub places: Option<Vec<String>>,
    pub places_open: bool,
    pub why: Option<String>,
    pub fixed_from: Option<String>,
    pub versions: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DependencyGroupView {
    pub group: NeedGroup,
    pub label: &'static str,
    pub count: usize,
    pub collapsed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DependencyLineView {
    Tree {
        position: usize,
        row: Box<DependencyInventoryRowView>,
        tree: Box<super::dependency_explore::TreeRowView>,
    },
    Family {
        position: usize,
        tree: Box<super::dependency_explore::TreeRowView>,
    },
    Message(String),
    Group(DependencyGroupView),
    Row(Box<DependencyInventoryRowView>),
    Delta(Box<DependencyDeltaRowView>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum DependencyInventoryBody {
    #[default]
    Loading,
    Blank,
    Unavailable(&'static str),
    NoManifests,
    NoMatches,
    Rows {
        lines: Vec<DependencyLineView>,
        total: usize,
        first: usize,
        shown: usize,
    },
    Delta {
        lines: Vec<DependencyLineView>,
        total: usize,
        first: usize,
        shown: usize,
    },
    Identical,
    PickBase,
    SameRef,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DependencyInventoryView {
    pub tree_mode: bool,
    pub body: DependencyInventoryBody,
    pub facets: Vec<FacetGroupView>,
    pub policies: Vec<DependencyPolicyView>,
    pub cooldown: DependencyCooldown,
    pub overrides_open: bool,
    pub syncing: bool,
    pub filtered: bool,
    pub summary: Option<DependencyCompareSummary>,
    pub sort: DependencySort,
    pub advisories_status: Option<String>,
    pub licence_rules_unread: bool,
    pub manifests: usize,
    pub packages: usize,
    pub versions: bool,
    pub only_problems: Option<bool>,
    pub risk: Vec<(&'static str, usize, BadgeTone)>,
    pub unchecked_reason: Option<&'static str>,
}

fn age_of(millis: i64) -> String {
    relative_short(millis / MILLIS_PER_SECOND, epoch_seconds(SystemTime::now()))
}

fn node_facts(
    node: &DependencyNode,
    insights: &HashMap<&str, Vec<&DependencyInsight>>,
) -> NodeFacts {
    let insight = insights
        .get(node.identity.name.as_str())
        .and_then(|named| named.iter().find(|insight| insight.identity == node.identity))
        .copied();
    let status = insight.map_or(DependencyInsightStatus::Unknown, |insight| insight.status);
    let shown = insight.map_or_else(
        || status_copy(Some(status)),
        |insight| insight_state(status, insight.provenance.freshness),
    );
    let matched = match status {
        DependencyInsightStatus::Vulnerable
            if insight.is_some_and(|insight| only_unmaintained(&insight.findings)) =>
        {
            (StatusFacet::Unmaintained, RiskGroup::NoKnownProblem, UNMAINTAINED_STATUS)
        }
        DependencyInsightStatus::Vulnerable => {
            (StatusFacet::Vulnerable, RiskGroup::Vulnerable, VULNERABLE_STATUS)
        }
        _ if shown == NO_KNOWN_PROBLEM_STATUS => {
            (StatusFacet::NoKnownProblem, RiskGroup::NoKnownProblem, shown)
        }
        _ => (StatusFacet::Unassessed, RiskGroup::Unassessed, shown),
    };
    let findings = insight.map_or_else(Vec::new, advisory_cards);
    let (facet, risk, shown) = matched;
    let records = findings.iter().map(|card| &card.record).filter(|record| has_remedy(record));
    let fixed_from = first_clear_version(node.identity.ecosystem, records, &node.resolved_version)
        .map(str::to_owned);
    NodeFacts {
        fetched_license: None,
        facet,
        status: shown,
        matched,
        unchecked: !matches!(
            status,
            DependencyInsightStatus::Clear | DependencyInsightStatus::Vulnerable
        ),
        unreported: matches!(
            status,
            DependencyInsightStatus::Unknown | DependencyInsightStatus::Offline
        ),
        note: StatusNote::None,
        risk,
        severity: insight.and_then(top_severity),
        release: None,
        findings,
        fixed_from,
        licence: None,
        declared: insight.map(|insight| insight.declared.raw.clone()),
        search: node.identity.name.to_lowercase(),
    }
}

fn has_remedy(record: &AdvisoryFinding) -> bool {
    let bounded = record
        .affected_ranges
        .iter()
        .all(|range| range.fixed.is_some() || range.last_affected.is_some());
    let listed = !record.affected_ranges.is_empty() || !record.affected_versions.is_empty();
    !record.fixed_versions.is_empty() || listed && bounded
}

pub(super) fn only_unmaintained(findings: &[AdvisoryFinding]) -> bool {
    let mut live = findings.iter().filter(|finding| !finding.withdrawn).peekable();
    live.peek().is_some()
        && live.all(|finding| finding.notice == Some(AdvisoryNotice::Unmaintained))
}

pub(super) fn licence_label(
    license: Option<&str>,
    concern: Option<&LicenseConcern>,
) -> Option<String> {
    let Some(license) = license else {
        return Some(copy::DEPENDENCY_LICENCE_UNKNOWN.to_string());
    };
    let shown = bounded_line(license, shared_types::MAX_DEPENDENCY_LICENSE_BYTES);
    match concern {
        Some(LicenseConcern::Unknown) => Some(copy::dependency_licence_unrecognised(shown)),
        Some(LicenseConcern::RulesUnread) => Some(copy::dependency_licence_unchecked(shown)),
        _ => None,
    }
}

pub fn licence_reason(license: Option<&str>, concern: &LicenseConcern) -> Option<String> {
    match concern {
        LicenseConcern::StrongerThanRepository { repository } => {
            license.map(|license| copy::dependency_why_licence_stronger(license, repository))
        }
        LicenseConcern::RefusedByDenyToml => license.map(copy::dependency_why_licence_refused),
        LicenseConcern::NotOpenSource => license.map(copy::dependency_why_licence_closed),
        LicenseConcern::RepositoryUnknown => {
            license.map(copy::dependency_why_licence_repository_unknown)
        }
        LicenseConcern::RulesUnread | LicenseConcern::Unknown => None,
    }
}

fn top_severity(insight: &DependencyInsight) -> Option<SeverityBand> {
    insight
        .findings
        .iter()
        .filter(|finding| !finding.withdrawn)
        .filter_map(|finding| severity_band(&finding.severity))
        .max()
}

pub(super) fn advisory_cards(insight: &DependencyInsight) -> Vec<AdvisoryCardView> {
    insight
        .findings
        .iter()
        .filter(|finding| !finding.withdrawn)
        .map(|finding| AdvisoryCardView {
            id: finding.identifier.primary.clone(),
            band: severity_band(&finding.severity),
            summary: advisory_passage(&finding.summary),
            fixed_in: finding.fixed_versions.clone(),
            link: advisory_link(finding),
            record: finding.clone(),
        })
        .collect()
}

pub(super) fn advisory_passage(summary: &str) -> String {
    bounded_passage(summary, shared_types::MAX_ADVISORY_SUMMARY_BYTES).replace('`', "")
}

fn advisory_link(finding: &AdvisoryFinding) -> Option<AdvisoryLink> {
    let secure = || finding.links.iter().filter_map(|link| secure_web_url(link));
    let url = secure()
        .find(|url| url.as_str().contains(&finding.identifier.primary))
        .or_else(|| secure().next())?;
    let host = url.host_str()?.to_owned();
    Some(AdvisoryLink { address: url.into(), host })
}

fn policy_actions(
    state: &InventoryState,
    current: &str,
    facts: &NodeFacts,
) -> Vec<(PolicyKind, String)> {
    let Some(latest) = facts.latest().filter(|_| !state.stored) else {
        return Vec::new();
    };
    let kinds: &[PolicyKind] = match facts.update() {
        Some(_) => &POLICY_KINDS,
        None if facts.findings.is_empty() => &[],
        None => &[PolicyKind::Waiver],
    };
    kinds
        .iter()
        .map(|&kind| (kind, copy::dependency_policy_action(kind, current, latest)))
        .collect()
}

fn inventory_row_view(
    key: usize,
    node: &DependencyNode,
    facts: &NodeFacts,
    state: &InventoryState,
) -> DependencyInventoryRowView {
    let update = facts.update().map(|update| {
        let tone = match update {
            UpdateKind::Patch => BadgeTone::Info,
            UpdateKind::Minor => BadgeTone::Accent,
            UpdateKind::Major => BadgeTone::Pink,
        };
        (update_name(update).as_str(), tone, update == UpdateKind::Major)
    });
    let awaited = state.reevaluating || state.releases_pending && facts.unreported;
    let pending = state.checking() || (awaited && facts.risk == RiskGroup::Unassessed);
    let packages = state.data().map(|data| &data.packages);
    let places = packages.map(|packages| packages.places(key)).filter(|places| places.len() > 1);
    DependencyInventoryRowView {
        places: places.map(<[String]>::to_vec),
        places_open: state.places == Some(key),
        why: if pending { None } else { row_note(facts, facts.license(node), state) },
        fixed_from: facts.fixed_from.clone(),
        versions: state
            .data()
            .is_some_and(|data| data.facts.iter().any(|facts| facts.release.is_some())),
        key: PackageId::of(&node.identity),
        name: bounded_line(&node.identity.name, shared_types::MAX_DEPENDENCY_NAME_BYTES),
        version: node.resolved_version.clone(),
        ecosystem: ecosystem_tag(node.identity.ecosystem).as_str(),
        ecosystem_tone: ecosystem_tone(node.identity.ecosystem),
        manifest: node.manifest.clone(),
        direct: matches!(node.relation, DependencyRelation::Direct),
        wanted: facts.wanted().map(str::to_owned),
        latest: facts.latest().map(str::to_owned),
        age_days: facts.age(),
        update,
        advisories: facts.findings.len(),
        severity: facts.severity,
        stay_allowed: matches!(facts.update(), Some(UpdateKind::Major)),
        policy_actions: policy_actions(state, &node.resolved_version, facts),
        status: if pending {
            status_badge(copy::COMMON_CHECKING, BadgeTone::Neutral, IconName::Clock)
        } else {
            facts.shown()
        },
        advisories_unchecked: state.checking() || facts.unchecked,
        status_unreported: pending || facts.status_unreported(),
        status_note: if pending { StatusNote::None } else { facts.note.clone() },
        selected: state.selected.as_ref().is_some_and(|selected| {
            packages.map_or(selected.key == key, |packages| {
                packages.of(selected.key) == packages.of(key)
            })
        }),
        menu_open: state.menu == Some(key),
    }
}

fn detail_report(scan: bool, detail: &DependencyDetail) -> Option<Vec<String>> {
    let mut report = scan.then(|| failure_lines(&detail.insights)).flatten();
    if let Some(failure) = &detail.license_failure {
        report.get_or_insert_default().push(copy::dependency_licence_rules_detail(failure));
    }
    report
}

fn row_note(facts: &NodeFacts, license: Option<&str>, state: &InventoryState) -> Option<String> {
    let label = license.and_then(|license| licence_label(Some(license), facts.licence.as_ref()));
    if facts.need() == NeedGroup::NotChecked
        && matches!(facts.licence, Some(LicenseConcern::RulesUnread))
    {
        return label;
    }
    why_line(facts, license, state)
        .into_iter()
        .chain(label)
        .reduce(|why, label| format!("{why}, {label}"))
}

fn why_line(facts: &NodeFacts, license: Option<&str>, state: &InventoryState) -> Option<String> {
    if facts.need() == NeedGroup::Licence {
        return facts.licence.as_ref().and_then(|concern| licence_reason(license, concern));
    }
    if let Some(card) = facts.findings.iter().max_by_key(|card| card.band) {
        return (!card.summary.is_empty()).then(|| card.summary.clone());
    }
    match facts.need() {
        NeedGroup::Problem
        | NeedGroup::Licence
        | NeedGroup::Unmaintained
        | NeedGroup::Fine
        | NeedGroup::Added
        | NeedGroup::Removed => None,
        NeedGroup::Update => facts.latest().map(copy::dependency_why_newer),
        NeedGroup::NotChecked => {
            let reason = state
                .data()
                .and_then(|data| data.unchecked_reason(state))
                .filter(|_| facts.status == NOT_CHECKED_STATUS);
            reason.or(Some(facts.status.text)).map(|text| text.to_string())
        }
    }
}

pub fn read_notices(read: &DependencyInventoryRead) -> Vec<Notice> {
    let (licenses, documents): (Vec<_>, Vec<_>) = read.notices.iter().partition(|notice| {
        matches!(
            notice,
            DependencyNotice::UnreadableLicenses { .. }
                | DependencyNotice::UnreadableLicenseRules { .. }
        )
    });
    let (skipped, lockfile): (Vec<_>, Vec<_>) = documents
        .into_iter()
        .partition(|notice| matches!(notice, DependencyNotice::UnreadableManifest { .. }));
    let group = |summary: &str, notices: Vec<&DependencyNotice>| {
        (!notices.is_empty()).then(|| {
            Notice::warning(
                summary,
                notices.into_iter().map(copy::dependency_notice_line).collect(),
            )
        })
    };
    let omission = read_omission(read)
        .map(|text| Notice::warning(copy::DEPENDENCY_OMISSION_NOTICE, vec![text.to_owned()]));
    [
        group(copy::DEPENDENCY_LOCKFILE_NOTICE.as_str(), lockfile),
        group(copy::DEPENDENCY_MANIFEST_NOTICE.as_str(), skipped),
        group(copy::DEPENDENCY_LICENSE_NOTICE.as_str(), licenses),
        omission,
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn read_omission(read: &DependencyInventoryRead) -> Option<&'static str> {
    match read.incomplete {
        Some(limit) => Some(limit_omission(limit).as_str()),
        None => read.inventory.truncated.then_some(copy::DEPENDENCY_OMITTED_PACKAGES.as_str()),
    }
}

fn limit_omission(limit: DependencyReadLimit) -> ::texts::Text {
    match limit {
        DependencyReadLimit::PackageListing | DependencyReadLimit::TreeListing => {
            copy::DEPENDENCY_OMITTED_TREE_LISTING
        }
        DependencyReadLimit::Documents => copy::DEPENDENCY_OMITTED_DOCUMENTS,
        DependencyReadLimit::SbomListing => copy::DEPENDENCY_OMITTED_SBOM,
        DependencyReadLimit::IncludedFiles => copy::DEPENDENCY_OMITTED_INCLUDES,
    }
}

fn risk_label(group: NeedGroup, syncing: bool) -> ::texts::Text {
    match group {
        NeedGroup::Problem => copy::DEPENDENCY_FILTER_VULNERABLE,
        NeedGroup::Licence => copy::DEPENDENCY_GROUP_LICENCE,
        NeedGroup::Unmaintained => copy::DEPENDENCY_GROUP_UNMAINTAINED,
        NeedGroup::Update => copy::DEPENDENCY_GROUP_UPDATE,
        NeedGroup::NotChecked if syncing => copy::COMMON_CHECKING,
        NeedGroup::NotChecked => copy::COMMON_NOT_CHECKED,
        NeedGroup::Fine => copy::DEPENDENCY_GROUP_FINE,
        NeedGroup::Added => copy::COMMON_ADDED,
        NeedGroup::Removed => copy::COMMON_REMOVED,
    }
}

fn risk_tone(group: NeedGroup) -> BadgeTone {
    match group {
        NeedGroup::Problem => BadgeTone::Critical,
        NeedGroup::Licence => BadgeTone::Warning,
        NeedGroup::Unmaintained => BadgeTone::Info,
        NeedGroup::Update => BadgeTone::Accent,
        NeedGroup::NotChecked => BadgeTone::Quiet,
        NeedGroup::Fine | NeedGroup::Added | NeedGroup::Removed => BadgeTone::Success,
    }
}

fn settle<T>(gate: &LoadGate, generation: u64, slot: &mut T, value: T) -> bool {
    let admitted = gate.admits(generation);
    if admitted {
        *slot = value;
    }
    admitted
}

fn unavailable_line(reason: DependencyUnavailable) -> ::texts::Text {
    match reason {
        DependencyUnavailable::Path => copy::DEPENDENCY_UNAVAILABLE_PATH,
        DependencyUnavailable::Repository => copy::DEPENDENCY_UNAVAILABLE_REPOSITORY,
        DependencyUnavailable::Revision => copy::DEPENDENCY_UNAVAILABLE_REVISION,
    }
}

impl DependencyInsightsModel {
    pub fn head_ref(&self) -> &str {
        let head = self.inventory.head.trim();
        if head.is_empty() { copy::DEPENDENCY_REVISION_HEAD } else { head }
    }

    fn compare_base(&self) -> Option<&str> {
        let base = self.inventory.base.trim();
        (self.inventory.compare && !base.is_empty()).then_some(base)
    }

    pub fn query(&self) -> &str {
        &self.inventory.query
    }

    pub fn set_query(&mut self, query: String) {
        self.inventory.query = query;
    }

    pub fn pick_ref(&mut self, index: usize) -> Option<RefSide> {
        let state = &mut self.inventory;
        let (side, choices) = state.ref_menu.take()?;
        let name = choices.into_iter().nth(index)?;
        match side {
            RefSide::Base => state.base = name,
            RefSide::Head => state.head = name,
        }
        Some(side)
    }

    pub fn swap_refs(&mut self) -> bool {
        let Some(base) = self.compare_base().map(str::to_owned) else {
            return false;
        };
        self.inventory.base = self.head_ref().to_owned();
        self.inventory.head = base;
        self.inventory.ref_menu = None;
        true
    }

    pub fn set_ref_menu(&mut self, menu: Option<(RefSide, Vec<String>)>) {
        self.inventory.ref_search.clear();
        self.inventory.ref_menu = menu;
    }

    pub fn ref_filter(&self) -> &str {
        self.inventory.ref_search.query()
    }

    pub fn set_ref_filter(&mut self, text: String) {
        self.inventory.ref_search.set_query(text);
    }

    fn matching_refs(&self) -> impl Iterator<Item = (usize, &String)> {
        let needle = self.inventory.ref_search.query().as_bytes();
        self.inventory
            .ref_menu
            .iter()
            .flat_map(|(_, choices)| choices.iter().enumerate())
            .filter(move |(_, name)| contains_ignoring_ascii_case(name, needle))
    }

    pub fn step_ref(&mut self, step: HighlightStep) -> bool {
        let count = self.matching_refs().count();
        self.inventory.ref_search.step(step, count);
        count > 0
    }

    pub fn highlighted_ref(&self) -> Option<usize> {
        let position = self.inventory.ref_search.active(self.matching_refs().count())?;
        self.matching_refs().nth(position).map(|(index, _)| index)
    }

    pub fn refs_view(&self) -> Option<DependencyRefsView> {
        self.inventory.compare.then(|| DependencyRefsView {
            base: self.compare_base().map(str::to_owned),
            head: self.head_ref().to_owned(),
            menu: self.inventory.ref_menu.as_ref().map(|(side, _)| *side),
            highlighted: self.highlighted_ref(),
            choices: self.matching_refs().map(|(index, name)| (index, name.clone())).collect(),
        })
    }

    pub fn comparing_deltas(&self) -> bool {
        self.compare_base().is_some()
    }

    pub fn delta_detail_view(&self) -> Option<DependencyDeltaDetailView> {
        let result = self.inventory.result()?;
        let entry = result.deltas.get(self.inventory.compare_selected?)?;
        let relation = head_profile(&self.inventory.load, &entry.delta).map(|held| held.relation);
        let mut view = delta_detail(entry, relation);
        view.facts = self.package_facts();
        if view.facts.as_ref().is_some_and(|facts| !facts.changelog.is_empty()) {
            view.blocks.retain(|(title, _)| *title != copy::DEPENDENCY_DELTA_CHANGELOG_TITLE);
        }
        Some(view)
    }

    fn compared_delta(&self) -> Option<&DependencyDelta> {
        let result = self.inventory.result().filter(|_| self.comparing_deltas())?;
        result.deltas.get(self.inventory.compare_selected?).map(|entry| &entry.delta)
    }

    fn head_node(&self, delta: &DependencyDelta) -> Option<(&DependencyNode, &NodeFacts)> {
        let data = self.inventory.data()?;
        data.node_at(data.head_index(delta)?)
    }

    fn menu_node(&self, result: &CompareResult) -> Option<(&DependencyNode, &NodeFacts)> {
        let (data, key) = (self.inventory.data()?, self.inventory.menu?);
        let found = match data.menu_node.get() {
            Some((held, found)) if held == key => found,
            _ => {
                let found = data.head_index(&result.deltas.get(key)?.delta);
                data.menu_node.set(Some((key, found)));
                found
            }
        };
        data.node_at(found?)
    }

    fn policy_node(&self) -> Option<(&DependencyNode, &NodeFacts)> {
        if self.comparing_deltas() {
            return self.head_node(self.compared_delta()?);
        }
        self.selected_node()
    }

    fn offer_delta_policies(&self, result: &CompareResult, lines: &mut [DependencyLineView]) {
        let Some((node, facts)) = self.menu_node(result) else {
            return;
        };
        for line in lines {
            if let DependencyLineView::Delta(row) = line
                && row.menu_open
            {
                row.policy_actions = policy_actions(&self.inventory, &node.resolved_version, facts);
                row.stay_allowed = matches!(facts.update(), Some(UpdateKind::Major));
            }
        }
    }

    fn select_delta(&mut self, key: Option<usize>) {
        if self.inventory.compare_selected != key {
            self.inventory.form = None;
        }
        self.inventory.compare_selected = key;
    }

    fn compared_shape(&self, result: &CompareResult) -> Arc<InventoryShape> {
        let memo = self.inventory.data().map(|data| &data.compared);
        memoized(memo, self.shape_key(), |key| {
            let manifests = result.manifests();
            let profile = |delta: &DependencyDelta| head_profile(&self.inventory.load, delta);
            let filter = DeltaFilter {
                profile: &profile,
                selected: &self.inventory.facets,
                query: &key.query,
                manifests: &manifests,
            };
            (filter.groups(&result.deltas), self.delta_lines(result, &filter))
        })
    }

    fn delta_lines(&self, result: &CompareResult, filter: &DeltaFilter) -> Vec<Line> {
        let mut rows: Vec<_> = filter.risks(result).collect();
        let (sort, grouped) = (self.inventory.sort, !self.inventory.flat);
        rows.sort_by(|a, b| {
            let rank = a.1.cmp(&b.1);
            sort.order(grouped, rank, |column| match column {
                DependencyColumn::Status => a.1.cmp(&b.1),
                _ => a.2.compare_by(column, b.2),
            })
        });
        if !grouped {
            return rows.into_iter().map(|(key, ..)| Line::Row(key)).collect();
        }
        let ranked = rows.into_iter().map(|(key, (need, _), _)| (key, need));
        risk_lines(ranked, &self.inventory.group_toggles, false)
    }

    pub fn step_delta(&mut self, step: DependencyStep) -> Option<usize> {
        let rows = row_positions(&self.compared_shape(self.inventory.result()?).lines);
        let current = self
            .inventory
            .compare_selected
            .and_then(|selected| rows.iter().position(|&(_, key)| key == selected));
        let next = stepped_index(current, step, rows.len());
        let (line, key) = *rows.get(next)?;
        if current == Some(next) && step != DependencyStep::Open {
            return None;
        }
        self.select_delta(Some(key));
        Some(line)
    }

    fn visible_package_key(&self, restored: Option<usize>) -> Option<usize> {
        let rows = self.row_lines()?;
        let rows: Vec<usize> = rows.into_iter().map(|(_, key)| key).collect();
        restored
            .or(self.inventory.selected.as_ref().map(|selected| selected.key))
            .filter(|key| rows.contains(key))
            .or(rows.first().copied())
    }

    fn restored_selection_key(&self) -> Option<usize> {
        let result = self.inventory.result()?;
        let wanted = &result.deltas.get(self.inventory.compare_selected?)?.delta.identity;
        let data = self.inventory.data()?;
        data.nodes.iter().position(|node| node.identity == *wanted)
    }

    pub fn comparing_refs(&self) -> bool {
        self.inventory.compare
    }

    pub fn sidebar_open(&self) -> bool {
        !self.inventory.sidebar_hidden
    }

    pub fn toggle_sidebar(&mut self) {
        self.inventory.sidebar_hidden = !self.inventory.sidebar_hidden;
    }

    pub fn grouping_by_risk(&self) -> bool {
        !self.inventory.flat
    }

    pub fn show_all_usages(&mut self) {
        self.inventory.explore.show_all_usages();
    }

    pub fn show_manifests(&mut self) {
        self.inventory.manifests_open = true;
    }

    pub fn toggle_cooldown_overrides(&mut self) {
        self.inventory.overrides_open = !self.inventory.overrides_open;
    }

    pub fn set_syncing(&mut self, syncing: bool) {
        self.inventory.syncing = syncing;
    }

    pub fn stepped_cooldown(&self, field: CooldownField, delta: i32) -> DependencyCooldown {
        let current = self.inventory.cooldown;
        let step = |days: u32| days.saturating_add_signed(delta).min(COOLDOWN_MAX_DAYS);
        let inherited = |own: Option<u32>| match own {
            Some(days) => step(days),
            None => step(current.global_days),
        };
        match field {
            CooldownField::Hold => {
                DependencyCooldown { global_days: step(current.global_days), ..current }
            }
            CooldownField::Cargo => DependencyCooldown {
                crates_io_days: Some(inherited(current.crates_io_days)),
                ..current
            },
            CooldownField::Npm => {
                DependencyCooldown { npm_days: Some(inherited(current.npm_days)), ..current }
            }
        }
    }

    pub fn syncing(&self) -> bool {
        self.inventory.syncing
    }

    pub fn cooldown_saving(&self) -> bool {
        self.inventory.cooldown_saving
    }

    pub fn set_cooldown_saving(&mut self, saving: bool) {
        self.inventory.cooldown_saving = saving;
    }

    pub fn toggled_bypass(&self) -> DependencyCooldown {
        let current = self.inventory.cooldown;
        DependencyCooldown { security_bypass: !current.security_bypass, ..current }
    }

    pub fn toggle_group_by_risk(&mut self) {
        self.inventory.flat = !self.inventory.flat;
    }

    pub fn sort_by(&mut self, column: DependencyColumn) {
        let sort = self.inventory.sort;
        let ascending = sort.column != Some(column) || !sort.ascending;
        self.inventory.sort = DependencySort { column: Some(column), ascending };
    }

    pub fn toggle_group(&mut self, group: NeedGroup) {
        if !self.inventory.group_toggles.remove(&group) {
            self.inventory.group_toggles.insert(group);
        }
    }

    fn node_index(&self, id: PackageId) -> Option<usize> {
        let data = self.inventory.data()?;
        data.nodes.iter().position(|node| PackageId::of(&node.identity) == id)
    }

    fn delta_index(&self, id: PackageId) -> Option<usize> {
        let result = self.inventory.result()?;
        result.deltas.iter().position(|entry| PackageId::of_delta(&entry.delta) == id)
    }

    pub fn open_menu(&mut self, id: PackageId) {
        self.inventory.forest.close_menu();
        self.inventory.menu =
            if self.comparing_deltas() { self.delta_index(id) } else { self.node_index(id) };
    }

    pub fn clear_transient(&mut self) -> bool {
        self.inventory.menu.take().is_some()
            || self.inventory.places.take().is_some()
            || self.inventory.form.take().is_some()
    }

    pub fn show_places(&mut self, id: PackageId) {
        self.inventory.places = self.node_index(id);
    }

    pub fn close_menu(&mut self) {
        self.inventory.places = None;
        self.inventory.menu = None;
        self.inventory.forest.close_menu();
    }

    pub fn package_url(&self, id: PackageId) -> Option<String> {
        let (identity, version) = if self.comparing_deltas() {
            let delta = &self.inventory.result()?.deltas.get(self.delta_index(id)?)?.delta;
            (&delta.identity, delta.to.as_deref().or(delta.from.as_deref())?)
        } else {
            let node = self.inventory.data()?.nodes.get(self.node_index(id)?)?;
            (&node.identity, node.resolved_version.as_str())
        };
        Some(copy::dependency_package_url(
            ecosystem_tag(identity.ecosystem).as_str(),
            &identity.name,
            version,
        ))
    }

    pub fn step_selection(&mut self, step: DependencyStep) -> Option<(usize, DependencySelection)> {
        if self.tree_mode() {
            return self.step_forest(step);
        }
        let rows = self.row_lines()?;
        let current = self.inventory.selected.as_ref().zip(self.inventory.data()).and_then(
            |(selected, data)| {
                let package = data.packages.of(selected.key);
                rows.iter().position(|&(_, key)| data.packages.of(key) == package)
            },
        );
        let next = stepped_index(current, step, rows.len());
        let (line, key) = *rows.get(next)?;
        if current == Some(next) {
            return None;
        }
        self.inventory.menu = None;
        self.select_package(key).map(|selection| (line, selection))
    }

    fn row_lines(&self) -> Option<Vec<(usize, usize)>> {
        let shape = self.shape(self.inventory.data()?);
        Some(row_positions(&shape.lines))
    }

    fn shape_key(&self) -> ShapeKey {
        let state = &self.inventory;
        ShapeKey {
            facets: state.facets.clone(),
            query: state.normalised_query(),
            sort: state.sort,
            flat: state.flat,
            toggles: state.group_toggles.clone(),
        }
    }

    fn shape(&self, data: &InventoryData) -> Arc<InventoryShape> {
        memoized(Some(&data.shape), self.shape_key(), |key| {
            let filter = FacetFilter {
                selected: &self.inventory.facets,
                query: &key.query,
                manifests: &data.manifests,
            };
            (
                filter.groups(&data.nodes, &data.facts, &data.packages),
                self.lines_from(data, &filter),
            )
        })
    }

    fn lines_from(&self, data: &InventoryData, filter: &FacetFilter) -> Vec<Line> {
        let state = &self.inventory;
        let mut rows: Vec<(usize, &DependencyNode, &NodeFacts)> = data
            .nodes
            .iter()
            .zip(data.facts.iter())
            .enumerate()
            .filter(|(key, (node, facts))| filter.passes(node, facts, data.packages.places(*key)))
            .map(|(key, (node, facts))| (key, node, facts))
            .collect();
        let grouped = !state.flat;
        rows.sort_by(|a, b| {
            let mut rank = a.2.need().cmp(&b.2.need()).then_with(|| a.2.risk.cmp(&b.2.risk));
            if grouped {
                rank = rank.then_with(|| b.2.severity.cmp(&a.2.severity));
            }
            state
                .sort
                .order(grouped, rank, |column| column.compare((a.1, a.2), (b.1, b.2)))
                .then_with(|| a.1.identity.name.cmp(&b.1.identity.name))
        });
        let mut shown = HashSet::new();
        rows.retain(|&(key, ..)| shown.insert(data.packages.of(key)));
        if !grouped {
            return rows.into_iter().map(|(key, ..)| Line::Row(key)).collect();
        }
        let ranked = rows.into_iter().map(|(key, _, facts)| (key, facts.need()));
        risk_lines(ranked, &state.group_toggles, !state.filtered())
    }

    pub fn toggle_compare(&mut self) -> Option<DependencySelection> {
        let leaving = self.inventory.compare;
        let restored = self.restored_selection_key();
        let state = &mut self.inventory;
        state.compare = !state.compare;
        state.compares.begin();
        state.compare_load = CompareLoad::Idle;
        state.compare_selected = None;
        state.form = None;
        state.ref_menu = None;
        state.menu = None;
        state.facets.clear();
        state.group_toggles.clear();
        state.sort = DependencySort::default();
        let key = if leaving { self.visible_package_key(restored) } else { None };
        key.and_then(|key| self.select_package(key))
    }

    pub fn toggle_facet(&mut self, value: FacetValue) {
        let facets = &mut self.inventory.facets;
        match facets.iter().position(|chosen| *chosen == value) {
            Some(index) => {
                facets.remove(index);
            }
            None => facets.push(value),
        }
    }

    pub fn clear_filters(&mut self) {
        self.inventory.facets.clear();
        self.inventory.query.clear();
    }

    pub fn reveal_row(&mut self, id: PackageId) -> Option<DependencySelection> {
        let key = self.node_index(id)?;
        let data = self.inventory.data()?;
        let state = &self.inventory;
        let query = state.normalised_query();
        let filter =
            FacetFilter { selected: &state.facets, query: &query, manifests: &data.manifests };
        let shown = data
            .nodes
            .get(key)
            .zip(data.facts.get(key))
            .is_some_and(|(node, facts)| filter.passes(node, facts, data.packages.places(key)));
        if !shown {
            self.clear_filters();
        }
        self.inventory.compare_selected = None;
        let selection = self.select_package(key);
        if self.tree_mode() {
            self.reveal_forest_package(key);
        }
        selection
    }

    pub fn advisory_npm_packages(&self) -> Option<BTreeSet<String>> {
        self.inventory
            .data()
            .filter(|data| data.advisories_matched)
            .map(|data| data.advisory_npm_packages.clone())
    }

    pub fn config_refusal(&self) -> Option<&'static str> {
        let checked = self.inventory.data().is_some_and(|data| data.advisories_matched);
        (!checked).then_some(copy::DEPENDENCY_CONFIG_UNCHECKED.as_str())
    }

    pub fn begin_policies(&mut self) -> u64 {
        self.inventory.policy_loads.begin()
    }

    pub fn apply_policies(&mut self, generation: u64, state: DependencyPolicyState, today: i64) {
        if self.inventory.policy_loads.admits(generation) {
            self.inventory.policies = state.policies;
            self.inventory.cooldown = state.cooldown;
            self.inventory.today = today;
        }
    }

    pub fn policies_current(&self, generation: u64) -> bool {
        self.inventory.policy_loads.admits(generation)
    }

    pub fn begin_inventory(&mut self) -> DependencyInventoryLoad {
        let head = self.head_ref().to_owned();
        let state = &mut self.inventory;
        let same_head = state.loaded_head == head;
        state.forest.reload();
        if !same_head {
            state.forest.trees.clear();
        }
        state.facets.retain(|value| !matches!(value, FacetValue::Manifest(_)));
        if !same_head || !matches!(state.load, InventoryLoad::Ready(_)) {
            state.load = InventoryLoad::Loading;
        }
        state.reopening =
            state.selected.take().map(|selected| selected.identity).or(state.reopening.take());
        state.drop_selection();
        state.menu = None;
        state.loaded_head = head.clone();
        state.matching = true;
        state.stored = false;
        state.reevaluating = false;
        state.releases_pending = false;
        state.listed = None;
        DependencyInventoryLoad { generation: state.loads.begin(), head }
    }

    pub fn begin_reevaluation(&mut self) -> Option<(u64, Vec<DependencyInsight>)> {
        if self.inventory.matching {
            return None;
        }
        let state = &mut self.inventory;
        let InventoryLoad::Ready(data) = &mut state.load else {
            return None;
        };
        if !data.advisories_matched {
            return None;
        }
        let rows = data.release_rows();
        data.forget_release_statuses();
        state.forest.trees.values_mut().for_each(|tree| tree.invalidate());
        state.reevaluating = true;
        state.releases_pending = true;
        Some((state.loads.begin(), rows))
    }

    pub fn fail_releases(&mut self, generation: u64) -> Option<Vec<String>> {
        if !self.inventory.loads.admits(generation) {
            return None;
        }
        self.inventory.reevaluating = false;
        self.inventory.releases_pending = false;
        self.republish_statuses()
    }

    pub fn finish_releases(&mut self, generation: u64) {
        if self.inventory.loads.admits(generation) {
            self.inventory.releases_pending = false;
        }
    }

    pub fn inventory_latest(&self) -> Arc<AtomicU64> {
        self.inventory.loads.latest_handle()
    }

    pub fn show_stored(
        &mut self,
        generation: u64,
        stored: MatchedInventory,
    ) -> Option<Vec<DependencyInsight>> {
        let waiting = matches!(self.inventory.load, InventoryLoad::Loading);
        if !waiting || !self.inventory.loads.admits(generation) {
            return None;
        }
        let rows = self.show_inventory(stored, true);
        self.inventory.stored = rows.is_some();
        rows
    }

    pub fn apply_stored_releases(
        &mut self,
        generation: u64,
        fetch: ReleaseFetch,
    ) -> Option<Vec<String>> {
        if !self.inventory.stored {
            return None;
        }
        self.apply_releases(generation, fetch)
    }

    pub fn list_inventory(&mut self, listed: MatchedInventory) {
        if matches!(self.inventory.load, InventoryLoad::Ready(_)) && !self.inventory.stored {
            self.inventory.listed = Some(listed);
        } else {
            self.show_inventory(listed, false);
        }
    }

    pub fn fail_matching(&mut self) -> Option<Vec<String>> {
        if let Some(listed) = self.inventory.listed.take() {
            self.show_inventory(listed, false);
        }
        self.finish_matching()
    }

    pub fn apply_inventory(
        &mut self,
        generation: u64,
        matched: MatchedInventory,
    ) -> (Option<Vec<DependencyInsight>>, Option<Vec<String>>) {
        if !self.inventory.loads.admits(generation) {
            return (None, None);
        }
        self.inventory.listed = None;
        let direct = self.show_inventory(matched, true);
        self.inventory.releases_pending = direct.is_some();
        (direct, self.finish_matching())
    }

    fn finish_matching(&mut self) -> Option<Vec<String>> {
        self.inventory.matching = false;
        self.inventory
            .explore
            .take_pending_tree()
            .and_then(|(generation, data)| self.apply_explore(generation, data))
    }

    fn show_inventory(
        &mut self,
        inventory: MatchedInventory,
        advisories_matched: bool,
    ) -> Option<Vec<DependencyInsight>> {
        let MatchedInventory { outcome, transitive } = inventory;
        self.inventory.stored = false;
        let (load, direct) = match outcome {
            DependencyInventoryOutcome::Ready(mut read) => {
                let mut insights: HashMap<&str, Vec<&DependencyInsight>> = HashMap::new();
                for insight in read.direct.iter().chain(&transitive) {
                    insights.entry(insight.identity.name.as_str()).or_default().push(insight);
                }
                let advisories_missing = read
                    .direct
                    .iter()
                    .chain(&transitive)
                    .any(|insight| insight.status == DependencyInsightStatus::Offline);
                let licence_rules_unread = read.notices.iter().any(|notice| {
                    matches!(notice, DependencyNotice::UnreadableLicenseRules { .. })
                });
                let concerns: HashMap<_, _> = read
                    .license_concerns
                    .iter()
                    .map(|known| ((&known.identity, known.version.as_str()), &known.concern))
                    .collect();
                let facts = read
                    .inventory
                    .nodes
                    .iter()
                    .map(|node| {
                        let mut facts = node_facts(node, &insights);
                        let key = (&node.identity, node.resolved_version.as_str());
                        facts.licence = concerns.get(&key).map(|concern| (*concern).clone());
                        facts
                    })
                    .collect();
                self.inventory.facets.retain(|value| match value {
                    FacetValue::Ecosystem(ecosystem) => read
                        .inventory
                        .nodes
                        .iter()
                        .any(|node| node.identity.ecosystem == *ecosystem),
                    _ => true,
                });
                let mut manifests: Vec<String> =
                    read.inventory.nodes.iter().map(|node| node.manifest.clone()).collect();
                manifests.sort();
                manifests.dedup();
                let mut by_identity = HashMap::new();
                for (key, node) in read.inventory.nodes.iter().enumerate() {
                    by_identity.entry(node.identity.clone()).or_insert(key);
                }
                let advisory_npm_packages = dependency_config::advisory_npm_packages(&read.direct);
                let packages = Packages::new(&read.inventory.nodes, &read.inventory.manifests);
                let nodes = std::mem::take(&mut read.inventory.nodes);
                let loaded = LoadedRows::from(read);
                let mut data = InventoryData {
                    advisory_npm_packages,
                    by_identity: Arc::new(by_identity),
                    nodes: Arc::new(nodes),
                    facts: Arc::new(facts),
                    manifests,
                    advisories_matched,
                    releases_offline: false,
                    advisories_missing,
                    licence_rules_unread,
                    releases_checked_millis: None,
                    releases_unchecked: 0,
                    shape: RefCell::default(),
                    compared: RefCell::default(),
                    menu_node: Cell::default(),
                    loaded,
                    transitive,
                    risk: BTreeMap::new(),
                    packages,
                };
                data.refresh_risk();
                let rows = data.release_rows();
                (InventoryLoad::Ready(Box::new(data)), Some(rows))
            }
            DependencyInventoryOutcome::Unavailable { reason } => {
                (InventoryLoad::Unavailable(reason), None)
            }
        };
        if let InventoryLoad::Ready(data) = &load {
            self.inventory.forest.reconcile(data);
        }
        self.inventory.load = load;
        let moved = self.inventory.selected.as_ref().is_some_and(|selected| {
            self.selected_node().is_none_or(|(node, _)| node.identity != selected.identity)
        }) || self.inventory.explore.tree().is_some_and(|tree| {
            self.inventory.data().is_none_or(|data| {
                tree.nodes
                    .iter()
                    .any(|node| data.node_state(&node.identity, &node.version).is_err())
            })
        });
        if moved {
            let state = &mut self.inventory;
            state.reopening = state.selected.take().map(|selected| selected.identity);
            state.drop_selection();
        }
        direct
    }

    pub fn inventory_revision(&self) -> Option<String> {
        self.inventory.data().map(|data| data.loaded.revision.clone())
    }

    pub fn inventory_admits(&self, generation: u64) -> bool {
        self.inventory.loads.admits(generation)
    }

    pub fn apply_releases(&mut self, generation: u64, fetch: ReleaseFetch) -> Option<Vec<String>> {
        if !self.inventory.loads.admits(generation) {
            return None;
        }
        if let ReleaseFetch::Fetched(fetched) = &fetch {
            for row in &fetched.rows {
                if let Some(tree) = self.inventory.forest.trees.get_mut(&row.identity.manifest_path)
                {
                    tree.invalidate();
                }
            }
        }
        if let InventoryLoad::Ready(data) = &mut self.inventory.load {
            data.apply_releases(fetch);
        }
        self.inventory.reevaluating = false;
        self.republish_statuses()
    }

    fn tree_states(&self, tree: &DependencyTreeView) -> Result<Vec<NodeState>> {
        tree.nodes
            .iter()
            .map(|node| {
                self.inventory
                    .data()
                    .ok_or_else(|| invalid(copy::DEPENDENCY_TREE_INVALID.as_str()))?
                    .node_state(&node.identity, &node.version)
            })
            .collect()
    }

    pub fn republish_statuses(&mut self) -> Option<Vec<String>> {
        let resolved = self.tree_states(self.inventory.explore.tree()?);
        match resolved {
            Ok(resolved) => self.inventory.explore.refresh(resolved),
            Err(error) => Some(vec![error.to_string()]),
        }
    }

    pub fn fail_inventory(&mut self, generation: u64) -> bool {
        let state = &mut self.inventory;
        let admitted = settle(&state.loads, generation, &mut state.load, InventoryLoad::Failed);
        if admitted {
            state.matching = false;
        }
        admitted
    }

    pub fn begin_compare(&mut self) -> Option<DependencyCompareLoad> {
        let generation = self.inventory.compares.begin();
        self.inventory.compare_load = CompareLoad::Idle;
        self.inventory.compare_selected = None;
        self.inventory.form = None;
        self.inventory.facets.retain(|value| !matches!(value, FacetValue::Manifest(_)));
        let base = self.compare_base()?.to_owned();
        let head = self.head_ref().to_owned();
        if base == head {
            return None;
        }
        self.inventory.compare_load = CompareLoad::Loading;
        Some(DependencyCompareLoad { generation, base, head })
    }

    pub fn apply_compare(&mut self, generation: u64, outcome: DependencyCompareOutcome) {
        let load = match outcome {
            DependencyCompareOutcome::Ready(diff) => {
                CompareLoad::Ready(Box::new(CompareResult::new(*diff)))
            }
            DependencyCompareOutcome::Unavailable(reason) => CompareLoad::Unavailable(reason),
        };
        let state = &mut self.inventory;
        if settle(&state.compares, generation, &mut state.compare_load, load) {
            if let Some(data) = self.inventory.data() {
                data.compared.take();
                data.menu_node.set(None);
            }
            self.inventory.compare_selected = self
                .inventory
                .result()
                .map(|result| self.compared_shape(result))
                .and_then(|shape| row_positions(&shape.lines).first().map(|&(_, key)| key));
        }
    }

    pub fn compare_is_partial(&self) -> bool {
        matches!(&self.inventory.compare_load, CompareLoad::Ready(result) if result.partial)
    }

    pub fn fail_compare(&mut self, generation: u64) -> bool {
        let state = &mut self.inventory;
        settle(&state.compares, generation, &mut state.compare_load, CompareLoad::Idle)
    }

    pub fn select_row(&mut self, id: PackageId) -> Option<DependencySelection> {
        if self.comparing_deltas() {
            self.select_delta(self.delta_index(id));
            return None;
        }
        let key = self.node_index(id)?;
        self.select_package(key)
    }

    pub fn settle_selection(&mut self) -> Option<DependencySelection> {
        let state = &self.inventory;
        if state.compare || state.matching || state.selection_refused || state.selected.is_some() {
            return None;
        }
        let reopened = state.reopening.as_ref().and_then(|identity| {
            state.data()?.nodes.iter().position(|node| node.identity == *identity)
        });
        let key = reopened.or_else(|| self.visible_package_key(None))?;
        self.select_package(key)
    }

    fn select_package(&mut self, key: usize) -> Option<DependencySelection> {
        let data = self.inventory.data()?;
        let node = data.nodes.get(key)?;
        let (manifest, identity) = (node.manifest.clone(), node.identity.clone());
        let loaded = data.advisories_matched.then(|| data.loaded.clone());
        let head = data.loaded.revision.clone();
        let base = self.compare_base().map(str::to_owned);
        let state = &mut self.inventory;
        let revisions = (state.loads.current(), state.compares.current(), head.clone());
        if state.selected.as_ref().is_none_or(|selected| selected.key != key) {
            state.form = None;
            state.manifests_open = false;
        }
        let detail = state
            .selected
            .take()
            .filter(|selected| selected.revisions == revisions)
            .and_then(|selected| selected.detail)
            .filter(|detail| detail.path == manifest);
        let detail_ready = detail.is_some();
        let generation = state.details.begin();
        let origin_generation = state.origins.begin();
        state.origin = OriginLoad::Loading;
        let explore_generation = state.explore.begin(identity.clone());
        state.forest.cursor = None;
        state.reopening = None;
        state.selection_refused = false;
        state.selected =
            Some(TabDetail { key, identity: identity.clone(), generation, revisions, detail });
        Some(DependencySelection {
            generation,
            origin_generation,
            explore_generation,
            manifest,
            identity,
            head,
            base,
            detail_ready,
            loaded,
        })
    }

    pub fn fix_view(&self) -> Option<super::dependency_explore::FixView> {
        let (node, facts) = self.selected_node()?;
        Some(explore_view(&self.inventory, node, facts).fix)
    }

    pub fn explore_mut(&mut self) -> &mut ExploreState {
        &mut self.inventory.explore
    }

    pub fn explore(&self) -> &ExploreState {
        &self.inventory.explore
    }

    pub fn apply_explore(&mut self, generation: u64, data: ExploreData) -> Option<Vec<String>> {
        if self.inventory.matching
            && let ExploreData::Tree(tree) = data
        {
            self.inventory.explore.defer_tree(generation, tree);
            return None;
        }
        let resolved = match &data {
            ExploreData::Tree(tree) => self.tree_states(tree),
            _ => Ok(Vec::new()),
        };
        let resolved = match resolved {
            Ok(resolved) => resolved,
            Err(error) => {
                return self.inventory.explore.fail(generation).then(|| vec![error.to_string()]);
            }
        };
        self.inventory.explore.apply(generation, data, resolved)
    }

    pub fn loaded_head(&self) -> &str {
        &self.inventory.loaded_head
    }

    pub fn selected_identity(&self) -> Option<&DependencyIdentity> {
        self.inventory.selected.as_ref().map(|selected| &selected.identity)
    }

    pub fn dismiss_selection(&mut self) {
        self.inventory.compare_selected = None;
        self.inventory.drop_selection();
        self.inventory.selection_refused = true;
    }

    fn selected_node(&self) -> Option<(&DependencyNode, &NodeFacts)> {
        let key = self.inventory.selected.as_ref()?.key;
        let data = self.inventory.data()?;
        Some((data.nodes.get(key)?, data.facts.get(key)?))
    }

    fn policy_target(&self) -> Option<PolicyTarget<'_>> {
        let (node, facts) = self.policy_node()?;
        Some(PolicyTarget {
            identity: &node.identity,
            manifest: &node.manifest,
            current: &node.resolved_version,
            latest: facts.latest()?,
            advisories: &facts.findings,
        })
    }

    fn package_facts(&self) -> Option<PackageFactsView> {
        let (node, facts) = self.policy_node()?;
        let state = &self.inventory;
        let requirement = state
            .data()?
            .loaded
            .direct
            .iter()
            .find(|row| row.identity == node.identity)
            .map(|row| row.declared.raw.as_str())
            .filter(|raw| raw.trim_start_matches('=').trim() != node.resolved_version);
        let versions = [
            (copy::COMMON_CURRENT_DERZEIT, Some(node.resolved_version.as_str()), None),
            (copy::COMMON_WANTED, facts.wanted(), requirement),
            (copy::COMMON_LATEST, facts.latest(), None),
        ]
        .into_iter()
        .filter_map(|(tag, version, requirement)| {
            version.map(|version| VersionRowView {
                tag: tag.as_str(),
                version: version.to_owned(),
                age_days: facts.release_age(version),
                requirement: requirement.map(copy::dependency_requirement),
            })
        })
        .collect();
        let (mut why, chain) = match &node.relation {
            DependencyRelation::Direct => {
                (vec![copy::dependency_why_direct(&node.manifest)], Vec::new())
            }
            DependencyRelation::Transitive { .. } => (Vec::new(), state.explore.shortest_path()),
        };
        if node.used_by > 0 {
            why.push(copy::dependency_used_by(node.used_by as usize));
        }
        let cards = state
            .policies
            .iter()
            .enumerate()
            .filter(|(_, policy)| policy_applies(policy, node))
            .map(|(index, policy)| {
                let group = policy.group();
                let cap = waiver_cap(state.policies.iter().filter(|other| other.in_group(&group)));
                policy_card(index, policy, cap, state.today)
            })
            .collect();
        let timeline = release_timeline(node.identity.ecosystem, &node.resolved_version, facts);
        let current = node.resolved_version.as_str();
        let (from, to) = match self.compared_delta() {
            Some(delta) => (delta.from.as_deref(), Some(current)),
            None => {
                let latest = facts.latest().map(|latest| {
                    if compare_versions(latest, current).is_lt() { current } else { latest }
                });
                (Some(current), latest)
            }
        };
        let (changelog, changelog_incomplete) = match from {
            Some(from) => release_changelog(from, to, node.identity.ecosystem, facts),
            None => (Vec::new(), false),
        };
        let stay_enabled = matches!(facts.update(), Some(UpdateKind::Major));
        let data = self.inventory.data()?;
        let key = *data.by_identity.get(&node.identity)?;
        let mut manifests = data.packages.places(key).to_vec();
        let total = manifests.len();
        if !state.manifests_open {
            manifests.truncate(MANIFEST_PREVIEW_COUNT);
        }
        let held = facts.license(node);
        let label = match (held, node.identity.ecosystem) {
            (None, Ecosystem::Go | Ecosystem::Conan) => {
                Some(copy::DEPENDENCY_LICENCE_NOT_NAMED.to_string())
            }
            _ => licence_label(held, facts.licence.as_ref()),
        };
        Some(PackageFactsView {
            license: held
                .filter(|_| label.is_none())
                .map(|license| bounded_line(license, shared_types::MAX_DEPENDENCY_LICENSE_BYTES)),
            licence_problem: facts
                .licence
                .as_ref()
                .filter(|concern| concern.does_not_fit())
                .and_then(|concern| licence_reason(held, concern)),
            licence_note: label.or_else(|| {
                facts
                    .licence
                    .as_ref()
                    .filter(|concern| !concern.does_not_fit())
                    .and_then(|concern| licence_reason(held, concern))
            }),
            help: facts.help_lines(
                node.identity.ecosystem,
                matches!(node.relation, DependencyRelation::Direct),
                &chain,
            ),
            hidden_manifests: total - manifests.len(),
            manifests,
            versions,
            advisories: facts.findings.clone(),
            why,
            chain,
            cards,
            timeline,
            changelog,
            changelog_incomplete,
            actions: policy_actions(state, &node.resolved_version, facts),
            stay_enabled,
            form: state
                .form
                .as_ref()
                .map(|form| form.view(&facts.findings, stay_enabled, state.today)),
            explore: explore_view(state, node, facts),
        })
    }

    pub fn advisory_link(&self, index: usize) -> Option<String> {
        Some(self.policy_node()?.1.findings.get(index)?.link.as_ref()?.address.clone())
    }

    pub fn open_policy_form(&mut self, kind: PolicyKind) -> Result<()> {
        let (_, facts) = self
            .policy_node()
            .ok_or_else(|| invalid(copy::DEPENDENCY_POLICY_NO_TARGET.as_str()))?;
        if kind == PolicyKind::Stay && !matches!(facts.update(), Some(UpdateKind::Major)) {
            return Err(invalid(copy::DEPENDENCY_POLICY_STAY_UNAVAILABLE.as_str()));
        }
        match self.inventory.form.as_mut() {
            Some(form) => form.kind = kind,
            None => self.inventory.form = Some(PolicyDraft::open(kind)),
        }
        Ok(())
    }

    pub fn cancel_policy_form(&mut self) {
        self.inventory.form = None;
    }

    pub fn set_policy_scope(&mut self, scope: PolicyScope) {
        self.inventory.form.iter_mut().for_each(|form| form.scope = scope);
    }

    pub fn set_policy_days(&mut self, days: i64) {
        self.inventory.form.iter_mut().for_each(|form| form.set_days(days));
    }

    pub fn toggle_policy_acknowledged(&mut self) {
        self.inventory.form.iter_mut().for_each(|form| form.accepted = !form.accepted);
    }

    pub fn write_policy_field(&mut self, field: PolicyField, text: String) {
        if let Some(form) = self.inventory.form.as_mut() {
            form.write(field, text);
        }
    }

    pub fn policy_draft(&self, set_by: &str, today: i64) -> Result<DependencyPolicyDraft> {
        let (Some(form), Some(target)) = (self.inventory.form.as_ref(), self.policy_target())
        else {
            return Err(invalid(copy::DEPENDENCY_POLICY_NO_TARGET.as_str()));
        };
        if !form.missing(!target.advisories.is_empty(), today).is_empty() {
            return Err(invalid(copy::DEPENDENCY_POLICY_INCOMPLETE.as_str()));
        }
        Ok(form.build(&target, today, set_by))
    }

    pub fn policy_group(&self, index: usize) -> Result<PolicyGroup> {
        self.inventory
            .policies
            .get(index)
            .map(DependencyPolicy::group)
            .ok_or_else(|| invalid(copy::DEPENDENCY_POLICY_STALE.as_str()))
    }

    pub fn apply_selection_detail(
        &mut self,
        generation: u64,
        scan: bool,
        detail: DependencyDetail,
    ) -> Option<Vec<String>> {
        let selected = self.inventory.selected.as_mut().filter(|s| s.generation == generation)?;
        let report = detail_report(scan, &detail);
        selected.detail = Some(detail);
        report
    }

    pub fn fail_selection_detail(&mut self, generation: u64) -> bool {
        let matches = self.inventory.selected.as_ref().is_some_and(|s| s.generation == generation);
        if matches {
            self.inventory.selected = None;
            self.inventory.selection_refused = true;
        }
        matches
    }

    pub fn apply_origin(&mut self, generation: u64, outcome: DependencyOriginOutcome) {
        let load = match outcome {
            DependencyOriginOutcome::Found(origin) => OriginLoad::Found(origin),
            DependencyOriginOutcome::Absent => OriginLoad::Absent,
            DependencyOriginOutcome::Unknown => OriginLoad::Unknown,
            DependencyOriginOutcome::Unavailable { .. } => OriginLoad::Unavailable,
        };
        let state = &mut self.inventory;
        settle(&state.origins, generation, &mut state.origin, load);
    }

    pub fn fail_origin(&mut self, generation: u64) -> bool {
        let state = &mut self.inventory;
        settle(&state.origins, generation, &mut state.origin, OriginLoad::Unavailable)
    }

    pub fn origin_commit(&self) -> Option<&str> {
        match &self.inventory.origin {
            OriginLoad::Found(origin) => Some(&origin.commit_oid),
            _ => None,
        }
    }

    pub fn selection_current(&self, generation: u64) -> bool {
        self.inventory.selected.as_ref().is_some_and(|s| s.generation == generation)
    }

    pub fn licence_wanted(&self) -> Option<(u64, String)> {
        let generation = self.inventory.selected.as_ref()?.generation;
        let (node, facts) = self.selected_node()?;
        (facts.license(node).is_none()
            && matches!(node.identity.ecosystem, Ecosystem::PyPi | Ecosystem::Maven))
        .then(|| (generation, node.resolved_version.clone()))
    }

    pub fn apply_licence(&mut self, generation: u64, found: Option<InstalledLicense>) {
        let selected = self.inventory.selected.as_ref().filter(|s| s.generation == generation);
        let Some((key, found)) = selected.map(|selected| selected.key).zip(found) else { return };
        let InventoryLoad::Ready(data) = &mut self.inventory.load else { return };
        if let Some(facts) = Arc::make_mut(&mut data.facts).get_mut(key) {
            facts.fetched_license = Some(found.license);
            facts.licence = found.concern;
        }
        data.shape.take();
        data.compared.take();
        data.refresh_risk();
    }

    pub fn selection_view(&self) -> Option<DependencyDetailView> {
        use DependencyOriginView::{Loading, Openable, Unavailable};

        let selected = self.inventory.selected.as_ref()?;
        let detail = selected.detail.as_ref()?;
        let mut view =
            detail_view(detail, &selected.identity.name, selected.identity.version.as_deref());
        let (node, facts) = self.selected_node()?;
        view.status = facts.shown();
        view.row = Some(inventory_row_view(selected.key, node, facts, &self.inventory));
        view.facts = self.package_facts();
        view.origin = Some(match &self.inventory.origin {
            OriginLoad::Idle | OriginLoad::Absent => return Some(view),
            OriginLoad::Loading => Loading,
            OriginLoad::Found(origin) => Openable(copy::dependency_origin_found(
                &super::rebase::short_oid(&origin.commit_oid),
                &origin.summary,
                origin.truncated,
            )),
            OriginLoad::Unknown => Unavailable(copy::DEPENDENCY_ORIGIN_UNKNOWN.to_owned()),
            OriginLoad::Unavailable => Unavailable(copy::DEPENDENCY_ORIGIN_UNAVAILABLE.to_owned()),
        });
        Some(view)
    }

    pub fn inventory_view(
        &self,
        window: impl FnOnce(usize) -> Range<usize>,
    ) -> DependencyInventoryView {
        let state = &self.inventory;
        let query = state.normalised_query();
        let mut view = DependencyInventoryView {
            tree_mode: self.tree_mode(),
            filtered: state.filtered(),
            sort: state.sort,
            only_problems: self.only_problems(),
            ..DependencyInventoryView::default()
        };
        if state.compare && state.matching {
            view.body = DependencyInventoryBody::Loading;
            return view;
        }
        if state.compare {
            self.apply_delta_view(&mut view, &query, window);
            return view;
        }
        match &state.load {
            InventoryLoad::Idle => view.body = DependencyInventoryBody::NoManifests,
            InventoryLoad::Failed => view.body = DependencyInventoryBody::Blank,
            InventoryLoad::Loading => {}
            InventoryLoad::Unavailable(reason) => {
                view.body = DependencyInventoryBody::Unavailable(unavailable_line(*reason).as_str())
            }
            InventoryLoad::Ready(data) => {
                let shape = self.shape(data);
                view.facets = shape.facets.clone();
                data.describe(&mut view, state);
                if data.nodes.is_empty() {
                    view.body = DependencyInventoryBody::NoManifests;
                    return view;
                }
                if self.tree_mode() {
                    view.body = self.forest_body(window);
                    if state.checking() {
                        view.facets.retain(|group| group.group != FacetGroup::Status);
                    }
                    return view;
                }
                view.body = self.table_rows(data, &shape.lines, window);
            }
        }
        if state.checking() {
            view.facets.retain(|group| group.group != FacetGroup::Status);
            view.summary = None;
        }
        view
    }

    fn table_rows(
        &self,
        data: &InventoryData,
        lines: &[Line],
        window: impl FnOnce(usize) -> Range<usize>,
    ) -> DependencyInventoryBody {
        if lines.is_empty() {
            return DependencyInventoryBody::NoMatches;
        }
        let state = &self.inventory;
        let total = lines.len();
        let range = window(total);
        let first = range.start;
        let shown = lines
            .iter()
            .map(|line| match line {
                Line::Group { count, .. } => *count,
                Line::Row(_) => usize::from(state.flat),
            })
            .sum();
        let lines = lines
            .iter()
            .skip(range.start)
            .take(range.len())
            .filter_map(|line| match *line {
                Line::Group { group, count, collapsed } => {
                    Some(DependencyLineView::Group(state.group_view(group, count, collapsed)))
                }
                Line::Row(key) => Some(DependencyLineView::Row(Box::new(inventory_row_view(
                    key,
                    data.nodes.get(key)?,
                    data.facts.get(key)?,
                    state,
                )))),
            })
            .collect();
        DependencyInventoryBody::Rows { lines, total, first, shown }
    }

    pub fn line_source(
        &self,
    ) -> impl Fn(&Self, usize) -> Option<DependencyLineView> + 'static + use<> {
        let compared = self.inventory.result().filter(|_| self.inventory.compare);
        let compared = compared.map(|result| self.compared_shape(result));
        move |model: &Self, index: usize| match &compared {
            Some(shape) => model.compared_line(*shape.lines.get(index)?),
            None => model.inventory_line(index),
        }
    }

    fn compared_line(&self, line: Line) -> Option<DependencyLineView> {
        let state = &self.inventory;
        let result = state.result()?;
        let profile = |identity: &DependencyIdentity| head_profile(&state.load, identity);
        let header = |group, count, collapsed| state.group_view(group, count, collapsed);
        let marked = (state.compare_selected, state.menu);
        let mut built = delta_line(result, &profile, line, marked, header)?;
        self.offer_delta_policies(result, std::slice::from_mut(&mut built));
        Some(built)
    }

    pub fn inventory_line(&self, index: usize) -> Option<DependencyLineView> {
        let InventoryLoad::Ready(data) = &self.inventory.load else {
            return None;
        };
        let only = move |total: usize| index.min(total)..index.saturating_add(1).min(total);
        let body = if self.tree_mode() {
            self.forest_body(only)
        } else {
            self.table_rows(data, &self.shape(data).lines, only)
        };
        match body {
            DependencyInventoryBody::Rows { lines, .. } => lines.into_iter().next(),
            _ => None,
        }
    }

    fn apply_delta_view(
        &self,
        view: &mut DependencyInventoryView,
        query: &str,
        window: impl FnOnce(usize) -> Range<usize>,
    ) {
        let state = &self.inventory;
        if let InventoryLoad::Ready(data) = &state.load {
            data.describe(view, state);
        }
        let Some(base) = self.compare_base() else {
            view.body = DependencyInventoryBody::PickBase;
            return;
        };
        view.body = match &state.compare_load {
            _ if base == self.head_ref() => DependencyInventoryBody::SameRef,
            CompareLoad::Loading => DependencyInventoryBody::Loading,
            CompareLoad::Idle => DependencyInventoryBody::Blank,
            CompareLoad::Unavailable(reason) => {
                DependencyInventoryBody::Unavailable(unavailable_line(*reason).as_str())
            }
            CompareLoad::Ready(result) => {
                let manifests = result.manifests();
                let profile = |delta: &DependencyDelta| head_profile(&state.load, delta);
                let filter = DeltaFilter {
                    profile: &profile,
                    selected: &state.facets,
                    query,
                    manifests: &manifests,
                };
                let shape = self.compared_shape(result);
                view.facets = shape.facets.clone();
                if let InventoryLoad::Ready(data) = &state.load {
                    data.blank_unknown_counts(view, state);
                }
                view.packages = result.deltas.len();
                let header = |group, count, collapsed| state.group_view(group, count, collapsed);
                let (selected, menu) = (state.compare_selected, state.menu);
                let (mut body, summary) =
                    delta_body(result, &filter, &shape.lines, selected, menu, header, window);
                if let DependencyInventoryBody::Delta { lines, .. } = &mut body {
                    self.offer_delta_policies(result, lines);
                }
                view.summary = summary;
                body
            }
        };
    }
}

fn contains_ignoring_ascii_case(haystack: &str, needle: &[u8]) -> bool {
    needle.is_empty()
        || haystack
            .as_bytes()
            .windows(needle.len())
            .any(|window| window.eq_ignore_ascii_case(needle))
}
