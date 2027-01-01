use std::fs;
use std::io::ErrorKind;

use git2::{Diff, Oid, Repository};
use shared_errors::Error;
use shared_types::agent_run_changes::{
    AgentRunChangeSet, AgentRunChangedCommit, AgentRunChanges, AgentRunChangesUnavailable,
    MAX_CHANGED_COMMITS, MAX_CHANGED_FILES, MAX_CHANGED_SUBJECT_BYTES,
};
use shared_types::text_safety::escape_control;

use crate::agent_snapshot::{
    MICROVM_MOUNT_NONCE_FILE, MICROVM_WORKTREE_GIT_DIRECTORY, STAGE_PENDING_PREFIX,
    is_staged_for_agent,
};
use crate::agent_worktrees::{AgentWorktreeIdentity, verify_agent_worktree};
use crate::diff::{tree_diff, workdir_diff_over};
use crate::diff_stats::changed_files;
use crate::repository::{git_err, open_admitted_linked_worktree, open_repository};
use crate::validation::parse_repository_oid;

const OPERATION: &str = "agent_run_changes";
const SHORT_ID_LENGTH: usize = 8;
const MILLIS_PER_SECOND: i64 = 1_000;

fn unavailable(reason: AgentRunChangesUnavailable) -> AgentRunChanges {
    AgentRunChanges::NoLongerAvailable { reason }
}

pub(crate) fn is_internal(path: &[u8]) -> bool {
    let (first, nested) = match path.iter().position(|byte| *byte == b'/') {
        Some(end) => (&path[..end], true),
        None => (path, false),
    };
    path == MICROVM_MOUNT_NONCE_FILE.as_bytes()
        || first == MICROVM_WORKTREE_GIT_DIRECTORY.as_bytes()
        || nested && first.starts_with(STAGE_PENDING_PREFIX.as_bytes())
}

pub fn agent_worktree_changes(
    repo_path: &str,
    identity: &AgentWorktreeIdentity,
    planned_start: Option<&str>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<AgentRunChanges, Error> {
    match fs::symlink_metadata(&identity.canonical_path) {
        Ok(_) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Ok(unavailable(AgentRunChangesUnavailable::WorktreeGone));
        }
        Err(error) => {
            return Err(Error::Repo {
                operation: OPERATION,
                path: Some(identity.canonical_path.clone()),
                detail: error.to_string(),
            });
        }
    }
    match verify_agent_worktree(repo_path, identity) {
        Ok(()) => {}
        Err(error @ (Error::Git { .. } | Error::Repo { .. } | Error::WorkingFile { .. })) => {
            return Err(error);
        }
        Err(_) => return Ok(unavailable(AgentRunChangesUnavailable::WorktreeChanged)),
    }
    checkpoint()?;
    let repo = open_admitted_linked_worktree(&identity.canonical_path, OPERATION)?;
    let start = match planned_start {
        Some(oid) => Some(commit_id(&repo, oid)?),
        None => first_head(&repo)?,
    };
    let Some(start) = start else {
        return Ok(unavailable(AgentRunChangesUnavailable::StartUnknown));
    };
    let head = repo
        .head()
        .and_then(|reference| reference.peel_to_commit())
        .map_err(|error| git_err(OPERATION, error))?
        .id();
    let mut dirty = Vec::new();
    let entries = crate::status::checked_worktree_status_entries(&repo, checkpoint)?;
    for entry in entries {
        checkpoint()?;
        for path in [Some(entry.path), entry.orig_path].into_iter().flatten() {
            let mut path = crate::path_identity::decode(&path)?;
            path.pop_if(|byte| *byte == b'/');
            if !is_internal(&path) {
                dirty.push(path);
            }
        }
    }
    let uncommitted = if is_staged_for_agent(&repo)? { None } else { Some(!dirty.is_empty()) };
    checkpoint()?;
    let diff = workdir_diff_over(&repo, &start.to_string(), dirty, true)?;
    change_set(&repo, &diff, (start, head), true, uncommitted, checkpoint)
}

