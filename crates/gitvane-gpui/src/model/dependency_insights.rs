use std::collections::HashMap;

use gitvane_core::dependency_local::{
    DependencyDetail, DependencyDiffSummary, DependencyFileSummary, is_dependency_source,
    summarize_file,
};
use shared_types::{
    AdvisoryBundleProvenance, AdvisoryCorpusStatus, AdvisoryFinding, AdvisoryFreshness,
    AdvisoryIdentifier, AdvisoryRangeKind, AdvisorySeverity, AdvisorySeverityScale,
    AdvisoryVersionRange, DependencyComparison, DependencyIdentity, DependencyInsight,
    DependencyInsightFailureReason, DependencyInsightStatus, ReleaseAvailability, ReleaseState,
};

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
pub struct DependencyDetailView {
    pub name: String,
    pub status: DependencyStatus,
    pub summary: String,
    pub online: bool,
    pub rows: Vec<DependencyDetailRowView>,
    pub comparison: Vec<String>,
    pub evidence: Vec<String>,
    pub corpus: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyBannerView {
    pub online: bool,
    pub loading: bool,
    pub rows: Vec<DependencyRowView>,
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
    failure_reported: bool,
    detail_generation: u64,
    detail_for: Option<(String, String)>,
    slots: HashMap<String, DetailSlot>,
    tokens: DependencyTokens,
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
    let state = match file.status {
        Some(state) => insight_state(state, file.freshness),
        None => status_copy(None),
    };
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

fn detail_view(detail: &DependencyDetail, name: &str) -> DependencyDetailView {
    let file = summarize_file(&detail.path, &detail.insights);
    let (status, summary) = file_state(&file);
    DependencyDetailView {
        name: name.to_owned(),
        status,
        summary,
        online: detail.online,
        rows: detail
            .insights
            .iter()
            .filter(|insight| insight.identity.name == name)
            .map(detail_row)
            .collect(),
        comparison: comparison_lines(&detail.comparison),
        evidence: evidence_lines(
            copy::DEPENDENCY_BASE_EVIDENCE,
            &detail.comparison.base_provenance,
        )
        .into_iter()
        .chain(evidence_lines(copy::DEPENDENCY_HEAD_EVIDENCE, &detail.comparison.head_provenance))
        .collect(),
        corpus: corpus_lines(&detail.corpus),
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
        self.failure_reported = false;
        self.reset_detail();
    }

    pub fn clear(&mut self) {
        self.generation += 1;
        self.scope = None;
        self.summary = None;
        self.loading = false;
        self.failure_reported = false;
        self.reset_detail();
    }

    fn reset_detail(&mut self) {
        self.detail_generation += 1;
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
        true
    }

    pub fn begin(&mut self, changed: &[String]) -> Option<DependencyLoad> {
        self.summary = None;
        self.loading = false;
        self.failure_reported = false;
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
        true
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    pub fn take_failure_report(&mut self) -> Option<Vec<String>> {
        let lines =
            failure_lines(&self.summary.as_ref()?.insights).filter(|_| !self.failure_reported)?;
        self.failure_reported = true;
        Some(lines)
    }

    pub fn changed_rows(&self) -> Vec<DependencyRowView> {
        self.summary.iter().flat_map(|summary| summary.files.iter().map(row_view)).collect()
    }

    pub fn view(&self, selected: &str) -> Option<DependencyBannerView> {
        let summary = self.summary.as_ref()?;
        let rows: Vec<_> =
            summary.files.iter().filter(|file| file.path == selected).map(row_view).collect();
        if rows.is_empty() {
            return None;
        }
        Some(DependencyBannerView {
            online: summary.online,
            loading: self.slots.get(selected).is_some_and(|slot| slot.pending),
            rows,
        })
    }

    pub fn detail_view(&self, selected: &str) -> Option<DependencyDetailView> {
        let (_, name) = self.detail_for.as_ref().filter(|(path, _)| path == selected)?;
        let detail = self.slots.get(selected)?.detail.as_ref()?;
        Some(detail_view(detail, name))
    }
}
