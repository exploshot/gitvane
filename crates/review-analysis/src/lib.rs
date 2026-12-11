use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

mod graph;
mod hunk_walk;
mod ordering;
mod patch_header;
mod phase;
mod reconciliation;
mod stacks;
mod titles;
mod tokens;
pub use hunk_walk::{HunkWalk, WALK_EDGE_CAP, WalkEdge, WalkStack, WalkUnit, derive_hunk_walk};
pub use patch_header::parse_hunk_header;
pub use reconciliation::{
    ProviderPatchCoverage, ProviderReviewCandidateSource, ProviderReviewCapture,
    ProviderReviewFence, ProviderReviewFile, ProviderReviewFileStatus, ReconciledReviewCapture,
    ReviewInventoryDiscrepancy, ReviewInventorySource, ReviewReconciliationProof,
    reconcile_review_capture,
};

use git_engine::{
    AnchorRequest, ReviewDiffEofMarkerEvidence, ReviewDiffFileEvidence, RevisionBlobReader,
    RevisionBlobSource, RevisionText, build_anchor, exact_tree_to_tree_review_evidence,
};

use crate::graph::{FileFacts, RelationGraph, SectionFacts};
use crate::ordering::{
    OrderedNode, kind_order, order_group, priority_for, ranking_for, score_node,
};
use crate::phase::{PhaseTimer, PhaseTotal};
use crate::tokens::{LanguageFamily, language_family, rust_module_scopes, tokenize_hunk};
use shared_errors::{Error, Result, ReviewOrderRuleSource};
use shared_types::account_registry::MAX_ACCOUNTS;
use shared_types::pull_request_inbox::PrInboxStaleReason;
use shared_types::{
    DiffFile, DiffFileStatus, DiffHunk, DiffLineOrigin, DiffSide, INBOX_RANKING_POLICY_VERSION,
    InboxRanking, InboxRankingSignal, InboxScoreComponent, InboxSignalValue,
    MAX_REVIEW_ANCHOR_SPAN_LINES, PR_INBOX_LIST_LIMIT, PrInboxAccountState, PrInboxAccountStatus,
    PrInboxRow, PrTeamMembershipStatus, REVIEW_ANALYSIS_SCHEMA_VERSION,
    REVIEW_ORDER_RULE_TABLE_VERSION, RankedInboxRow, ReviewAnalysis, ReviewAnalysisInventory,
    ReviewAnalysisPage, ReviewAnalysisScope, ReviewAnchor, ReviewBranch, ReviewChangeKind,
    ReviewDensity, ReviewFile, ReviewFileLineCoverage, ReviewNodeId, ReviewOrderRuleTable,
    ReviewPriority, ReviewScoreComponent, ReviewSection, ReviewSectionTree, ReviewStack,
    ReviewStackCohesion, ReviewStackTree, ReviewTree, UNRELATED_STACK_ID, UNRELATED_STACK_TITLE,
    compare_ranked_inbox_rows,
};

