use std::collections::HashMap;

use gitvane_core::dependency_local::{
    DependencyDetail, DependencyDiffSummary, DependencyFileSummary, is_dependency_source,
    summarize_file,
};
use shared_types::{
    AdvisoryCorpusStatus, AdvisoryFinding, AdvisoryFreshness, AdvisorySeverity,
    AdvisorySeverityScale, DependencyComparison, DependencyInsight, DependencyInsightStatus,
    ReleaseAvailability, ReleaseState,
};

use super::dependency_tokens::{DependencyCardView, DependencyTokens, LineToken, TokenPointer};
use crate::atoms::BadgeTone;
use crate::copy;
use crate::model::times::fetched_label;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyRowView {
    pub path: String,
    pub status: &'static str,
    pub tone: BadgeTone,
    pub summary: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DependencyAction {
    ToggleDetail,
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
    pub status: &'static str,
    pub tone: BadgeTone,
    pub summary: String,
    pub online: bool,
    pub rows: Vec<DependencyDetailRowView>,
    pub comparison: Vec<String>,
    pub corpus: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyBannerView {
    pub online: &'static str,
    pub detail_open: bool,
    pub detail: Option<DependencyDetailView>,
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
    detail: Option<DependencyDetail>,
}

#[derive(Debug, Default)]
pub struct DependencyInsightsModel {
    scope: Option<(String, Option<String>)>,
    generation: u64,
    summary: Option<DependencyDiffSummary>,
    detail_generation: u64,
    detail_for: Option<String>,
    slots: HashMap<String, DetailSlot>,
    tokens: DependencyTokens,
}

pub(super) fn status_copy(status: Option<DependencyInsightStatus>) -> (&'static str, BadgeTone) {
    match status {
        Some(DependencyInsightStatus::Clear) => (copy::DEPENDENCY_STATUS_CLEAR, BadgeTone::Accent),
        Some(DependencyInsightStatus::Vulnerable) => {
            (copy::DEPENDENCY_STATUS_VULNERABLE, BadgeTone::Danger)
        }
        Some(DependencyInsightStatus::Unknown) => {
            (copy::DEPENDENCY_STATUS_UNKNOWN, BadgeTone::Neutral)
        }
        Some(DependencyInsightStatus::Unsupported) => {
            (copy::DEPENDENCY_STATUS_UNSUPPORTED, BadgeTone::Neutral)
        }
        Some(DependencyInsightStatus::Stale) => (copy::DEPENDENCY_STATUS_STALE, BadgeTone::Warning),
        Some(DependencyInsightStatus::Offline) => {
            (copy::DEPENDENCY_STATUS_OFFLINE, BadgeTone::Neutral)
        }
        Some(DependencyInsightStatus::Failed) => {
            (copy::DEPENDENCY_STATUS_FAILED, BadgeTone::Danger)
        }
        None => (copy::DEPENDENCY_STATUS_ABSENT, BadgeTone::Neutral),
    }
}

pub(super) fn insight_state(insight: &DependencyInsight) -> (&'static str, BadgeTone) {
    match (&insight.status, &insight.provenance.freshness) {
        (DependencyInsightStatus::Clear, AdvisoryFreshness::Stale) => {
            (copy::DEPENDENCY_STATUS_STALE, BadgeTone::Warning)
        }
        (DependencyInsightStatus::Clear, AdvisoryFreshness::Absent) => {
            (copy::DEPENDENCY_STATUS_ABSENT, BadgeTone::Neutral)
        }
        (DependencyInsightStatus::Clear, AdvisoryFreshness::Invalid) => {
            (copy::DEPENDENCY_STATUS_INVALID, BadgeTone::Danger)
        }
        (status, _) => status_copy(Some(*status)),
    }
}

fn row_view(file: &DependencyFileSummary) -> DependencyRowView {
    let (status, tone) = status_copy(file.status);
    DependencyRowView {
        path: file.path.clone(),
        status,
        tone,
        summary: copy::dependency_summary_line(
            file.dependencies,
            file.advisories,
            file.status == Some(DependencyInsightStatus::Clear),
        ),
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
        fixed: copy::dependency_finding_fixed(&finding.fixed_versions),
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

fn comparison_lines(comparison: &DependencyComparison) -> Vec<String> {
    [
        (copy::DEPENDENCY_INTRODUCED, comparison.introduced.len()),
        (copy::DEPENDENCY_FIXED, comparison.fixed.len()),
        (copy::DEPENDENCY_UNCHANGED, comparison.unchanged.len()),
        (copy::DEPENDENCY_ADDED, comparison.added.len()),
        (copy::DEPENDENCY_REMOVED, comparison.removed.len()),
        (copy::DEPENDENCY_INCOMPARABLE, comparison.incomparable.len()),
    ]
    .into_iter()
    .map(|(label, count)| copy::dependency_count_line(label, count))
    .collect()
}

fn corpus_lines(corpus: &AdvisoryCorpusStatus) -> Vec<String> {
    let freshness = match corpus.provenance.freshness {
        AdvisoryFreshness::Fresh => copy::DEPENDENCY_FRESH,
        AdvisoryFreshness::Stale => copy::DEPENDENCY_STALE,
        AdvisoryFreshness::Absent => copy::DEPENDENCY_ABSENT,
        AdvisoryFreshness::Invalid => copy::DEPENDENCY_INVALID,
    };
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
    lines.extend(
        corpus
            .counts_by_ecosystem
            .iter()
            .map(|entry| copy::dependency_count_line(entry.ecosystem.name(), entry.count)),
    );
    lines
}

fn detail_view(detail: &DependencyDetail) -> DependencyDetailView {
    let file = summarize_file(&detail.path, &detail.insights);
    let outdated = detail
        .insights
        .iter()
        .find(|insight| insight.provenance.freshness != AdvisoryFreshness::Fresh);
    let (status, tone) = match (file.status, outdated) {
        (Some(DependencyInsightStatus::Clear), Some(insight)) => insight_state(insight),
        _ => status_copy(file.status),
    };
    let clear = file.status == Some(DependencyInsightStatus::Clear) && outdated.is_none();
    DependencyDetailView {
        status,
        tone,
        summary: copy::dependency_summary_line(file.dependencies, file.advisories, clear),
        online: detail.online,
        rows: detail.insights.iter().map(detail_row).collect(),
        comparison: comparison_lines(&detail.comparison),
        corpus: corpus_lines(&detail.corpus),
    }
}

impl DependencyInsightsModel {
    pub fn set_commit(&mut self, head: &str, parents: &[String]) {
        self.generation += 1;
        self.scope = Some((head.to_owned(), parents.first().cloned()));
        self.summary = None;
        self.close_detail();
    }

    pub fn clear(&mut self) {
        self.generation += 1;
        self.scope = None;
        self.summary = None;
        self.close_detail();
    }

    fn close_detail(&mut self) {
        self.detail_generation += 1;
        self.detail_for = None;
        self.slots.clear();
        self.tokens = DependencyTokens::default();
    }

    pub fn detail_open(&self, selected: &str) -> bool {
        self.detail_for.as_deref() == Some(selected)
    }

    pub fn scanned(&self, selected: &str) -> bool {
        self.slots.get(selected).is_some_and(|slot| slot.scanned)
    }

    pub fn tracked(&self, selected: &str) -> bool {
        self.slots.contains_key(selected)
    }

    pub fn focus_tokens(&mut self, selected: &str) -> bool {
        if let Some(slot) = self.slots.get(selected) {
            if self.tokens.path() != selected
                && let Some(detail) = &slot.detail
            {
                self.tokens = DependencyTokens::build(&detail.path, &detail.insights);
            }
            return false;
        }
        self.summary
            .as_ref()
            .is_some_and(|summary| summary.files.iter().any(|file| file.path == selected))
    }

    pub fn toggle_detail(&mut self, selected: &str) -> bool {
        if self.detail_open(selected) {
            self.detail_for = None;
            return false;
        }
        self.detail_for = Some(selected.to_owned());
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
            .and_modify(|slot| slot.generation = generation)
            .or_insert(DetailSlot { generation, scanned: false, detail: None });
        Some(DependencyDetailLoad { generation, head, base })
    }

    pub fn apply_detail(&mut self, generation: u64, scan: bool, detail: DependencyDetail) -> bool {
        let Some(slot) = self.slots.get_mut(&detail.path) else {
            return false;
        };
        if slot.generation != generation {
            return false;
        }
        if self.tokens.path() == detail.path {
            self.tokens = DependencyTokens::build(&detail.path, &detail.insights);
        }
        slot.scanned = scan;
        slot.detail = Some(detail);
        true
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
        }
        true
    }

    pub fn begin(&mut self, changed: &[String]) -> Option<DependencyLoad> {
        self.summary = None;
        self.close_detail();
        let (head, base) = self.scope.clone()?;
        self.generation += 1;
        let mut paths: Vec<String> =
            changed.iter().filter(|path| is_dependency_source(path)).cloned().collect();
        paths.sort_unstable();
        paths.dedup();
        if paths.is_empty() {
            return None;
        }
        Some(DependencyLoad { generation: self.generation, head, base, paths })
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
        true
    }

    pub fn view(&self, selected: &str) -> Option<DependencyBannerView> {
        let summary = self.summary.as_ref()?;
        let rows: Vec<_> =
            summary.files.iter().filter(|file| file.path == selected).map(row_view).collect();
        if rows.is_empty() {
            return None;
        }
        Some(DependencyBannerView {
            online: if summary.online {
                copy::DEPENDENCY_ONLINE_ON
            } else {
                copy::DEPENDENCY_ONLINE_OFF
            },
            detail_open: self.detail_open(selected),
            detail: self
                .slots
                .get(selected)
                .and_then(|slot| slot.detail.as_ref())
                .filter(|_| self.detail_open(selected))
                .map(detail_view),
            rows,
        })
    }
}
