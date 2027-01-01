use super::{ReadOperation, ReadResult};
use crate::code_index::{MAX_CODE_HIT_TEXT_BYTES, MAX_CODE_QUERY_BYTES, MAX_CODE_SEARCH_LIMIT};
use shared_errors::{Error, Result};
use shared_types::dependency_actions::{
    MAX_PATHS_PER_PACKAGE, MAX_TREE_NODES, MAX_USAGE_TEXT_BYTES, MAX_USAGES, license_within_cap,
};
use shared_types::repository_insights::OwnershipGapUnavailability::{Limited, SyntaxUnknown};
use shared_types::repository_insights::{OwnershipGaps, RepositoryActivity};
use shared_types::{
    BumpTarget, DEPENDENCY_ECOSYSTEMS, DependencyInsightSelector, DependencyInventoryOutcome,
    DependencyOriginOutcome, HistoryIndexStatus, MAX_DEPENDENCY_INSIGHTS,
    MAX_DEPENDENCY_PATH_BYTES, MAX_DEPENDENCY_VERSION_BYTES,
};

const ACTIVITY_DAYS_PER_WEEK: usize = 7;
const ACTIVITY_HOURS_PER_DAY: usize = 24;
const ACTIVITY_LARGEST_LIMIT: usize = 20;
const ACTIVITY_SECONDS_PER_DAY: i64 = 86_400;
use shared_types::repository_insights::{
    HistorySizeOutcome, LargeHistoryBlob, SIZE_INSIGHT_LIMIT, SIZE_INSIGHT_PATH_BYTES,
    SIZE_INSIGHT_SCHEMA_VERSION,
};

const SNAPSHOT_BYTES: usize = 1024;
const MAX_GREP_PATTERN_BYTES: usize = 4096;
const RANGE_COUNT: u32 = 5000;
const HEAT_RANGE_COUNT: u32 = 256;
const DATE_BIN_COUNT: usize = 64;
const FILTER_REFS: usize = 10_000;
const REF_BYTES: usize = 4096;
const REVISION_BYTES: usize = 4096;
const SUBJECT_BYTES: usize = 16_384;
const STAGED_PATHS: usize = 10_000;
const STAGED_PATH_BYTES: usize = 4096;
const INSIGHT_SNAPSHOT_BYTES: usize = 64;
const FILE_PATH_BYTES: usize = 4096;
const DIRECTORY_SEPARATOR: char = '/';
const PATHSPEC_NEGATION: char = '!';
const TREE_MODES: [&str; 5] = ["040000", "100644", "100755", "120000", "160000"];
const OBJECT_KINDS: [&str; 4] = ["blob", "tree", "commit", "tag"];
const SHA_LENGTHS: [usize; 2] = [40, 64];
const REF_PREFIX: &str = "refs/";
const LOCAL_REF_PREFIX: &str = "refs/heads/";
const REMOTE_REF_PREFIX: &str = "refs/remotes/";
const TAG_REF_PREFIX: &str = "refs/tags/";
const INVALID_REQUEST: &str = "indexed history request is invalid";
const INVALID_RESPONSE: &str = "indexed history response is invalid";

fn file_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= FILE_PATH_BYTES
        && !path.starts_with('/')
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|component| !component.is_empty() && component != "." && component != "..")
}

fn optional_revision(revision: Option<&str>) -> bool {
    revision.is_none_or(|value| {
        !value.is_empty() && value.len() <= REVISION_BYTES && !value.chars().any(char::is_control)
    })
}

