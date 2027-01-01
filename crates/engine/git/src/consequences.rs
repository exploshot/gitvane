use crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX;
use crate::repository::git_err;
use crate::signing::COMMIT_KEY;
use crate::validation::validated_oid;
use git2::{ErrorCode, Oid, Repository};
use shared_errors::{Error, Result};
use shared_types::{
    BranchRef, DestructiveOperation, OperationConsequence, RefKind, RemoteRewrite, SignatureLoss,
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
    if !matches!(
        operation,
        DestructiveOperation::DeleteBranches { .. }
            | DestructiveOperation::DeleteTag { .. }
            | DestructiveOperation::DropStash { .. }
            | DestructiveOperation::DiscardFiles { .. }
            | DestructiveOperation::RemoveWorktreeWithBranch { .. }
    ) {
        crate::own_head::require_own(&crate::repository::open_repository(repo_path)?)?;
    }
    let mut preview = match operation {
        DestructiveOperation::HistoryEdit { .. } | DestructiveOperation::RewriteRange { .. } => {
            Ok(OperationConsequence::unchanged(operation.clone()))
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
        DestructiveOperation::DeleteBranches { .. }
        | DestructiveOperation::DeleteTag { .. }
        | DestructiveOperation::DropStash { .. }
        | DestructiveOperation::DiscardFiles { .. } => {
            crate::deletion_loss::preview(repo_path, operation, checkpoint)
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
        DestructiveOperation::ResetHard { target_oid, .. } => Some((
            repo.head().and_then(|head| head.peel_to_commit()).map_err(git_error)?.id(),
            vec![validated_oid(target_oid)?],
        )),
        _ => None,
    };
    if let Some((head, base)) = range {
        let rewritten = crate::branch_containment::range_walk(&repo, head, &base, &[], PREVIEW)?;
        if !matches!(operation, DestructiveOperation::ResetHard { .. }) {
            let loss = lost_signatures(&repo, rewritten.take(MAX_CONSEQUENCE_ENTRIES))?;
            preview.signatures = loss;
        }
        let checked_out = repo.head().map_err(git_error)?;
        let branch = checked_out.name().map_err(git_error)?;
        let (remote, above) = remote_rewrite(repo_path, &repo, (branch, head), &base, checkpoint)?;
        preview.branches_above = above;
        if !matches!(operation, DestructiveOperation::ResetHard { .. }) {
            preview.remote_rewrite = Some(remote);
        }
    }
    Ok(preview)
}

const PREVIEW: &str = "preview_destructive_operation";
const SIGNATURE_HEADER: &str = "gpgsig";

pub(crate) fn lost_signatures(
    repository: &Repository,
    rewritten: impl Iterator<Item = std::result::Result<Oid, git2::Error>>,
) -> Result<SignatureLoss> {
    let signs = match repository.config().map_err(git_error)?.get_bool(COMMIT_KEY) {
        Ok(enabled) => enabled,
        Err(error) if error.code() == ErrorCode::NotFound => false,
        Err(error) => return Err(git_error(error)),
    };
    if signs {
        return Ok(SignatureLoss::default());
    }
    let mut commits = 0;
    for oid in rewritten {
        let commit = repository.find_commit(oid.map_err(git_error)?).map_err(git_error)?;
        match commit.header_field_bytes(SIGNATURE_HEADER) {
            Ok(_) => commits += 1,
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(git_error(error)),
        }
    }
    Ok(SignatureLoss { commits })
}
const FETCH_HEAD: &str = "FETCH_HEAD";

pub(crate) fn remote_rewrite(
    path: &str,
    repo: &Repository,
    (branch_ref, head): (&str, Oid),
    base: &[Oid],
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<(RemoteRewrite, Vec<String>)> {
    use crate::branch_containment::{WORD_BITS, range_walk, reach_tip_masks};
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
    let (remotes, locals): (Vec<&BranchRef>, Vec<&BranchRef>) = refs
        .iter()
        .filter(|branch| !matches!(branch.kind, RefKind::Tag))
        .filter(|branch| {
            let resolved = crate::validation::parse_repository_oid(repo, &branch.target_sha)
                .ok()
                .is_some_and(|oid| repo.find_commit(oid).is_ok());
            incomplete |= !resolved;
            resolved
        })
        .partition(|branch| matches!(branch.kind, RefKind::RemoteBranch));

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

    let defaults = crate::branches::default_branch_names(repo)?;
    let (trunks, others): (Vec<_>, Vec<_>) = locals
        .into_iter()
        .filter(|branch| branch.full_name != branch_ref)
        .partition(|branch| defaults.contains(&branch.name));
    let tip_of = |branch: &&BranchRef| {
        crate::validation::parse_repository_oid(repo, &branch.target_sha).map_err(git_error)
    };
    let other_tips = others.iter().map(tip_of).collect::<Result<Vec<_>>>()?;
    let mut tips = remote_tips.clone();
    tips.extend(&other_tips);
    for trunk in &trunks {
        tips.push(tip_of(trunk)?);
    }
    let range: std::collections::HashSet<Oid> = commits.iter().copied().collect();
    let masks = if published_commits > 0 || !others.is_empty() {
        let heads = range.iter().chain(&other_tips).copied().collect();
        reach_tip_masks(repo, &tips, &heads, base, checkpoint)?
    } else {
        Default::default()
    };
    let reaches = |oid: &Oid, index: usize| {
        masks.get(oid).is_some_and(|mask| mask[index / WORD_BITS] >> (index % WORD_BITS) & 1 == 1)
    };
    let trunk_start = remotes.len() + others.len();
    let mut above = others
        .iter()
        .zip(&other_tips)
        .enumerate()
        .filter(|(index, (_, tip))| {
            range.iter().any(|oid| reaches(oid, remotes.len() + index))
                && !(trunk_start..tips.len()).any(|trunk| reaches(tip, trunk))
        })
        .map(|(_, (branch, _))| branch.name.clone())
        .take(MAX_CONSEQUENCE_ENTRIES)
        .collect::<Vec<_>>();
    above.sort();

    let mut branches = std::collections::BTreeMap::new();
    let mut touches_default_branch = false;
    let mut has_default_ref = false;
    let own_name = branch_ref.strip_prefix(LOCAL_BRANCH_REF_PREFIX);
    if published_commits > 0 {
        for (index, branch) in remotes.iter().enumerate() {
            let count = commits.iter().filter(|oid| reaches(oid, index)).count();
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
    let last_fetched_unix = last_fetch_time(repo);
    let rewrite = RemoteRewrite {
        published_commits,
        capped,
        incomplete,
        branches,
        last_fetched_unix,
        touches_default_branch: has_default_ref.then_some(touches_default_branch),
        own_branch: own_branch && has_default_ref && !touches_default_branch,
        rewritten_branch: own_name.map(str::to_owned),
    };
    Ok((rewrite, above))
}

fn last_fetch_time(repo: &Repository) -> Option<i64> {
    let modified = [repo.path(), repo.commondir()]
        .into_iter()
        .filter_map(|dir| std::fs::metadata(dir.join(FETCH_HEAD)).ok()?.modified().ok())
        .max()?;
    i64::try_from(modified.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs()).ok()
}

fn git_error(error: git2::Error) -> Error {
    git_err(PREVIEW, error)
}
