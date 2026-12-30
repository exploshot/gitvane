mod branch;

mod checks;

mod journal;

mod recovery;

mod replay;

mod snapshot;

use branch::{
    find_registration, names_same_checkout, registered_worktree, remove_backup_checkout,
    restore_recovery_checkout,
};

pub use branch::{
    cleanup_branch, clear_merge_cleanup_record, merge_cleanup_candidate, read_merge_cleanup_record,
    record_merge_cleanup, stage_branch_cleanup, validate_merge_cleanup_branch,
};

use checks::{
    check_cleanup_worktree, check_submodule_work, operation_holds_branch, partial_failure, refused,
    validate_linked_worktree_for_stage,
};

pub(crate) use checks::{
    cleanup_worktree_blocker, first_dirty_submodule, is_hidden, linked_worktree_has_changes,
    operation_claims_branch,
};

use journal::{
    cleanup_git_error, cleanup_operation_active, clear_finder_metadata_destination,
    unrecorded_entry_requires_attention,
};

pub(crate) use journal::invalid_cleanup;

#[cfg(unix)]
pub(crate) use journal::{is_staged_tree_depth_error, staged_tree_depth_path};

#[cfg(unix)]
use journal::{
    blocked_by_foreign_entry, cleanup_step, create_merge_cleanup_staging_root,
    merge_cleanup_identity, merge_cleanup_intent_path, merge_cleanup_journal_temporary_prefix,
    merge_cleanup_metadata, merge_cleanup_pointer_path, merge_cleanup_staging_root,
    read_merge_cleanup_bytes, read_merge_cleanup_intent, read_merge_cleanup_journal,
    read_merge_cleanup_pointer, remove_merge_cleanup_intent,
    remove_merge_cleanup_journal_temporaries, remove_unrecorded_merge_cleanup_staging,
    rename_cleanup_checkout, restore_checkout_head, sorted_directory_names, sync_cleanup_directory,
    validate_cleanup, validate_cleanup_metadata, write_merge_cleanup_intent,
    write_merge_cleanup_journal, write_merge_cleanup_pointer,
};

#[cfg(unix)]
pub use journal::merge_cleanup_journal_path;

#[cfg(unix)]
use recovery::{
    abandon_merge_cleanup_record, cleanup_record_orphaned, discover_merge_cleanup_scope,
};

#[cfg(unix)]
pub(crate) use recovery::{collect_merge_cleanup_recovery, replay_merge_cleanup_quarantines};

pub use recovery::abandon_merge_cleanup;

#[cfg(unix)]
use replay::{
    bind_merge_cleanup_scope, checkout_registered, cleanup_recovery_error,
    cleanup_replay_requires_abandonment, is_prune_snapshot_name,
    read_validated_merge_cleanup_intent, remove_recorded_merge_cleanup_backup,
    replay_merge_cleanup_pointer, replay_merge_cleanup_staging_intent, sweep_prune_snapshot,
    validate_merge_cleanup_directories, validate_merge_cleanup_owner, validate_merge_cleanup_scope,
    validate_pruned_cleanup_gitlink,
};

#[cfg(unix)]
pub use snapshot::{move_merge_cleanup_recovery_with, stage_merge_cleanup_worktree_with};

#[cfg(not(unix))]
use snapshot::stage_linked_worktree;

#[cfg(target_os = "macos")]
use snapshot::path_is_immutable;

#[cfg(not(target_os = "macos"))]
use snapshot::path_is_immutable;

use snapshot::{link_checkout, restore_staged_worktree, verify_snapshot_checkout};

pub use snapshot::recovery_checkout_with;

#[cfg(unix)]
use snapshot::{
    finish_merge_cleanup_stage, record_incomplete_merge_cleanup_backup,
    remove_merge_cleanup_staging_root_after_replay, remove_merge_cleanup_staging_root_if_empty,
};

use std::io::{self, BufRead, Read};
use std::path::{Path, PathBuf};

