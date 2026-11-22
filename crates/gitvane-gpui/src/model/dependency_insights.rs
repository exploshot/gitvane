use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

pub use gitvane_core::dependency_local::DependencyCompareOutcome;
use gitvane_core::dependency_local::{
    DependencyDetail, DependencyDiffSummary, DependencyFileSummary, ReleaseFetch,
    is_dependency_source, summarize_file,
};
use shared_types::{
    AdvisoryBundleProvenance, AdvisoryCorpusStatus, AdvisoryFinding, AdvisoryFreshness,
    AdvisoryIdentifier, AdvisoryRangeKind, AdvisorySeverity, AdvisorySeverityScale,
    AdvisoryVersionRange, DependencyComparison, DependencyIdentity, DependencyInsight,
    DependencyInsightFailureReason, DependencyInsightStatus, DependencyInventoryDiff,
    DependencyInventoryOutcome, DependencyNode, DependencyOrigin, DependencyOriginOutcome,
    DependencyRelation, DependencyUnavailable, Ecosystem, ReleaseAvailability, ReleaseState,
};

use super::LoadGate;
use super::dependency_tokens::{DependencyCardView, DependencyTokens, LineToken, TokenPointer};
use crate::atoms::{BadgeTone, IconName};
use crate::copy;
use crate::model::times::fetched_label;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DependencyStatus {
    pub text: &'static str,
    pub tone: BadgeTone,
    pub icon: IconName,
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
    Refresh,
    Scan,
    SyncCorpus,
    OpenSettings,
    PickEcosystem(Option<Ecosystem>),
    PickFilter(DependencyFilter),
    ToggleCompare,
    ToggleSidebar,
    ToggleGroupByRisk,
    ScanManifests,
    SelectRow(usize),
    OpenOrigin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DependencyFilter {
    Direct,
    Transitive,
    Outdated,
    Vulnerable,
}

pub const DEPENDENCY_FILTERS: [DependencyFilter; 4] = [
    DependencyFilter::Direct,
    DependencyFilter::Transitive,
    DependencyFilter::Outdated,
    DependencyFilter::Vulnerable,
];

impl DependencyFilter {
    pub fn label(self) -> &'static str {
        match self {
            Self::Direct => copy::DEPENDENCY_FILTER_DIRECT,
            Self::Transitive => copy::DEPENDENCY_FILTER_TRANSITIVE,
            Self::Outdated => copy::DEPENDENCY_FILTER_OUTDATED,
            Self::Vulnerable => copy::DEPENDENCY_FILTER_VULNERABLE,
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Transitive => "transitive",
            Self::Outdated => "outdated",
            Self::Vulnerable => "vulnerable",
        }
    }
}