pub fn agent_commit_range_changes(
    repo_path: &str,
    base_oid: &str,
    head_oid: &str,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<AgentRunChanges, Error> {
    let repo = open_repository(repo_path)?;
    let base = commit_id(&repo, base_oid)?;
    let head = commit_id(&repo, head_oid)?;
    for oid in [base, head] {
        match repo.find_commit(oid) {
            Ok(_) => {}
            Err(error) if error.code() == git2::ErrorCode::NotFound => {
                return Ok(unavailable(AgentRunChangesUnavailable::WorktreeGone));
            }
            Err(error) => return Err(git_err(OPERATION, error)),
        }
    }
    let diff = tree_diff(&repo, Some(base_oid), head_oid, true)?;
    change_set(&repo, &diff, (base, head), false, Some(false), checkpoint)
}

fn change_set(
    repo: &Repository,
    diff: &Diff<'_>,
    (start, head): (Oid, Oid),
    workdir_new: bool,
    uncommitted: Option<bool>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<AgentRunChanges, Error> {
    let (files, total_files) = changed_files(repo, diff, workdir_new, &is_internal, checkpoint)?;
    let (commits, commits_cut) = commits_since(repo, start, head, checkpoint)?;
    let uncounted = files.iter().any(|file| !file.binary && file.added.is_none());
    Ok(AgentRunChanges::Available {
        changes: Box::new(AgentRunChangeSet {
            start_commit: start.to_string(),
            commits,
            commits_cut,
            files_cut: uncounted || (files.len() as u64) < total_files,
            total_files,
            added: files.iter().filter_map(|file| file.added).map(u64::from).sum(),
            removed: files.iter().filter_map(|file| file.removed).map(u64::from).sum(),
            files,
            uncommitted,
        }),
    })
}

fn commit_id(repo: &Repository, value: &str) -> Result<Oid, Error> {
    parse_repository_oid(repo, value).map_err(|error| git_err(OPERATION, error))
}

fn first_head(repo: &Repository) -> Result<Option<Oid>, Error> {
    let reflog = repo.reflog("HEAD").map_err(|error| git_err(OPERATION, error))?;
    Ok(reflog
        .iter()
        .next_back()
        .map(|entry| if entry.id_old().is_zero() { entry.id_new() } else { entry.id_old() }))
}

fn commits_since(
    repo: &Repository,
    start: Oid,
    head: Oid,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<(Vec<AgentRunChangedCommit>, bool), Error> {
    let failed = |error| git_err(OPERATION, error);
    let mut walk = repo.revwalk().map_err(failed)?;
    walk.push(head).map_err(failed)?;
    walk.hide(start).map_err(failed)?;
    walk.simplify_first_parent().map_err(failed)?;
    let mut commits = Vec::new();
    let mut listed = 0;
    for oid in walk {
        checkpoint()?;
        if commits.len() == MAX_CHANGED_COMMITS {
            return Ok((commits, true));
        }
        let commit = repo.find_commit(oid.map_err(failed)?).map_err(failed)?;
        let summary: String =
            commit.summary_bytes().map(String::from_utf8_lossy).into_iter().collect();
        let mut subject = escape_control(&summary);
        subject.truncate(subject.floor_char_boundary(MAX_CHANGED_SUBJECT_BYTES));
        let oid = commit.id().to_string();
        let parent = commit.parent_ids().next().map(|parent| parent.to_string());
        let diff = tree_diff(repo, parent.as_deref(), &oid, true)?;
        let (mut files, total_files) = changed_files(repo, &diff, false, &is_internal, checkpoint)?;
        files.truncate(MAX_CHANGED_FILES - listed);
        listed += files.len();
        commits.push(AgentRunChangedCommit {
            files,
            total_files,
            short_id: oid.chars().take(SHORT_ID_LENGTH).collect(),
            oid,
            subject,
            committed_at_ms: commit.time().seconds().saturating_mul(MILLIS_PER_SECOND),
        });
    }
    Ok((commits, false))
}