use git2::{
    BranchType, Delta, DiffDelta, DiffOptions, ErrorCode, Index, IndexEntry,
    IndexEntryExtendedFlag, IndexEntryFlag, Oid, Repository, RepositoryState, WorktreeLockStatus,
};
use serde::{Deserialize, Serialize};
use shared_errors::{Error, MergeCleanupCheck as CleanupCheck, NestedReason};
use shared_types::{BranchHygieneVerdict, MergeCleanup};

use crate::diff::head_tree;
use crate::external_filter::comparing_edits;
use crate::git_environment::{GitEnvironmentPolicy, optional_config};
use crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX;
use crate::repository::{git_err, open_repository, open_repository_path};
use crate::staged_directory_removal::{FINDER_FILE, SnapshotEntry, SnapshotKind, VerifiedCheckout};
#[cfg(unix)]
use crate::staged_directory_removal::{
    MAX_STAGED_TREE_DEPTH, QuarantineReconciliation, SNAPSHOT_ROOT_QUARANTINE_NAME,
    StagedQuarantineIdentity, reconcile_recorded_snapshot_quarantine,
    record_staged_checkout_snapshot, remove_recorded_snapshot_directory,
    remove_staged_directory_until_done, remove_staged_directory_without_checkout,
};
use crate::status::worktree_ignored_path_count;
use crate::submodule_removal::{
    normalized_join, submodule_history_block, tags_confirmation_required,
};
#[cfg(unix)]
use crate::worktrees::{RemovalIdentity, move_to_removal_staging, removal_identity};
use crate::worktrees::{
    StagedWorktreeRemoval, finish_staged_worktree_removal, get_worktree_state, list_worktrees,
    refuse_nested_worktree,
};

const OPERATION: &str = "merge_cleanup";
const RECORD: &str = "gitvane-merge-cleanup.json";
const MAX_RECORD_BYTES: u64 = 64 * 1024;
const RECORD_TOO_LARGE: &str = "merge cleanup record exceeds its bound";
const MERGE_HEAD: &str = "MERGE_HEAD";
const MERGE_HEAD_LINE_FEED_BYTES: u64 = 1;
const MAX_MERGE_HEAD_BYTES: u64 =
    crate::validation::MAX_OID_HEX_LEN as u64 + MERGE_HEAD_LINE_FEED_BYTES;
const MERGE_HEAD_TOO_LARGE: &str = "MERGE_HEAD exceeds its bound";
const CURRENT_BRANCH: &str = "the current branch cannot be cleaned up";
const NOT_LOCAL_BRANCH: &str = "cleanup requires a local branch";
const TIP_MOVED: &str = "the merged branch moved after the merge started";
const NOT_MERGED: &str = "the branch tip is not an ancestor of HEAD";
const CLASSIFICATION_CHANGED: &str = "the branch classification changed after the report was read";
const BASE_MOVED: &str = "the base branch moved after the report was read";
const BASE_BRANCH: &str = "the base branch cannot be cleaned up";
const MULTIPLE_WORKTREES: &str = "the branch is checked out in multiple worktrees";
const MULTIPLE_BRANCHES: &str = "multiple local branches match MERGE_HEAD";
const NO_BRANCH: &str = "no local branch matches MERGE_HEAD";
const OPERATION_ACTIVE: &str = "another worktree has an operation in progress";
const REBASE_BRANCH_FILES: [&str; 3] =
    ["rebase-merge/head-name", "rebase-merge/update-refs", "rebase-apply/head-name"];
const BISECT_START: &str = "BISECT_START";
const MAX_OPERATION_CLAIM_LINE_BYTES: u64 = 4096;
const OPERATION_CLAIM_LINE_TOO_LONG: &str = "operation claim file line exceeds its bound";
const REF_OPERATION: &str = "find checked out branches";
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SubmoduleStatus {
    Include,
    Ignore,
}

