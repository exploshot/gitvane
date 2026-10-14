use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;

use shared_errors::{Error, Result};
use specta::Type;

use crate::review_order::{
    MAX_REVIEW_GLOB_BYTES, MAX_REVIEW_RELATION_WEIGHT, MAX_REVIEW_SYMBOL_BYTES,
    REVIEW_ORDER_RULE_TABLE_VERSION, REVIEW_SIGNAL_COUNT, REVIEW_SIGNALS, ReviewNodeRanking,
    ReviewOrderReason, ReviewRelation, ReviewRelationEvidence, ReviewRelationKind, ReviewRole,
    ReviewSignalValue, ReviewStackCohesion, UNRELATED_STACK_ID,
};
use crate::{
    DiffSide, PR_INBOX_LIST_LIMIT, PrInboxAccountStatus, PrInboxRow, ReviewAnchor,
    provider::ProviderKind,
};

pub const REVIEW_ANALYSIS_SCHEMA_VERSION: &str = "pr-review-analysis/v5";
pub const INBOX_RANKING_POLICY_VERSION: u32 = 1;
pub const MAX_REVIEW_ANALYSIS_JSON_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_REVIEW_ANALYSIS_CHUNK_BYTES: usize = MAX_REVIEW_ANALYSIS_JSON_BYTES;
pub const MAX_REVIEW_ID_BYTES: usize = 64;
pub const MAX_REVIEW_PATH_BYTES: usize = 4_096;
pub const MAX_REVIEW_TITLE_BYTES: usize = 4_096;
pub const MAX_REVIEW_EXPLANATION_BYTES: usize = 8_192;
pub const MAX_REVIEW_ANCHOR_SPAN_LINES: u32 = 512;
pub const MAX_REVIEW_NODE_EXPANSION_BATCH: usize = 4_096;

const OID_SHA1_HEX_LEN: usize = 40;
const OID_SHA256_HEX_LEN: usize = 64;
const DIGEST_HEX_LEN: usize = 64;
const SIGNAL_COUNT: usize = 7;
const IDENTITY_MEMORY_MULTIPLIER: usize = 16;
const MAX_REVIEW_ANALYSIS_IDENTITY_MEMORY_BYTES: usize =
    MAX_REVIEW_ANALYSIS_CHUNK_BYTES * IDENTITY_MEMORY_MULTIPLIER;
