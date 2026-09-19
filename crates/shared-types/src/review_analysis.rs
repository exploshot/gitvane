use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;

use shared_errors::{Error, Result};
use specta::Type;

use crate::{
    provider::ProviderKind, DiffSide, PrInboxAccountStatus, PrInboxRow, ReviewAnchor,
    PR_INBOX_LIST_LIMIT,
};

pub const REVIEW_ANALYSIS_SCHEMA_VERSION: &str = "pr-review-analysis/v1";
pub const INBOX_RANKING_POLICY_VERSION: u32 = 1;
pub const MAX_REVIEW_ANALYSIS_JSON_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_REVIEW_ANALYSIS_FILES: usize = 2_000;
pub const MAX_REVIEW_STACKS: usize = 256;
pub const MAX_REVIEW_SECTIONS: usize = 8_192;
pub const MAX_REVIEW_ANCHORS: usize = 100_000;
pub const MAX_REVIEW_ID_BYTES: usize = 64;
pub const MAX_REVIEW_PATH_BYTES: usize = 4_096;
pub const MAX_REVIEW_TITLE_BYTES: usize = 4_096;
pub const MAX_REVIEW_EXPLANATION_BYTES: usize = 8_192;
pub const MAX_REVIEW_ANCHOR_SPAN_LINES: u32 = 512;

const OID_SHA1_HEX_LEN: usize = 40;
const OID_SHA256_HEX_LEN: usize = 64;
const DIGEST_HEX_LEN: usize = 64;
const SIGNAL_COUNT: usize = 7;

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
    FileLimit,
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
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewStack {
    pub id: String,
    pub title: String,
    pub explanation: String,
    pub file_ids: Vec<String>,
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
    pub title: String,
    pub review_priority: ReviewPriority,
    pub change_kind: ReviewChangeKind,
    pub explanation: String,
    pub changed_line_ranges: Vec<ReviewAnchor>,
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

fn validate_text(value: &str, maximum: usize, field: &str) -> Result<()> {
    if value.is_empty() || value.len() > maximum || value.chars().any(char::is_control) {
        return Err(invalid(format!("review analysis {field} is invalid")));
    }
    Ok(())
}

fn validate_repository_path(value: &str, field: &str) -> Result<()> {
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

fn validate_id(value: &str, field: &str) -> Result<()> {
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

fn validate_oid(value: &str, field: &str) -> Result<()> {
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
    for node_id in node_ids {
        let mut cursor = node_id.as_str();
        let mut seen = BTreeSet::new();
        while let Some(parent_id) = parent_by_child.get(cursor) {
            if !seen.insert(cursor) {
                return Err(invalid(format!("review analysis {field} contains a cycle")));
            }
            cursor = parent_id;
        }
        if cursor != roots[0].as_str() {
            return Err(invalid(format!("review analysis {field} is disconnected")));
        }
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

impl ReviewAnalysis {
    pub fn decode_json_slice(input: &[u8]) -> Result<Self> {
        if input.len() > MAX_REVIEW_ANALYSIS_JSON_BYTES {
            return Err(invalid("review analysis JSON exceeds the byte limit"));
        }
        serde_json::from_slice(input)
            .map_err(|error| invalid(format!("review analysis JSON is invalid: {error}")))
    }

    pub fn validated_against(&self, inventory: &ReviewAnalysisInventory) -> Result<&Self> {
        if self.schema_version != REVIEW_ANALYSIS_SCHEMA_VERSION {
            return Err(invalid("review analysis schema version is unsupported"));
        }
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
        if inventory.files.is_empty() || inventory.files.len() > MAX_REVIEW_ANALYSIS_FILES {
            return Err(invalid("review analysis inventory file count is invalid"));
        }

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
        if self.files.len() != expected_files.len() {
            return Err(invalid("review analysis does not cover the exact file inventory"));
        }

        let mut files = BTreeMap::new();
        let mut section_count = 0usize;
        let mut anchor_count = 0usize;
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
            match (&file.line_coverage, &file.section_tree) {
                (ReviewFileLineCoverage::Complete, Some(section_tree))
                    if !section_tree.sections.is_empty() =>
                {
                    let mut section_ids = BTreeSet::new();
                    let mut last_old_line_end = None;
                    let mut last_new_line_end = None;
                    for section in &section_tree.sections {
                        validate_id(&section.id, "section id")?;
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
                            validate_anchor(anchor, file, &self.scope)?;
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
                        anchor_count = anchor_count
                            .checked_add(section.changed_line_ranges.len())
                            .ok_or_else(|| invalid("review analysis anchor count overflowed"))?;
                    }
                    validate_tree(&section_ids, &section_tree.branches, "section tree")?;
                    section_count = section_count
                        .checked_add(section_tree.sections.len())
                        .ok_or_else(|| invalid("review analysis section count overflowed"))?;
                }
                (ReviewFileLineCoverage::Complete, _) => {
                    return Err(invalid("complete line coverage requires a section tree"));
                }
                (_, None) => {}
                (_, Some(_)) => {
                    return Err(invalid("unavailable line coverage cannot contain sections"));
                }
            }
            if files.insert(file.id.as_str(), file).is_some() {
                return Err(invalid("review analysis repeats a file id"));
            }
        }
        if section_count > MAX_REVIEW_SECTIONS || anchor_count > MAX_REVIEW_ANCHORS {
            return Err(invalid("review analysis section or anchor count exceeds its limit"));
        }

        if self.stacks.is_empty() || self.stacks.len() > MAX_REVIEW_STACKS {
            return Err(invalid("review analysis stack count is invalid"));
        }
        let mut stacks = BTreeMap::new();
        let mut assigned_files = BTreeSet::new();
        for stack in &self.stacks {
            validate_id(&stack.id, "stack id")?;
            validate_text(&stack.title, MAX_REVIEW_TITLE_BYTES, "stack title")?;
            validate_text(&stack.explanation, MAX_REVIEW_EXPLANATION_BYTES, "stack explanation")?;
            if stack.file_ids.is_empty() || stacks.insert(stack.id.as_str(), stack).is_some() {
                return Err(invalid("review analysis stack inventory is invalid"));
            }
            for file_id in &stack.file_ids {
                if !files.contains_key(file_id.as_str()) || !assigned_files.insert(file_id.as_str())
                {
                    return Err(invalid("review analysis file is not assigned exactly once"));
                }
            }
        }
        if assigned_files.len() != files.len() {
            return Err(invalid("review analysis file is not assigned exactly once"));
        }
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
        Ok(self)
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

fn compare_ranked_rows(left: &RankedInboxRow, right: &RankedInboxRow) -> Ordering {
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
            .any(|rows| compare_ranked_rows(&rows[0], &rows[1]) == Ordering::Greater)
        {
            return Err(invalid("inbox ranking rows are not in canonical order"));
        }
        Ok(self)
    }
}