const FIRST_PUBLICATION_BATCH: usize = 1;
const MAX_PUBLICATION_BATCH: usize = 128;
const SECONDS_PER_DAY: i64 = 86_400;
const MAX_AGE_DAYS: i64 = 14;
const DIFF_BUCKET_LINES: u64 = 250;
const MAX_DIFF_BUCKET: i64 = 10;
const BASE_REVISION_SIDE: &str = "base";
const HEAD_REVISION_SIDE: &str = "head";
const ANCHOR_PATH_UNAVAILABLE: &str = "review anchor path is unavailable";
const ANCHOR_REVISION_UNAVAILABLE: &str = "review anchor revision is unavailable";
const SETUP_PHASE: &str = "analyze-setup";
const AUTHORITATIVE_DIFF_PHASE: &str = "analyze-authoritative-diff";
const FILE_BUILD_PHASE: &str = "analyze-file-build";
const RELATION_GRAPH_PHASE: &str = "analyze-relation-graph";
const STACK_GROUPING_PHASE: &str = "analyze-stack-grouping";
const NODE_ORDERING_PHASE: &str = "analyze-node-ordering";
const STACK_ORDERING_PHASE: &str = "analyze-stack-ordering";
const PAGE_MATERIALIZATION_PHASE: &str = "analyze-page-materialization";
const PUBLICATION_PHASE: &str = "analyze-publication";
const ANALYSIS_VALIDATION_PHASE: &str = "analyze-validation";
const HOTSPOT_UNAVAILABLE_SUMMARY: &str = "Hotspot history unavailable:";
const STACK_ID_PREFIX: &str = "stack";
const SECTION_ID_PREFIX: &str = "section";
const SECTION_ID_HEX_BYTES: usize = 24;
const SECTION_ID_OCCURRENCE_SEPARATOR: &str = "-";
const PYTHON_EXTENSIONS: [&str; 3] = [".py", ".pyi", ".pyw"];
const ID_DIGITS: usize = 4;
const FIRST_ORDER_RANK: u32 = 0;
const MAX_BUCKET_STATUSES_PER_ACCOUNT: usize = 2;
pub const MAX_INBOX_ACCOUNT_STATUSES: usize = MAX_ACCOUNTS * MAX_BUCKET_STATUSES_PER_ACCOUNT;
pub const MAX_INBOX_ACCOUNT_STATUS_BYTES: usize = 256 * 1024;
pub const MAX_INBOX_ROW_BYTES: usize = 1024 * 1024;
pub const MAX_INBOX_LABELS_PER_ROW: usize = 256;
pub const MAX_INBOX_LABEL_ALLOCATION_BYTES: usize = 512 * 1024;
pub const MAX_REVIEW_ANALYSIS_INVENTORY_FILES: usize = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnchorVerification {
    Rebuild,
    Trusted,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewDensityProjection {
    pub visible_nodes: Vec<ReviewNodeId>,
    pub expanded_nodes: Vec<ReviewNodeId>,
    pub folded_nodes: Vec<ReviewNodeId>,
    pub folded_group_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxCiUrgency {
    SuccessOrUnknown,
    Pending,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxRankingInput {
    pub row: PrInboxRow,
    pub review_requested_from_me: Option<bool>,
    pub mentioned_me: Option<bool>,
    pub ci_urgency: Option<InboxCiUrgency>,
    pub additions: Option<u32>,
    pub deletions: Option<u32>,
    pub configured_teammate_author: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InboxRankingWeights {
    pub review_requested_from_me: i64,
    pub mentioned_me: i64,
    pub ci_urgency: i64,
    pub draft: i64,
    pub age_days: i64,
    pub diff_size_bucket: i64,
    pub configured_teammate_author: i64,
}

impl Default for InboxRankingWeights {
    fn default() -> Self {
        Self {
            review_requested_from_me: 10,
            mentioned_me: 6,
            ci_urgency: 4,
            draft: -10,
            age_days: 1,
            diff_size_bucket: -1,
            configured_teammate_author: 7,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxRankingContext {
    pub evaluated_at: i64,
    pub weights: InboxRankingWeights,
    pub accounts: Vec<PrInboxAccountStatus>,
    pub truncated: bool,
}

fn invalid(reason: impl Into<String>) -> Error {
    Error::Validation { reason: reason.into() }
}

fn charge_account_status_bytes(remaining: &mut usize, value: &str) -> Result<()> {
    *remaining = remaining
        .checked_sub(value.len())
        .ok_or_else(|| invalid("inbox account statuses exceed their byte limit"))?;
    Ok(())
}

fn validate_account_status_allocation(accounts: &[PrInboxAccountStatus]) -> Result<()> {
    if accounts.len() > MAX_INBOX_ACCOUNT_STATUSES {
        return Err(invalid("inbox account status count exceeds its limit"));
    }
    let mut remaining = MAX_INBOX_ACCOUNT_STATUS_BYTES;
    for account in accounts {
        charge_account_status_bytes(&mut remaining, &account.connection_id)?;
        if let Some(id) = &account.provider_account_id {
            charge_account_status_bytes(&mut remaining, id)?;
        }
        if let PrInboxAccountState::Failed { reason: PrInboxStaleReason::Provider(failure) } =
            &account.state
        {
            charge_account_status_bytes(&mut remaining, &failure.code)?;
            charge_account_status_bytes(&mut remaining, &failure.message)?;
        }
        if let Some(PrTeamMembershipStatus::RefreshFailed { detail }) = &account.team_membership {
            charge_account_status_bytes(&mut remaining, detail)?;
        }
    }
    Ok(())
}

fn charge_inbox_row_bytes(remaining: &mut usize, value: &str) -> Result<()> {
    *remaining = remaining
        .checked_sub(value.len())
        .ok_or_else(|| invalid("inbox rows exceed their byte limit"))?;
    Ok(())
}

fn charge_inbox_label_allocation(remaining: &mut usize, labels: &[String]) -> Result<()> {
    if labels.len() > MAX_INBOX_LABELS_PER_ROW {
        return Err(invalid("inbox row label count exceeds its limit"));
    }
    let vector_bytes = labels
        .len()
        .checked_mul(std::mem::size_of::<String>())
        .ok_or_else(|| invalid("inbox row label allocation exceeds its limit"))?;
    *remaining = remaining
        .checked_sub(vector_bytes)
        .ok_or_else(|| invalid("inbox row label allocation exceeds its limit"))?;
    for label in labels {
        *remaining = remaining
            .checked_sub(label.len())
            .ok_or_else(|| invalid("inbox row label allocation exceeds its limit"))?;
    }
    Ok(())
}

fn validate_inbox_row_allocation(inputs: &[InboxRankingInput]) -> Result<()> {
    let mut remaining = MAX_INBOX_ROW_BYTES;
    let mut label_allocation_remaining = MAX_INBOX_LABEL_ALLOCATION_BYTES;
    for input in inputs {
        let row = &input.row;
        let pull_request = &row.pull_request;
        for value in [
            pull_request.id.as_str(),
            pull_request.provider_repository_id.as_str(),
            pull_request.remote_pull_request_id.as_str(),
            pull_request.title.as_str(),
            pull_request.head_oid.as_str(),
            row.connection_id.as_str(),
            row.provider_account_id.as_str(),
            row.provider_host.as_str(),
            row.repository_remote_id.as_str(),
            row.repository_full_path.as_str(),
        ] {
            charge_inbox_row_bytes(&mut remaining, value)?;
        }
        if let Some(value) = &row.ci_status {
            charge_inbox_row_bytes(&mut remaining, value)?;
        }
        if let Some(value) = &pull_request.base_oid {
            charge_inbox_row_bytes(&mut remaining, value)?;
        }
        if let Some(value) = &pull_request.author {
            charge_inbox_row_bytes(&mut remaining, value)?;
        }
        if let Some(labels) = &pull_request.labels {
            charge_inbox_label_allocation(&mut label_allocation_remaining, labels)?;
            for label in labels {
                charge_inbox_row_bytes(&mut remaining, label)?;
            }
        }
    }
    Ok(())
}

struct AuthoritativeDiffFile {
    compatible: Option<DiffFile>,
    _eof_markers: Vec<ReviewDiffEofMarkerEvidence>,
}

fn evidence_path(path: Option<&Vec<u8>>) -> Result<&str> {
    let path = path.ok_or_else(|| invalid("exact review diff path is unavailable"))?;
    std::str::from_utf8(path).map_err(|_| invalid("exact review diff path is not UTF-8"))
}

fn evidence_current_path(file: &ReviewDiffFileEvidence) -> Result<&str> {
    match file.status {
        DiffFileStatus::Deleted => evidence_path(file.old_path.as_ref()),
        _ => match file.new_path.as_ref() {
            Some(path) => evidence_path(Some(path)),
            None => evidence_path(file.old_path.as_ref()),
        },
    }
}

fn evidence_previous_path(file: &ReviewDiffFileEvidence) -> Result<Option<String>> {
    match (&file.old_path, &file.new_path) {
        (Some(old_path), Some(new_path)) if old_path != new_path => {
            Ok(Some(evidence_path(Some(old_path))?.to_string()))
        }
        _ => Ok(None),
    }
}

fn current_path(file: &DiffFile) -> Result<&str> {
    match file.status {
        DiffFileStatus::Deleted => file.old_path.as_deref(),
        _ => file.new_path.as_deref().or(file.old_path.as_deref()),
    }
    .ok_or_else(|| invalid("review diff file has no repository path"))
}

fn validate_inventory_fence(inventory: &ReviewAnalysisInventory) -> Result<()> {
    if inventory.completeness != shared_types::ReviewInventoryCompleteness::Complete {
        return Err(invalid("review analysis inventory is truncated"));
    }
    if inventory.files.is_empty() {
        return Err(invalid("review analysis inventory is empty"));
    }
    if inventory.files.len() > MAX_REVIEW_ANALYSIS_INVENTORY_FILES {
        return Err(Error::ReviewAnalysisInventoryLimitExceeded {
            actual: inventory.files.len(),
            maximum: MAX_REVIEW_ANALYSIS_INVENTORY_FILES,
        });
    }
    Ok(())
}

fn local_review_evidence(
    repo_path: &str,
    inventory: &ReviewAnalysisInventory,
) -> Result<Vec<ReviewDiffFileEvidence>> {
    validate_inventory_fence(inventory)?;
    exact_tree_to_tree_review_evidence(
        repo_path,
        &inventory.scope.base_oid,
        &inventory.scope.head_oid,
    )
}

fn authoritative_diff(
    inventory: &ReviewAnalysisInventory,
    diff: Vec<ReviewDiffFileEvidence>,
) -> Result<BTreeMap<String, AuthoritativeDiffFile>> {
    if diff.len() != inventory.files.len() {
        return Err(invalid("review analysis inventory does not match the complete diff"));
    }
    let expected =
        inventory.files.iter().map(|file| (file.path.as_str(), file)).collect::<BTreeMap<_, _>>();
    if expected.len() != inventory.files.len() {
        return Err(invalid("review analysis inventory repeats a path"));
    }
    let mut files = BTreeMap::new();
    for file in diff {
        let path = evidence_current_path(&file)?.to_string();
        let inventory_file = expected
            .get(path.as_str())
            .ok_or_else(|| invalid("review analysis inventory omits a changed file"))?;
        let previous_path = evidence_previous_path(&file)?;
        if inventory_file.previous_path.as_ref() != previous_path.as_ref() {
            return Err(invalid("review analysis inventory path mapping is invalid"));
        }
        if !reconciliation::local_line_coverage_supports(inventory_file.line_coverage, &file) {
            return Err(invalid("review analysis inventory coverage contradicts the local diff"));
        }
        let (compatible, eof_markers) = match inventory_file.line_coverage {
            ReviewFileLineCoverage::Complete => {
                let projection = file.compatible_review_diff_file()?;
                (Some(projection.file), projection.eof_markers)
            }
            ReviewFileLineCoverage::NoTextualChanges { .. }
            | ReviewFileLineCoverage::Unavailable { .. } => (None, Vec::new()),
        };
        if files
            .insert(path, AuthoritativeDiffFile { compatible, _eof_markers: eof_markers })
            .is_some()
        {
            return Err(invalid("review analysis inventory path mapping is invalid"));
        }
    }
    Ok(files)
}

fn path_kind(path: &str) -> Option<ReviewChangeKind> {
    let lower = path.to_ascii_lowercase();
    let name = lower.rsplit('/').next().map(str::to_string);
    if lower.contains("/generated/")
        || lower.starts_with("generated/")
        || lower.contains(".generated.")
        || lower.ends_with(".gen.rs")
        || lower.ends_with(".gen.ts")
    {
        return Some(ReviewChangeKind::Generated);
    }
    if lower.contains("/__snapshots__/") || lower.ends_with(".snap") {
        return Some(ReviewChangeKind::Snapshot);
    }
    if lower.contains(".stories.") || lower.contains("/storybook/") {
        return Some(ReviewChangeKind::Storybook);
    }
    if lower.contains("/tests/")
        || lower.starts_with("tests/")
        || lower.contains("/__tests__/")
        || lower.contains(".test.")
        || lower.contains(".spec.")
    {
        return Some(ReviewChangeKind::Test);
    }
    if name.as_deref().is_some_and(|value| {
        matches!(
            value,
            "cargo.toml"
                | "cargo.lock"
                | "package.json"
                | "package-lock.json"
                | "pnpm-lock.yaml"
                | "yarn.lock"
                | "go.mod"
                | "go.sum"
                | "requirements.txt"
                | "poetry.lock"
        )
    }) {
        return Some(ReviewChangeKind::Dependency);
    }
    if lower.starts_with("docs/")
        || lower.contains("/docs/")
        || lower.ends_with(".md")
        || lower.ends_with(".mdx")
        || lower.ends_with(".rst")
    {
        return Some(ReviewChangeKind::Docs);
    }
    if name.as_deref().is_some_and(|value| {
        value.starts_with('.')
            || value.ends_with("rc")
            || value.contains("config.")
            || matches!(value, "makefile" | "dockerfile" | "justfile")
    }) || lower.starts_with(".github/")
        || lower.ends_with(".toml")
        || lower.ends_with(".yaml")
        || lower.ends_with(".yml")
    {
        return Some(ReviewChangeKind::Config);
    }
    if lower.ends_with(".d.ts")
        || lower.contains("/types/")
        || lower.starts_with("types/")
        || lower.ends_with(".graphql")
        || lower.ends_with(".proto")
    {
        return Some(ReviewChangeKind::Type);
    }
    None
}

fn stylesheet_path(path: &str) -> bool {
    [".css", ".scss", ".sass", ".less"]
        .iter()
        .any(|extension| path.to_ascii_lowercase().ends_with(extension))
}

fn indentation_sensitive_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    PYTHON_EXTENSIONS.iter().any(|extension| lower.ends_with(extension))
}

fn import_line(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with("import ")
        || trimmed.starts_with("export ")
        || trimmed.starts_with("use ")
        || trimmed.starts_with("pub use ")
        || trimmed.starts_with("require(")
        || trimmed.starts_with("#include ")
        || trimmed.starts_with("from ")
}

fn compact_line(line: &str) -> (Vec<char>, BTreeSet<usize>) {
    let mut characters = Vec::new();
    let mut whitespace_boundaries = BTreeSet::new();
    for character in line.chars() {
        if character.is_whitespace() {
            whitespace_boundaries.insert(characters.len());
        } else {
            characters.push(character);
        }
    }
    (characters, whitespace_boundaries)
}

fn token_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '_' | '$')
}

fn literal_character(character: char) -> bool {
    matches!(character, '\'' | '"' | '`')
}

fn safe_whitespace_boundary(characters: &[char], boundary: usize) -> bool {
    let Some(before) = boundary.checked_sub(1).and_then(|index| characters.get(index)) else {
        return true;
    };
    let Some(after) = characters.get(boundary) else {
        return true;
    };
    if token_character(*before) && token_character(*after) {
        return false;
    }
    if !token_character(*before) && !token_character(*after) {
        return false;
    }
    !((*before).is_ascii_digit() && *after == '.' || *before == '.' && (*after).is_ascii_digit())
}

fn formatting_line(old: &str, new: &str) -> bool {
    if old.chars().any(literal_character) || new.chars().any(literal_character) {
        return false;
    }
    let (old_characters, old_boundaries) = compact_line(old);
    let (new_characters, new_boundaries) = compact_line(new);
    if old_characters != new_characters {
        return false;
    }
    old_boundaries
        .symmetric_difference(&new_boundaries)
        .all(|boundary| safe_whitespace_boundary(&old_characters, *boundary))
}

fn blank_change_inside_multiline_string(
    hunk: &DiffHunk,
    old_states: Option<&tokens::CommentLineStates>,
    new_states: Option<&tokens::CommentLineStates>,
) -> bool {
    hunk.lines.iter().any(|line| {
        line.content.trim().is_empty()
            && match line.origin {
                DiffLineOrigin::Deletion => {
                    old_states.zip(line.old_lineno).is_some_and(|(states, line_number)| {
                        states.is_multiline_string_line(line_number)
                    })
                }
                DiffLineOrigin::Addition => {
                    new_states.zip(line.new_lineno).is_some_and(|(states, line_number)| {
                        states.is_multiline_string_line(line_number)
                    })
                }
                DiffLineOrigin::Context => false,
            }
    })
}

fn formatting_hunk(hunk: &DiffHunk, indentation_sensitive: bool) -> bool {
    let old_lines = hunk
        .lines
        .iter()
        .filter(|line| line.origin == DiffLineOrigin::Deletion)
        .map(|line| line.content.as_str())
        .filter(|line| !line.trim().is_empty())
        .collect::<Vec<_>>();
    let new_lines = hunk
        .lines
        .iter()
        .filter(|line| line.origin == DiffLineOrigin::Addition)
        .map(|line| line.content.as_str())
        .filter(|line| !line.trim().is_empty())
        .collect::<Vec<_>>();
    old_lines.len() == new_lines.len()
        && old_lines.iter().zip(new_lines).all(|(old, new)| {
            let old_indent = old.chars().take_while(|character| character.is_whitespace());
            let new_indent = new.chars().take_while(|character| character.is_whitespace());
            (!indentation_sensitive || old_indent.eq(new_indent)) && formatting_line(old, new)
        })
}

fn classify_hunk(
    path: &str,
    path_classification: Option<ReviewChangeKind>,
    stylesheet: bool,
    hunk: &DiffHunk,
    old_comment_states: Option<&tokens::CommentLineStates>,
    new_comment_states: Option<&tokens::CommentLineStates>,
) -> ReviewChangeKind {
    if let Some(kind) = path_classification {
        return kind;
    }
    let blank_inside_multiline_string =
        blank_change_inside_multiline_string(hunk, old_comment_states, new_comment_states);
    let mut has_changed = false;
    let mut any_import = false;
    let mut all_import_or_blank = true;
    for line in hunk.lines.iter().filter(|line| line.origin != DiffLineOrigin::Context) {
        has_changed = true;
        let content = line.content.as_str();
        let is_import = import_line(content);
        any_import = any_import || is_import;
        all_import_or_blank = all_import_or_blank && (content.trim().is_empty() || is_import);
    }
    if any_import && all_import_or_blank && !blank_inside_multiline_string {
        return ReviewChangeKind::Imports;
    }
    if has_changed
        && !stylesheet
        && !blank_inside_multiline_string
        && formatting_hunk(hunk, indentation_sensitive_path(path))
    {
        return ReviewChangeKind::Formatting;
    }
    ReviewChangeKind::Runtime
}

fn source_text(
    reader: &RevisionBlobReader<'_>,
    path: &str,
    side: &'static str,
) -> Result<RevisionText> {
    let text = reader
        .read_blob_text(path)?
        .ok_or_else(|| invalid(format!("review analysis {side} revision text is unavailable")))?;
    RevisionText::from_text(&text)
}

struct FileRevisions<'file, 'source> {
    base_reader: &'file RevisionBlobReader<'source>,
    head_reader: &'file RevisionBlobReader<'source>,
    old_path: Option<&'file str>,
    new_path: Option<&'file str>,
    old_revision: Option<RevisionText>,
    new_revision: Option<RevisionText>,
}

impl<'file, 'source> FileRevisions<'file, 'source> {
    fn for_file(
        base_reader: &'file RevisionBlobReader<'source>,
        head_reader: &'file RevisionBlobReader<'source>,
        file: &'file DiffFile,
    ) -> Self {
        Self {
            base_reader,
            head_reader,
            old_path: file.old_path.as_deref().or(file.new_path.as_deref()),
            new_path: file.new_path.as_deref().or(file.old_path.as_deref()),
            old_revision: None,
            new_revision: None,
        }
    }

    fn path(&self, side: DiffSide) -> Option<&'file str> {
        match side {
            DiffSide::Old => self.old_path,
            DiffSide::New => self.new_path,
        }
    }

    fn revision(&mut self, side: DiffSide) -> Result<&RevisionText> {
        let path = self.path(side).ok_or_else(|| invalid(ANCHOR_PATH_UNAVAILABLE))?;
        let (reader, label, slot) = match side {
            DiffSide::Old => (self.base_reader, BASE_REVISION_SIDE, &mut self.old_revision),
            DiffSide::New => (self.head_reader, HEAD_REVISION_SIDE, &mut self.new_revision),
        };
        if slot.is_none() {
            *slot = Some(source_text(reader, path, label)?);
        }
        slot.as_ref().ok_or_else(|| invalid(ANCHOR_REVISION_UNAVAILABLE))
    }
}

fn ranges_for_hunk(
    revisions: &mut FileRevisions<'_, '_>,
    scope: &ReviewAnalysisScope,
    file: &DiffFile,
    hunk: &DiffHunk,
) -> Result<Vec<shared_types::ReviewAnchor>> {
    let path = current_path(file)?;
    let mut anchors = Vec::new();
    for side in [DiffSide::Old, DiffSide::New] {
        let mut numbers = hunk
            .lines
            .iter()
            .filter_map(|line| match side {
                DiffSide::Old if line.origin == DiffLineOrigin::Deletion => line.old_lineno,
                DiffSide::New if line.origin == DiffLineOrigin::Addition => line.new_lineno,
                _ => None,
            })
            .collect::<Vec<_>>();
        if numbers.is_empty() {
            continue;
        }
        numbers.sort_unstable();
        let anchor_path = revisions.path(side).ok_or_else(|| invalid(ANCHOR_PATH_UNAVAILABLE))?;
        let revision = revisions.revision(side)?;
        let mut start = None;
        let mut end = 0u32;
        for number in numbers {
            let contiguous = end.checked_add(1) == Some(number);
            let span_full =
                start.is_some_and(|first| number - first >= MAX_REVIEW_ANCHOR_SPAN_LINES);
            if start.is_some() && (!contiguous || span_full) {
                anchors.push(build_anchor(
                    &AnchorRequest {
                        file_path: anchor_path,
                        side,
                        line_start: start
                            .ok_or_else(|| invalid("review anchor range is unavailable"))?,
                        line_end: end,
                        base_oid: &scope.base_oid,
                        head_oid: &scope.head_oid,
                    },
                    revision,
                )?);
                start = None;
            }
            if start.is_none() {
                start = Some(number);
            }
            end = number;
        }
        if let Some(line_start) = start {
            anchors.push(build_anchor(
                &AnchorRequest {
                    file_path: anchor_path,
                    side,
                    line_start,
                    line_end: end,
                    base_oid: &scope.base_oid,
                    head_oid: &scope.head_oid,
                },
                revision,
            )?);
        }
    }
    if anchors.is_empty() {
        return Err(invalid(format!("review hunk for {path} has no changed lines")));
    }
    Ok(anchors)
}

struct FileDraft {
    previous_path: Option<String>,
    line_coverage: ReviewFileLineCoverage,
    section_anchors: Vec<Vec<ReviewAnchor>>,
    facts: FileFacts,
}

fn file_change_kind(
    path_classification: Option<ReviewChangeKind>,
    sections: &[SectionFacts],
) -> ReviewChangeKind {
    if let Some(kind) =
        sections.iter().map(|section| section.change_kind).min_by_key(|kind| kind_order(*kind))
    {
        return kind;
    }
    match path_classification {
        Some(kind) => kind,
        None => ReviewChangeKind::Runtime,
    }
}

fn section_fingerprints(path: &str, hunk: &DiffHunk) -> (String, String) {
    let mut identity = Sha256::new();
    identity.update(path.as_bytes());
    identity.update([0]);
    if let Some(symbol) = tokens::function_context(&hunk.header) {
        identity.update(symbol.as_bytes());
    }
    identity.update([0]);
    for line in hunk.lines.iter().filter(|line| line.origin == DiffLineOrigin::Context) {
        identity.update(&line.raw_content);
        identity.update([0]);
    }
    let identity = identity.finalize();
    let id = format!(
        "{SECTION_ID_PREFIX}-{}",
        identity[..SECTION_ID_HEX_BYTES]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );
    let mut content = Sha256::new();
    for line in &hunk.lines {
        let origin = match line.origin {
            DiffLineOrigin::Addition => b'+',
            DiffLineOrigin::Deletion => b'-',
            DiffLineOrigin::Context => continue,
        };
        content.update([origin]);
        content.update(&line.raw_content);
        content.update([0]);
    }
    (id, format!("{:x}", content.finalize()))
}

fn build_file(
    base_reader: &RevisionBlobReader<'_>,
    head_reader: &RevisionBlobReader<'_>,
    inventory_file: &shared_types::ReviewInventoryFile,
    diff_file: Option<&DiffFile>,
) -> Result<FileDraft> {
    let path_classification = path_kind(&inventory_file.path);
    let stylesheet = stylesheet_path(&inventory_file.path);
    let section_anchors = Vec::new();
    let mut sections = Vec::new();
    if inventory_file.line_coverage == ReviewFileLineCoverage::Complete {
        let diff_file = diff_file
            .ok_or_else(|| invalid("complete review coverage local patch is unavailable"))?;
        if diff_file.binary || diff_file.hunks.is_empty() {
            return Err(invalid("complete review coverage has no textual hunks"));
        }
        let family = language_family(&inventory_file.path);
        let source = if family == LanguageFamily::Unknown {
            None
        } else {
            head_reader.read_blob_text(&inventory_file.path)?
        };
        let old_source = if matches!(
            family,
            LanguageFamily::Python | LanguageFamily::Script | LanguageFamily::Go
        ) {
            let old_path = match inventory_file.previous_path.as_deref() {
                Some(path) => path,
                None => &inventory_file.path,
            };
            base_reader.read_blob_text(old_path)?
        } else {
            None
        };
        let module_scopes = if family == LanguageFamily::Rust {
            match source.as_deref() {
                Some(source) => rust_module_scopes(source)?,
                None => Vec::new(),
            }
        } else {
            Vec::new()
        };
        let mut remaining_comment_state_bytes = tokens::MAX_COMMENT_LINE_STATE_BYTES;
        let comment_states = if family == LanguageFamily::Rust {
            None
        } else {
            source
                .as_deref()
                .map(|source| {
                    tokens::comment_line_states(family, source, &mut remaining_comment_state_bytes)
                })
                .transpose()?
        };
        let old_comment_states = old_source
            .as_deref()
            .map(|source| {
                tokens::comment_line_states(family, source, &mut remaining_comment_state_bytes)
            })
            .transpose()?;
        let mut section_id_occurrences = BTreeMap::new();
        for hunk in &diff_file.hunks {
            let (fingerprint, content_anchor) = section_fingerprints(&inventory_file.path, hunk);
            let occurrence = section_id_occurrences.entry(fingerprint.clone()).or_insert(0);
            *occurrence += 1;
            let id = if *occurrence == 1 {
                fingerprint
            } else {
                format!("{fingerprint}{SECTION_ID_OCCURRENCE_SEPARATOR}{occurrence}")
            };
            sections.push(SectionFacts {
                id,
                content_anchor,
                change_kind: classify_hunk(
                    &inventory_file.path,
                    path_classification,
                    stylesheet,
                    hunk,
                    old_comment_states.as_ref(),
                    comment_states.as_ref(),
                ),
                tokens: tokenize_hunk(
                    &inventory_file.path,
                    hunk,
                    &module_scopes,
                    comment_states.as_ref(),
                )?,
            });
        }
    }
    let change_kind = file_change_kind(path_classification, &sections);
    Ok(FileDraft {
        previous_path: inventory_file.previous_path.clone(),
        line_coverage: inventory_file.line_coverage,
        section_anchors,
        facts: FileFacts {
            id: inventory_file.id.clone(),
            path: inventory_file.path.clone(),
            change_kind,
            sections,
        },
    })
}

fn materialize_file_anchors(
    draft: &mut FileDraft,
    diff: &BTreeMap<String, AuthoritativeDiffFile>,
    base_reader: &RevisionBlobReader<'_>,
    head_reader: &RevisionBlobReader<'_>,
    scope: &ReviewAnalysisScope,
) -> Result<()> {
    if draft.line_coverage != ReviewFileLineCoverage::Complete {
        return Ok(());
    }
    let diff_file = diff
        .get(&draft.facts.path)
        .and_then(|file| file.compatible.as_ref())
        .ok_or_else(|| invalid("complete review coverage local patch is unavailable"))?;
    let mut revisions = FileRevisions::for_file(base_reader, head_reader, diff_file);
    for hunk in &diff_file.hunks {
        draft.section_anchors.push(ranges_for_hunk(&mut revisions, scope, diff_file, hunk)?);
    }
    Ok(())
}

fn section_nodes_by_file(graph: &RelationGraph) -> Result<Vec<Vec<usize>>> {
    let mut grouped = vec![Vec::new(); graph.file_nodes];
    for (index, node) in graph.nodes.iter().enumerate().skip(graph.file_nodes) {
        let bucket = grouped
            .get_mut(node.file_index)
            .ok_or_else(|| invalid("review section node names an unknown file"))?;
        bucket.push(index);
    }
    Ok(grouped)
}

fn node_ids_for(graph: &RelationGraph, members: &[usize]) -> Result<BTreeMap<usize, String>> {
    let mut ids = BTreeMap::new();
    for index in members {
        let id = match &graph.facts(*index)?.node_id {
            ReviewNodeId::File { file_id } => file_id.clone(),
            ReviewNodeId::Section { section_id, .. } => section_id.clone(),
        };
        ids.insert(*index, id);
    }
    Ok(ids)
}

fn order_rank(position: usize) -> Result<u32> {
    u32::try_from(position).map_err(|_| invalid("review order rank overflowed"))
}

struct ScoredNodes {
    scores: BTreeMap<usize, i64>,
    breakdowns: BTreeMap<usize, Vec<ReviewScoreComponent>>,
}

fn score_all(graph: &RelationGraph, table: &ReviewOrderRuleTable) -> Result<ScoredNodes> {
    let mut scores = BTreeMap::new();
    let mut breakdowns = BTreeMap::new();
    for index in 0..graph.nodes.len() {
        let (score, breakdown) = score_node(graph, index, table)?;
        scores.insert(index, score);
        breakdowns.insert(index, breakdown);
    }
    Ok(ScoredNodes { scores, breakdowns })
}

fn build_section_tree(
    graph: &RelationGraph,
    draft: &FileDraft,
    members: &[usize],
    scored: &ScoredNodes,
    table: &ReviewOrderRuleTable,
) -> Result<Option<ReviewSectionTree>> {
    if members.is_empty() {
        return Ok(None);
    }
    let ordered = order_group(graph, members, &scored.scores, &BTreeMap::new())?;
    let mut ranks = BTreeMap::new();
    for (position, node) in ordered.iter().enumerate() {
        ranks.insert(node.index, (order_rank(position)?, node.reason.clone()));
    }
    let mut sections = Vec::with_capacity(members.len());
    for (position, index) in members.iter().enumerate() {
        let facts = graph.facts(*index)?;
        let section_index = facts
            .section_index
            .ok_or_else(|| invalid("review section node carries no section index"))?;
        let section = draft
            .facts
            .sections
            .get(section_index)
            .ok_or_else(|| invalid("review section draft is unavailable"))?;
        let anchors = draft
            .section_anchors
            .get(section_index)
            .ok_or_else(|| invalid("review section anchors are unavailable"))?;
        let (rank, reason) =
            ranks.get(index).ok_or_else(|| invalid("review section order is unavailable"))?;
        let score = *scored
            .scores
            .get(index)
            .ok_or_else(|| invalid("review section score is unavailable"))?;
        let breakdown = scored
            .breakdowns
            .get(index)
            .ok_or_else(|| invalid("review section score breakdown is unavailable"))?;
        if section_index != position {
            return Err(invalid("review section drafts are out of hunk order"));
        }
        sections.push(ReviewSection {
            id: section.id.clone(),
            content_anchor: section.content_anchor.clone(),
            title: titles::node_title(graph, *index)?,
            review_priority: priority_for(score, table),
            change_kind: section.change_kind,
            explanation: titles::node_explanation(graph, *index)?,
            changed_line_ranges: anchors.clone(),
            ranking: ranking_for(
                graph.role(*index)?,
                *rank,
                reason.clone(),
                score,
                breakdown.clone(),
            ),
        });
    }
    let ids = node_ids_for(graph, members)?;
    let branches = ordering::branches_for(graph, &ordered, &ids)?;
    Ok(Some(ReviewSectionTree { sections, branches }))
}

struct AssemblyContext<'a, 'source> {
    graph: &'a RelationGraph,
    groups: &'a [stacks::StackGroup],
    scored: &'a ScoredNodes,
    table: &'a ReviewOrderRuleTable,
    hotspot_scores: &'a BTreeMap<String, u32>,
    hotspot_unavailable_reason: Option<&'a str>,
    inventory: &'a ReviewAnalysisInventory,
    diff: &'a BTreeMap<String, AuthoritativeDiffFile>,
    base_reader: &'a RevisionBlobReader<'source>,
    head_reader: &'a RevisionBlobReader<'source>,
    begin: &'a mut dyn FnMut(&ReviewAnalysis) -> Result<String>,
    publish: &'a mut dyn FnMut(Vec<ReviewAnalysisPage>) -> Result<()>,
    progress: &'a mut dyn FnMut(usize, usize, Option<usize>, Option<usize>) -> Result<()>,
}

fn assemble(drafts: &mut [FileDraft], context: AssemblyContext<'_, '_>) -> Result<ReviewAnalysis> {
    let AssemblyContext {
        graph,
        groups,
        scored,
        table,
        hotspot_scores,
        hotspot_unavailable_reason,
        inventory,
        diff,
        base_reader,
        head_reader,
        begin,
        publish,
        progress,
    } = context;
    let sections_by_file = section_nodes_by_file(graph)?;
    let mut stack_ordering = PhaseTotal::new();
    let mut page_materialization = PhaseTotal::new();
    let mut publication = PhaseTotal::new();
    let partitioned_at = Instant::now();
    let mut stacks = Vec::with_capacity(groups.len());
    let mut trees = Vec::with_capacity(groups.len());
    let mut batch_size = FIRST_PUBLICATION_BATCH;
    let mut batch = Vec::with_capacity(MAX_PUBLICATION_BATCH);
    for (position, group) in groups.iter().enumerate() {
        let file_ids = node_ids_for(graph, &group.members)?.into_values().collect();
        let shared_prefix = match &group.cohesion {
            ReviewStackCohesion::PathAffinity { shared_prefix } => Some(shared_prefix.as_str()),
            ReviewStackCohesion::RelationComponent { .. } | ReviewStackCohesion::Unrelated => None,
        };
        let (stack_id, title, explanation) = match group.cohesion {
            ReviewStackCohesion::Unrelated => (
                UNRELATED_STACK_ID.to_string(),
                UNRELATED_STACK_TITLE.to_string(),
                "These files share no relation with the rest of the change.".to_string(),
            ),
            ReviewStackCohesion::PathAffinity { .. }
            | ReviewStackCohesion::RelationComponent { .. } => {
                let index = position
                    .checked_add(1)
                    .ok_or_else(|| invalid("review stack index overflowed"))?;
                let (title, explanation) =
                    titles::stack_title(graph, &group.members, shared_prefix)?;
                (
                    format!("{STACK_ID_PREFIX}-{index:0width$}", width = ID_DIGITS),
                    title,
                    explanation,
                )
            }
        };
        stacks.push(ReviewStack {
            id: stack_id.clone(),
            title,
            explanation,
            file_ids,
            cohesion: group.cohesion.clone(),
        });
        trees.push(ReviewStackTree { stack_id, tree: ReviewTree { branches: Vec::new() } });
    }
    stack_ordering.add(partitioned_at)?;

    let file_count = drafts.len();
    let stack_count = stacks.len();
    let relation_count = graph.relations.len();
    let truncation_notice = if graph.relations_truncated {
        " Relation limit reached; additional relations were omitted."
    } else {
        ""
    };
    let hotspot_notice = match hotspot_unavailable_reason {
        Some(reason) => format!(" {HOTSPOT_UNAVAILABLE_SUMMARY} {reason}."),
        None => String::new(),
    };
    let mut analysis = ReviewAnalysis {
        schema_version: REVIEW_ANALYSIS_SCHEMA_VERSION.to_string(),
        scope: inventory.scope.clone(),
        intent: "Review the pull request in dependency order, one related stack at a time."
            .to_string(),
        summary: format!(
            "Review {file_count} changed files across {stack_count} stacks linked by \
             {relation_count} relations.{truncation_notice}{hotspot_notice}"
        ),
        confidence: None,
        stacks,
        files: Vec::with_capacity(file_count),
        file_tree: trees,
        order_rule_version: REVIEW_ORDER_RULE_TABLE_VERSION,
        order_rule_digest: table.digest(),
        relations: Vec::new(),
        relations_truncated: graph.relations_truncated,
    };
    for draft in drafts.iter_mut() {
        materialize_file_anchors(draft, diff, base_reader, head_reader, &inventory.scope)?;
    }
    let begun_at = Instant::now();
    let generation = begin(&analysis)?;
    publication.add(begun_at)?;
    analysis.relations = graph.relations.clone();
    let partitioning_at = Instant::now();
    let file_stacks = analysis
        .stacks
        .iter()
        .flat_map(|stack| {
            stack.file_ids.iter().map(move |file_id| (file_id.as_str(), stack.id.as_str()))
        })
        .collect::<BTreeMap<_, _>>();
    let mut relations_by_stack = analysis
        .stacks
        .iter()
        .map(|stack| (stack.id.clone(), Vec::new()))
        .collect::<BTreeMap<_, Vec<_>>>();
    for relation in &graph.relations {
        let file_id = match &relation.from_node_id {
            ReviewNodeId::File { file_id } | ReviewNodeId::Section { file_id, .. } => file_id,
        };
        let stack_id = file_stacks
            .get(file_id.as_str())
            .ok_or_else(|| invalid("review relation file is outside the stack partition"))?;
        relations_by_stack
            .get_mut(*stack_id)
            .ok_or_else(|| invalid("review relation stack is unavailable"))?
            .push(relation.clone());
    }
    page_materialization.add(partitioning_at)?;
    for (position, group) in groups.iter().enumerate() {
        let ordering_at = Instant::now();
        let ordered = order_group(graph, &group.members, &scored.scores, hotspot_scores)?;
        let ids = node_ids_for(graph, &group.members)?;
        let branches = ordering::branches_for(graph, &ordered, &ids)?;
        let mut file_ids = Vec::with_capacity(ordered.len());
        let mut file_ranks: BTreeMap<usize, (u32, OrderedNode)> = BTreeMap::new();
        for (rank, node) in ordered.into_iter().enumerate() {
            let id = ids
                .get(&node.index)
                .ok_or_else(|| invalid("review stack file id is unavailable"))?
                .clone();
            file_ids.push(id);
            file_ranks.insert(node.index, (order_rank(rank)?, node));
        }
        let stack = analysis
            .stacks
            .get_mut(position)
            .ok_or_else(|| invalid("review stack partition is unavailable"))?;
        stack.file_ids = file_ids;
        let tree = analysis
            .file_tree
            .get_mut(position)
            .ok_or_else(|| invalid("review stack tree is unavailable"))?;
        tree.tree.branches = branches;
        stack_ordering.add(ordering_at)?;
        let materializing_at = Instant::now();
        let mut stack_files = Vec::with_capacity(group.members.len());
        for index in &group.members {
            let draft = drafts
                .get_mut(*index)
                .ok_or_else(|| invalid("review stack file draft is unavailable"))?;
            let members = sections_by_file
                .get(*index)
                .ok_or_else(|| invalid("review file section nodes are unavailable"))?;
            let section_tree = build_section_tree(graph, draft, members, scored, table)?;
            let (rank, node) = file_ranks
                .get(index)
                .ok_or_else(|| invalid("review file is not assigned to a stack"))?;
            let score = *scored
                .scores
                .get(index)
                .ok_or_else(|| invalid("review file score is unavailable"))?;
            let breakdown = scored
                .breakdowns
                .get(index)
                .ok_or_else(|| invalid("review file score breakdown is unavailable"))?;
            stack_files.push(ReviewFile {
                id: draft.facts.id.clone(),
                path: draft.facts.path.clone(),
                previous_path: draft.previous_path.clone(),
                review_priority: priority_for(score, table),
                change_kind: draft.facts.change_kind,
                explanation: titles::node_explanation(graph, *index)?,
                line_coverage: draft.line_coverage,
                section_tree,
                ranking: ranking_for(
                    graph.role(*index)?,
                    *rank,
                    node.reason.clone(),
                    score,
                    breakdown.clone(),
                ),
            });
        }
        let relations = relations_by_stack
            .remove(&stack.id)
            .ok_or_else(|| invalid("review stack relations are unavailable"))?;
        let ordinal = u32::try_from(position)
            .map_err(|_| invalid("review analysis page ordinal is unrepresentable"))?;
        let next_ordinal =
            if position + 1 < stack_count {
                Some(ordinal.checked_add(1).ok_or_else(|| {
                    invalid("review analysis next page ordinal is unrepresentable")
                })?)
            } else {
                None
            };
        let page = ReviewAnalysisPage {
            generation: generation.clone(),
            ordinal,
            next_ordinal,
            stack: stack.clone(),
            files: stack_files.clone(),
            file_tree: tree.clone(),
            relations,
        };
        page_materialization.add(materializing_at)?;
        let publishing_at = Instant::now();
        progress(file_count, file_count, Some(position + 1), Some(stack_count))?;
        batch.push(page);
        if batch.len() >= batch_size {
            publish(std::mem::take(&mut batch))?;
            batch_size = batch_size.saturating_mul(2).min(MAX_PUBLICATION_BATCH);
        }
        publication.add(publishing_at)?;
        analysis.files.extend(stack_files);
    }
    if !batch.is_empty() {
        let publishing_at = Instant::now();
        publish(batch)?;
        publication.add(publishing_at)?;
    }
    stack_ordering.finish(STACK_ORDERING_PHASE, groups.len());
    page_materialization.finish(PAGE_MATERIALIZATION_PHASE, file_count);
    publication.finish(PUBLICATION_PHASE, stack_count);
    analysis.files.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(analysis)
}

#[derive(Debug, Clone, Copy)]
pub struct ReviewAnalysisPhaseDurations {
    pub setup: Duration,
    pub authoritative_diff: Duration,
    pub file_build: Duration,
    pub relation_graph: Duration,
    pub stack_grouping: Duration,
    pub stack_cohesion_relation_visits: usize,
    pub test_subject_directory_lookups: usize,
    pub node_ordering: Duration,
    pub validation: Duration,
}

pub fn analyze_pull_request(
    repo_path: &str,
    inventory: &ReviewAnalysisInventory,
) -> Result<ReviewAnalysis> {
    analyze_pull_request_with_rules(
        repo_path,
        inventory,
        &ReviewOrderRuleTable::default(),
        &ReviewOrderRuleSource::Global,
    )
}

pub fn analyze_pull_request_with_rules(
    repo_path: &str,
    inventory: &ReviewAnalysisInventory,
    rule_table: &ReviewOrderRuleTable,
    table_source: &ReviewOrderRuleSource,
) -> Result<ReviewAnalysis> {
    analyze_pull_request_with_rules_and_phase_durations(
        repo_path,
        inventory,
        rule_table,
        table_source,
    )
    .map(|(analysis, _durations)| analysis)
}

pub fn analyze_pull_request_with_rules_and_phase_durations(
    repo_path: &str,
    inventory: &ReviewAnalysisInventory,
    rule_table: &ReviewOrderRuleTable,
    table_source: &ReviewOrderRuleSource,
) -> Result<(ReviewAnalysis, ReviewAnalysisPhaseDurations)> {
    analyze_pull_request_with_rules_and_phase_durations_and_progress(
        repo_path,
        inventory,
        rule_table,
        table_source,
        &mut |_, _, _, _| Ok(()),
    )
}

pub fn analyze_pull_request_with_rules_and_phase_durations_and_progress(
    repo_path: &str,
    inventory: &ReviewAnalysisInventory,
    rule_table: &ReviewOrderRuleTable,
    table_source: &ReviewOrderRuleSource,
    progress: &mut impl FnMut(usize, usize, Option<usize>, Option<usize>) -> Result<()>,
) -> Result<(ReviewAnalysis, ReviewAnalysisPhaseDurations)> {
    analyze_pull_request_with_rules_and_publication(
        repo_path,
        inventory,
        rule_table,
        table_source,
        progress,
        &mut |_| Ok(String::new()),
        &mut |_| Ok(()),
    )
}

pub fn analyze_pull_request_with_rules_and_publication(
    repo_path: &str,
    inventory: &ReviewAnalysisInventory,
    rule_table: &ReviewOrderRuleTable,
    table_source: &ReviewOrderRuleSource,
    progress: &mut impl FnMut(usize, usize, Option<usize>, Option<usize>) -> Result<()>,
    begin: &mut dyn FnMut(&ReviewAnalysis) -> Result<String>,
    publish: &mut dyn FnMut(Vec<ReviewAnalysisPage>) -> Result<()>,
) -> Result<(ReviewAnalysis, ReviewAnalysisPhaseDurations)> {
    let local_diff_started = Instant::now();
    let local_evidence = local_review_evidence(repo_path, inventory)?;
    let local_diff_duration = local_diff_started.elapsed();
    let (analysis, mut durations) = analyze_pull_request_with_rules_and_hotspots(
        repo_path,
        inventory,
        ReviewOrderRuleInput { table: rule_table, source: table_source },
        &ReviewHotspotInput::Available(BTreeMap::new()),
        local_evidence,
        ReviewAnalysisCallbacks { progress, begin, publish },
    )?;
    durations.authoritative_diff += local_diff_duration;
    Ok((analysis, durations))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewHotspotInput {
    Available(BTreeMap<String, u32>),
    Unavailable { reason: String },
}

pub struct ReviewAnalysisCallbacks<'a> {
    pub progress: &'a mut dyn FnMut(usize, usize, Option<usize>, Option<usize>) -> Result<()>,
    pub begin: &'a mut dyn FnMut(&ReviewAnalysis) -> Result<String>,
    pub publish: &'a mut dyn FnMut(Vec<ReviewAnalysisPage>) -> Result<()>,
}

#[derive(Debug, Clone, Copy)]
pub struct ReviewOrderRuleInput<'a> {
    pub table: &'a ReviewOrderRuleTable,
    pub source: &'a ReviewOrderRuleSource,
}

pub fn analyze_pull_request_with_rules_and_hotspots(
    repo_path: &str,
    inventory: &ReviewAnalysisInventory,
    rules: ReviewOrderRuleInput<'_>,
    hotspots: &ReviewHotspotInput,
    local_evidence: Vec<ReviewDiffFileEvidence>,
    callbacks: ReviewAnalysisCallbacks<'_>,
) -> Result<(ReviewAnalysis, ReviewAnalysisPhaseDurations)> {
    let ReviewAnalysisCallbacks { progress, begin, publish } = callbacks;
    let empty_scores = BTreeMap::new();
    let (hotspot_scores, hotspot_unavailable_reason) = match hotspots {
        ReviewHotspotInput::Available(scores) => (scores, None),
        ReviewHotspotInput::Unavailable { reason } => (&empty_scores, Some(reason.as_str())),
    };
    let setup_phase = PhaseTimer::start();
    validate_inventory_fence(inventory)?;
    let rule_table = rules.table.validated(rules.source)?;
    let source = RevisionBlobSource::open(repo_path)?;
    let base_reader = source.revision(&inventory.scope.base_oid)?;
    let head_reader = source.revision(&inventory.scope.head_oid)?;
    let setup_duration = setup_phase.finish(SETUP_PHASE, inventory.files.len());
    let diff_phase = PhaseTimer::start();
    let diff = authoritative_diff(inventory, local_evidence)?;
    let authoritative_diff_duration = diff_phase.finish(AUTHORITATIVE_DIFF_PHASE, diff.len());
    let build_phase = PhaseTimer::start();
    let mut drafts = Vec::with_capacity(inventory.files.len());
    for inventory_file in &inventory.files {
        let diff_file = diff.get(&inventory_file.path).ok_or_else(|| {
            invalid("review inventory file is absent from the authoritative diff")
        })?;
        drafts.push(build_file(
            &base_reader,
            &head_reader,
            inventory_file,
            diff_file.compatible.as_ref(),
        )?);
        progress(drafts.len(), inventory.files.len(), None, None)?;
    }
    if diff.len() != drafts.len() {
        return Err(invalid("authoritative diff contains unconsumed files"));
    }
    drafts.sort_by(|left, right| left.facts.path.cmp(&right.facts.path));
    let file_build_duration = build_phase.finish(FILE_BUILD_PHASE, drafts.len());

    let facts = drafts.iter().map(|draft| draft.facts.clone()).collect::<Vec<_>>();
    let graph_phase = PhaseTimer::start();
    let graph = graph::build(&facts, rule_table)?;
    let relation_graph_duration = graph_phase.finish(RELATION_GRAPH_PHASE, graph.nodes.len());
    let grouping_phase = PhaseTimer::start();
    let (groups, stack_cohesion_relation_visits) = stacks::group(&graph, rule_table)?;
    let stack_grouping_duration = grouping_phase.finish(STACK_GROUPING_PHASE, groups.len());
    let ordering_phase = PhaseTimer::start();
    let scored = score_all(&graph, rule_table)?;
    let analysis = assemble(
        &mut drafts,
        AssemblyContext {
            graph: &graph,
            groups: &groups,
            scored: &scored,
            table: rule_table,
            hotspot_scores,
            hotspot_unavailable_reason,
            inventory,
            diff: &diff,
            base_reader: &base_reader,
            head_reader: &head_reader,
            begin,
            publish,
            progress,
        },
    )?;
    let node_ordering_duration = ordering_phase.finish(NODE_ORDERING_PHASE, graph.nodes.len());
    let validation_phase = PhaseTimer::start();
    validate_analysis_against_diff(
        &base_reader,
        &head_reader,
        &analysis,
        inventory,
        &diff,
        AnchorVerification::Trusted,
    )?;
    let validation_duration =
        validation_phase.finish(ANALYSIS_VALIDATION_PHASE, analysis.files.len());
    let durations = ReviewAnalysisPhaseDurations {
        setup: setup_duration,
        authoritative_diff: authoritative_diff_duration,
        file_build: file_build_duration,
        relation_graph: relation_graph_duration,
        stack_grouping: stack_grouping_duration,
        stack_cohesion_relation_visits,
        test_subject_directory_lookups: graph.test_subject_directory_lookups,
        node_ordering: node_ordering_duration,
        validation: validation_duration,
    };
    Ok((analysis, durations))
}

fn side_key(side: DiffSide) -> u8 {
    match side {
        DiffSide::Old => 0,
        DiffSide::New => 1,
    }
}

fn tree_root<'a>(
    node_ids: &BTreeSet<&'a str>,
    branches: &[ReviewBranch],
    field: &str,
) -> Result<&'a str> {
    let children = branches.iter().map(|branch| branch.child_id.as_str()).collect::<BTreeSet<_>>();
    let roots =
        node_ids.iter().copied().filter(|node_id| !children.contains(node_id)).collect::<Vec<_>>();
    match roots.as_slice() {
        [root] => Ok(*root),
        _ => Err(invalid(format!("review {field} has no single root"))),
    }
}

