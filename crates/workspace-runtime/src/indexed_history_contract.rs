use super::{ReadOperation, ReadResult};
use shared_errors::{Error, Result};
use shared_types::{HistoryIndexStatus, MessageAvailability, MessageInsights};

const SNAPSHOT_BYTES: usize = 1024;
const RANGE_COUNT: u32 = 5000;
const FILTER_REFS: usize = 10_000;
const REF_BYTES: usize = 4096;
const REVISION_BYTES: usize = 4096;
const SHA_LENGTHS: [usize; 2] = [40, 64];
const REF_PREFIX: &str = "refs/";
const INVALID_REQUEST: &str = "indexed history request is invalid";
const INVALID_RESPONSE: &str = "indexed history response is invalid";

fn invalid(reason: &'static str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}
fn snapshot(value: &str) -> bool {
    !value.is_empty() && value.len() <= SNAPSHOT_BYTES
}
fn sha(value: &str) -> bool {
    SHA_LENGTHS.contains(&value.len())
        && value.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}
fn status(value: &HistoryIndexStatus) -> bool {
    snapshot(&value.snapshot)
        && value.total_count.is_none_or(|total| total >= value.indexed_count)
        && (!value.is_complete || value.total_count == Some(value.indexed_count))
}
fn valid_seed_ref(name: &str) -> bool {
    name.len() <= REF_BYTES
        && (name.starts_with(REF_PREFIX) || git_engine::is_canonical_oid(name))
        && !name.chars().any(char::is_control)
}
fn valid_message_insights(value: &MessageInsights) -> bool {
    let sampled = value.sampled_commits > 0;
    let empty_report = !sampled
        && value.conventional_percent == 0
        && !value.conventional
        && value.scopes.is_empty()
        && value.ticket_keys.is_empty()
        && value.ticket_position.is_none()
        && value.subject_limit.is_none()
        && value.suggested_type.is_none()
        && value.suggested_scope.is_none()
        && value.warnings.is_empty();
    value.sampled_commits <= crate::message_insights::SAMPLE_LIMIT as usize
        && value.subject_lengths.len() == value.sampled_commits
        && value.subject_lengths.windows(2).all(|pair| pair[0] <= pair[1])
        && value.scopes.iter().all(|scope| crate::message_insights::valid_conventional_scope(scope))
        && value.scopes.windows(2).all(|pair| pair[0] < pair[1])
        && value.ticket_keys.iter().all(|key| crate::message_insights::valid_ticket_project(key))
        && value.ticket_keys.windows(2).all(|pair| pair[0] < pair[1])
        && value.conventional_percent <= crate::message_insights::PERCENT
        && value
            .suggested_type
            .as_deref()
            .is_none_or(crate::message_insights::valid_conventional_type)
        && value
            .suggested_scope
            .as_deref()
            .is_none_or(crate::message_insights::valid_conventional_scope)
        && (value.conventional
            || (value.suggested_type.is_none() && value.suggested_scope.is_none()))
        && value.suggested_scope.as_ref().is_none_or(|scope| value.scopes.contains(scope))
        && (value.ticket_position.is_none() || !value.ticket_keys.is_empty())
        && value.warnings.is_empty()
        && match &value.availability {
            MessageAvailability::Available => {
                sampled
                    && value.conventional
                        == crate::message_insights::uses_conventional(
                            value.conventional_percent,
                            value.sampled_commits,
                        )
                    && value.subject_limit
                        == crate::message_insights::subject_limit(&value.subject_lengths)
                    && value.unavailable_reason.is_none()
            }
            MessageAvailability::Indexing => {
                empty_report && !value.history_complete && value.unavailable_reason.is_none()
            }
            MessageAvailability::NoHistory => {
                empty_report && value.history_complete && value.unavailable_reason.is_none()
            }
            MessageAvailability::Unavailable => {
                empty_report && !value.history_complete && value.unavailable_reason.is_some()
            }
        }
}
impl ReadOperation {
    pub fn remote_history_request(&self) -> Result<Self> {
        self.validate_indexed_history()?;
        Ok(match self {
            Self::MessageInsights { .. } => Self::MessageInsights { message: None },
            operation => operation.clone(),
        })
    }

    pub fn validate_indexed_history(&self) -> Result<()> {
        let valid = match self {
            Self::MessageInsights { message } => message
                .as_ref()
                .is_none_or(|value| value.len() <= crate::message_insights::MESSAGE_MAX_BYTES),
            Self::CommitIndexStatus { seed_filter, .. } => {
                seed_filter.as_ref().is_none_or(|filter| {
                    filter.hidden_refs.len() <= FILTER_REFS
                        && filter
                            .hidden_refs
                            .iter()
                            .chain(filter.solo_ref.iter())
                            .all(|name| valid_seed_ref(name.as_str()))
                })
            }
            Self::CommitIndexProgress { snapshot: value } => snapshot(value),
            Self::CommitRange { snapshot: value, start, count, pinned_sha } => {
                snapshot(value)
                    && (1..=RANGE_COUNT).contains(count)
                    && start.checked_add(u64::from(*count)).is_some()
                    && pinned_sha
                        .as_ref()
                        .is_none_or(|value| crate::graph_layout::valid_pinned_sha(value))
            }
            Self::CommitPosition { snapshot: value, sha: oid } => snapshot(value) && sha(oid),
            Self::ResolveMergeBase { base_sha, head_sha } => sha(base_sha) && sha(head_sha),
            Self::Remotes { .. }
            | Self::ResolveRepositoryProviderLink { .. }
            | Self::RemoteShow { .. }
            | Self::ConfiguredFetchRefspecs { .. }
            | Self::ConfiguredPullPolicy {}
            | Self::BuildRebase { .. }
            | Self::RebaseAvailability { .. }
            | Self::ParseRebase { .. }
            | Self::MergeConflicts { .. }
            | Self::StructuralMergePaths { .. }
            | Self::RebaseRecoveries { .. }
            | Self::NativeRebaseInProgress { .. }
            | Self::PreviewBranchIntegration { .. }
            | Self::PreviewBranchIntegrationUndo { .. }
            | Self::BranchIntegrationSessions {}
            | Self::BranchIntegrationMovedCommits { .. }
            | Self::BranchIntegrationConflicts { .. }
            | Self::BranchHygiene { .. }
            | Self::Worktrees { .. }
            | Self::WorktreeState { .. }
            | Self::WorktreeStates { .. }
            | Self::Submodules { .. }
            | Self::SubmoduleInspection { .. }
            | Self::Subtrees { .. }
            | Self::CommitIdentity { .. }
            | Self::CommitPatch { .. }
            | Self::DestructivePreview { .. }
            | Self::CommitGraph { .. }
            | Self::Branches { .. }
            | Self::Tags { .. }
            | Self::Status { .. }
            | Self::StatusSnapshot { .. }
            | Self::ChangeToken { .. }
            | Self::Diff { .. }
            | Self::WorktreeWipDiff { .. }
            | Self::DiffFiles { .. }
            | Self::DiffStats { .. }
            | Self::DiffFile { .. }
            | Self::DiffPath { .. }
            | Self::DiffContext { .. }
            | Self::WorkingFile { .. }
            | Self::Stashes { .. }
            | Self::StashShowConfig { .. }
            | Self::StashShowPatch { .. }
            | Self::GraphPage { .. }
            | Self::LogPage { .. }
            | Self::HistoryPurges {} => true,
            Self::ResolveRevision { revision, .. } => {
                !revision.is_empty()
                    && revision.len() <= REVISION_BYTES
                    && !revision.chars().any(char::is_control)
            }
        };
        if valid { Ok(()) } else { Err(invalid(INVALID_REQUEST)) }
    }
}
impl ReadResult {
    pub fn settle_remote_history(self, request: &ReadOperation) -> Result<Self> {
        self.validate_indexed_history(&request.remote_history_request()?)?;
        Ok(match (self, request) {
            (Self::MessageInsights(report), ReadOperation::MessageInsights { message }) => {
                Self::MessageInsights(crate::message_insights::with_message(
                    report,
                    message.as_deref(),
                ))
            }
            (result, _) => result,
        })
    }

    pub fn validate_indexed_history(&self, request: &ReadOperation) -> Result<()> {
        request.validate_indexed_history()?;
        if !self.matches(request) {
            return Err(invalid(INVALID_RESPONSE));
        }
        let valid = match (self, request) {
            (Self::MessageInsights(value), ReadOperation::MessageInsights { .. }) => {
                valid_message_insights(value)
            }
            (Self::CommitIndexStatus(value), ReadOperation::CommitIndexStatus { .. }) => {
                status(value)
            }
            (Self::CommitIndexProgress(value), ReadOperation::CommitIndexProgress { snapshot }) => {
                status(value) && value.snapshot == *snapshot
            }
            (
                Self::CommitRange(value),
                ReadOperation::CommitRange { snapshot, start, count, pinned_sha },
            ) => {
                let expected = value.indexed_count.saturating_sub(*start).min(u64::from(*count));
                value.snapshot == *snapshot
                    && value.start == *start
                    && value.nodes.len() as u64 <= expected
                    && (!value.layout_pending || pinned_sha.is_some())
                    && (expected == 0 || value.layout_pending || !value.nodes.is_empty())
                    && value
                        .nodes
                        .iter()
                        .all(|node| sha(&node.sha) && node.parents.iter().all(|parent| sha(parent)))
                    && value
                        .nodes
                        .iter()
                        .map(|node| &node.sha)
                        .collect::<std::collections::BTreeSet<_>>()
                        .len()
                        == value.nodes.len()
                    && value.layout.len() == value.nodes.len()
                    && value.layout.iter().zip(&value.nodes).enumerate().all(
                        |(offset, (row, node))| {
                            row.sha == node.sha
                                && row.row as u64 == value.start + offset as u64
                                && row.lane as u64 <= value.indexed_count
                                && row.edges.iter().all(|edge| {
                                    sha(&edge.parent_sha)
                                        && node.parents.contains(&edge.parent_sha)
                                        && edge.parent_row > row.row
                                        && (edge.parent_row as u64) < value.indexed_count
                                        && (edge.parent_lane as u64) <= value.indexed_count
                                })
                        },
                    )
            }
            (Self::CommitPosition(_), ReadOperation::CommitPosition { .. }) => true,
            (Self::ResolveRevision(oid), ReadOperation::ResolveRevision { .. }) => sha(oid),
            (Self::ResolveMergeBase(oid), ReadOperation::ResolveMergeBase { .. }) => sha(oid),
            (
                Self::Remotes(_)
                | Self::ResolveRepositoryProviderLink(_)
                | Self::RemoteShow(_)
                | Self::BuildRebase(_)
                | Self::RebaseAvailability(_)
                | Self::ParseRebase(_)
                | Self::MergeConflicts(_)
                | Self::StructuralMergePaths(_)
                | Self::RebaseRecoveries(_)
                | Self::NativeRebaseInProgress(_)
                | Self::PreviewBranchIntegration(_)
                | Self::PreviewBranchIntegrationUndo(_)
                | Self::BranchIntegrationSessions(_)
                | Self::BranchIntegrationMovedCommits(_)
                | Self::BranchIntegrationConflicts(_)
                | Self::Worktrees(_)
                | Self::WorktreeState(_)
                | Self::WorktreeStates(_)
                | Self::Submodules(_)
                | Self::SubmoduleInspection(_)
                | Self::Subtrees(_)
                | Self::CommitIdentity(_)
                | Self::CommitPatch(_)
                | Self::DestructivePreview(_)
                | Self::CommitGraph(_)
                | Self::Branches(_)
                | Self::Tags(_)
                | Self::Status(_)
                | Self::StatusSnapshot(_)
                | Self::ChangeToken(_)
                | Self::Diff(_)
                | Self::DiffFiles(_)
                | Self::DiffStats(_)
                | Self::DiffFile(_)
                | Self::DiffPath(_)
                | Self::DiffContext(_)
                | Self::WorkingFile(_)
                | Self::Stashes(_)
                | Self::StashShowConfig(_)
                | Self::StashShowPatch(_)
                | Self::GraphPage(_)
                | Self::LogPage { .. }
                | Self::HistoryPurges(_),
                _,
            ) => true,
            _ => false,
        };
        if valid { Ok(()) } else { Err(invalid(INVALID_RESPONSE)) }
    }
}