const IDENTITY_ENTRY_MEMORY_BYTES: usize = std::mem::size_of::<ReviewNodeId>()
    + MAX_REVIEW_ID_BYTES * 2
    + std::mem::size_of::<usize>() * 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ReviewPriority {
    Primary,
    Secondary,
    Skim,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ReviewChangeKind {
    Runtime,
    Test,
    Storybook,
    Snapshot,
    Type,
    Docs,
    Config,
    Dependency,
    Generated,
    Formatting,
    Imports,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
pub enum ReviewDensity {
    #[serde(rename = "0.1x")]
    PointOne,
    #[serde(rename = "1x")]
    One,
    #[serde(rename = "10x")]
    Ten,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewAnalysisScope {
    pub provider_kind: ProviderKind,
    pub provider_account_id: String,
    pub provider_repository_id: String,
    pub pull_request_id: String,
    pub base_oid: String,
    pub head_oid: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ReviewNoTextualChangeReason {
    Binary,
    RenameOnly,
    ModeOnly,
    Empty,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ReviewLineUnavailableReason {
    ProviderOmitted,
    ProviderCollapsed,
    ProviderTooLarge,
    AggregateBudget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum ReviewFileLineCoverage {
    Complete,
    NoTextualChanges { reason: ReviewNoTextualChangeReason },
    Unavailable { reason: ReviewLineUnavailableReason },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum ReviewInventoryTruncationReason {
    PageCap,
    RepeatedCursor,
    ProviderTruncated,
    ByteLimit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum ReviewInventoryCompleteness {
    Complete,
    Truncated { reason: ReviewInventoryTruncationReason },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewInventoryFile {
    pub id: String,
    pub path: String,
    pub previous_path: Option<String>,
    pub line_coverage: ReviewFileLineCoverage,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewAnalysisInventory {
    pub scope: ReviewAnalysisScope,
    pub completeness: ReviewInventoryCompleteness,
    pub files: Vec<ReviewInventoryFile>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewAnalysis {
    pub schema_version: String,
    pub scope: ReviewAnalysisScope,
    pub intent: String,
    pub summary: String,
    pub confidence: Option<f64>,
    pub stacks: Vec<ReviewStack>,
    pub files: Vec<ReviewFile>,
    pub file_tree: Vec<ReviewStackTree>,
    pub order_rule_version: u32,
    pub order_rule_digest: String,
    pub relations: Vec<ReviewRelation>,
    pub relations_truncated: bool,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewAnalysisManifest {
    pub schema_version: String,
    pub generation: String,
    pub scope: ReviewAnalysisScope,
    pub intent: String,
    pub summary: String,
    pub confidence: Option<f64>,
    pub order_rule_version: u32,
    pub order_rule_digest: String,
    pub relations_truncated: bool,
    pub stack_ids: Vec<String>,
    #[serde(default)]
    pub stack_summaries: Vec<ReviewStackSummary>,
    pub file_ids: Vec<String>,
    pub file_tree_stack_ids: Vec<String>,
    #[serde(default)]
    pub pending_stack_ids: Vec<String>,
    #[serde(default = "review_publication_complete")]
    pub complete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewStackSummary {
    pub id: String,
    pub title: String,
    pub file_count: u32,
}

fn review_publication_complete() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewAnalysisPage {
    pub generation: String,
    pub ordinal: u32,
    pub next_ordinal: Option<u32>,
    pub stack: ReviewStack,
    pub files: Vec<ReviewFile>,
    pub file_tree: ReviewStackTree,
    pub relations: Vec<ReviewRelation>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewStack {
    pub id: String,
    pub title: String,
    pub explanation: String,
    pub file_ids: Vec<String>,
    pub cohesion: ReviewStackCohesion,
}

impl ReviewStack {
    pub fn summary(&self) -> Result<ReviewStackSummary> {
        Ok(ReviewStackSummary {
            id: self.id.clone(),
            title: self.title.clone(),
            file_count: u32::try_from(self.file_ids.len())
                .map_err(|_| invalid("review stack file count is unrepresentable"))?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewStackTree {
    pub stack_id: String,
    pub tree: ReviewTree,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewFile {
    pub id: String,
    pub path: String,
    pub previous_path: Option<String>,
    pub review_priority: ReviewPriority,
    pub change_kind: ReviewChangeKind,
    pub explanation: String,
    pub line_coverage: ReviewFileLineCoverage,
    pub section_tree: Option<ReviewSectionTree>,
    pub ranking: ReviewNodeRanking,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewSectionTree {
    pub sections: Vec<ReviewSection>,
    pub branches: Vec<ReviewBranch>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewSection {
    pub id: String,
    pub content_anchor: String,
    pub title: String,
    pub review_priority: ReviewPriority,
    pub change_kind: ReviewChangeKind,
    pub explanation: String,
    pub changed_line_ranges: Vec<ReviewAnchor>,
    pub ranking: ReviewNodeRanking,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewTree {
    pub branches: Vec<ReviewBranch>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewBranch {
    pub parent_id: String,
    pub child_id: String,
    pub order: u32,
    pub explanation: String,
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize, Type,
)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum ReviewNodeId {
    File {
        #[serde(rename = "fileId")]
        file_id: String,
    },
    Section {
        #[serde(rename = "fileId")]
        file_id: String,
        #[serde(rename = "sectionId")]
        section_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetReviewDensityRequest {
    pub provider_account_id: String,
    pub density: ReviewDensity,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetReviewNodeExpandedRequest {
    pub scope: ReviewAnalysisScope,
    pub node_id: ReviewNodeId,
    pub expanded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetReviewNodesExpandedRequest {
    pub scope: ReviewAnalysisScope,
    pub node_ids: Vec<ReviewNodeId>,
    pub expanded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewNodeExpansion {
    pub node_id: ReviewNodeId,
    pub expanded: bool,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
    Type,
)]
#[serde(rename_all = "camelCase")]
pub enum InboxRankingSignal {
    ReviewRequestedFromMe,
    MentionedMe,
    CiUrgency,
    Draft,
    AgeDays,
    DiffSizeBucket,
    ConfiguredTeammateAuthor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum InboxSignalValue {
    Available {
        #[serde(rename = "rawValue")]
        raw_value: i64,
    },
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InboxScoreComponent {
    pub signal: InboxRankingSignal,
    pub value: InboxSignalValue,
    pub weight: i64,
    pub contribution: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RankedInboxRow {
    pub row: PrInboxRow,
    pub rank_score: i64,
    pub score_breakdown: Vec<InboxScoreComponent>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InboxRanking {
    pub policy_version: u32,
    pub evaluated_at: i64,
    pub rows: Vec<RankedInboxRow>,
    pub accounts: Vec<PrInboxAccountStatus>,
    pub truncated: bool,
}

fn invalid(reason: impl Into<String>) -> Error {
    Error::Validation { reason: reason.into() }
}

pub fn validate_text(value: &str, maximum: usize, field: &str) -> Result<()> {
    if value.is_empty() || value.len() > maximum || value.chars().any(char::is_control) {
        return Err(invalid(format!("review analysis {field} is invalid")));
    }
    Ok(())
}

pub fn validate_repository_path(value: &str, field: &str) -> Result<()> {
    validate_text(value, MAX_REVIEW_PATH_BYTES, field)?;
    let bytes = value.as_bytes();
    let drive_prefixed = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if value.starts_with('/')
        || value.contains('\\')
        || drive_prefixed
        || value.split('/').any(|component| {
            component.is_empty()
                || component == "."
                || component == ".."
                || component.eq_ignore_ascii_case(".git")
        })
    {
        return Err(invalid(format!("review analysis {field} is not repository-relative")));
    }
    Ok(())
}

pub fn validate_id(value: &str, field: &str) -> Result<()> {
    validate_text(value, MAX_REVIEW_ID_BYTES, field)?;
    if !value.bytes().enumerate().all(|(index, byte)| {
        byte.is_ascii_lowercase()
            || byte.is_ascii_digit()
            || (byte == b'-' && index > 0 && index + 1 < value.len())
    }) {
        return Err(invalid(format!("review analysis {field} is invalid")));
    }
    Ok(())
}

pub fn validate_oid(value: &str, field: &str) -> Result<()> {
    if !matches!(value.len(), OID_SHA1_HEX_LEN | OID_SHA256_HEX_LEN)
        || !value.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(invalid(format!("review analysis {field} is invalid")));
    }
    Ok(())
}

fn validate_digest(value: &str, field: &str) -> Result<()> {
    if value.len() != DIGEST_HEX_LEN || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(invalid(format!("review analysis {field} is invalid")));
    }
    Ok(())
}

fn validate_scope(scope: &ReviewAnalysisScope) -> Result<()> {
    validate_text(&scope.provider_account_id, MAX_REVIEW_PATH_BYTES, "provider account id")?;
    validate_text(&scope.provider_repository_id, MAX_REVIEW_PATH_BYTES, "provider repository id")?;
    validate_text(&scope.pull_request_id, MAX_REVIEW_PATH_BYTES, "pull request id")?;
    validate_oid(&scope.base_oid, "base oid")?;
    validate_oid(&scope.head_oid, "head oid")
}

fn validate_tree(
    node_ids: &BTreeSet<String>,
    branches: &[ReviewBranch],
    field: &str,
) -> Result<()> {
    if node_ids.is_empty() || branches.len() + 1 != node_ids.len() {
        return Err(invalid(format!("review analysis {field} is not a tree")));
    }
    let mut parent_by_child = BTreeMap::new();
    let mut orders_by_parent: BTreeMap<&str, BTreeSet<u32>> = BTreeMap::new();
    for branch in branches {
        validate_text(&branch.explanation, MAX_REVIEW_EXPLANATION_BYTES, "branch explanation")?;
        if branch.parent_id == branch.child_id
            || !node_ids.contains(&branch.parent_id)
            || !node_ids.contains(&branch.child_id)
            || parent_by_child.insert(branch.child_id.as_str(), branch.parent_id.as_str()).is_some()
            || !orders_by_parent.entry(&branch.parent_id).or_default().insert(branch.order)
        {
            return Err(invalid(format!("review analysis {field} has invalid branches")));
        }
    }
    for orders in orders_by_parent.values() {
        if orders.iter().copied().ne(0..orders.len() as u32) {
            return Err(invalid(format!(
                "review analysis {field} has non-contiguous branch order"
            )));
        }
    }
    let roots = node_ids
        .iter()
        .filter(|node_id| !parent_by_child.contains_key(node_id.as_str()))
        .collect::<Vec<_>>();
    if roots.len() != 1 {
        return Err(invalid(format!("review analysis {field} has no single root")));
    }
    let mut resolved = BTreeSet::new();
    for node_id in node_ids {
        let mut cursor = node_id.as_str();
        let mut seen = BTreeSet::new();
        while cursor != roots[0].as_str() && !resolved.contains(cursor) {
            if !seen.insert(cursor) {
                return Err(invalid(format!("review analysis {field} contains a cycle")));
            }
            cursor = parent_by_child
                .get(cursor)
                .ok_or_else(|| invalid(format!("review analysis {field} is disconnected")))?;
        }
        resolved.extend(seen);
    }
    Ok(())
}

fn validate_anchor(
    anchor: &ReviewAnchor,
    file: &ReviewFile,
    scope: &ReviewAnalysisScope,
) -> Result<()> {
    let expected_path = match anchor.side {
        DiffSide::Old => match file.previous_path.as_deref() {
            Some(previous_path) => previous_path,
            None => &file.path,
        },
        DiffSide::New => &file.path,
    };
    let span = anchor
        .line_end
        .checked_sub(anchor.line_start)
        .and_then(|difference| difference.checked_add(1));
    if anchor.file_path != expected_path
        || anchor.base_oid != scope.base_oid
        || anchor.head_oid != scope.head_oid
        || anchor.line_start == 0
        || !span.is_some_and(|value| value <= MAX_REVIEW_ANCHOR_SPAN_LINES)
    {
        return Err(invalid("review analysis anchor is outside its declared scope"));
    }
    validate_oid(&anchor.base_oid, "anchor base oid")?;
    validate_oid(&anchor.head_oid, "anchor head oid")?;
    validate_digest(&anchor.context_hash, "anchor context hash")?;
    validate_digest(&anchor.target_hash, "anchor target hash")
}

fn validate_relation_evidence(evidence: &ReviewRelationEvidence) -> Result<()> {
    match evidence {
        ReviewRelationEvidence::SharedSymbol { symbol } => {
            validate_text(symbol, MAX_REVIEW_SYMBOL_BYTES, "relation symbol")
        }
        ReviewRelationEvidence::ImportSpecifier { specifier } => {
            validate_text(specifier, MAX_REVIEW_PATH_BYTES, "relation import specifier")
        }
        ReviewRelationEvidence::PathAffinity { shared_prefix } => {
            validate_path_prefix(shared_prefix, "relation path affinity prefix")
        }
        ReviewRelationEvidence::DerivationRule { source_glob, derived_glob } => {
            validate_text(source_glob, MAX_REVIEW_GLOB_BYTES, "relation source glob")?;
            validate_text(derived_glob, MAX_REVIEW_GLOB_BYTES, "relation derived glob")
        }
    }
}

fn validate_path_prefix(prefix: &str, field: &str) -> Result<()> {
    if prefix.is_empty() {
        return Ok(());
    }
    validate_repository_path(prefix, field)
}

fn validate_ranking(
    ranking: &ReviewNodeRanking,
    contains_node: &impl Fn(&ReviewNodeId) -> bool,
    field: &str,
) -> Result<()> {
    if ranking.score_breakdown.len() != REVIEW_SIGNAL_COUNT {
        return Err(invalid(format!("review analysis {field} breakdown is incomplete")));
    }
    let mut score = 0i64;
    for (component, expected_signal) in ranking.score_breakdown.iter().zip(REVIEW_SIGNALS) {
        if component.signal != expected_signal || !expected_signal.accepts_weight(component.weight)
        {
            return Err(invalid(format!("review analysis {field} breakdown is not canonical")));
        }
        let expected_contribution = match component.value {
            ReviewSignalValue::Available { raw_value }
                if (0..=expected_signal.maximum_raw_value()).contains(&raw_value) =>
            {
                raw_value.checked_mul(component.weight).ok_or_else(|| {
                    invalid(format!("review analysis {field} contribution overflowed"))
                })?
            }
            ReviewSignalValue::Unavailable => 0,
            ReviewSignalValue::Available { .. } => {
                return Err(invalid(format!("review analysis {field} signal value is invalid")));
            }
        };
        if component.contribution != expected_contribution {
            return Err(invalid(format!("review analysis {field} contribution is invalid")));
        }
        score = score
            .checked_add(component.contribution)
            .ok_or_else(|| invalid(format!("review analysis {field} score overflowed")))?;
    }
    if score != ranking.score {
        return Err(invalid(format!("review analysis {field} score does not match its breakdown")));
    }
    match &ranking.order_reason {
        ReviewOrderReason::NoRelationEvidence => Ok(()),
        ReviewOrderReason::RoleRank { role } if *role == ranking.role => Ok(()),
        ReviewOrderReason::RoleRank { .. } => {
            Err(invalid(format!("review analysis {field} order reason role is inconsistent")))
        }
        ReviewOrderReason::DefinesSharedSymbol { symbol, dependent_count } => {
            validate_text(symbol, MAX_REVIEW_SYMBOL_BYTES, "order reason symbol")?;
            if *dependent_count == 0 {
                return Err(invalid(format!(
                    "review analysis {field} order reason names no dependents"
                )));
            }
            Ok(())
        }
        ReviewOrderReason::FollowsDependency { node_id, .. }
        | ReviewOrderReason::CycleBroken { node_id, .. } => {
            if !contains_node(node_id) {
                return Err(invalid(format!(
                    "review analysis {field} order reason names an unknown node"
                )));
            }
            Ok(())
        }
    }
}

struct BoundedJsonWriter {
    bytes: Vec<u8>,
}

impl BoundedJsonWriter {
    fn new() -> Self {
        Self { bytes: Vec::new() }
    }
}

impl Write for BoundedJsonWriter {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        let next_length = self
            .bytes
            .len()
            .checked_add(buffer.len())
            .ok_or_else(|| std::io::Error::other("review analysis JSON length overflowed"))?;
        if next_length > MAX_REVIEW_ANALYSIS_JSON_BYTES {
            return Err(std::io::Error::other("review analysis JSON exceeds the byte limit"));
        }
        self.bytes.extend_from_slice(buffer);
        Ok(buffer.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub struct ReviewAnalysisPageValidator<'a> {
    manifest: &'a ReviewAnalysisManifest,
    next_ordinal: usize,
    expected_files: BTreeSet<&'a str>,
    files: BTreeSet<String>,
    paths: BTreeSet<String>,
    nodes: BTreeMap<ReviewNodeId, ReviewRole>,
    ranking_targets: BTreeSet<ReviewNodeId>,
    incident: BTreeMap<ReviewNodeId, bool>,
    identity_bytes: usize,
}

impl<'a> ReviewAnalysisPageValidator<'a> {
    pub fn new(manifest: &'a ReviewAnalysisManifest) -> Result<Self> {
        validate_id(&manifest.generation, "review analysis generation")?;
        if manifest.schema_version != REVIEW_ANALYSIS_SCHEMA_VERSION
            || manifest.order_rule_version != REVIEW_ORDER_RULE_TABLE_VERSION
        {
            return Err(invalid("review analysis schema or order rule version is unsupported"));
        }
        validate_digest(&manifest.order_rule_digest, "order rule digest")?;
        validate_scope(&manifest.scope)?;
        validate_text(&manifest.intent, MAX_REVIEW_TITLE_BYTES, "intent")?;
        validate_text(&manifest.summary, MAX_REVIEW_EXPLANATION_BYTES, "summary")?;
        if manifest
            .confidence
            .is_some_and(|value| !value.is_finite() || !(0.0..=1.0).contains(&value))
        {
            return Err(invalid("review analysis confidence is invalid"));
        }
        if manifest.stack_ids.is_empty()
            || manifest.file_ids.is_empty()
            || manifest.file_tree_stack_ids.len() != manifest.stack_ids.len()
            || manifest.file_tree_stack_ids.iter().collect::<BTreeSet<_>>()
                != manifest.stack_ids.iter().collect::<BTreeSet<_>>()
        {
            return Err(invalid("review analysis manifest inventory is invalid"));
        }
        if !manifest.stack_summaries.is_empty() {
            let summary_files =
                manifest.stack_summaries.iter().try_fold(0_u64, |total, summary| {
                    total
                        .checked_add(u64::from(summary.file_count))
                        .ok_or_else(|| invalid("review analysis stack file count overflowed"))
                })?;
            if manifest.stack_summaries.len() != manifest.stack_ids.len()
                || summary_files
                    != u64::try_from(manifest.file_ids.len())
                        .map_err(|_| invalid("review analysis file count is unrepresentable"))?
            {
                return Err(invalid("review analysis stack summaries are invalid"));
            }
            for (summary, id) in manifest.stack_summaries.iter().zip(&manifest.stack_ids) {
                validate_text(&summary.title, MAX_REVIEW_TITLE_BYTES, "stack title")?;
                if &summary.id != id || summary.file_count == 0 {
                    return Err(invalid("review analysis stack summaries are invalid"));
                }
            }
        }
        let mut stacks = BTreeSet::new();
        for stack_id in &manifest.stack_ids {
            validate_id(stack_id, "stack id")?;
            if !stacks.insert(stack_id.as_str()) {
                return Err(invalid("review analysis manifest repeats a stack"));
            }
        }
        let mut expected_files = BTreeSet::new();
        for file_id in &manifest.file_ids {
            validate_id(file_id, "file id")?;
            if !expected_files.insert(file_id.as_str()) {
                return Err(invalid("review analysis manifest repeats a file"));
            }
        }
        let identity_bytes = expected_files.iter().try_fold(0usize, |total, file_id| {
            total
                .checked_add(IDENTITY_ENTRY_MEMORY_BYTES)
                .and_then(|total| total.checked_add(file_id.len()))
                .ok_or_else(|| invalid("review analysis identity memory overflowed"))
        })?;
        if identity_bytes > MAX_REVIEW_ANALYSIS_IDENTITY_MEMORY_BYTES {
            return Err(invalid("review analysis identity memory exceeds its limit"));
        }
        Ok(Self {
            manifest,
            next_ordinal: 0,
            expected_files,
            files: BTreeSet::new(),
            paths: BTreeSet::new(),
            nodes: BTreeMap::new(),
            ranking_targets: BTreeSet::new(),
            incident: BTreeMap::new(),
            identity_bytes,
        })
    }

    fn charge_identity(&mut self, bytes: usize) -> Result<()> {
        self.identity_bytes = self
            .identity_bytes
            .checked_add(IDENTITY_ENTRY_MEMORY_BYTES)
            .and_then(|total| total.checked_add(bytes))
            .ok_or_else(|| invalid("review analysis identity memory overflowed"))?;
        if self.identity_bytes > MAX_REVIEW_ANALYSIS_IDENTITY_MEMORY_BYTES {
            return Err(invalid("review analysis identity memory exceeds its limit"));
        }
        Ok(())
    }

    pub fn accept(&mut self, page: &ReviewAnalysisPage) -> Result<()> {
        let ordinal = u32::try_from(self.next_ordinal)
            .map_err(|_| invalid("review analysis page ordinal is unrepresentable"))?;
        let expected_stack = self
            .manifest
            .stack_ids
            .get(self.next_ordinal)
            .ok_or_else(|| invalid("review analysis page inventory is excessive"))?;
        let expected_next =
            if self.next_ordinal + 1 < self.manifest.stack_ids.len() {
                Some(ordinal.checked_add(1).ok_or_else(|| {
                    invalid("review analysis next page ordinal is unrepresentable")
                })?)
            } else {
                None
            };
        if page.generation != self.manifest.generation
            || page.ordinal != ordinal
            || page.next_ordinal != expected_next
            || page.stack.id != *expected_stack
            || page.file_tree.stack_id != page.stack.id
        {
            return Err(invalid("review analysis page order or stack identity is invalid"));
        }
        if let Some(summary) = self.manifest.stack_summaries.get(self.next_ordinal)
            && (summary.title != page.stack.title
                || usize::try_from(summary.file_count)
                    .map_err(|_| invalid("review stack file count is unrepresentable"))?
                    != page.files.len())
        {
            return Err(invalid("review stack page does not match its manifest summary"));
        }
        validate_text(&page.stack.title, MAX_REVIEW_TITLE_BYTES, "stack title")?;
        validate_text(&page.stack.explanation, MAX_REVIEW_EXPLANATION_BYTES, "stack explanation")?;
        if page.stack.file_ids.is_empty()
            || (page.stack.cohesion == ReviewStackCohesion::Unrelated)
                != (page.stack.id == UNRELATED_STACK_ID)
        {
            return Err(invalid("review analysis stack inventory is invalid"));
        }
        if let ReviewStackCohesion::PathAffinity { shared_prefix } = &page.stack.cohesion {
            validate_path_prefix(shared_prefix, "stack cohesion prefix")?;
        }
        let stack_files = page.stack.file_ids.iter().map(String::as_str).collect::<BTreeSet<_>>();
        let page_files = page.files.iter().map(|file| file.id.as_str()).collect::<BTreeSet<_>>();
        if stack_files.len() != page.stack.file_ids.len()
            || page_files.len() != page.files.len()
            || stack_files != page_files
        {
            return Err(invalid("review analysis stack page file inventory is invalid"));
        }
        let mut file_ranks = BTreeSet::new();
        for file in &page.files {
            validate_id(&file.id, "file id")?;
            validate_repository_path(&file.path, "file path")?;
            if let Some(previous_path) = &file.previous_path {
                validate_repository_path(previous_path, "previous file path")?;
            }
            validate_text(&file.explanation, MAX_REVIEW_EXPLANATION_BYTES, "file explanation")?;
            if !self.expected_files.contains(file.id.as_str())
                || !self.files.insert(file.id.clone())
                || !self.paths.insert(file.path.clone())
                || !file_ranks.insert(file.ranking.order_rank)
            {
                return Err(invalid("review analysis stack page repeats or omits a file"));
            }
            self.charge_identity(file.id.len())?;
            self.charge_identity(file.path.len())?;
            ReviewAnalysis::validate_section_tree(file, &self.manifest.scope)?;
            self.accept_ranking(
                ReviewNodeId::File { file_id: file.id.clone() },
                &file.ranking,
                "file ranking",
            )?;
            if let Some(tree) = &file.section_tree {
                let mut section_ranks = BTreeSet::new();
                for section in &tree.sections {
                    if !section_ranks.insert(section.ranking.order_rank) {
                        return Err(invalid("review analysis section repeats an order rank"));
                    }
                    self.accept_ranking(
                        ReviewNodeId::Section {
                            file_id: file.id.clone(),
                            section_id: section.id.clone(),
                        },
                        &section.ranking,
                        "section ranking",
                    )?;
                }
                let section_count = u32::try_from(tree.sections.len())
                    .map_err(|_| invalid("review analysis section count overflowed"))?;
                if section_ranks.iter().copied().ne(0..section_count) {
                    return Err(invalid("review analysis section order ranks are not contiguous"));
                }
            }
        }
        let file_count = u32::try_from(page.stack.file_ids.len())
            .map_err(|_| invalid("review analysis stack file count overflowed"))?;
        if file_ranks.iter().copied().ne(0..file_count) {
            return Err(invalid("review analysis file order ranks are not contiguous"));
        }
        let tree_nodes = page.stack.file_ids.iter().cloned().collect::<BTreeSet<_>>();
        validate_tree(&tree_nodes, &page.file_tree.tree.branches, "file tree")?;
        let mut relation_keys = BTreeSet::new();
        for relation in &page.relations {
            validate_relation_shape(relation)?;
            let source_file = match &relation.from_node_id {
                ReviewNodeId::File { file_id } | ReviewNodeId::Section { file_id, .. } => file_id,
            };
            if !stack_files.contains(source_file.as_str()) {
                return Err(invalid("review analysis relation is outside its stack page"));
            }
            let key = (relation.from_node_id.clone(), relation.to_node_id.clone(), relation.kind);
            if !relation_keys.insert(key) {
                return Err(invalid("review analysis relations are not in canonical order"));
            }
            let role_evidence = relation.kind != ReviewRelationKind::SiblingPath;
            for endpoint in [&relation.from_node_id, &relation.to_node_id] {
                if let Some(incident) = self.incident.get_mut(endpoint) {
                    *incident |= role_evidence;
                } else {
                    self.incident.insert(endpoint.clone(), role_evidence);
                    self.charge_identity(node_identity_bytes(endpoint))?;
                }
            }
        }
        self.next_ordinal += 1;
        Ok(())
    }

    fn accept_ranking(
        &mut self,
        node: ReviewNodeId,
        ranking: &ReviewNodeRanking,
        field: &str,
    ) -> Result<()> {
        validate_ranking(ranking, &|_| true, field)?;
        if let ReviewOrderReason::FollowsDependency { node_id, .. }
        | ReviewOrderReason::CycleBroken { node_id, .. } = &ranking.order_reason
        {
            validate_node_identity(node_id)?;
            if self.ranking_targets.insert(node_id.clone()) {
                self.charge_identity(node_identity_bytes(node_id))?;
            }
        }
        let bytes = node_identity_bytes(&node);
        if self.nodes.insert(node, ranking.role).is_some() {
            return Err(invalid("review analysis repeats a node"));
        }
        self.charge_identity(bytes)?;
        Ok(())
    }

    pub fn finish(self) -> Result<()> {
        if self.next_ordinal != self.manifest.stack_ids.len()
            || self.files.len() != self.expected_files.len()
        {
            return Err(invalid("review analysis page inventory is incomplete"));
        }
        if self
            .ranking_targets
            .iter()
            .chain(self.incident.keys())
            .any(|node| !self.nodes.contains_key(node))
        {
            return Err(invalid("review analysis references an unknown node"));
        }
        for (node, role) in &self.nodes {
            if (*role == ReviewRole::Isolated)
                == self.incident.get(node).is_some_and(|incident| *incident)
            {
                return Err(invalid(
                    "review analysis node role does not match its relation evidence",
                ));
            }
        }
        Ok(())
    }
}

fn validate_relation_shape(relation: &ReviewRelation) -> Result<()> {
    validate_node_identity(&relation.from_node_id)?;
    validate_node_identity(&relation.to_node_id)?;
    if relation.from_node_id == relation.to_node_id {
        return Err(invalid("review analysis relation connects a node to itself"));
    }
    if relation.weight < 1 || relation.weight > MAX_REVIEW_RELATION_WEIGHT {
        return Err(invalid("review analysis relation weight is outside its range"));
    }
    if !relation.kind.admits(&relation.evidence) {
        return Err(invalid("review analysis relation evidence does not match its kind"));
    }
    validate_relation_evidence(&relation.evidence)
}

fn validate_node_identity(node: &ReviewNodeId) -> Result<()> {
    match node {
        ReviewNodeId::File { file_id } => validate_id(file_id, "relation file id"),
        ReviewNodeId::Section { file_id, section_id } => {
            validate_id(file_id, "relation file id")?;
            validate_id(section_id, "relation section id")
        }
    }
}

fn node_identity_bytes(node: &ReviewNodeId) -> usize {
    match node {
        ReviewNodeId::File { file_id } => file_id.len(),
        ReviewNodeId::Section { file_id, section_id } => file_id.len() + section_id.len(),
    }
}

impl ReviewAnalysis {
    pub fn manifest_and_pages(
        &self,
        inventory: &ReviewAnalysisInventory,
        generation: &str,
    ) -> Result<(ReviewAnalysisManifest, Vec<ReviewAnalysisPage>)> {
        let manifest = self.manifest(inventory, generation)?;
        let pages = self.pages(generation).collect::<Result<Vec<_>>>()?;
        Ok((manifest, pages))
    }

    pub fn manifest(
        &self,
        inventory: &ReviewAnalysisInventory,
        generation: &str,
    ) -> Result<ReviewAnalysisManifest> {
        self.validated_against(inventory)?;
        validate_id(generation, "review analysis generation")?;
        Ok(ReviewAnalysisManifest {
            schema_version: self.schema_version.clone(),
            generation: generation.to_owned(),
            scope: self.scope.clone(),
            intent: self.intent.clone(),
            summary: self.summary.clone(),
            confidence: self.confidence,
            order_rule_version: self.order_rule_version,
            order_rule_digest: self.order_rule_digest.clone(),
            relations_truncated: self.relations_truncated,
            stack_ids: self.stacks.iter().map(|stack| stack.id.clone()).collect(),
            stack_summaries: self
                .stacks
                .iter()
                .map(ReviewStack::summary)
                .collect::<Result<Vec<_>>>()?,
            file_ids: self.files.iter().map(|file| file.id.clone()).collect(),
            file_tree_stack_ids: self.file_tree.iter().map(|tree| tree.stack_id.clone()).collect(),
            pending_stack_ids: Vec::new(),
            complete: true,
        })
    }

    pub fn pages<'a>(
        &'a self,
        generation: &'a str,
    ) -> impl Iterator<Item = Result<ReviewAnalysisPage>> + 'a {
        let mut file_stacks = BTreeMap::new();
        let files_by_id =
            self.files.iter().map(|file| (file.id.as_str(), file)).collect::<BTreeMap<_, _>>();
        let trees_by_stack = self
            .file_tree
            .iter()
            .map(|tree| (tree.stack_id.as_str(), tree))
            .collect::<BTreeMap<_, _>>();
        for stack in &self.stacks {
            for file_id in &stack.file_ids {
                file_stacks.insert(file_id.as_str(), stack.id.as_str());
            }
        }
        let mut relations_by_stack: BTreeMap<&str, Vec<&ReviewRelation>> = BTreeMap::new();
        for relation in &self.relations {
            let file_id = match &relation.from_node_id {
                ReviewNodeId::File { file_id } | ReviewNodeId::Section { file_id, .. } => file_id,
            };
            if let Some(stack_id) = file_stacks.get(file_id.as_str()) {
                relations_by_stack.entry(*stack_id).or_default().push(relation);
            }
        }
        self.stacks.iter().enumerate().map(move |(index, stack)| {
            let ordinal = u32::try_from(index)
                .map_err(|_| invalid("review analysis page ordinal is unrepresentable"))?;
            let next_ordinal = if index + 1 < self.stacks.len() {
                Some(ordinal.checked_add(1).ok_or_else(|| {
                    invalid("review analysis next page ordinal is unrepresentable")
                })?)
            } else {
                None
            };
            let files = stack
                .file_ids
                .iter()
                .map(|file_id| {
                    files_by_id
                        .get(file_id.as_str())
                        .map(|file| (**file).clone())
                        .ok_or_else(|| invalid("review analysis stack file is missing"))
                })
                .collect::<Result<Vec<_>>>()?;
            let file_tree = (**trees_by_stack
                .get(stack.id.as_str())
                .ok_or_else(|| invalid("review analysis stack tree is missing"))?)
            .clone();
            let relations = match relations_by_stack.get(stack.id.as_str()) {
                Some(relations) => relations.iter().map(|relation| (**relation).clone()).collect(),
                None => Vec::new(),
            };
            Ok(ReviewAnalysisPage {
                generation: generation.to_owned(),
                ordinal,
                next_ordinal,
                stack: stack.clone(),
                files,
                file_tree,
                relations,
            })
        })
    }

    pub fn from_pages(
        manifest: ReviewAnalysisManifest,
        pages: Vec<ReviewAnalysisPage>,
    ) -> Result<Self> {
        let mut validator = ReviewAnalysisPageValidator::new(&manifest)?;
        let mut stacks = Vec::with_capacity(pages.len());
        let mut files_by_id = BTreeMap::new();
        let mut trees_by_stack = BTreeMap::new();
        let mut relations = Vec::new();
        for page in pages {
            validator.accept(&page)?;
            stacks.push(page.stack);
            for file in page.files {
                files_by_id.insert(file.id.clone(), file);
            }
            trees_by_stack.insert(page.file_tree.stack_id.clone(), page.file_tree);
            relations.extend(page.relations);
        }
        validator.finish()?;
        let mut files = Vec::with_capacity(manifest.file_ids.len());
        for file_id in &manifest.file_ids {
            files.push(
                files_by_id
                    .remove(file_id)
                    .ok_or_else(|| invalid("review analysis manifest file order is invalid"))?,
            );
        }
        let mut file_tree = Vec::with_capacity(manifest.file_tree_stack_ids.len());
        for stack_id in &manifest.file_tree_stack_ids {
            file_tree.push(
                trees_by_stack
                    .remove(stack_id)
                    .ok_or_else(|| invalid("review analysis manifest tree order is invalid"))?,
            );
        }
        relations.sort_by(|left, right| {
            (&left.from_node_id, &left.to_node_id, left.kind).cmp(&(
                &right.from_node_id,
                &right.to_node_id,
                right.kind,
            ))
        });
        Ok(Self {
            schema_version: manifest.schema_version,
            scope: manifest.scope,
            intent: manifest.intent,
            summary: manifest.summary,
            confidence: manifest.confidence,
            stacks,
            files,
            file_tree,
            order_rule_version: manifest.order_rule_version,
            order_rule_digest: manifest.order_rule_digest,
            relations,
            relations_truncated: manifest.relations_truncated,
        })
    }

    pub fn decode_json_slice(input: &[u8]) -> Result<Self> {
        if input.len() > MAX_REVIEW_ANALYSIS_JSON_BYTES {
            return Err(invalid("review analysis JSON exceeds the byte limit"));
        }
        serde_json::from_slice(input)
            .map_err(|error| invalid(format!("review analysis JSON is invalid: {error}")))
    }

    pub fn validated_against(&self, inventory: &ReviewAnalysisInventory) -> Result<&Self> {
        self.validate_header(inventory)?;
        let expected_files = Self::index_inventory(inventory)?;
        let files = self.validate_files(&expected_files)?;
        let nodes = self.collect_ranking_nodes();
        self.validate_rankings(&nodes)?;
        let stacks = self.validate_stacks(&files)?;
        self.validate_stack_trees(&stacks)?;
        Ok(self)
    }

    fn validate_header(&self, inventory: &ReviewAnalysisInventory) -> Result<()> {
        if self.schema_version != REVIEW_ANALYSIS_SCHEMA_VERSION {
            return Err(invalid("review analysis schema version is unsupported"));
        }
        if self.order_rule_version != REVIEW_ORDER_RULE_TABLE_VERSION {
            return Err(invalid("review analysis order rule version is unsupported"));
        }
        validate_digest(&self.order_rule_digest, "order rule digest")?;
        validate_scope(&self.scope)?;
        if self.scope != inventory.scope {
            return Err(invalid("review analysis scope does not match its inventory"));
        }
        if inventory.completeness != ReviewInventoryCompleteness::Complete {
            return Err(invalid("review analysis inventory is incomplete"));
        }
        validate_text(&self.intent, MAX_REVIEW_TITLE_BYTES, "intent")?;
        validate_text(&self.summary, MAX_REVIEW_EXPLANATION_BYTES, "summary")?;
        if self
            .confidence
            .is_some_and(|confidence| !confidence.is_finite() || !(0.0..=1.0).contains(&confidence))
        {
            return Err(invalid("review analysis confidence is invalid"));
        }
        if inventory.files.is_empty() {
            return Err(invalid("review analysis inventory is empty"));
        }

        Ok(())
    }

    fn index_inventory(
        inventory: &ReviewAnalysisInventory,
    ) -> Result<BTreeMap<&str, &ReviewInventoryFile>> {
        let mut expected_files = BTreeMap::new();
        let mut expected_paths = BTreeSet::new();
        for file in &inventory.files {
            validate_id(&file.id, "inventory file id")?;
            validate_repository_path(&file.path, "inventory file path")?;
            if let Some(previous_path) = &file.previous_path {
                validate_repository_path(previous_path, "inventory previous file path")?;
            }
            if expected_files.insert(file.id.as_str(), file).is_some()
                || !expected_paths.insert(file.path.as_str())
            {
                return Err(invalid("review analysis inventory repeats a file"));
            }
        }

        Ok(expected_files)
    }

    fn validate_files<'a>(
        &'a self,
        expected_files: &BTreeMap<&str, &ReviewInventoryFile>,
    ) -> Result<BTreeMap<&'a str, &'a ReviewFile>> {
        if self.files.len() != expected_files.len() {
            return Err(invalid("review analysis does not cover the exact file inventory"));
        }
        let mut files = BTreeMap::new();
        for file in &self.files {
            validate_id(&file.id, "file id")?;
            validate_repository_path(&file.path, "file path")?;
            validate_text(&file.explanation, MAX_REVIEW_EXPLANATION_BYTES, "file explanation")?;
            let expected = expected_files
                .get(file.id.as_str())
                .ok_or_else(|| invalid("review analysis contains a file outside its inventory"))?;
            if file.path != expected.path
                || file.previous_path != expected.previous_path
                || file.line_coverage != expected.line_coverage
            {
                return Err(invalid("review analysis file does not match its inventory"));
            }
            Self::validate_section_tree(file, &self.scope)?;
            if files.insert(file.id.as_str(), file).is_some() {
                return Err(invalid("review analysis repeats a file id"));
            }
        }
        Ok(files)
    }

    fn validate_section_tree(file: &ReviewFile, scope: &ReviewAnalysisScope) -> Result<()> {
        match (&file.line_coverage, &file.section_tree) {
            (ReviewFileLineCoverage::Complete, Some(section_tree))
                if !section_tree.sections.is_empty() =>
            {
                let mut section_ids = BTreeSet::new();
                let mut last_old_line_end = None;
                let mut last_new_line_end = None;
                for section in &section_tree.sections {
                    validate_id(&section.id, "section id")?;
                    if section.content_anchor.len() != DIGEST_HEX_LEN
                        || !section.content_anchor.bytes().all(|byte| byte.is_ascii_hexdigit())
                    {
                        return Err(invalid("review section content anchor is invalid"));
                    }
                    validate_text(&section.title, MAX_REVIEW_TITLE_BYTES, "section title")?;
                    validate_text(
                        &section.explanation,
                        MAX_REVIEW_EXPLANATION_BYTES,
                        "section explanation",
                    )?;
                    if section.changed_line_ranges.is_empty()
                        || !section_ids.insert(section.id.clone())
                    {
                        return Err(invalid("review analysis section inventory is invalid"));
                    }
                    for anchor in &section.changed_line_ranges {
                        validate_anchor(anchor, file, scope)?;
                        let last_line_end = match anchor.side {
                            DiffSide::Old => &mut last_old_line_end,
                            DiffSide::New => &mut last_new_line_end,
                        };
                        if last_line_end
                            .as_ref()
                            .is_some_and(|line_end| anchor.line_start <= *line_end)
                        {
                            return Err(invalid(
                                "review analysis anchors overlap or are out of order",
                            ));
                        }
                        *last_line_end = Some(anchor.line_end);
                    }
                }
                validate_tree(&section_ids, &section_tree.branches, "section tree")?;
            }
            (ReviewFileLineCoverage::Complete, _) => {
                return Err(invalid("complete line coverage requires a section tree"));
            }
            (_, None) => {}
            (_, Some(_)) => {
                return Err(invalid("unavailable line coverage cannot contain sections"));
            }
        }
        Ok(())
    }

    fn collect_ranking_nodes(&self) -> BTreeMap<ReviewNodeId, &ReviewNodeRanking> {
        let mut nodes = BTreeMap::new();
        for file in &self.files {
            nodes.insert(ReviewNodeId::File { file_id: file.id.clone() }, &file.ranking);
            if let Some(section_tree) = &file.section_tree {
                for section in &section_tree.sections {
                    nodes.insert(
                        ReviewNodeId::Section {
                            file_id: file.id.clone(),
                            section_id: section.id.clone(),
                        },
                        &section.ranking,
                    );
                }
            }
        }
        nodes
    }

    fn validate_rankings(&self, nodes: &BTreeMap<ReviewNodeId, &ReviewNodeRanking>) -> Result<()> {
        if self.stacks.is_empty() {
            return Err(invalid("review analysis has no stacks"));
        }
        for file in &self.files {
            validate_ranking(&file.ranking, &|node| nodes.contains_key(node), "file ranking")?;
            let Some(section_tree) = &file.section_tree else {
                continue;
            };
            let mut section_ranks = BTreeSet::new();
            for section in &section_tree.sections {
                validate_ranking(
                    &section.ranking,
                    &|node| nodes.contains_key(node),
                    "section ranking",
                )?;
                if !section_ranks.insert(section.ranking.order_rank) {
                    return Err(invalid("review analysis section repeats an order rank"));
                }
            }
            let section_count = u32::try_from(section_tree.sections.len())
                .map_err(|_| invalid("review analysis section count overflowed"))?;
            if section_ranks.iter().copied().ne(0..section_count) {
                return Err(invalid("review analysis section order ranks are not contiguous"));
            }
        }
        self.validate_relations(nodes)?;

        Ok(())
    }

    fn validate_stacks<'a>(
        &'a self,
        files: &BTreeMap<&str, &ReviewFile>,
    ) -> Result<BTreeMap<&'a str, &'a ReviewStack>> {
        let mut stacks = BTreeMap::new();
        let mut assigned_files = BTreeSet::new();
        for stack in &self.stacks {
            validate_id(&stack.id, "stack id")?;
            validate_text(&stack.title, MAX_REVIEW_TITLE_BYTES, "stack title")?;
            validate_text(&stack.explanation, MAX_REVIEW_EXPLANATION_BYTES, "stack explanation")?;
            if stack.file_ids.is_empty() || stacks.insert(stack.id.as_str(), stack).is_some() {
                return Err(invalid("review analysis stack inventory is invalid"));
            }
            if (stack.cohesion == ReviewStackCohesion::Unrelated)
                != (stack.id == UNRELATED_STACK_ID)
            {
                return Err(invalid(
                    "review analysis unrelated stack marker does not match its stack id",
                ));
            }
            if let ReviewStackCohesion::PathAffinity { shared_prefix } = &stack.cohesion {
                validate_path_prefix(shared_prefix, "stack cohesion prefix")?;
            }
            let mut file_ranks = BTreeSet::new();
            for file_id in &stack.file_ids {
                let Some(file) = files.get(file_id.as_str()) else {
                    return Err(invalid("review analysis file is not assigned exactly once"));
                };
                if !assigned_files.insert(file_id.as_str())
                    || !file_ranks.insert(file.ranking.order_rank)
                {
                    return Err(invalid("review analysis file is not assigned exactly once"));
                }
            }
            let stack_file_count = u32::try_from(stack.file_ids.len())
                .map_err(|_| invalid("review analysis stack file count overflowed"))?;
            if file_ranks.iter().copied().ne(0..stack_file_count) {
                return Err(invalid("review analysis file order ranks are not contiguous"));
            }
        }
        if assigned_files.len() != files.len() {
            return Err(invalid("review analysis file is not assigned exactly once"));
        }
        Ok(stacks)
    }

    fn validate_stack_trees(&self, stacks: &BTreeMap<&str, &ReviewStack>) -> Result<()> {
        if self.file_tree.len() != stacks.len() {
            return Err(invalid("review analysis does not contain one tree per stack"));
        }
        let mut tree_stack_ids = BTreeSet::new();
        for stack_tree in &self.file_tree {
            let stack = stacks
                .get(stack_tree.stack_id.as_str())
                .ok_or_else(|| invalid("review analysis tree references an unknown stack"))?;
            if !tree_stack_ids.insert(stack_tree.stack_id.as_str()) {
                return Err(invalid("review analysis repeats a stack tree"));
            }
            let node_ids = stack.file_ids.iter().cloned().collect::<BTreeSet<_>>();
            if node_ids.len() != stack.file_ids.len() {
                return Err(invalid("review analysis stack repeats a file id"));
            }
            validate_tree(&node_ids, &stack_tree.tree.branches, "file tree")?;
        }
        Ok(())
    }

    fn validate_relations(&self, nodes: &BTreeMap<ReviewNodeId, &ReviewNodeRanking>) -> Result<()> {
        let mut incident = BTreeSet::new();
        let mut previous = None;
        for relation in &self.relations {
            validate_relation_shape(relation)?;
            if !nodes.contains_key(&relation.from_node_id)
                || !nodes.contains_key(&relation.to_node_id)
            {
                return Err(invalid("review analysis relation endpoint is not a known node"));
            }
            let key = (&relation.from_node_id, &relation.to_node_id, relation.kind);
            if previous.is_some_and(|last| last >= key) {
                return Err(invalid("review analysis relations are not in canonical order"));
            }
            previous = Some(key);
            if relation.kind != ReviewRelationKind::SiblingPath {
                incident.insert(&relation.from_node_id);
                incident.insert(&relation.to_node_id);
            }
        }
        for (node_id, ranking) in nodes {
            if (ranking.role == ReviewRole::Isolated) == incident.contains(node_id) {
                return Err(invalid(
                    "review analysis node role does not match its relation evidence",
                ));
            }
        }
        Ok(())
    }

    pub fn to_validated_json(&self, inventory: &ReviewAnalysisInventory) -> Result<String> {
        self.validated_against(inventory)?;
        let mut writer = BoundedJsonWriter::new();
        serde_json::to_writer(&mut writer, self).map_err(|error| {
            invalid(format!(
                "review analysis JSON could not be serialized within its byte limit: {error}"
            ))
        })?;
        String::from_utf8(writer.bytes)
            .map_err(|error| invalid(format!("review analysis JSON is not UTF-8: {error}")))
    }
}

impl InboxRankingSignal {
    fn weight(self) -> i64 {
        match self {
            Self::ReviewRequestedFromMe => 10,
            Self::MentionedMe => 6,
            Self::CiUrgency => 4,
            Self::Draft => -10,
            Self::AgeDays => 1,
            Self::DiffSizeBucket => -1,
            Self::ConfiguredTeammateAuthor => 7,
        }
    }

    fn maximum_raw_value(self) -> i64 {
        match self {
            Self::CiUrgency => 2,
            Self::AgeDays => 14,
            Self::DiffSizeBucket => 10,
            Self::ReviewRequestedFromMe
            | Self::MentionedMe
            | Self::Draft
            | Self::ConfiguredTeammateAuthor => 1,
        }
    }
}

const SIGNALS: [InboxRankingSignal; SIGNAL_COUNT] = [
    InboxRankingSignal::ReviewRequestedFromMe,
    InboxRankingSignal::MentionedMe,
    InboxRankingSignal::CiUrgency,
    InboxRankingSignal::Draft,
    InboxRankingSignal::AgeDays,
    InboxRankingSignal::DiffSizeBucket,
    InboxRankingSignal::ConfiguredTeammateAuthor,
];

pub fn compare_ranked_inbox_rows(left: &RankedInboxRow, right: &RankedInboxRow) -> Ordering {
    right
        .rank_score
        .cmp(&left.rank_score)
        .then_with(|| {
            right
                .row
                .pull_request
                .provider_updated_at
                .cmp(&left.row.pull_request.provider_updated_at)
        })
        .then_with(|| left.row.provider_account_id.cmp(&right.row.provider_account_id))
        .then_with(|| left.row.repository_remote_id.cmp(&right.row.repository_remote_id))
        .then_with(|| {
            left.row
                .pull_request
                .remote_pull_request_id
                .cmp(&right.row.pull_request.remote_pull_request_id)
        })
}

impl InboxRanking {
    pub fn validated(&self) -> Result<&Self> {
        if self.policy_version != INBOX_RANKING_POLICY_VERSION || self.evaluated_at < 0 {
            return Err(invalid("inbox ranking policy metadata is invalid"));
        }
        if self.rows.len() > PR_INBOX_LIST_LIMIT as usize {
            return Err(invalid("inbox ranking row count exceeds its limit"));
        }
        let mut identities = BTreeSet::new();
        for ranked in &self.rows {
            if ranked.score_breakdown.len() != SIGNAL_COUNT {
                return Err(invalid("inbox ranking score breakdown is incomplete"));
            }
            let mut score = 0i64;
            for (component, expected_signal) in ranked.score_breakdown.iter().zip(SIGNALS) {
                if component.signal != expected_signal
                    || component.weight != expected_signal.weight()
                {
                    return Err(invalid("inbox ranking score breakdown is not canonical"));
                }
                let expected_contribution = match component.value {
                    InboxSignalValue::Available { raw_value }
                        if (0..=expected_signal.maximum_raw_value()).contains(&raw_value) =>
                    {
                        raw_value
                            .checked_mul(component.weight)
                            .ok_or_else(|| invalid("inbox ranking score contribution overflowed"))?
                    }
                    InboxSignalValue::Unavailable => 0,
                    InboxSignalValue::Available { .. } => {
                        return Err(invalid("inbox ranking signal value is invalid"));
                    }
                };
                if component.contribution != expected_contribution {
                    return Err(invalid("inbox ranking score contribution is invalid"));
                }
                score = score
                    .checked_add(component.contribution)
                    .ok_or_else(|| invalid("inbox ranking score overflowed"))?;
            }
            if score != ranked.rank_score {
                return Err(invalid("inbox ranking total score is invalid"));
            }
            let identity = (
                ranked.row.provider_account_id.as_str(),
                ranked.row.repository_remote_id.as_str(),
                ranked.row.pull_request.remote_pull_request_id.as_str(),
            );
            if !identities.insert(identity) {
                return Err(invalid("inbox ranking repeats a pull request"));
            }
        }
        if self
            .rows
            .windows(2)
            .any(|rows| compare_ranked_inbox_rows(&rows[0], &rows[1]) == Ordering::Greater)
        {
            return Err(invalid("inbox ranking rows are not in canonical order"));
        }
        Ok(self)
    }
}