fn ordered_leader<'a>(ranks: impl Iterator<Item = (&'a str, u32)>, field: &str) -> Result<&'a str> {
    let mut leader = None;
    for (node_id, order_rank) in ranks {
        if order_rank != FIRST_ORDER_RANK {
            continue;
        }
        if leader.is_some() {
            return Err(invalid(format!("review {field} has two first-ranked nodes")));
        }
        leader = Some(node_id);
    }
    leader.ok_or_else(|| invalid(format!("review {field} has no first-ranked node")))
}

fn validate_tree_roots(analysis: &ReviewAnalysis) -> Result<()> {
    let files =
        analysis.files.iter().map(|file| (file.id.as_str(), file)).collect::<BTreeMap<_, _>>();
    let trees = analysis
        .file_tree
        .iter()
        .map(|tree| (tree.stack_id.as_str(), &tree.tree))
        .collect::<BTreeMap<_, _>>();
    for stack in &analysis.stacks {
        let tree = trees
            .get(stack.id.as_str())
            .ok_or_else(|| invalid("review stack tree is unavailable"))?;
        let node_ids = stack.file_ids.iter().map(String::as_str).collect::<BTreeSet<_>>();
        let root_id = tree_root(&node_ids, &tree.branches, "file tree")?;
        let mut ranks = Vec::with_capacity(stack.file_ids.len());
        for file_id in &stack.file_ids {
            let file = files
                .get(file_id.as_str())
                .ok_or_else(|| invalid("review stack references an unknown file"))?;
            ranks.push((file.id.as_str(), file.ranking.order_rank));
        }
        if root_id != ordered_leader(ranks.into_iter(), "file tree")? {
            return Err(invalid("review file tree root is outranked"));
        }
    }
    for file in &analysis.files {
        let Some(section_tree) = &file.section_tree else {
            continue;
        };
        let node_ids = section_tree
            .sections
            .iter()
            .map(|section| section.id.as_str())
            .collect::<BTreeSet<_>>();
        let root_id = tree_root(&node_ids, &section_tree.branches, "section tree")?;
        let ranks = section_tree
            .sections
            .iter()
            .map(|section| (section.id.as_str(), section.ranking.order_rank));
        if root_id != ordered_leader(ranks, "section tree")? {
            return Err(invalid("review section tree root is outranked"));
        }
    }
    Ok(())
}