fn pathspecs_valid(pathspecs: &[String]) -> bool {
    pathspecs.len() <= STAGED_PATHS
        && pathspecs.iter().all(|spec| {
            file_path(spec.trim_end_matches(DIRECTORY_SEPARATOR))
                && !spec.starts_with(PATHSPEC_NEGATION)
        })
}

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
fn commit_range(
    value: &shared_types::CommitRange,
    snapshot: &str,
    start: u64,
    count: u32,
    pinned: bool,
) -> bool {
    let expected = value.indexed_count.saturating_sub(start).min(u64::from(count));
    value.snapshot == snapshot
        && value.start == start
        && value.nodes.len() as u64 <= expected
        && (!value.layout_pending || pinned)
        && (expected == 0 || value.layout_pending || !value.nodes.is_empty())
        && value
            .nodes
            .iter()
            .all(|node| sha(&node.sha) && node.parents.iter().all(|parent| sha(parent)))
        && value.nodes.iter().map(|node| &node.sha).collect::<std::collections::HashSet<_>>().len()
            == value.nodes.len()
        && value.layout.len() == value.nodes.len()
        && value.layout.iter().zip(&value.nodes).enumerate().all(|(offset, (row, node))| {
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
        })
}
fn first_window_preview(value: &shared_types::GraphPage) -> bool {
    value.nodes.len() <= RANGE_COUNT as usize
        && value.layout.len() == value.nodes.len()
        && value.snapshot_id.is_empty()
        && value.next_cursor.is_none()
        && !value.has_more
        && value.nodes.iter().all(|node| sha(&node.sha) && node.parents.iter().all(|p| sha(p)))
        && crate::graph_rows::open_lanes_valid(value)
        && value
            .layout
            .iter()
            .zip(&value.nodes)
            .enumerate()
            .all(|(offset, (row, node))| row.sha == node.sha && row.row == offset)
}
fn status(value: &HistoryIndexStatus) -> bool {
    snapshot(&value.snapshot)
        && value.total_count.is_none_or(|total| total >= value.indexed_count)
        && (!value.is_complete || value.total_count == Some(value.indexed_count))
        && value.refs.len() <= FILTER_REFS
        && value.refs.iter().all(|reference| {
            valid_seed_ref(&reference.full_name)
                && (reference.full_name.starts_with(LOCAL_REF_PREFIX)
                    || reference.full_name.starts_with(REMOTE_REF_PREFIX)
                    || reference.full_name.starts_with(TAG_REF_PREFIX))
                && sha(&reference.target_sha)
                && (!reference.is_head || reference.full_name.starts_with(LOCAL_REF_PREFIX))
        })
        && value.refs.iter().filter(|reference| reference.is_head).count() <= 1
        && value
            .refs
            .iter()
            .map(|reference| reference.full_name.as_str())
            .collect::<std::collections::HashSet<_>>()
            .len()
            == value.refs.len()
}
fn valid_seed_ref(name: &str) -> bool {
    name.len() <= REF_BYTES
        && (name.starts_with(REF_PREFIX) || engine_git::is_canonical_oid(name))
        && !name.chars().any(char::is_control)
}
fn owner_gap_directories(
    files: &[shared_types::repository_insights::OwnershipGapFile],
) -> Option<std::collections::BTreeMap<String, u32>> {
    let mut directories = std::collections::BTreeMap::<String, u32>::new();
    for file in files {
        for (index, _) in file.path.match_indices('/') {
            let count = directories.entry(file.path[..=index].to_owned()).or_default();
            *count = count.checked_add(1)?;
        }
    }
    Some(directories)
}
fn history_size(outcome: &HistorySizeOutcome) -> bool {
    let HistorySizeOutcome::Ready(report) = outcome else {
        return true;
    };
    if report.schema_version != SIZE_INSIGHT_SCHEMA_VERSION
        || report.snapshot.len() != INSIGHT_SNAPSHOT_BYTES
        || !sha(&report.snapshot)
        || report.blobs.len() > SIZE_INSIGHT_LIMIT
    {
        return false;
    }
    let mut paths = std::collections::BTreeSet::new();
    let mut oids = std::collections::BTreeSet::new();
    let head_oids: std::collections::BTreeSet<_> =
        report.blobs.iter().filter(|blob| blob.retained_at_head).map(|blob| &blob.oid).collect();
    let mut estimated = 0u64;
    for blob in &report.blobs {
        if !history_blob(blob)
            || (blob.at_head && !blob.retained_at_head)
            || blob.retained_at_head != head_oids.contains(&blob.oid)
            || !paths.insert((&blob.path, &blob.oid))
        {
            return false;
        }
        if !head_oids.contains(&blob.oid) && oids.insert(&blob.oid) {
            estimated = estimated.saturating_add(blob.size_bytes);
        }
    }
    report.blobs.windows(2).all(|pair| {
        pair[0].size_bytes > pair[1].size_bytes
            || (pair[0].size_bytes == pair[1].size_bytes
                && (&pair[0].path, &pair[0].oid) <= (&pair[1].path, &pair[1].oid))
    }) && estimated == report.estimated_reclaimable_bytes
}

fn history_blob(blob: &LargeHistoryBlob) -> bool {
    !blob.path.is_empty()
        && blob.path.len() <= SIZE_INSIGHT_PATH_BYTES
        && blob.path.trim() == blob.path
        && !blob.path.chars().any(char::is_control)
        && !blob.path.contains('\\')
        && blob.path.split('/').all(|segment| !matches!(segment, "" | "." | ".."))
        && sha(&blob.oid)
        && sha(&blob.first_commit)
        && sha(&blob.last_commit)
}
impl ReadOperation {
    pub fn remote_history_request(&self) -> Result<Self> {
        self.validate_indexed_history()?;
        Ok(match self {
            Self::ReleasePlan { .. } => {
                return Err(shared_errors::Error::Flow {
                    reason: shared_errors::FlowRejection::ReleaseNotAvailableHere,
                });
            }
            Self::MessageInsights { .. } => Self::MessageInsightsSample {},
            operation => operation.clone(),
        })
    }

