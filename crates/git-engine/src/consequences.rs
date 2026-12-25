use crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX;
use crate::repository::git_err;
use crate::validation::validated_oid;
use git2::{ErrorCode, Oid, Repository};
use shared_errors::{Error, Result};
use shared_types::{
    BranchRef, DestructiveOperation, OperationConsequence, RefKind, RemoteRewrite,
    WorktreeRemoveWithBranchRequest,
};

use crate::{
    history_edit::preview_drop_commit, reset::reset_hard_consequence,
    revert::revert_commit_consequence, worktrees::preview_worktree_removal_with_branch,
};

pub(crate) use shared_types::MAX_CONSEQUENCE_ENTRIES;

pub fn preview_destructive_operation(
    repo_path: &str,
    operation: &DestructiveOperation,
    checkpoint: &dyn Fn() -> Result<()>,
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
        let checked_out = repo.head().map_err(git_error)?;
        let branch = checked_out.name().map_err(git_error)?;
        preview.remote_rewrite =
            Some(remote_rewrite(repo_path, &repo, (branch, head), &base, checkpoint)?);
    }
    Ok(preview)
}

const PREVIEW: &str = "preview_destructive_operation";
const FETCH_HEAD: &str = "FETCH_HEAD";
const FETCH_TIME_FORMAT: &str = "%Y-%m-%d %H:%M UTC";

pub(crate) fn remote_rewrite(
    path: &str,
    repo: &Repository,
    (branch_ref, head): (&str, Oid),
    base: &[Oid],
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<RemoteRewrite> {
    use crate::branch_containment::{WORD_BITS, range_walk, reach_masks};
    let mut commits = range_walk(repo, head, base, &[], PREVIEW)?
        .take(MAX_CONSEQUENCE_ENTRIES + 1)
        .map(|oid| oid.map_err(git_error))
        .collect::<Result<Vec<_>>>()?;
    let capped = commits.len() > MAX_CONSEQUENCE_ENTRIES;
    commits.truncate(MAX_CONSEQUENCE_ENTRIES);

    let identity = crate::get_commit_identity(path, crate::GitEnvironmentPolicy::ScrubInherited)?;
    let mut own_branch = identity.is_some() && !commits.is_empty();
    for oid in &commits {
        let commit = repo.find_commit(*oid).map_err(git_error)?;
        let author = commit.author();
        own_branch &= identity.as_ref().is_some_and(|identity| {
            author.name_bytes() == identity.name.as_bytes()
                && author.email_bytes() == identity.email.as_bytes()
        });
    }

    let refs = crate::branches::list_branch_refs(path)?;
    let mut incomplete = false;
    let remotes: Vec<&BranchRef> = refs
        .iter()
        .filter(|branch| matches!(branch.kind, RefKind::RemoteBranch))
        .filter(|branch| {
            let resolved = crate::validation::parse_repository_oid(repo, &branch.target_sha)
                .ok()
                .is_some_and(|oid| repo.find_commit(oid).is_ok());
            incomplete |= !resolved;
            resolved
        })
        .collect();

    let remote_tips = remotes
        .iter()
        .map(|branch| crate::validation::parse_repository_oid(repo, &branch.target_sha))
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(git_error)?;
    let unpublished: std::collections::HashSet<Oid> =
        range_walk(repo, head, base, &remote_tips, PREVIEW)?
            .take(MAX_CONSEQUENCE_ENTRIES + 1)
            .map(|oid| oid.map_err(git_error))
            .collect::<Result<_>>()?;
    let published_commits = commits.iter().filter(|oid| !unpublished.contains(oid)).count();

    let mut branches = std::collections::BTreeMap::new();
    let mut touches_default_branch = false;
    let mut has_default_ref = false;
    let own_name = branch_ref.strip_prefix(LOCAL_BRANCH_REF_PREFIX);
    if published_commits > 0 {
        let range: std::collections::HashSet<Oid> = commits.iter().copied().collect();
        let masks = reach_masks(repo, &remotes, &range, checkpoint)?;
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
                let default_head = match repo.find_reference(&format!("refs/remotes/{remote}/HEAD"))
                {
                    Ok(reference) => {
                        reference.symbolic_target().map_err(git_error)?.map(str::to_owned)
                    }
                    Err(error) if error.code() == ErrorCode::NotFound => None,
                    Err(error) => return Err(git_err(PREVIEW, error)),
                };
                has_default_ref |= default_head.is_some();
                let local =
                    branch.name.strip_prefix(remote).and_then(|name| name.strip_prefix('/'));
                touches_default_branch |= default_head.as_deref()
                    == Some(branch.full_name.as_str())
                    && (count > 0 || (local.is_some() && local == own_name));
            }
            if count > 0 {
                branches.insert(branch.name.clone(), count);
            }
        }
    }
    let (last_fetched_unix, last_fetched_at) = last_fetch_time(repo).unzip();
    Ok(RemoteRewrite {
        published_commits,
        capped,
        incomplete,
        branches,
        last_fetched_at,
        last_fetched_unix,
        touches_default_branch: has_default_ref.then_some(touches_default_branch),
        own_branch: own_branch && has_default_ref && !touches_default_branch,
        rewritten_branch: own_name.map(str::to_owned),
    })
}

fn last_fetch_time(repo: &Repository) -> Option<(i64, String)> {
    let modified = [repo.path(), repo.commondir()]
        .into_iter()
        .filter_map(|dir| std::fs::metadata(dir.join(FETCH_HEAD)).ok()?.modified().ok())
        .max()?;
    let seconds =
        i64::try_from(modified.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs()).ok()?;
    let moment = jiff::Timestamp::from_second(seconds).ok()?.to_zoned(jiff::tz::TimeZone::UTC);
    let formatted = jiff::fmt::strtime::format(FETCH_TIME_FORMAT, &moment).ok()?;
    Some((seconds, formatted))
}

fn git_error(error: git2::Error) -> Error {
    git_err(PREVIEW, error)
}