fn changed_lines(file: &DiffFile) -> Result<BTreeMap<(u8, u32), usize>> {
    let mut lines = BTreeMap::new();
    for (hunk_index, hunk) in file.hunks.iter().enumerate() {
        for line in &hunk.lines {
            match line.origin {
                DiffLineOrigin::Deletion => {
                    if let Some(line_number) = line.old_lineno
                        && lines
                            .insert((side_key(DiffSide::Old), line_number), hunk_index)
                            .is_some()
                    {
                        return Err(invalid("authoritative diff repeats an old changed line"));
                    }
                }
                DiffLineOrigin::Addition => {
                    if let Some(line_number) = line.new_lineno
                        && lines
                            .insert((side_key(DiffSide::New), line_number), hunk_index)
                            .is_some()
                    {
                        return Err(invalid("authoritative diff repeats a new changed line"));
                    }
                }
                DiffLineOrigin::Context => {}
            }
        }
    }
    Ok(lines)
}

pub fn validate_review_analysis(
    repo_path: &str,
    analysis: &ReviewAnalysis,
    inventory: &ReviewAnalysisInventory,
) -> Result<()> {
    let diff = authoritative_diff(inventory, local_review_evidence(repo_path, inventory)?)?;
    let source = RevisionBlobSource::open(repo_path)?;
    let base_reader = source.revision(&analysis.scope.base_oid)?;
    let head_reader = source.revision(&analysis.scope.head_oid)?;
    validate_analysis_against_diff(
        &base_reader,
        &head_reader,
        analysis,
        inventory,
        &diff,
        AnchorVerification::Rebuild,
    )
}