const MODULES_DIRECTORY: &str = "modules";
const GITLINK_MODE: u32 = 0o160000;
const GITDIR_FILE_PREFIX: &str = "gitdir: ";
const GITDIR_FILE_INVALID: &str = "initialized submodule has an unreadable gitdir file";
const CHECKOUT_REQUIRED: &str = "linked worktree has no checkout directory";
const SUBMODULE_GIT_ENTRY: &str = ".git";
const TRUST_CTIME: &str = "[core]\ntrustctime = true\n";
const SPARSE_CHECKOUT_KEY: &str = "core.sparseCheckout";
const DIRECTORY_SUFFIX: &[u8] = b"/";
const HOOK_NAME: &str = "reference-transaction";
const HOOK_ACTIVE: &str = "linked worktree cleanup cannot run with a reference-transaction hook";
const STAGING_PREFIX: &str = "gitvane-merge-cleanup-";
#[cfg(unix)]
const STAGING_ROOT_PREFIX: &str = "gitvane-merge-cleanup-staging-";
#[cfg(unix)]
const JOURNAL_POINTER_PREFIX: &str = "gitvane-merge-cleanup-journal-";
#[cfg(unix)]
const STAGING_INTENT_PREFIX: &str = "gitvane-merge-cleanup-intent-";
#[cfg(unix)]
const JOURNAL_SUFFIX: &str = ".json";
#[cfg(unix)]
const SNAPSHOT_DIRECTORY_SUFFIX_LENGTH: usize = 6;
#[cfg(unix)]
const STAGING_NONCE_BYTES: usize = 16;
const APPLEDOUBLE_PREFIX: &str = "._";
const STAGED_CHECKOUT: &str = "checkout";
const RECOVERY_CHECKOUT: &str = "recovery";
const WORKTREE_GIT_METADATA: &str = ".git";
const INDEX_STAGE_NORMAL: i32 = 0;
#[cfg(unix)]
const QUARANTINE_RECORD_VERSION: u8 = 2;
#[cfg(unix)]
const MAX_QUARANTINE_RECORD_BYTES: u64 = 64 * 1024 * 1024;
const SNAPSHOT_CHANGED: &str = "linked worktree changed after its clean snapshot";
const READ_ONLY_CHECKOUT: &str = "linked worktree contains a read-only directory";
const IMMUTABLE_CHECKOUT: &str = "linked worktree contains an immutable path";
const UNSUPPORTED_CHECKOUT_ENTRY: &str = "linked worktree contains an unsupported file type";
#[cfg(unix)]
const CHECKOUT_GITLINK: &str = ".git";
#[cfg(unix)]
const GITLINK_PREFIX: &str = "gitdir: ";
#[cfg(unix)]
const MAX_GITLINK_BYTES: u64 = 64 * 1024;
const HEAD_REFERENCE: &str = "HEAD";
#[cfg(unix)]
const HEAD_DETACH_REFLOG_PREFIX: &str = "checkout: moving from ";
#[cfg(unix)]
const HEAD_DETACH_REFLOG_SEPARATOR: &str = " to ";
const WORKTREE_ADMIN_DIRECTORY: &str = "worktrees";
#[cfg(unix)]
const WORKTREE_ADMIN_GITDIR: &str = "gitdir";
#[cfg(unix)]
const ADMIN_INDEX: &str = "index";
#[cfg(unix)]
const ADMIN_COMMONDIR: &str = "commondir";
#[cfg(unix)]
const ADMIN_LOGS: &str = "logs";
#[cfg(unix)]
const MAX_HEAD_LOG_BYTES: u64 = 16 * 1024 * 1024;
#[cfg(unix)]
const ADMIN_HEAD_LOG: &str = "logs/HEAD";
#[cfg(unix)]
const ADMIN_REFS: &str = "refs";
#[cfg(unix)]
const ADMIN_LOCKED: &str = "locked";
#[cfg(unix)]
const ADMIN_DISPOSABLE_FILES: [&str; 4] =
    ["COMMIT_EDITMSG", "FETCH_HEAD", "ORIG_HEAD", "gitvane-status-refresh"];