    pub fn validate_indexed_history(&self) -> Result<()> {
        let valid = match self {
            Self::ReleasePlan { .. } => true,
            Self::ConfiguredPullPolicy {} => true,
            Self::RejectedPush { request, list_limit } => {
                (engine_git::PUSH_LOSS_LIST_LIMIT..=engine_git::PUSH_LOSS_EXPANDED_LIMIT)
                    .contains(list_limit)
                    && [&request.remote_name, &request.source_branch, &request.destination_branch]
                        .iter()
                        .all(|value| optional_revision(Some(value.as_str())))
                    && request.expected_remote_oid.as_deref().is_none_or(sha)
                    && request.expected_local_oid.as_deref().is_none_or(sha)
            }
            Self::MessageInsights { message } => message
                .as_ref()
                .is_none_or(|value| value.len() <= crate::message_insights::MESSAGE_MAX_BYTES),
            Self::MessageInsightsSample {} | Self::CommitMessageRules {} => true,
            Self::CurrentFileHotspots { .. } | Self::CurrentOwnershipGaps { .. } => true,
            Self::FileHotspots { snapshot: value, .. } => snapshot(value),
            Self::Coupling { paths } => {
                paths.len() <= crate::repository_insights::COUPLING_SELECTION_LIMIT
                    && paths
                        .iter()
                        .all(|path| crate::repository_insights::valid_selection_path(path))
            }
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
            Self::FirstWindowPreview { .. } => true,
            Self::CommitRange { snapshot: value, start, count, pinned_sha } => {
                snapshot(value)
                    && (1..=RANGE_COUNT).contains(count)
                    && start.checked_add(u64::from(*count)).is_some()
                    && pinned_sha
                        .as_ref()
                        .is_none_or(|value| crate::graph_layout::valid_pinned_sha(value))
            }
            Self::CommitPosition { snapshot: value, sha: oid } => snapshot(value) && sha(oid),
            Self::RevealCommit { snapshot: value, revision } => {
                snapshot(value)
                    && !revision.is_empty()
                    && revision.len() <= REVISION_BYTES
                    && !revision.chars().any(char::is_control)
            }
            Self::RepositoryActivity { snapshot: value, query } => {
                snapshot(value) && crate::repository_insights::validate_query(query).is_ok()
            }
            Self::GraphDateMap { snapshot: value } => snapshot(value),
            Self::GraphDateSelection { snapshot: value, from_timestamp, to_timestamp } => {
                snapshot(value) && from_timestamp <= to_timestamp
            }
            Self::GraphHeatRange { snapshot: value, start, count, .. } => {
                snapshot(value)
                    && (1..=HEAT_RANGE_COUNT).contains(count)
                    && start.checked_add(u64::from(*count)).is_some()
            }
            Self::ResolveMergeBase { base_sha, head_sha } => sha(base_sha) && sha(head_sha),
            Self::IsAncestor { ancestor_sha, descendant_sha } => {
                sha(ancestor_sha) && sha(descendant_sha)
            }
            Self::PossibleBisectCommits { bad, good, skipped, .. } => {
                sha(bad) && good.iter().chain(skipped).all(|value| sha(value))
            }
            Self::BranchHygiene { stale_after_days, .. }
            | Self::PrepareBranchCleanup { stale_after_days, .. } => {
                (crate::branch_hygiene::MIN_STALE_AFTER_DAYS
                    ..=crate::branch_hygiene::MAX_STALE_AFTER_DAYS)
                    .contains(stale_after_days)
            }
            Self::FileHistory { path, revision } => {
                file_path(path) && optional_revision(revision.as_deref())
            }
            Self::FileAtRevision { path, revision } => {
                file_path(path) && optional_revision(Some(revision))
            }
            Self::ListFiles { revision, pathspecs } => {
                pathspecs_valid(pathspecs) && optional_revision(revision.as_deref())
            }
            Self::ArchiveTree { revision, .. } => optional_revision(Some(revision)),
            Self::FormatCommits { commits, template, date } => {
                commits.len() <= FILTER_REFS
                    && commits.iter().all(|commit| sha(commit))
                    && template.len() <= REF_BYTES
                    && date.as_ref().is_none_or(|style| style.len() <= REF_BYTES)
            }
            Self::ListTree { revision, path, .. } => {
                optional_revision(Some(revision)) && pathspecs_valid(path.as_slice())
            }
            Self::Describe { spec } => {
                let globs = spec.matching.iter().chain(&spec.excluding);
                optional_revision(spec.revision.as_deref())
                    && spec.matching.len() + spec.excluding.len() <= FILTER_REFS
                    && globs.chain(&spec.dirty).all(|text| text.len() <= REF_BYTES)
            }
            Self::GrepTree { pattern, revision, pathspecs } => {
                !pattern.is_empty()
                    && pattern.len() <= MAX_GREP_PATTERN_BYTES
                    && pathspecs_valid(pathspecs)
                    && optional_revision(revision.as_deref())
            }
            Self::CodeSearch { query, limit } => {
                !query.is_empty()
                    && query.len() <= MAX_CODE_QUERY_BYTES
                    && (1..=MAX_CODE_SEARCH_LIMIT).contains(limit)
            }
            Self::CodeIndexBuild {} => true,
            Self::GraphRefsPage { request } => {
                snapshot(&request.snapshot_id) && request.offset <= FILTER_REFS as u32
            }
            Self::SubmoduleHistory { head, .. } => optional_revision(Some(head)),
            Self::FileBlame { path, revision } => {
                file_path(path) && optional_revision(revision.as_deref())
            }
            Self::ResolveHeadState {}
            | Self::ResolveHeadCommit {}
            | Self::AutomaticFetchStatus {}
            | Self::Remotes { .. }
            | Self::ResolveRepositoryProviderLink { .. }
            | Self::RemoteShow { .. }
            | Self::ConfiguredFetchRefspecs { .. }
            | Self::ConfiguredPushTarget {}
            | Self::PublishPushTarget { .. }
            | Self::BranchPushTarget { .. }
            | Self::PushMappedRemote { .. }
            | Self::BuildRebase { .. }
            | Self::HistoryReorderPreflight { .. }
            | Self::RebaseAvailability { .. }
            | Self::ParseRebase { .. }
            | Self::MergeRecovery {}
            | Self::MergeConflicts { .. }
            | Self::StructuralMergePaths { .. }
            | Self::RebaseRecoveries { .. }
            | Self::InProgressOperations {}
            | Self::WaitingRebaseStep {}
            | Self::PreviewBranchIntegration { .. }
            | Self::BranchIntegrationSessions {}
            | Self::BranchIntegrationMovedCommits { .. }
            | Self::BranchIntegrationConflicts { .. }
            | Self::Worktrees { .. }
            | Self::WorktreeState { .. }
            | Self::WorktreeStates { .. }
            | Self::PreviewBisect { .. }
            | Self::BisectStates {}
            | Self::Submodules { .. }
            | Self::SubmoduleInspection { .. }
            | Self::Subtrees { .. }
            | Self::ListSplitBlocks {}
            | Self::CommitIdentity { .. }
            | Self::CommitPatch { .. }
            | Self::DestructivePreview { .. }
            | Self::ContextTarget { .. }
            | Self::SubmoduleRefs { .. }
            | Self::CommitGraph { .. }
            | Self::Branches { .. }
            | Self::BranchRefs { .. }
            | Self::IssuePrefixSources {}
            | Self::BranchRemoteContainment { .. }
            | Self::Tags { .. }
            | Self::TagObject { .. }
            | Self::Status { .. }
            | Self::RefreshedStatus { .. }
            | Self::StatusSnapshot { .. }
            | Self::ChangeToken { .. }
            | Self::Diff { .. }
            | Self::WorktreeWipDiff { .. }
            | Self::DiffFiles { .. }
            | Self::DiffStats { .. }
            | Self::DiffFile { .. }
            | Self::LfsFilesLeft { .. }
            | Self::HistoryCut { .. }
            | Self::LfsDownloadInfo { .. }
            | Self::ImageBlob { .. }
            | Self::UassetSummary { .. }
            | Self::SoundBlob { .. }
            | Self::TableText { .. }
            | Self::ReviewFileDiff { .. }
            | Self::ReviewFiles { .. }
            | Self::DiffPath { .. }
            | Self::DiffContext { .. }
            | Self::WorkingFile { .. }
            | Self::Stashes { .. }
            | Self::StashShowConfig { .. }
            | Self::StashShowPatch { .. }
            | Self::GraphPage { .. }
            | Self::LogPage { .. }
            | Self::Changelog { .. }
            | Self::HistorySearch { .. }
            | Self::LocalReviewSnapshot { .. }
            | Self::LocalReviewDiff { .. }
            | Self::HistoryPurges {}
            | Self::HistorySize { .. }
            | Self::Discards {}
            | Self::ListUndoSteps {} => true,
            Self::DependencyInventory { ecosystems, .. } => {
                !ecosystems.is_empty()
                    && ecosystems.len() <= DEPENDENCY_ECOSYSTEMS.len()
                    && ecosystems
                        .iter()
                        .enumerate()
                        .all(|(index, kind)| !ecosystems[..index].contains(kind))
            }
            Self::DependencyTree { manifest, .. } => dependency_path(manifest),
            Self::DependencyPaths { identity, .. } | Self::DependencyLocations { identity, .. } => {
                dependency_identity(identity)
            }
            Self::DependencyUsages { query } => {
                query.validated().is_ok() && dependency_identity(&query.identity)
            }
            Self::DependencyBumpPlan { identity, target, .. } => {
                dependency_identity(identity)
                    && match target {
                        BumpTarget::Fixed(version) => {
                            !version.is_empty()
                                && version.len() <= MAX_DEPENDENCY_VERSION_BYTES
                                && !version.chars().any(char::is_control)
                        }
                        BumpTarget::Latest | BumpTarget::Wanted => true,
                    }
            }
            Self::DependencyOrigin { manifest, identity, .. } => {
                manifest == &identity.manifest_path
                    && (DependencyInsightSelector { identity: identity.clone(), version: None })
                        .validated()
                        .is_ok()
            }
            Self::UnmergedBranches { names } => {
                !names.is_empty()
                    && names.len() <= FILTER_REFS
                    && names.iter().all(|name| !name.is_empty() && name.len() <= REF_BYTES)
            }
            Self::ResolveRevision { revision, .. }
            | Self::BranchesContaining { revision }
            | Self::BundleVerify { file: revision }
            | Self::ReadObject { object: revision, .. } => {
                !revision.is_empty()
                    && revision.len() <= REVISION_BYTES
                    && !revision.chars().any(char::is_control)
            }
        };
        if valid { Ok(()) } else { Err(invalid(INVALID_REQUEST)) }
    }
}
fn dependency_identity(identity: &shared_types::DependencyIdentity) -> bool {
    (DependencyInsightSelector { identity: identity.clone(), version: None }).validated().is_ok()
}