pub fn validate_review_analysis_with_rules(
    repo_path: &str,
    analysis: &ReviewAnalysis,
    inventory: &ReviewAnalysisInventory,
    rule_table: &ReviewOrderRuleTable,
    table_source: &ReviewOrderRuleSource,
) -> Result<()> {
    let rule_table = rule_table.validated(table_source)?;
    if analysis.order_rule_digest != rule_table.digest() {
        return Err(invalid("review analysis rule digest does not match the effective rules"));
    }
    validate_review_analysis(repo_path, analysis, inventory)
}

fn validate_analysis_against_diff(
    base_reader: &RevisionBlobReader<'_>,
    head_reader: &RevisionBlobReader<'_>,
    analysis: &ReviewAnalysis,
    inventory: &ReviewAnalysisInventory,
    diff: &BTreeMap<String, AuthoritativeDiffFile>,
    verification: AnchorVerification,
) -> Result<()> {
    analysis.validated_against(inventory)?;
    validate_tree_roots(analysis)?;
    for file in &analysis.files {
        let authoritative_file = diff
            .get(&file.path)
            .ok_or_else(|| invalid("review analysis file is absent from the authoritative diff"))?;
        match (&file.line_coverage, &file.section_tree) {
            (ReviewFileLineCoverage::Complete, Some(section_tree)) => {
                let diff_file = authoritative_file.compatible.as_ref().ok_or_else(|| {
                    invalid("complete review coverage local patch is unavailable")
                })?;
                let expected = changed_lines(diff_file)?;
                let mut actual = BTreeSet::new();
                let old_path = diff_file.old_path.as_deref().or(diff_file.new_path.as_deref());
                let new_path = diff_file.new_path.as_deref().or(diff_file.old_path.as_deref());
                let rebuilding = verification == AnchorVerification::Rebuild;
                let old_revision = if rebuilding
                    && expected.keys().any(|(side, _)| *side == side_key(DiffSide::Old))
                {
                    Some(source_text(
                        base_reader,
                        old_path.ok_or_else(|| invalid("review base path is unavailable"))?,
                        BASE_REVISION_SIDE,
                    )?)
                } else {
                    None
                };
                let new_revision = if rebuilding
                    && expected.keys().any(|(side, _)| *side == side_key(DiffSide::New))
                {
                    Some(source_text(
                        head_reader,
                        new_path.ok_or_else(|| invalid("review head path is unavailable"))?,
                        HEAD_REVISION_SIDE,
                    )?)
                } else {
                    None
                };
                for section in &section_tree.sections {
                    let mut section_hunk = None;
                    for anchor in &section.changed_line_ranges {
                        if rebuilding {
                            let revision = match anchor.side {
                                DiffSide::Old => old_revision.as_ref(),
                                DiffSide::New => new_revision.as_ref(),
                            }
                            .ok_or_else(|| invalid(ANCHOR_REVISION_UNAVAILABLE))?;
                            let rebuilt = build_anchor(
                                &AnchorRequest {
                                    file_path: &anchor.file_path,
                                    side: anchor.side,
                                    line_start: anchor.line_start,
                                    line_end: anchor.line_end,
                                    base_oid: &anchor.base_oid,
                                    head_oid: &anchor.head_oid,
                                },
                                revision,
                            )?;
                            if rebuilt != *anchor {
                                return Err(invalid(
                                    "review anchor hashes do not match revision text",
                                ));
                            }
                        }
                        let mut hunk = None;
                        for line_number in anchor.line_start..=anchor.line_end {
                            let key = (side_key(anchor.side), line_number);
                            let owner = expected.get(&key).ok_or_else(|| {
                                invalid("review anchor includes an unchanged line")
                            })?;
                            if hunk.is_some_and(|value| value != *owner) || !actual.insert(key) {
                                return Err(invalid(
                                    "review anchor crosses a hunk or repeats a line",
                                ));
                            }
                            if section_hunk.is_some_and(|value| value != *owner) {
                                return Err(invalid(
                                    "review section anchors cross authoritative hunks",
                                ));
                            }
                            section_hunk = Some(*owner);
                            hunk = Some(*owner);
                        }
                    }
                    let hunk_index = section_hunk
                        .ok_or_else(|| invalid("review section has no changed-line anchors"))?;
                    let authoritative_hunk = diff_file
                        .hunks
                        .get(hunk_index)
                        .ok_or_else(|| invalid("review section hunk is unavailable"))?;
                    let (_, expected_content_anchor) =
                        section_fingerprints(&file.path, authoritative_hunk);
                    if section.content_anchor != expected_content_anchor {
                        return Err(invalid(
                            "review section content anchor does not match its diff hunk",
                        ));
                    }
                }
                if actual.len() != expected.len() {
                    return Err(invalid("review anchors do not partition every changed line"));
                }
            }
            (ReviewFileLineCoverage::NoTextualChanges { .. }, None)
            | (ReviewFileLineCoverage::Unavailable { .. }, None) => {
                if authoritative_file.compatible.is_some() {
                    return Err(invalid("no-text review coverage carries local patch evidence"));
                }
            }
            _ => return Err(invalid("review line coverage contradicts the authoritative diff")),
        }
    }
    Ok(())
}