#[cfg(unix)]
const SYMBOLIC_HEAD_PREFIX: &str = "ref: ";
const ADMIN_SNAPSHOT: &str = "admin";
const PARTIAL_ADMIN: &str = "partial-admin";
const READ_ONLY_ADMIN: &str = "linked worktree registration cannot be removed";

#[cfg(unix)]
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MergeCleanupQuarantineRecord {
    version: u8,
    repository_identity: PathBuf,
    staging: PathBuf,
    staging_identity: (u64, u64),
    checkout: PathBuf,
    checkout_identity: (u64, u64),
    branch_ref: String,
    backup: Option<MergeCleanupBackupRecord>,
    quarantine: Option<MergeCleanupQuarantine>,
    #[serde(default)]
    snapshot: Option<Vec<SnapshotEntry>>,
}

#[cfg(unix)]
impl MergeCleanupQuarantineRecord {
    fn checkout_candidates(&self) -> impl Iterator<Item = PathBuf> + '_ {
        [
            self.checkout.clone(),
            self.staging.join(STAGED_CHECKOUT),
            self.staging.join(RECOVERY_CHECKOUT),
        ]
        .into_iter()
        .chain(self.backup.iter().map(|backup| backup.path.clone()))
    }
}

#[cfg(unix)]
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MergeCleanupJournalPointer {
    version: u8,
    repository_identity: PathBuf,
    staging: PathBuf,
    staging_identity: (u64, u64),
}

#[cfg(unix)]
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MergeCleanupStagingIntent {
    version: u8,
    repository_identity: PathBuf,
    staging: PathBuf,
}

#[cfg(unix)]
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MergeCleanupQuarantine {
    path: PathBuf,
    staged: (u64, u64),
    quarantine: (u64, u64),
}

#[cfg(unix)]
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MergeCleanupBackupRecord {
    path: PathBuf,
    identity: Option<(u64, u64)>,
    directory_identity: Option<(u64, u64)>,
    #[serde(default)]
    snapshot: Option<Vec<SnapshotEntry>>,
}

#[cfg(unix)]
struct ForeignEntrySearch<'a> {
    roots: &'a [&'a Path],
    snapshot: &'a [SnapshotEntry],
    quarantine: Option<&'a Path>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MergeCleanupCandidate {
    pub branch_name: String,
    pub tip_oid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum BranchCleanupCondition {
    Head,
    Hygiene {
        base_ref: String,
        base_tip_oid: String,
        verdict: Box<BranchHygieneVerdict>,
        include_ignored: bool,
    },
}

pub(crate) enum CleanupWorktreeBlocker {
    Dirty,
    Ignored { count: usize },
}

#[cfg(unix)]
enum ReplayDestination {
    Staged,
    RestoredBackup((u64, u64)),
}

#[cfg(unix)]
impl ReplayDestination {
    fn expected_identity(&self, checkout_identity: (u64, u64)) -> (u64, u64) {
        match self {
            Self::Staged => checkout_identity,
            Self::RestoredBackup(identity) => *identity,
        }
    }
}

#[derive(Default)]
pub(crate) struct MergeCleanupRecovery {
    pub outcomes: Vec<shared_types::MergeCleanupRecoveryOutcome>,
    #[cfg(unix)]
    pending: Vec<(PendingMergeCleanupScope, Error)>,
}

#[cfg(unix)]
#[derive(Default)]
struct PendingMergeCleanupScope {
    validated: bool,
    named: bool,
    checkout: Option<PathBuf>,
    branch_ref: Option<String>,
    claimed_branch_ref: Option<String>,
}

#[cfg(unix)]
impl PendingMergeCleanupScope {
    fn names_only(&self) -> bool {
        !self.validated && !self.named
    }

    fn is_leftover_snapshot(&self) -> bool {
        self.named
            && self.checkout.is_none()
            && self.branch_ref.is_none()
            && self.claimed_branch_ref.is_none()
    }
}

