use crate::repository::git_err;
use crate::validation::validated_oid;
use git2::{Commit, ErrorCode, Oid, Repository};
use shared_errors::{Error, Result};
use shared_types::{
    BranchRef, DestructiveOperation, OperationConsequence, RefKind, RemoteRewrite,
    WorktreeRemoveWithBranchRequest,
};

use crate::{
    history_edit::preview_drop_commit, reset::reset_hard_consequence,
    revert::revert_commit_consequence, worktrees::preview_worktree_removal_with_branch,
};

pub(crate) const MAX_CONSEQUENCE_ENTRIES: usize = 5_000;

pub fn preview_destructive_operation(
    repo_path: &str,
    operation: &DestructiveOperation,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<OperationConsequence> {
    let mut preview = match operation {
        DestructiveOperation::HistoryEdit { .. } | DestructiveOperation::RewriteRange { .. } => {
            Ok(OperationConsequence {
                operation: operation.clone(),
                remote_rewrite: None,
                discarded_commits: Vec::new(),
                deleted_refs: Vec::new(),
                discarded_paths: Vec::new(),
                changed_paths: Vec::new(),
                removed_worktree_paths: Vec::new(),
                truncated: false,
                blockers: Vec::new(),
            })
        }
        DestructiveOperation::ResetHard { branch_name, target_oid } => {
            reset_hard_consequence(repo_path, branch_name, target_oid)
        }
        DestructiveOperation::DropCommit { commit_oid } => {
            preview_drop_commit(repo_path, commit_oid)
        }
        DestructiveOperation::RevertCommit { commit_oid, mainline_parent_index } => {
            revert_commit_consequence(repo_path, commit_oid, *mainline_parent_index)
        }
        DestructiveOperation::RemoveWorktreeWithBranch { worktree_path, branch_name } => {
            preview_worktree_removal_with_branch(
                repo_path,
                &WorktreeRemoveWithBranchRequest {
                    worktree_path: worktree_path.clone(),
                    branch_name: branch_name.clone(),
                },
            )
        }
    }?;
    let repo = crate::repository::open_repository(repo_path)?;
    let range = match operation {
        DestructiveOperation::DropCommit { commit_oid } => {
            let commit = repo.find_commit(validated_oid(commit_oid)?).map_err(git_error)?;
            Some((
                repo.head().and_then(|head| head.peel_to_commit()).map_err(git_error)?.id(),
                commit.parent_ids().next().into_iter().collect(),
            ))
        }
        DestructiveOperation::HistoryEdit { edit } => {
            let target = validated_oid(crate::history_edit::edit_commit_oid(edit))?;
            let base = crate::history_edit::rewrite_base(&repo, edit, target)?;
            Some((
                repo.head().and_then(|head| head.peel_to_commit()).map_err(git_error)?.id(),
                vec![base],
            ))
        }
        DestructiveOperation::RewriteRange { upstream_oid, head_oid } => {
            let head = validated_oid(head_oid)?;
            let base = match upstream_oid {
                Some(base) => vec![validated_oid(base)?],
                None => repo.find_commit(head).map_err(git_error)?.parent_ids().collect(),
            };
            Some((head, base))
        }
        _ => None,
    };
    if let Some((head, base)) = range {
        preview.remote_rewrite = Some(remote_rewrite(repo_path, &repo, head, &base, checkpoint)?);
    }
    Ok(preview)
}

const PREVIEW: &str = "preview_destructive_operation";
const FETCH_HEAD: &str = "FETCH_HEAD";
const FETCH_TIME_FORMAT: &str = "%Y-%m-%d %H:%M UTC";

fn remote_rewrite(
    path: &str,
    repo: &Repository,
    head: Oid,
    base: &[Oid],
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<RemoteRewrite> {
    use crate::branch_containment::{WORD_BITS, range_walk, reach_masks};
    let mut commits = range_walk(repo, head, base, &[])?
        .take(MAX_CONSEQUENCE_ENTRIES + 1)
        .map(|oid| oid.map_err(git_error))
        .collect::<Result<Vec<_>>>()?;
    let capped = commits.len() > MAX_CONSEQUENCE_ENTRIES;
    commits.truncate(MAX_CONSEQUENCE_ENTRIES);

    let identity = crate::get_commit_identity(path, crate::GitEnvironmentPolicy::ScrubInherited)?;
    let mut own_branch = identity.is_some() && !commits.is_empty();
    for oid in &commits {
        let commit = repo.find_commit(*oid).map_err(git_error)?;
        own_branch &= identity.as_ref().zip(author_identity(&commit)).is_some_and(
            |(identity, (name, email))| identity.name == name && identity.email == email,
        );
    }

    let refs = crate::branches::list_branch_refs(path)?;
    let remotes: Vec<&BranchRef> = refs
        .iter()
        .filter(|branch| matches!(branch.kind, RefKind::RemoteBranch))
        .filter(|branch| resolves_to_commit(repo, &branch.target_sha))
        .collect();
    let range: std::collections::HashSet<Oid> = commits.iter().copied().collect();
    let masks = reach_masks(repo, &remotes, &range, checkpoint)?;
    let published_commits = commits.iter().filter(|oid| masks.contains_key(oid)).count();

    let mut branches = std::collections::BTreeMap::new();
    let mut touches_default_branch = false;
    let mut has_default_ref = false;
    let head_ref = repo.head().map_err(git_error)?;
    let head_name = head_ref.shorthand().map_err(git_error)?;
    for (index, branch) in remotes.iter().enumerate() {
        let count = commits
            .iter()
            .filter(|oid| {
                masks
                    .get(*oid)
                    .is_some_and(|mask| mask[index / WORD_BITS] >> (index % WORD_BITS) & 1 == 1)
            })
            .count();
        if let Some(remote) = &branch.remote_name {
            match repo.find_reference(&format!("refs/remotes/{remote}/HEAD")) {
                Ok(reference) => {
                    let target = reference.symbolic_target().map_err(git_error)?;
                    has_default_ref |= target.is_some();
                    let local =
                        branch.name.strip_prefix(remote).and_then(|name| name.strip_prefix('/'));
                    touches_default_branch |= target == Some(branch.full_name.as_str())
                        && (count > 0 || local == Some(head_name))
                }
                Err(error) if error.code() == ErrorCode::NotFound => {}
                Err(error) => return Err(git_err(PREVIEW, error)),
            }
        }
        if count > 0 {
            branches.insert(branch.name.clone(), count);
        }
    }
    Ok(RemoteRewrite {
        published_commits,
        capped,
        branches,
        last_fetched_at: last_fetch_time(repo),
        touches_default_branch: has_default_ref.then_some(touches_default_branch),
        own_branch: own_branch && has_default_ref && !touches_default_branch,
    })
}

fn author_identity(commit: &Commit<'_>) -> Option<(String, String)> {
    let author = commit.author();
    let name = author.name().ok()?;
    let email = author.email().ok()?;
    Some((name.to_owned(), email.to_owned()))
}

fn resolves_to_commit(repo: &Repository, sha: &str) -> bool {
    crate::validation::parse_repository_oid(repo, sha)
        .ok()
        .is_some_and(|oid| repo.find_commit(oid).is_ok())
}

fn last_fetch_time(repo: &Repository) -> Option<String> {
    let metadata = std::fs::metadata(repo.path().join(FETCH_HEAD)).ok()?;
    let seconds = metadata.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    let moment = jiff::Timestamp::from_second(i64::try_from(seconds).ok()?)
        .ok()?
        .to_zoned(jiff::tz::TimeZone::UTC);
    jiff::fmt::strtime::format(FETCH_TIME_FORMAT, &moment).ok()
}

fn git_error(error: git2::Error) -> Error {
    git_err(PREVIEW, error)
}