pub fn ecosystem_label(ecosystem: Ecosystem) -> &'static str {
    match ecosystem {
        Ecosystem::Npm => copy::DEPENDENCY_ECOSYSTEM_NPM,
        Ecosystem::CratesIo => copy::DEPENDENCY_ECOSYSTEM_CRATES,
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
pub struct DependencyOriginView {
    pub line: String,
    pub openable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyDetailView {
    pub name: String,
    pub origin: Option<DependencyOriginView>,
    pub status: DependencyStatus,
    pub summary: String,
    pub online: bool,
    pub rows: Vec<DependencyDetailRowView>,
    pub comparison: Vec<String>,
    pub evidence: Vec<String>,
    pub corpus: Vec<String>,
    pub partial: Option<&'static str>,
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
struct DetailSlot {
    generation: u64,
    scanned: bool,
    pending: bool,
    detail: Option<DependencyDetail>,
}

#[derive(Debug, Default)]
pub struct DependencyInsightsModel {
    scope: Option<(String, Option<String>)>,
    generation: u64,
    summary: Option<DependencyDiffSummary>,
    loading: bool,
    summary_failure_reported: bool,
    detail_failure_reported: bool,
    detail_generation: u64,
    detail_for: Option<(String, String)>,
    slots: HashMap<String, DetailSlot>,
    tokens: DependencyTokens,
    inventory: InventoryState,
}

pub(super) fn status_copy(state: Option<DependencyInsightStatus>) -> DependencyStatus {
    let (text, tone, icon) = match state {
        Some(DependencyInsightStatus::Clear) => {
            (copy::DEPENDENCY_STATUS_CLEAR, BadgeTone::Accent, IconName::Check)
        }
        Some(DependencyInsightStatus::Vulnerable) => {
            (copy::DEPENDENCY_STATUS_VULNERABLE, BadgeTone::Danger, IconName::TriangleAlert)
        }
        Some(DependencyInsightStatus::Unknown) => {
            (copy::DEPENDENCY_STATUS_UNKNOWN, BadgeTone::Neutral, IconName::Search)
        }
        Some(DependencyInsightStatus::Unsupported) => {
            (copy::DEPENDENCY_STATUS_UNSUPPORTED, BadgeTone::Neutral, IconName::EyeOff)
        }
        Some(DependencyInsightStatus::Stale) => {
            (copy::DEPENDENCY_STATUS_STALE, BadgeTone::Warning, IconName::Clock)
        }
        Some(DependencyInsightStatus::Offline) => {
            (copy::DEPENDENCY_STATUS_OFFLINE, BadgeTone::Neutral, IconName::Globe)
        }
        Some(DependencyInsightStatus::Failed) => {
            (copy::DEPENDENCY_FAILED, BadgeTone::Danger, IconName::CircleX)
        }
        None => (copy::DEPENDENCY_STATUS_ABSENT, BadgeTone::Neutral, IconName::FileMinus),
    };
    DependencyStatus { text, tone, icon }
}

pub(super) fn insight_state(
    state: DependencyInsightStatus,
    freshness: AdvisoryFreshness,
) -> DependencyStatus {
    match (state, freshness) {
        (DependencyInsightStatus::Clear, AdvisoryFreshness::Stale) => {
            status_copy(Some(DependencyInsightStatus::Stale))
        }
        (DependencyInsightStatus::Clear, AdvisoryFreshness::Absent) => status_copy(None),
        (DependencyInsightStatus::Clear, AdvisoryFreshness::Invalid) => DependencyStatus {
            text: copy::DEPENDENCY_STATUS_INVALID,
            tone: BadgeTone::Danger,
            icon: IconName::CircleDot,
        },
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

fn row_view(file: &DependencyFileSummary) -> DependencyRowView {
    let (status, summary) = file_state(file);
    DependencyRowView { path: file.path.clone(), status, summary }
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
        kind,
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
        title,
        severity: severity_text(&finding.severity),
        summary: finding.summary.clone(),
        fixed: copy::dependency_named_line(copy::DEPENDENCY_FIXED_IN, &finding.fixed_versions),
        affected_versions: copy::dependency_named_line(
            copy::DEPENDENCY_AFFECTED_VERSIONS,
            &finding.affected_versions,
        ),
        ranges: finding.affected_ranges.iter().map(range_text).collect(),
        licence: finding.source_licence.clone(),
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

fn identifiers_line(label: &str, identifiers: &[AdvisoryIdentifier]) -> String {
    copy::dependency_named_line(label, identifiers.iter().map(|id| id.primary.as_str()))
}

fn identities_line(label: &str, identities: &[DependencyIdentity]) -> String {
    copy::dependency_named_line(
        label,
        identities.iter().map(|identity| {
            copy::dependency_identity(
                &identity.name,
                &identity.manifest_path,
                identity.source.name(),
            )
        }),
    )
}

fn comparison_lines(comparison: &DependencyComparison) -> Vec<String> {
    vec![
        identifiers_line(copy::DEPENDENCY_INTRODUCED, &comparison.introduced),
        identifiers_line(copy::DEPENDENCY_FIXED, &comparison.fixed),
        identifiers_line(copy::DEPENDENCY_UNCHANGED, &comparison.unchanged),
        identities_line(copy::DEPENDENCY_ADDED, &comparison.added),
        identities_line(copy::DEPENDENCY_REMOVED, &comparison.removed),
        identities_line(copy::DEPENDENCY_INCOMPARABLE, &comparison.incomparable),
    ]
}

fn freshness_label(freshness: AdvisoryFreshness) -> &'static str {
    match freshness {
        AdvisoryFreshness::Fresh => copy::DEPENDENCY_FRESH,
        AdvisoryFreshness::Stale => copy::DEPENDENCY_STALE,
        AdvisoryFreshness::Absent => copy::DEPENDENCY_ABSENT,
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
                &copy::dependency_evidence_label(side, bundle.ecosystem.name()),
                [
                    copy::dependency_corpus_state(
                        freshness_label(provenance.freshness),
                        provenance.bundle_revision_sha256.as_deref(),
                    ),
                    copy::dependency_corpus_fetched(&fetched_label(provenance.fetched_at_millis)),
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
            freshness,
            corpus.provenance.bundle_revision_sha256.as_deref(),
        ),
        copy::dependency_corpus_fetched(&fetched_label(corpus.provenance.fetched_at_millis)),
    ];
    lines.extend(corpus.counts_by_ecosystem.iter().map(|entry| {
        copy::dependency_named_line(entry.ecosystem.name(), [entry.count.to_string()])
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
    let (status, summary) = file_state(&summarize_file(&detail.path, own.iter().copied()));
    let unknown = status_copy(Some(DependencyInsightStatus::Unknown));
    DependencyDetailView {
        name: name.to_owned(),
        origin: None,
        status: if own.is_empty() { unknown } else { status },
        summary,
        online: detail.online,
        rows: own.into_iter().map(detail_row).collect(),
        comparison: comparison_lines(&detail.comparison),
        evidence: evidence_lines(
            copy::DEPENDENCY_BASE_EVIDENCE,
            &detail.comparison.base_provenance,
        )
        .into_iter()
        .chain(evidence_lines(copy::DEPENDENCY_HEAD_EVIDENCE, &detail.comparison.head_provenance))
        .collect(),
        corpus: corpus_lines(&detail.corpus),
        partial: detail.incomplete.map(|_| copy::DEPENDENCY_PARTIAL),
    }
}

fn failure_lines(insights: &[DependencyInsight]) -> Option<Vec<String>> {
    insights.iter().any(|insight| insight.status == DependencyInsightStatus::Failed).then(|| {
        insights
            .iter()
            .filter_map(|insight| insight.failure_reason.as_ref())
            .map(|reason| match reason {
                DependencyInsightFailureReason::RejectedAdvisoryRecords { identifiers } => {
                    copy::dependency_named_line(copy::DEPENDENCY_REJECTED_RECORDS, identifiers)
                }
            })
            .collect()
    })
}

impl DependencyInsightsModel {
    pub fn set_commit(&mut self, head: &str, parents: &[String]) {
        self.generation += 1;
        self.scope = Some((head.to_owned(), parents.first().cloned()));
        self.summary = None;
        self.loading = false;
        self.summary_failure_reported = false;
        self.reset_detail();
    }

    pub fn clear(&mut self) {
        self.generation += 1;
        self.scope = None;
        self.summary = None;
        self.loading = false;
        self.summary_failure_reported = false;
        self.reset_detail();
    }

    fn reset_detail(&mut self) {
        self.detail_generation += 1;
        self.detail_failure_reported = false;
        self.detail_for = None;
        self.slots.clear();
        self.tokens = DependencyTokens::default();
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
        self.tokens = DependencyTokens::build(selected, insights);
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
            self.tokens = DependencyTokens::build(&detail.path, &detail.insights);
        }
        if let Some(file) = self
            .summary
            .as_mut()
            .and_then(|summary| summary.files.iter_mut().find(|file| file.path == detail.path))
        {
            *file = summarize_file(&detail.path, &detail.insights);
        }
        let report = scan.then(|| failure_lines(&detail.insights)).flatten();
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
        let Some(slot) = self.slots.get(path) else {
            return false;
        };
        if slot.generation != generation {
            return false;
        }
        if slot.detail.is_none() {
            self.slots.remove(path);
        } else if let Some(slot) = self.slots.get_mut(path) {
            slot.pending = false;
        }
        !std::mem::replace(&mut self.detail_failure_reported, true)
    }

    pub fn begin(&mut self, changed: &[String]) -> Option<DependencyLoad> {
        self.summary = None;
        self.loading = false;
        self.summary_failure_reported = false;
        let (head, base) = self.scope.clone()?;
        self.generation += 1;
        let mut paths: Vec<String> =
            changed.iter().filter(|path| is_dependency_source(path)).cloned().collect();
        paths.sort_unstable();
        paths.dedup();
        if paths.is_empty() {
            return None;
        }
        self.loading = true;
        Some(DependencyLoad { generation: self.generation, head, base, paths })
    }

    pub fn apply(&mut self, generation: u64, summary: DependencyDiffSummary) -> bool {
        if generation != self.generation {
            return false;
        }
        self.summary = Some(summary);
        self.loading = false;
        true
    }

    pub fn fail(&mut self, generation: u64) -> bool {
        if generation != self.generation {
            return false;
        }
        self.summary = None;
        self.loading = false;
        !std::mem::replace(&mut self.summary_failure_reported, true)
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    pub fn take_failure_report(&mut self) -> Option<Vec<String>> {
        let lines = failure_lines(&self.summary.as_ref()?.insights)
            .filter(|_| !self.summary_failure_reported)?;
        self.summary_failure_reported = true;
        Some(lines)
    }

    pub fn changed_rows(&self) -> Vec<DependencyRowView> {
        self.summary.iter().flat_map(|summary| summary.files.iter().map(row_view)).collect()
    }

    pub fn detail_view(&self, selected: &str) -> Option<DependencyDetailView> {
        let (_, name) = self.detail_for.as_ref().filter(|(path, _)| path == selected)?;
        let detail = self.slots.get(selected)?.detail.as_ref()?;
        Some(detail_view(detail, name, None))
    }
}

#[derive(Debug)]
struct NodeFacts {
    outdated: bool,
    vulnerable: bool,
    status: DependencyStatus,
    search: String,
}

#[derive(Debug)]
struct InventoryData {
    nodes: Vec<DependencyNode>,
    facts: Vec<NodeFacts>,
    releases_offline: bool,
    truncated: bool,
}

impl InventoryData {
    fn apply_releases(&mut self, fetch: ReleaseFetch) {
        match fetch {
            ReleaseFetch::Offline => self.releases_offline = true,
            ReleaseFetch::Fetched(fetched) => {
                for (node, facts) in self.nodes.iter().zip(&mut self.facts) {
                    if matches!(node.relation, DependencyRelation::Direct) {
                        facts.outdated = fetched.rows.iter().any(|row| {
                            row.outdated
                                && row.identity == node.identity
                                && row.resolved_version == node.resolved_version
                        });
                    }
                }
            }
        }
    }
}

#[derive(Debug, Default)]
enum InventoryLoad {
    #[default]
    Idle,
    Loading,
    Ready(InventoryData),
    Unavailable(DependencyUnavailable),
    Failed,
}

#[derive(Debug, Default)]
enum CompareLoad {
    #[default]
    Idle,
    Loading,
    Ready(Box<DependencyInventoryDiff>),
    Unavailable(DependencyUnavailable),
}

#[derive(Debug, Default)]
enum OriginLoad {
    #[default]
    Idle,
    Loading,
    Found(DependencyOrigin),
    Absent,
    Unavailable,
}

#[derive(Debug)]
struct TabDetail {
    key: usize,
    identity: DependencyIdentity,
    generation: u64,
    scanned: bool,
    detail: Option<DependencyDetail>,
}

#[derive(Debug, Default)]
struct InventoryState {
    loads: LoadGate,
    compares: LoadGate,
    details: LoadGate,
    origins: LoadGate,
    release_epoch: Arc<AtomicU64>,
    loaded_head: String,
    load: InventoryLoad,
    compare_load: CompareLoad,
    origin: OriginLoad,
    ecosystem: Option<Ecosystem>,
    filter: Option<DependencyFilter>,
    query: String,
    compare: bool,
    sidebar_hidden: bool,
    group_by_risk: bool,
    base: String,
    head: String,
    selected: Option<TabDetail>,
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
    pub manifest: String,
    pub identity: DependencyIdentity,
    pub head: String,
    pub base: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyInventoryRowView {
    pub key: usize,
    pub name: String,
    pub version: String,
    pub ecosystem: &'static str,
    pub via: Option<String>,
    pub status: DependencyStatus,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DependencyInventoryBody {
    Loading,
    Unavailable(&'static str),
    NoManifests,
    NoMatches,
    Rows { rows: Vec<DependencyInventoryRowView>, total: usize, first: usize },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DependencyCompareBody {
    Loading,
    Unavailable(&'static str),
    Ready { lines: Vec<String>, changes: Vec<String>, partial: Option<&'static str> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DependencyFilterView {
    pub filter: DependencyFilter,
    pub count: usize,
    pub selected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyInventoryView {
    pub body: DependencyInventoryBody,
    pub ecosystems: Vec<(Ecosystem, bool)>,
    pub all_ecosystems: bool,
    pub filters: Vec<DependencyFilterView>,
    pub compare: Option<DependencyCompareBody>,
    pub truncated: bool,
    pub releases_offline: bool,
    pub manifests: usize,
    pub packages: usize,
}

fn node_facts(node: &DependencyNode, direct: &[DependencyInsight]) -> NodeFacts {
    let insight = match node.relation {
        DependencyRelation::Direct => {
            direct.iter().find(|insight| insight.identity == node.identity)
        }
        DependencyRelation::Transitive { .. } => None,
    };
    let status = match insight {
        Some(insight) => insight.status,
        None => DependencyInsightStatus::Unknown,
    };
    NodeFacts {
        outdated: false,
        vulnerable: status == DependencyInsightStatus::Vulnerable,
        status: status_copy(Some(status)),
        search: node.identity.name.to_lowercase(),
    }
}

fn matches_filter(filter: DependencyFilter, node: &DependencyNode, facts: &NodeFacts) -> bool {
    match filter {
        DependencyFilter::Direct => matches!(node.relation, DependencyRelation::Direct),
        DependencyFilter::Transitive => {
            matches!(node.relation, DependencyRelation::Transitive { .. })
        }
        DependencyFilter::Outdated => facts.outdated,
        DependencyFilter::Vulnerable => facts.vulnerable,
    }
}

fn inventory_row_view(
    key: usize,
    node: &DependencyNode,
    facts: &NodeFacts,
    selected: bool,
) -> DependencyInventoryRowView {
    let via = match &node.relation {
        DependencyRelation::Transitive { parents, .. } => parents
            .first()
            .map(|parent| copy::dependency_via(&parent.name, parents.len().saturating_sub(1))),
        DependencyRelation::Direct => None,
    };
    DependencyInventoryRowView {
        key,
        name: node.identity.name.clone(),
        version: node.resolved_version.clone(),
        ecosystem: ecosystem_label(node.identity.ecosystem),
        via,
        status: facts.status,
        selected,
    }
}

fn settle<T>(gate: &LoadGate, generation: u64, slot: &mut T, value: T) -> bool {
    let admitted = gate.admits(generation);
    if admitted {
        *slot = value;
    }
    admitted
}

fn unavailable_line(reason: DependencyUnavailable) -> &'static str {
    match reason {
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

    pub fn base_draft(&self) -> &str {
        &self.inventory.base
    }

    pub fn set_base_draft(&mut self, draft: String) {
        self.inventory.base = draft;
    }

    pub fn head_draft(&self) -> &str {
        &self.inventory.head
    }

    pub fn set_head_draft(&mut self, draft: String) {
        self.inventory.head = draft;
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
        self.inventory.group_by_risk
    }

    pub fn toggle_group_by_risk(&mut self) {
        self.inventory.group_by_risk = !self.inventory.group_by_risk;
    }

    pub fn toggle_compare(&mut self) {
        self.inventory.compare = !self.inventory.compare;
        self.inventory.compares.begin();
        self.inventory.compare_load = CompareLoad::Idle;
    }

    pub fn pick_ecosystem(&mut self, ecosystem: Option<Ecosystem>) {
        self.inventory.ecosystem = ecosystem;
    }

    pub fn pick_filter(&mut self, filter: DependencyFilter) {
        self.inventory.filter = (self.inventory.filter != Some(filter)).then_some(filter);
    }

    pub fn begin_inventory(&mut self) -> DependencyInventoryLoad {
        let head = self.head_ref().to_owned();
        let state = &mut self.inventory;
        state.release_epoch.fetch_add(1, Ordering::SeqCst);
        state.load = InventoryLoad::Loading;
        state.details.begin();
        state.origins.begin();
        state.selected = None;
        state.origin = OriginLoad::Idle;
        state.loaded_head = head.clone();
        DependencyInventoryLoad { generation: state.loads.begin(), head }
    }

    pub fn release_epoch(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.inventory.release_epoch)
    }

    pub fn apply_inventory(
        &mut self,
        generation: u64,
        outcome: DependencyInventoryOutcome,
    ) -> Option<Vec<DependencyInsight>> {
        if !self.inventory.loads.admits(generation) {
            return None;
        }
        let (load, direct) = match outcome {
            DependencyInventoryOutcome::Ready(read) => {
                let truncated = read.inventory.truncated || read.incomplete.is_some();
                let facts = read
                    .inventory
                    .nodes
                    .iter()
                    .map(|node| node_facts(node, &read.direct))
                    .collect();
                let data = InventoryData {
                    nodes: read.inventory.nodes,
                    facts,
                    releases_offline: false,
                    truncated,
                };
                (InventoryLoad::Ready(data), Some(read.direct))
            }
            DependencyInventoryOutcome::Unavailable { reason } => {
                (InventoryLoad::Unavailable(reason), None)
            }
        };
        self.inventory.load = load;
        direct
    }

    pub fn inventory_admits(&self, generation: u64) -> bool {
        self.inventory.loads.admits(generation)
    }

    pub fn apply_releases(&mut self, generation: u64, fetch: ReleaseFetch) {
        if !self.inventory.loads.admits(generation) {
            return;
        }
        match &mut self.inventory.load {
            InventoryLoad::Ready(data) => data.apply_releases(fetch),
            InventoryLoad::Idle
            | InventoryLoad::Loading
            | InventoryLoad::Unavailable(_)
            | InventoryLoad::Failed => {}
        }
    }

    pub fn fail_inventory(&mut self, generation: u64) -> bool {
        let state = &mut self.inventory;
        settle(&state.loads, generation, &mut state.load, InventoryLoad::Failed)
    }

    pub fn begin_compare(&mut self) -> Option<DependencyCompareLoad> {
        let generation = self.inventory.compares.begin();
        self.inventory.compare_load = CompareLoad::Idle;
        let base = self.compare_base()?.to_owned();
        let head = self.head_ref().to_owned();
        self.inventory.compare_load = CompareLoad::Loading;
        Some(DependencyCompareLoad { generation, base, head })
    }

    pub fn apply_compare(&mut self, generation: u64, outcome: DependencyCompareOutcome) {
        let load = match outcome {
            DependencyCompareOutcome::Ready(diff) => CompareLoad::Ready(diff),
            DependencyCompareOutcome::Unavailable(reason) => CompareLoad::Unavailable(reason),
        };
        let state = &mut self.inventory;
        settle(&state.compares, generation, &mut state.compare_load, load);
    }

    pub fn compare_is_partial(&self) -> bool {
        matches!(&self.inventory.compare_load, CompareLoad::Ready(diff) if diff.incomplete.is_some())
    }

    pub fn fail_compare(&mut self, generation: u64) -> bool {
        let state = &mut self.inventory;
        settle(&state.compares, generation, &mut state.compare_load, CompareLoad::Idle)
    }

    pub fn select_row(&mut self, key: usize) -> Option<DependencySelection> {
        let InventoryLoad::Ready(data) = &self.inventory.load else {
            return None;
        };
        let node = data.nodes.get(key)?;
        let (manifest, identity) = (node.manifest.clone(), node.identity.clone());
        let head = self.inventory.loaded_head.clone();
        let base = self.compare_base().map(str::to_owned);
        let state = &mut self.inventory;
        let generation = state.details.begin();
        let origin_generation = state.origins.begin();
        state.origin = OriginLoad::Loading;
        state.selected = Some(TabDetail {
            key,
            identity: identity.clone(),
            generation,
            scanned: false,
            detail: None,
        });
        Some(DependencySelection { generation, origin_generation, manifest, identity, head, base })
    }

    pub fn reload_selection(&mut self, scan: bool) -> Option<DependencySelection> {
        let key = self.inventory.selected.as_ref()?.key;
        let selection = self.select_row(key)?;
        if let Some(selected) = self.inventory.selected.as_mut() {
            selected.scanned = scan;
        }
        Some(selection)
    }

    pub fn dismiss_selection(&mut self) {
        self.inventory.details.begin();
        self.inventory.origins.begin();
        self.inventory.selected = None;
        self.inventory.origin = OriginLoad::Idle;
    }

    pub fn selection_scanned(&self) -> bool {
        self.inventory.selected.as_ref().is_some_and(|selected| selected.scanned)
    }

    pub fn apply_selection_detail(
        &mut self,
        generation: u64,
        scan: bool,
        detail: DependencyDetail,
    ) -> Option<Vec<String>> {
        let selected = self.inventory.selected.as_mut().filter(|s| s.generation == generation)?;
        let report = scan.then(|| failure_lines(&detail.insights)).flatten();
        selected.scanned = scan;
        selected.detail = Some(detail);
        report
    }

    pub fn fail_selection_detail(&mut self, generation: u64) -> bool {
        let matches = self.inventory.selected.as_ref().is_some_and(|s| s.generation == generation);
        if matches {
            self.inventory.selected = None;
        }
        matches
    }

    pub fn apply_origin(&mut self, generation: u64, outcome: DependencyOriginOutcome) {
        let load = match outcome {
            DependencyOriginOutcome::Found(origin) => OriginLoad::Found(origin),
            DependencyOriginOutcome::Absent => OriginLoad::Absent,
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

    pub fn selection_view(&self) -> Option<DependencyDetailView> {
        let selected = self.inventory.selected.as_ref()?;
        let detail = selected.detail.as_ref()?;
        let mut view =
            detail_view(detail, &selected.identity.name, selected.identity.version.as_deref());
        let (line, openable) = match &self.inventory.origin {
            OriginLoad::Idle => return Some(view),
            OriginLoad::Loading => (copy::DEPENDENCY_LOADING.to_owned(), false),
            OriginLoad::Found(origin) => (
                copy::dependency_origin_found(
                    &super::rebase::short_oid(&origin.commit_oid),
                    &origin.summary,
                    origin.truncated,
                ),
                true,
            ),
            OriginLoad::Absent => (copy::DEPENDENCY_ORIGIN_ABSENT.to_owned(), false),
            OriginLoad::Unavailable => (copy::DEPENDENCY_ORIGIN_UNAVAILABLE.to_owned(), false),
        };
        view.origin = Some(DependencyOriginView { line, openable });
        Some(view)
    }

    fn compare_body(&self) -> Option<DependencyCompareBody> {
        match &self.inventory.compare_load {
            CompareLoad::Idle => None,
            CompareLoad::Loading => Some(DependencyCompareBody::Loading),
            CompareLoad::Unavailable(reason) => {
                Some(DependencyCompareBody::Unavailable(unavailable_line(*reason)))
            }
            CompareLoad::Ready(diff) => Some(DependencyCompareBody::Ready {
                partial: diff.incomplete.map(|_| copy::DEPENDENCY_PARTIAL),
                lines: comparison_lines(&diff.comparison),
                changes: diff
                    .changed
                    .iter()
                    .map(|change| {
                        copy::dependency_version_change(
                            &change.identity.name,
                            &change.from,
                            &change.to,
                        )
                    })
                    .collect(),
            }),
        }
    }

    pub fn inventory_view(
        &self,
        window: impl FnOnce(usize) -> Range<usize>,
    ) -> DependencyInventoryView {
        let state = &self.inventory;
        let query = state.query.trim().to_lowercase();
        let selected = state.selected.as_ref().map(|selected| selected.key);
        let compare = self.compare_body();
        let mut view = DependencyInventoryView {
            body: DependencyInventoryBody::Loading,
            ecosystems: Vec::new(),
            all_ecosystems: state.ecosystem.is_none(),
            filters: Vec::new(),
            compare,
            truncated: false,
            releases_offline: false,
            manifests: 0,
            packages: 0,
        };
        let mut counts = [0; DEPENDENCY_FILTERS.len()];
        match &state.load {
            InventoryLoad::Idle => view.body = DependencyInventoryBody::NoManifests,
            InventoryLoad::Failed => {
                view.body = DependencyInventoryBody::Unavailable(copy::DEPENDENCY_INVENTORY_FAILED)
            }
            InventoryLoad::Loading => {}
            InventoryLoad::Unavailable(reason) => {
                view.body = DependencyInventoryBody::Unavailable(unavailable_line(*reason))
            }
            InventoryLoad::Ready(data) => {
                let mut ecosystems: Vec<Ecosystem> = Vec::new();
                for node in &data.nodes {
                    if !ecosystems.contains(&node.identity.ecosystem) {
                        ecosystems.push(node.identity.ecosystem);
                    }
                }
                view.ecosystems = ecosystems
                    .into_iter()
                    .map(|ecosystem| (ecosystem, state.ecosystem == Some(ecosystem)))
                    .collect();
                let passes: Vec<bool> = data
                    .nodes
                    .iter()
                    .zip(&data.facts)
                    .map(|(node, facts)| {
                        state.ecosystem.is_none_or(|ecosystem| node.identity.ecosystem == ecosystem)
                            && (query.is_empty() || facts.search.contains(&query))
                    })
                    .collect();
                for (slot, filter) in counts.iter_mut().zip(DEPENDENCY_FILTERS) {
                    *slot = data
                        .nodes
                        .iter()
                        .zip(&data.facts)
                        .zip(&passes)
                        .filter(|((node, facts), pass)| {
                            **pass && matches_filter(filter, node, facts)
                        })
                        .count();
                }
                let shown: Vec<usize> = data
                    .nodes
                    .iter()
                    .zip(&data.facts)
                    .zip(&passes)
                    .enumerate()
                    .filter(|(_, ((node, facts), pass))| {
                        **pass
                            && state.filter.is_none_or(|filter| matches_filter(filter, node, facts))
                    })
                    .map(|(index, _)| index)
                    .collect();
                view.truncated = data.truncated;
                view.releases_offline = data.releases_offline;
                view.packages = data.nodes.len();
                view.manifests = data
                    .nodes
                    .iter()
                    .map(|node| node.manifest.as_str())
                    .collect::<HashSet<_>>()
                    .len();
                view.body = if data.nodes.is_empty() {
                    DependencyInventoryBody::NoManifests
                } else if shown.is_empty() {
                    DependencyInventoryBody::NoMatches
                } else {
                    let range = window(shown.len());
                    let first = range.start;
                    let rows = shown
                        .iter()
                        .skip(range.start)
                        .take(range.len())
                        .filter_map(|&index| {
                            Some(inventory_row_view(
                                index,
                                data.nodes.get(index)?,
                                data.facts.get(index)?,
                                selected == Some(index),
                            ))
                        })
                        .collect();
                    DependencyInventoryBody::Rows { rows, total: shown.len(), first }
                };
            }
        }
        view.filters = DEPENDENCY_FILTERS
            .into_iter()
            .zip(counts)
            .map(|(filter, count)| DependencyFilterView {
                filter,
                count,
                selected: state.filter == Some(filter),
            })
            .collect();
        view
    }
}