#[cfg(unix)]
impl MergeCleanupRecovery {
    fn skipped(self, error: Error) -> MergeCleanup {
        MergeCleanup {
            branch_deleted: false,
            worktree_removed: None,
            skipped_reason: Some(error.to_string()),
            cleanup_recovery: self.outcomes,
        }
    }

    pub(crate) fn reserves_checkout(&self, checkout: &Path) -> Result<bool, Error> {
        for (scope, _) in &self.pending {
            if scope.names_only() {
                return Ok(true);
            }
            if let Some(reserved) = &scope.checkout
                && (reserved == checkout || names_same_checkout(reserved, checkout)?)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(crate) fn permits_unrelated_missing_detached_checkout(
        &self,
        repo: &Repository,
        checkout: &Path,
        branch_name: &str,
        head_available: bool,
    ) -> Result<bool, Error> {
        let mut matched = false;
        for (scope, _) in &self.pending {
            if scope.checkout.as_deref().is_some_and(|path| path != checkout)
                || scope.is_leftover_snapshot()
            {
                continue;
            }
            if !scope.validated || scope.checkout.is_none() {
                return Ok(false);
            }
            let Some(claimed) = scope
                .claimed_branch_ref
                .as_deref()
                .and_then(|reference| reference.strip_prefix(LOCAL_BRANCH_REF_PREFIX))
            else {
                return Ok(false);
            };
            if claimed == branch_name {
                return Ok(false);
            }
            matched = true;
        }
        for name in repo.worktrees().map_err(|error| git_err(OPERATION, error))?.iter() {
            let name = name.map_err(|error| git_err(OPERATION, error))?;
            let worktree = repo.find_worktree(name).map_err(|error| git_err(OPERATION, error))?;
            let admin = repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(name);
            if (worktree.path() == checkout || names_same_checkout(worktree.path(), checkout)?)
                && operation_claims_branch(&admin, branch_name)?
            {
                return Ok(false);
            }
        }
        Ok(matched || head_available)
    }

    pub(crate) fn check_target(
        &self,
        repo: &Repository,
        checkout: Option<&Path>,
        branch_name: Option<&str>,
    ) -> Result<(), Error> {
        for (scope, error) in &self.pending {
            let same_checkout =
                checkout.is_some_and(|path| scope.checkout.as_deref() == Some(path));
            let same_branch = branch_name.is_some_and(|name| {
                [scope.branch_ref.as_deref(), scope.claimed_branch_ref.as_deref()]
                    .into_iter()
                    .flatten()
                    .any(|reference| reference.strip_prefix(LOCAL_BRANCH_REF_PREFIX) == Some(name))
            });
            if same_checkout || same_branch {
                return Err(error.clone());
            }
            if scope.names_only() {
                let target_live =
                    crate::worktrees::cleanup_target_is_live(repo, checkout, branch_name);
                if !matches!(target_live, Ok(true)) {
                    return Err(error.clone());
                }
            }
        }
        Ok(())
    }

    pub(crate) fn verifies_missing_checkout(
        &self,
        repo: &Repository,
        checkout: &Path,
        branch_name: &str,
    ) -> Result<bool, Error> {
        for (scope, error) in &self.pending {
            if !scope.validated
                || scope.checkout.as_deref() != Some(checkout)
                || scope.branch_ref.is_none()
            {
                continue;
            }
            let Error::MergeCleanupRecovery { path, .. } = error else {
                return Err(error.clone());
            };
            let Some(suffix) = path
                .file_name()
                .and_then(std::ffi::OsStr::to_str)
                .and_then(|name| name.strip_prefix(JOURNAL_POINTER_PREFIX))
            else {
                return Err(error.clone());
            };
            let common = merge_cleanup_identity(repo)
                .map_err(|source| cleanup_recovery_error(path, source))?;
            if path.parent() != Some(common.as_path()) || !suffix.ends_with(JOURNAL_SUFFIX) {
                return Err(error.clone());
            }
            let intent = common.join(format!("{STAGING_INTENT_PREFIX}{suffix}"));
            let DiscoveredCleanup::Scope(discovered) =
                discover_merge_cleanup_scope(repo, &common, &intent)
                    .map_err(|source| cleanup_recovery_error(&intent, source))?
            else {
                return Ok(false);
            };
            return Ok(discovered.validated
                && discovered.checkout.as_deref() == Some(checkout)
                && discovered.branch_ref == scope.branch_ref
                && discovered
                    .branch_ref
                    .as_deref()
                    .and_then(|reference| reference.strip_prefix(LOCAL_BRANCH_REF_PREFIX))
                    == Some(branch_name));
        }
        Ok(false)
    }

    fn record(
        &mut self,
        repo: &Repository,
        path: &Path,
        scope: PendingMergeCleanupScope,
        replay: io::Result<bool>,
    ) {
        use shared_types::{MergeCleanupRecoveryOutcome, StagedPathStatus};

        let (status, error_code, detail, recovery_command) = match replay {
            Ok(false) => return,
            Ok(true) => (StagedPathStatus::Completed, None, None, Vec::new()),
            Err(source) => {
                let abandonable = cleanup_replay_requires_abandonment(&source);
                let error = cleanup_recovery_error(path, source);
                let code = error.code().to_owned();
                let detail = error.to_string();
                self.pending.push((scope, error));
                let repository_path = match repo.workdir() {
                    Some(path) => path,
                    None => repo.commondir(),
                };
                let mut recovery_command = vec![
                    RECOVERY_EXECUTABLE.to_owned(),
                    RECOVERY_REPOSITORY_FLAG.to_owned(),
                    repository_path.to_string_lossy().into_owned(),
                    RECOVERY_WORKTREE_COMMAND.to_owned(),
                    RECOVERY_PRUNE_COMMAND.to_owned(),
                ];
                if abandonable {
                    recovery_command.extend([
                        RECOVERY_ABANDON_FLAG.to_owned(),
                        path.to_string_lossy().into_owned(),
                    ]);
                }
                (StagedPathStatus::RequiresAttention, Some(code), Some(detail), recovery_command)
            }
        };
        self.outcomes.push(MergeCleanupRecoveryOutcome {
            path: path.to_string_lossy().into_owned(),
            status,
            error_code,
            detail,
            recovery_command,
        });
    }
}

#[cfg(unix)]
const RECOVERY_EXECUTABLE: &str = "gv";
#[cfg(unix)]
const RECOVERY_REPOSITORY_FLAG: &str = "--repo";
#[cfg(unix)]
const RECOVERY_WORKTREE_COMMAND: &str = "worktree";
#[cfg(unix)]
const RECOVERY_PRUNE_COMMAND: &str = "prune";
#[cfg(unix)]
const RECOVERY_ABANDON_FLAG: &str = "--abandon-cleanup";
#[cfg(unix)]
const ABANDONED_EXTENSION: &str = "abandoned";
#[cfg(unix)]
const RECOVERY_RETAINED: &str = "Replay abandoned; recovery copies kept";

#[cfg(unix)]
enum DiscoveredCleanup {
    Unpublished,
    Scope(PendingMergeCleanupScope),
    Orphaned(Box<MergeCleanupQuarantineRecord>),
    Blocked(PendingMergeCleanupScope, io::Error),
}

#[cfg(unix)]
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct CleanupRecordPath {
    path: PathBuf,
    intent: Option<PathBuf>,
}

#[cfg(unix)]
type CleanupRecordPaths = (Vec<CleanupRecordPath>, Vec<PathBuf>);

struct PruneRecovery {
    registration: git2::Worktree,
    admin: PathBuf,
    #[cfg(unix)]
    admin_identity: RemovalIdentity,
    snapshot: tempfile::TempDir,
}

pub struct BranchCleanupPreflight {
    #[cfg(unix)]
    repo: Repository,
    worktrees: Vec<shared_types::Worktree>,
    recovery: MergeCleanupRecovery,
}

impl BranchCleanupPreflight {
    pub fn prepare(repo_path: &str) -> Result<Self, Error> {
        #[cfg(unix)]
        let repo = open_repository(repo_path)?;
        let worktrees = list_worktrees(repo_path)?;
        #[cfg(unix)]
        let mut recovery = collect_merge_cleanup_recovery(&repo, false)?;
        #[cfg(unix)]
        recovery.pending.retain(|(scope, _)| !scope.validated);
        #[cfg(not(unix))]
        let recovery = MergeCleanupRecovery::default();
        Ok(Self {
            #[cfg(unix)]
            repo,
            worktrees,
            recovery,
        })
    }

    pub fn into_cleanup_recovery(self) -> Vec<shared_types::MergeCleanupRecoveryOutcome> {
        self.recovery.outcomes
    }

    pub fn check(&self, branch_name: &str, include_ignored: bool) -> Result<Option<String>, Error> {
        let bound = self
            .worktrees
            .iter()
            .find(|worktree| worktree.branch_name.as_deref() == Some(branch_name));
        #[cfg(unix)]
        self.recovery.check_target(
            &self.repo,
            bound.map(|worktree| Path::new(&worktree.path)),
            Some(branch_name),
        )?;
        let Some(worktree) = bound else {
            return Ok(None);
        };
        if worktree.prunable || worktree.unavailable_reason.is_some() {
            return Ok(Some(worktree.path.clone()));
        }
        let linked = open_repository(&worktree.path)?;
        for submodules in [SubmoduleStatus::Include, SubmoduleStatus::Ignore] {
            check_cleanup_worktree(
                &linked,
                &worktree.path,
                GitEnvironmentPolicy::HonourCaller,
                include_ignored,
                submodules,
            )?;
        }
        Ok(Some(worktree.path.clone()))
    }
}

struct DetachedCheckout {
    linked: Repository,
    recovery: PathBuf,
    backup: PathBuf,
    stage_dir: PathBuf,
}

impl DetachedCheckout {
    fn restore(&self, _repo: &Repository, path: &str, branch_ref: &str) -> Result<(), Error> {
        restore_recovery_checkout(&self.linked, path, &self.recovery, branch_ref)?;
        remove_backup_checkout(&self.backup, &self.stage_dir)?;
        #[cfg(unix)]
        finish_merge_cleanup_stage(_repo, &self.stage_dir).map_err(cleanup_git_error)?;
        Ok(())
    }

    #[cfg(unix)]
    fn hand_over(
        &self,
        repo: &Repository,
        path: &str,
        pruned: &PruneRecovery,
        mut verified: VerifiedCheckout,
    ) -> Result<StagedWorktreeRemoval, Error> {
        let holder =
            self.backup.parent().and_then(Path::file_name).ok_or_else(cleanup_operation_active)?;
        verified.discard(holder);
        let removal = move_to_removal_staging(
            repo,
            Path::new(path),
            &self.recovery,
            &pruned.admin,
            pruned.admin_identity.clone(),
            Some(&verified),
        )?;
        std::fs::rename(&self.backup, removal.checkout().join(holder))
            .map_err(cleanup_git_error)?;
        remove_backup_checkout(&self.backup, &self.stage_dir)?;
        finish_merge_cleanup_stage(repo, &self.stage_dir).map_err(cleanup_git_error)?;
        Ok(removal)
    }

    #[cfg(not(unix))]
    fn discard_stage(&self) -> Result<(), Error> {
        std::fs::remove_dir_all(&self.stage_dir).map_err(cleanup_git_error)?;
        remove_backup_checkout(&self.backup, &self.stage_dir)
    }
}

#[cfg(test)]
#[path = "../../tests/unit/merge_cleanup.rs"]
mod tests;