fn fold_kind(kind: ReviewChangeKind) -> bool {
    matches!(
        kind,
        ReviewChangeKind::Generated
            | ReviewChangeKind::Formatting
            | ReviewChangeKind::Imports
            | ReviewChangeKind::Snapshot
    )
}

fn override_matches(overrides: &BTreeSet<ReviewNodeId>, node: &ReviewNodeId) -> bool {
    overrides.contains(node)
}

fn validate_density_overrides(
    files: &BTreeMap<&str, &ReviewFile>,
    expanded_overrides: &BTreeSet<ReviewNodeId>,
) -> Result<()> {
    for node in expanded_overrides {
        match node {
            ReviewNodeId::File { file_id } => {
                if !files.contains_key(file_id.as_str()) {
                    return Err(invalid("review density override references an unknown file"));
                }
            }
            ReviewNodeId::Section { file_id, section_id } => {
                let file = files
                    .get(file_id.as_str())
                    .ok_or_else(|| invalid("review density override references an unknown file"))?;
                let section_tree = file.section_tree.as_ref().ok_or_else(|| {
                    invalid("review density override references an unavailable file section")
                })?;
                if !section_tree.sections.iter().any(|section| section.id == section_id.as_str()) {
                    return Err(invalid("review density override references an unknown section"));
                }
            }
        }
    }
    Ok(())
}