fn dependency_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= MAX_DEPENDENCY_PATH_BYTES
        && !path.contains(['\\', ':'])
        && !path.chars().any(char::is_control)
        && path.split('/').all(|part| !part.is_empty() && part != "." && part != "..")
}

impl ReadResult {
    pub fn settle_remote_history(self, request: &ReadOperation) -> Result<Self> {
        self.validate_indexed_history(&request.remote_history_request()?)?;
        Ok(match (self, request) {
            (Self::MessageInsightsSample(sample), ReadOperation::MessageInsights { message }) => {
                Self::MessageInsights(crate::message_insights::analyze_sample(
                    &sample,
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
            (Self::MessageInsights(_), ReadOperation::MessageInsights { .. }) => true,
            (Self::MessageInsightsSample(value), ReadOperation::MessageInsightsSample {}) => {
                value.bound == crate::message_insights::SAMPLE_LIMIT
                    && value.subjects.len() <= value.bound as usize
                    && value.subjects.iter().all(|subject| subject.len() <= SUBJECT_BYTES)
                    && value.staged_paths.len() <= STAGED_PATHS
                    && value.staged_paths.iter().all(|path| path.len() <= STAGED_PATH_BYTES)
            }
            (
                Self::OwnershipGaps(OwnershipGaps::Available {
                    since,
                    codeowners_path,
                    files,
                    directories,
                }),
                ReadOperation::CurrentOwnershipGaps { since: requested, provider_kind },
            ) => {
                *since == *requested
                    && provider_kind.is_some_and(|kind| {
                        codeowners_path.as_ref().is_none_or(|path| {
                            crate::ownership_gaps::codeowners_paths(kind).contains(&path.as_str())
                        })
                    })
                    && files.len() <= crate::file_hotspots::MAX_HOTSPOT_FILES
                    && files.iter().all(|file| {
                        !file.path.is_empty()
                            && file.path.len() <= crate::file_hotspots::MAX_HOTSPOT_PATH_BYTES
                            && !file.path.chars().any(char::is_control)
                            && file
                                .path
                                .split('/')
                                .all(|part| !part.is_empty() && part != "." && part != "..")
                            && file.commit_count >= crate::file_hotspots::HOTSPOT_COMMIT_FLOOR
                            && file.insertions.saturating_add(file.deletions)
                                >= crate::file_hotspots::HOTSPOT_LINE_FLOOR
                    })
                    && files
                        .iter()
                        .map(|file| &file.path)
                        .collect::<std::collections::BTreeSet<_>>()
                        .len()
                        == files.len()
                    && owner_gap_directories(files).is_some_and(|expected| {
                        directories.len() == expected.len()
                            && directories.iter().zip(expected).all(|(directory, (path, count))| {
                                directory.path == path && directory.uncovered_hotspot_files == count
                            })
                    })
            }
            (
                Self::OwnershipGaps(
                    OwnershipGaps::IndexBuilding
                    | OwnershipGaps::SnapshotReplaced
                    | OwnershipGaps::Unavailable { reason: SyntaxUnknown },
                ),
                ReadOperation::CurrentOwnershipGaps { .. },
            ) => true,
            (
                Self::OwnershipGaps(
                    OwnershipGaps::Unavailable { reason: Limited(reason) }
                    | OwnershipGaps::RepositoryUnavailable { reason },
                ),
                ReadOperation::CurrentOwnershipGaps { .. },
            ) => {
                !reason.is_empty()
                    && reason.len() <= crate::file_hotspots::MAX_HOTSPOT_PATH_BYTES
                    && !reason.chars().any(char::is_control)
            }
            (
                Self::FileHotspots(crate::file_hotspots::FileHotspots::Available { since, files }),
                ReadOperation::CurrentFileHotspots { since: requested }
                | ReadOperation::FileHotspots { since: requested, .. },
            ) => {
                *since == *requested
                    && files.len() <= crate::file_hotspots::MAX_HOTSPOT_FILES
                    && files.iter().all(|file| {
                        !file.path.is_empty()
                            && file.path.len() <= crate::file_hotspots::MAX_HOTSPOT_PATH_BYTES
                            && !file.path.chars().any(char::is_control)
                            && file.commit_count > 0
                            && file.last_touch >= *since
                            && file.hotspot
                                == (file.commit_count >= crate::file_hotspots::HOTSPOT_COMMIT_FLOOR
                                    && file.insertions.saturating_add(file.deletions)
                                        >= crate::file_hotspots::HOTSPOT_LINE_FLOOR)
                    })
                    && files.windows(2).all(|pair| {
                        crate::file_hotspots::hotspot_order(&pair[0], &pair[1])
                            != std::cmp::Ordering::Greater
                    })
                    && files
                        .iter()
                        .map(|file| &file.path)
                        .collect::<std::collections::BTreeSet<_>>()
                        .len()
                        == files.len()
            }
            (
                Self::FileHotspots(
                    crate::file_hotspots::FileHotspots::IndexBuilding
                    | crate::file_hotspots::FileHotspots::SnapshotReplaced,
                ),
                ReadOperation::CurrentFileHotspots { .. } | ReadOperation::FileHotspots { .. },
            ) => true,
            (
                Self::FileHotspots(crate::file_hotspots::FileHotspots::Unavailable { reason }),
                ReadOperation::CurrentFileHotspots { .. } | ReadOperation::FileHotspots { .. },
            ) => {
                !reason.is_empty()
                    && reason.len() <= crate::file_hotspots::MAX_HOTSPOT_PATH_BYTES
                    && !reason.chars().any(char::is_control)
            }
            (Self::Coupling(sample), ReadOperation::Coupling { .. }) => match sample {
                crate::repository_insights::CouplingSample::Unavailable { .. } => true,
                crate::repository_insights::CouplingSample::Ready { window_commits, commits } => {
                    *window_commits <= engine_git::COUPLING_WINDOW as u32
                        && commits.len() <= *window_commits as usize
                        && commits.iter().all(|commit| {
                            commit.len() <= engine_git::COUPLING_FILE_CAP
                                && commit.iter().all(|path| {
                                    crate::repository_insights::valid_selection_path(path)
                                })
                        })
                }
            },
            (Self::CommitIndexStatus(value), ReadOperation::CommitIndexStatus { .. }) => {
                status(value)
            }
            (Self::CommitIndexProgress(value), ReadOperation::CommitIndexProgress { snapshot }) => {
                status(value) && value.snapshot == *snapshot
            }
            (
                Self::CommitRange(value),
                ReadOperation::CommitRange { snapshot, start, count, pinned_sha },
            ) => commit_range(value, snapshot, *start, *count, pinned_sha.is_some()),
            (Self::FirstWindowPreview(value), ReadOperation::FirstWindowPreview { .. }) => {
                first_window_preview(value)
            }
            (Self::CommitPosition(_), ReadOperation::CommitPosition { .. }) => true,
            (Self::RevealCommit(value), ReadOperation::RevealCommit { snapshot, .. }) => {
                sha(&value.sha)
                    && value.range.as_ref().is_none_or(|range| {
                        commit_range(
                            range,
                            snapshot,
                            range.start,
                            crate::history_reveal::REVEAL_WINDOW_ROWS,
                            false,
                        )
                    })
            }
            (
                Self::RepositoryActivity(RepositoryActivity::Ready {
                    snapshot: actual,
                    indexed_count,
                    is_complete,
                    counts_complete,
                    line_indexed_count,
                    lines_complete,
                    calendar,
                    punch_card,
                    volume,
                    largest,
                    matches,
                    ..
                }),
                ReadOperation::RepositoryActivity { snapshot: requested, query },
            ) => {
                actual == requested
                    && (!*is_complete || *counts_complete && *lines_complete)
                    && line_indexed_count <= indexed_count
                    && calendar.len() as i64 <= query.through_day - query.from_day + 1
                    && calendar.windows(2).all(|pair| pair[0].day < pair[1].day)
                    && calendar.iter().all(|day| {
                        day.day >= query.from_day && day.day <= query.through_day && day.commits > 0
                    })
                    && punch_card.len() == ACTIVITY_DAYS_PER_WEEK * ACTIVITY_HOURS_PER_DAY
                    && punch_card.iter().all(|cell| {
                        usize::from(cell.weekday) < ACTIVITY_DAYS_PER_WEEK
                            && usize::from(cell.hour) < ACTIVITY_HOURS_PER_DAY
                    })
                    && punch_card
                        .iter()
                        .map(|cell| (cell.weekday, cell.hour))
                        .collect::<std::collections::BTreeSet<_>>()
                        .len()
                        == punch_card.len()
                    && volume.len() <= calendar.len()
                    && volume.windows(2).all(|pair| pair[0].start_day < pair[1].start_day)
                    && largest.len() <= ACTIVITY_LARGEST_LIMIT
                    && largest.iter().all(|commit| {
                        sha(&commit.sha)
                            && commit.timestamp.div_euclid(ACTIVITY_SECONDS_PER_DAY)
                                >= query.from_day
                            && commit.timestamp.div_euclid(ACTIVITY_SECONDS_PER_DAY)
                                <= query.through_day
                    })
                    && matches.as_ref().is_none_or(|selection| {
                        query.selection.as_ref().is_some_and(|request| {
                            selection.commits.len() <= request.limit as usize
                                && selection.commits.iter().all(|commit| {
                                    sha(&commit.sha)
                                        && commit.timestamp.div_euclid(ACTIVITY_SECONDS_PER_DAY)
                                            >= request.from_day
                                        && commit.timestamp.div_euclid(ACTIVITY_SECONDS_PER_DAY)
                                            <= request.through_day
                                })
                        })
                    })
                    && query.selection.is_some() == matches.is_some()
                    && calendar
                        .iter()
                        .try_fold(0_u64, |total, day| total.checked_add(day.commits))
                        .is_some_and(|total| total <= *indexed_count)
            }
            (
                Self::RepositoryActivity(RepositoryActivity::Building),
                ReadOperation::RepositoryActivity { .. },
            ) => true,
            (
                Self::RepositoryActivity(RepositoryActivity::Unavailable { .. }),
                ReadOperation::RepositoryActivity { .. },
            ) => true,
            (Self::GraphDateMap(value), ReadOperation::GraphDateMap { snapshot }) => {
                let layout =
                    store::GraphDateBins::new(value.earliest_timestamp, value.latest_timestamp)
                        .map_err(|_| invalid(INVALID_RESPONSE))?;
                value.snapshot == *snapshot
                    && value.bins.len() <= DATE_BIN_COUNT
                    && (value.indexed_count == 0) == value.bins.is_empty()
                    && (value.indexed_count == 0 || value.bins.len() == layout.bin_count())
                    && value.bins.iter().enumerate().all(|(index, bin)| {
                        layout.bounds(index).is_ok_and(|(start, _)| bin.start_timestamp == start)
                    })
                    && value.bins.iter().try_fold(0_u64, |total, bin| total.checked_add(bin.count))
                        == Some(value.indexed_count)
            }
            (
                Self::GraphDateSelection(value),
                ReadOperation::GraphDateSelection { snapshot, from_timestamp, to_timestamp },
            ) => {
                value.snapshot == *snapshot
                    && value.from_timestamp == *from_timestamp
                    && value.to_timestamp == *to_timestamp
                    && value.first_position.is_some() == value.last_position.is_some()
                    && value
                        .first_position
                        .zip(value.last_position)
                        .is_none_or(|(first, last)| first <= last && last < value.indexed_count)
            }
            (
                Self::GraphHeatRange(value),
                ReadOperation::GraphHeatRange { snapshot, start, count, metric },
            ) => {
                value.snapshot == *snapshot
                    && value.start == *start
                    && value.metric == *metric
                    && value.points.len() <= *count as usize
                    && value
                        .points
                        .iter()
                        .enumerate()
                        .all(|(offset, point)| point.position == *start + offset as u64)
            }
            (Self::GraphRefsPage(page), ReadOperation::GraphRefsPage { request }) => {
                let end = request.offset.checked_add(page.refs.len() as u32);
                page.snapshot_id == request.snapshot_id
                    && page.total_refs <= FILTER_REFS as u32
                    && end.is_some_and(|end| {
                        end <= page.total_refs
                            && if end == page.total_refs {
                                page.next_offset.is_none()
                            } else {
                                !page.refs.is_empty() && page.next_offset == Some(end)
                            }
                    })
                    && page.refs.iter().all(|reference| {
                        valid_seed_ref(&reference.full_name)
                            && (reference.full_name.starts_with(LOCAL_REF_PREFIX)
                                || reference.full_name.starts_with(REMOTE_REF_PREFIX)
                                || reference.full_name.starts_with(TAG_REF_PREFIX))
                            && sha(&reference.target_sha)
                            && (!reference.is_head
                                || reference.full_name.starts_with(LOCAL_REF_PREFIX))
                    })
                    && page.refs.iter().filter(|reference| reference.is_head).count() <= 1
                    && page
                        .refs
                        .iter()
                        .map(|reference| &reference.full_name)
                        .collect::<std::collections::HashSet<_>>()
                        .len()
                        == page.refs.len()
            }
            (Self::RejectedPush(value), ReadOperation::RejectedPush { request, list_limit }) => {
                sha(&value.local_oid)
                    && (request.destination_branch == value.branch_name
                        || request.destination_branch.strip_prefix(LOCAL_REF_PREFIX)
                            == Some(value.branch_name.as_str()))
                    && !value.remote_url.is_empty()
                    && value.remote_oid.as_deref().is_none_or(sha)
                    && match &value.comparison {
                        shared_types::RemoteCommitLoss::Unknown => true,
                        shared_types::RemoteCommitLoss::Cut { at_least } => {
                            value.remote_oid.is_some()
                                && *at_least <= engine_git::PUSH_LOSS_MAX_COMMITS + 1
                        }
                        shared_types::RemoteCommitLoss::Known { commits, total, lost_total } => {
                            value.remote_oid.is_some()
                                && commits.len() == (*total).min(*list_limit)
                                && *total <= engine_git::PUSH_LOSS_MAX_COMMITS + 1
                                && lost_total <= total
                                && commits.iter().all(|commit| {
                                    sha(&commit.oid)
                                        && commit.subject.len() <= SUBJECT_BYTES
                                        && commit.author.len() <= SUBJECT_BYTES
                                })
                                && commits.iter().filter(|commit| commit.would_be_lost).count()
                                    <= *lost_total
                        }
                    }
            }
            (Self::ResolveHeadState((oid, branch)), ReadOperation::ResolveHeadState {}) => {
                oid.as_deref().is_none_or(sha) && optional_revision(branch.as_deref())
            }
            (Self::ResolveHeadCommit(oid), ReadOperation::ResolveHeadCommit {}) => {
                oid.as_deref().is_none_or(sha)
            }
            (Self::ResolveRevision(oid), ReadOperation::ResolveRevision { .. }) => sha(oid),
            (Self::ResolveMergeBase(oid), ReadOperation::ResolveMergeBase { .. }) => sha(oid),
            (Self::IsAncestor(_), ReadOperation::IsAncestor { .. }) => true,
            (Self::HistorySize(outcome), ReadOperation::HistorySize { .. }) => {
                history_size(outcome)
            }
            (Self::DependencyInventory(outcome), ReadOperation::DependencyInventory { .. }) => {
                match outcome {
                    DependencyInventoryOutcome::Ready(read) => {
                        sha(&read.inventory.revision_oid)
                            && read.inventory.nodes.len() <= MAX_DEPENDENCY_INSIGHTS
                            && read.direct.len() <= MAX_DEPENDENCY_INSIGHTS
                    }
                    DependencyInventoryOutcome::Unavailable { .. } => true,
                }
            }
            (Self::DependencyOrigin(outcome), ReadOperation::DependencyOrigin { .. }) => {
                match outcome {
                    DependencyOriginOutcome::Found(origin) => {
                        sha(&origin.commit_oid) && origin.summary.len() <= SUBJECT_BYTES
                    }
                    DependencyOriginOutcome::Absent
                    | DependencyOriginOutcome::Unknown
                    | DependencyOriginOutcome::Unavailable { .. } => true,
                }
            }
            (Self::DependencyTree(view), ReadOperation::DependencyTree { .. }) => {
                view.nodes.len() <= MAX_TREE_NODES
                    && view.roots.iter().all(|root| (*root as usize) < view.nodes.len())
                    && view.nodes.iter().all(|node| {
                        node.children.iter().all(|child| (*child as usize) < view.nodes.len())
                            && node.license.as_deref().is_none_or(license_within_cap)
                    })
            }
            (Self::DependencyPaths(paths), ReadOperation::DependencyPaths { .. }) => {
                paths.len() <= MAX_PATHS_PER_PACKAGE
            }
            (Self::DependencyLocations(_), ReadOperation::DependencyLocations { .. }) => true,
            (Self::DependencyUsages(report), ReadOperation::DependencyUsages { .. }) => {
                report.usages.len() <= MAX_USAGES
                    && report.usages.iter().all(|usage| usage.text.len() <= MAX_USAGE_TEXT_BYTES)
            }
            (Self::DependencyBumpPlan(plan), ReadOperation::DependencyBumpPlan { .. }) => {
                plan.validated().is_ok()
            }
            (Self::HistorySearch(value), ReadOperation::HistorySearch { .. }) => {
                value.examined <= engine_git::MAX_HISTORY_SEARCH_COMMITS
                    && value.hits.len() <= engine_git::MAX_HISTORY_SEARCH_HITS
                    && value.hits.len() <= value.examined as usize
                    && (!value.truncated
                        || value.examined == engine_git::MAX_HISTORY_SEARCH_COMMITS
                        || value.hits.len() == engine_git::MAX_HISTORY_SEARCH_HITS)
                    && value.hits.iter().all(|hit| {
                        engine_git::is_canonical_oid(&hit.sha)
                            && hit.summary.chars().count()
                                <= engine_git::MAX_HISTORY_SEARCH_SUMMARY_CHARS
                    })
                    && value
                        .hits
                        .iter()
                        .map(|hit| &hit.sha)
                        .collect::<std::collections::BTreeSet<_>>()
                        .len()
                        == value.hits.len()
            }
            (Self::ListFiles(paths), ReadOperation::ListFiles { .. }) => {
                paths.iter().all(|path| file_path(path))
            }
            (Self::ListTree(entries), ReadOperation::ListTree { .. }) => {
                entries.len() <= engine_git::MAX_TREE_ENTRIES
                    && entries.iter().all(|entry| {
                        file_path(&entry.path)
                            && TREE_MODES.contains(&entry.mode.as_str())
                            && OBJECT_KINDS.contains(&entry.kind.as_str())
                            && engine_git::is_canonical_oid(&entry.oid)
                    })
            }
            (Self::Archive(archive), ReadOperation::ArchiveTree { .. }) => {
                archive.bytes.len() <= engine_git::MAX_ARCHIVE_BYTES
            }
            (Self::Describe(_), ReadOperation::Describe { .. }) => true,
            (Self::FormattedCommits(texts), ReadOperation::FormatCommits { commits, .. }) => {
                texts.len() == commits.len()
            }
            (Self::GrepTree(report), ReadOperation::GrepTree { .. }) => {
                report.matches.len() <= engine_git::MAX_GREP_MATCHES
                    && report.matches.iter().all(|found| {
                        file_path(&found.path) && found.line > 0 && !found.text.contains('\n')
                    })
            }
            (Self::CodeSearch(report), ReadOperation::CodeSearch { limit, .. }) => {
                report.hits.len() <= *limit as usize
                    && report.hits.iter().all(|hit| {
                        file_path(&hit.path)
                            && engine_git::is_canonical_oid(&hit.blob_oid)
                            && (1..=hit.last_line).contains(&hit.first_line)
                            && hit.score.is_finite()
                            && hit.text.len() <= MAX_CODE_HIT_TEXT_BYTES
                    })
            }
            (Self::ListSplitBlocks(value), ReadOperation::ListSplitBlocks {}) => value.is_valid(),
            (Self::CodeIndexBuild(_), ReadOperation::CodeIndexBuild {}) => true,
            (Self::ReadObject(read), ReadOperation::ReadObject { .. }) => {
                OBJECT_KINDS.contains(&read.kind.as_str())
            }
            (
                Self::BundleVerify(_)
                | Self::AutomaticFetchStatus(_)
                | Self::Remotes(_)
                | Self::ResolveRepositoryProviderLink(_)
                | Self::RemoteShow(_)
                | Self::ConfiguredFetchRefspecs(_)
                | Self::ConfiguredPullPolicy(_)
                | Self::ConfiguredPushTarget(_)
                | Self::PublishPushTarget(_)
                | Self::BranchPushTarget(_)
                | Self::PushMappedRemote(_)
                | Self::BuildRebase(_)
                | Self::HistoryReorderPreflight(_)
                | Self::RebaseAvailability(_)
                | Self::ParseRebase(_)
                | Self::MergeRecovery(_)
                | Self::MergeConflicts(_)
                | Self::StructuralMergePaths(_)
                | Self::RebaseRecoveries(_)
                | Self::InProgressOperations(_)
                | Self::WaitingRebaseStep(_)
                | Self::PreviewBranchIntegration(_)
                | Self::BranchIntegrationSessions(_)
                | Self::BranchIntegrationMovedCommits(_)
                | Self::BranchIntegrationConflicts(_)
                | Self::Worktrees(_)
                | Self::WorktreeState(_)
                | Self::WorktreeStates(_)
                | Self::PreviewBisect(_)
                | Self::PossibleBisectCommits(_)
                | Self::BisectStates(_)
                | Self::Submodules(_)
                | Self::SubmoduleInspection(_)
                | Self::Subtrees(_)
                | Self::CommitIdentity(_)
                | Self::CommitPatch(_)
                | Self::DestructivePreview(_)
                | Self::ContextTarget(_)
                | Self::UnmergedBranches(_)
                | Self::SubmoduleRefs(_)
                | Self::CommitGraph(_)
                | Self::Branches(_)
                | Self::IssuePrefixSources(_)
                | Self::BranchHygiene(_)
                | Self::PrepareBranchCleanup(_)
                | Self::Tags(_)
                | Self::TagObject(_)
                | Self::Status(_)
                | Self::StatusSnapshot(_)
                | Self::ChangeToken(_)
                | Self::Diff(_)
                | Self::DiffFiles(_)
                | Self::DiffStats(_)
                | Self::DiffFile(_)
                | Self::LfsFilesLeft(_)
                | Self::HistoryCut(_)
                | Self::LfsDownloadInfo(_)
                | Self::ImageBlob(_)
                | Self::UassetSummary(_)
                | Self::SoundBlob(_)
                | Self::TableText(_)
                | Self::ReviewFileDiff(_)
                | Self::ReviewFiles(_)
                | Self::DiffPath(_)
                | Self::DiffContext(_)
                | Self::WorkingFile(_)
                | Self::FileHistory(_)
                | Self::FileAtRevision(_)
                | Self::Archive(_)
                | Self::FileBlame(_)
                | Self::Stashes(_)
                | Self::StashShowConfig(_)
                | Self::StashShowPatch(_)
                | Self::GraphPage(_)
                | Self::LogPage { .. }
                | Self::LocalReviewSnapshot(_)
                | Self::LocalReviewDiff(_)
                | Self::HistoryPurges(_)
                | Self::Discards(_)
                | Self::ListUndoSteps(_),
                _,
            ) => true,
            _ => false,
        };
        if valid { Ok(()) } else { Err(invalid(INVALID_RESPONSE)) }
    }
}