pub fn project_review_density(
    analysis: &ReviewAnalysis,
    density: ReviewDensity,
    expanded_overrides: &BTreeSet<ReviewNodeId>,
) -> Result<ReviewDensityProjection> {
    let inventory = ReviewAnalysisInventory {
        scope: analysis.scope.clone(),
        completeness: shared_types::ReviewInventoryCompleteness::Complete,
        files: analysis
            .files
            .iter()
            .map(|file| shared_types::ReviewInventoryFile {
                id: file.id.clone(),
                path: file.path.clone(),
                previous_path: file.previous_path.clone(),
                line_coverage: file.line_coverage,
            })
            .collect(),
    };
    analysis.validated_against(&inventory)?;
    validate_tree_roots(analysis)?;
    let files =
        analysis.files.iter().map(|file| (file.id.as_str(), file)).collect::<BTreeMap<_, _>>();
    validate_density_overrides(&files, expanded_overrides)?;
    let section_override_files = expanded_overrides
        .iter()
        .filter_map(|node| match node {
            ReviewNodeId::Section { file_id, .. } => Some(file_id.as_str()),
            ReviewNodeId::File { .. } => None,
        })
        .collect::<BTreeSet<_>>();
    let mut visible_nodes = Vec::new();
    let mut expanded_nodes = Vec::new();
    let mut folded_nodes = Vec::new();
    for stack in &analysis.stacks {
        for file_id in &stack.file_ids {
            let file = files
                .get(file_id.as_str())
                .ok_or_else(|| invalid("review projection references an unknown file"))?;
            let file_node = ReviewNodeId::File { file_id: file.id.clone() };
            let section_override = section_override_files.contains(file.id.as_str());
            let file_override =
                override_matches(expanded_overrides, &file_node) || section_override;
            let file_visible = match density {
                ReviewDensity::Ten | ReviewDensity::One => true,
                ReviewDensity::PointOne => {
                    file.review_priority == ReviewPriority::Primary || file_override
                }
            };
            if !file_visible {
                folded_nodes.push(file_node);
                continue;
            }
            visible_nodes.push(file_node.clone());
            let file_expanded = match density {
                ReviewDensity::Ten => true,
                ReviewDensity::One => !fold_kind(file.change_kind),
                ReviewDensity::PointOne => file.review_priority == ReviewPriority::Primary,
            } || file_override;
            let Some(section_tree) = &file.section_tree else {
                if file_expanded {
                    expanded_nodes.push(file_node);
                }
                continue;
            };
            if !file_expanded {
                folded_nodes.push(file_node);
                continue;
            }
            expanded_nodes.push(file_node);
            for section in &section_tree.sections {
                let section_node = ReviewNodeId::Section {
                    file_id: file.id.clone(),
                    section_id: section.id.clone(),
                };
                let section_visible = match density {
                    ReviewDensity::Ten => true,
                    ReviewDensity::One => !fold_kind(section.change_kind),
                    ReviewDensity::PointOne => section.review_priority == ReviewPriority::Primary,
                } || override_matches(expanded_overrides, &section_node);
                if section_visible {
                    visible_nodes.push(section_node.clone());
                    expanded_nodes.push(section_node);
                } else {
                    folded_nodes.push(section_node);
                }
            }
        }
    }
    let folded_group_count = folded_nodes.len();
    Ok(ReviewDensityProjection { visible_nodes, expanded_nodes, folded_nodes, folded_group_count })
}

fn available_bool(value: Option<bool>) -> InboxSignalValue {
    match value {
        Some(true) => InboxSignalValue::Available { raw_value: 1 },
        Some(false) => InboxSignalValue::Available { raw_value: 0 },
        None => InboxSignalValue::Unavailable,
    }
}

fn component(
    signal: InboxRankingSignal,
    value: InboxSignalValue,
    weight: i64,
) -> Result<InboxScoreComponent> {
    let contribution = match value {
        InboxSignalValue::Available { raw_value } => raw_value
            .checked_mul(weight)
            .ok_or_else(|| invalid("inbox ranking contribution overflowed"))?,
        InboxSignalValue::Unavailable => 0,
    };
    Ok(InboxScoreComponent { signal, value, weight, contribution })
}

fn ci_value(value: Option<InboxCiUrgency>) -> InboxSignalValue {
    match value {
        Some(InboxCiUrgency::SuccessOrUnknown) => InboxSignalValue::Available { raw_value: 0 },
        Some(InboxCiUrgency::Pending) => InboxSignalValue::Available { raw_value: 1 },
        Some(InboxCiUrgency::Failed) => InboxSignalValue::Available { raw_value: 2 },
        None => InboxSignalValue::Unavailable,
    }
}

fn age_value(evaluated_at: i64, updated_at: Option<i64>) -> Result<InboxSignalValue> {
    match updated_at {
        Some(updated_at) if updated_at >= 0 => {
            let elapsed = evaluated_at.saturating_sub(updated_at).max(0);
            Ok(InboxSignalValue::Available {
                raw_value: (elapsed / SECONDS_PER_DAY).min(MAX_AGE_DAYS),
            })
        }
        Some(_) => Err(invalid("inbox provider update time is invalid")),
        None => Ok(InboxSignalValue::Unavailable),
    }
}

fn diff_value(additions: Option<u32>, deletions: Option<u32>) -> Result<InboxSignalValue> {
    match (additions, deletions) {
        (Some(additions), Some(deletions)) => {
            let total = u64::from(additions)
                .checked_add(u64::from(deletions))
                .ok_or_else(|| invalid("inbox diff size overflowed"))?;
            let bucket = total
                .checked_add(DIFF_BUCKET_LINES - 1)
                .ok_or_else(|| invalid("inbox diff bucket overflowed"))?
                / DIFF_BUCKET_LINES;
            let raw_value = i64::try_from(bucket)
                .map_err(|_| invalid("inbox diff bucket overflowed"))?
                .min(MAX_DIFF_BUCKET);
            Ok(InboxSignalValue::Available { raw_value })
        }
        (None, None) => Ok(InboxSignalValue::Unavailable),
        _ => Err(invalid("inbox diff size inputs are incomplete")),
    }
}

pub fn rank_pull_request_inbox(
    inputs: &[InboxRankingInput],
    context: &InboxRankingContext,
) -> Result<InboxRanking> {
    if context.evaluated_at < 0 || inputs.len() > PR_INBOX_LIST_LIMIT as usize {
        return Err(invalid("inbox ranking context or row count is invalid"));
    }
    validate_account_status_allocation(&context.accounts)?;
    validate_inbox_row_allocation(inputs)?;
    if context.weights != InboxRankingWeights::default() {
        return Err(invalid("inbox ranking weights do not match policy version 1"));
    }
    let mut rows = Vec::with_capacity(inputs.len());
    for input in inputs {
        let weights = context.weights;
        let values = [
            (
                InboxRankingSignal::ReviewRequestedFromMe,
                available_bool(input.review_requested_from_me),
                weights.review_requested_from_me,
            ),
            (
                InboxRankingSignal::MentionedMe,
                available_bool(input.mentioned_me),
                weights.mentioned_me,
            ),
            (InboxRankingSignal::CiUrgency, ci_value(input.ci_urgency), weights.ci_urgency),
            (InboxRankingSignal::Draft, available_bool(Some(input.row.is_draft)), weights.draft),
            (
                InboxRankingSignal::AgeDays,
                age_value(context.evaluated_at, input.row.pull_request.provider_updated_at)?,
                weights.age_days,
            ),
            (
                InboxRankingSignal::DiffSizeBucket,
                diff_value(input.additions, input.deletions)?,
                weights.diff_size_bucket,
            ),
            (
                InboxRankingSignal::ConfiguredTeammateAuthor,
                available_bool(input.configured_teammate_author),
                weights.configured_teammate_author,
            ),
        ];
        let score_breakdown = values
            .into_iter()
            .map(|(signal, value, weight)| component(signal, value, weight))
            .collect::<Result<Vec<_>>>()?;
        let rank_score = score_breakdown.iter().try_fold(0i64, |score, item| {
            score
                .checked_add(item.contribution)
                .ok_or_else(|| invalid("inbox ranking score overflowed"))
        })?;
        rows.push(RankedInboxRow { row: input.row.clone(), rank_score, score_breakdown });
    }
    rows.sort_by(compare_ranked_inbox_rows);
    let ranking = InboxRanking {
        policy_version: INBOX_RANKING_POLICY_VERSION,
        evaluated_at: context.evaluated_at,
        rows,
        accounts: context.accounts.clone(),
        truncated: context.truncated,
    };
    ranking.validated()?;
    Ok(ranking)
}
