use std::collections::HashSet;

use git2::{Oid, Repository};
use shared_errors::Error;
use shared_types::{
    BranchRef, RebaseAvailability, RefKind,
    history_reorder::{
        HistoryReorderPreflight, HistoryReorderRefusal, HistoryReorderRow, HistoryReorderRowRefusal,
    },
};

use crate::{
    branches::list_branch_refs,
    rebase::{build_rebase_plan, rebase_availability},
    repository::{git_err, open_repository},
    validation::validated_oid,
};

const HISTORY_REORDER_STEP: &str = "history_reorder_preflight";
const MIN_REORDERABLE_COMMITS: usize = 2;

pub fn history_reorder_preflight(
    repo_path: &str,
    branch_name: &str,
) -> Result<HistoryReorderPreflight, Error> {
    let branches = list_branch_refs(repo_path)?;
    let branch = branches
        .iter()
        .find(|candidate| {
            matches!(candidate.kind, RefKind::LocalBranch) && candidate.name == branch_name
        })
        .ok_or_else(|| Error::RevisionNotFound { revision: branch_name.to_string() })?;
    let Some(upstream) = branch.upstream.as_deref().and_then(|name| find_upstream(&branches, name))
    else {
        return Ok(refused(HistoryReorderRefusal::NoUpstream));
    };
    let (ahead, behind) = open_repository(repo_path)?
        .graph_ahead_behind(
            validated_oid(&branch.target_sha)?,
            validated_oid(&upstream.target_sha)?,
        )
        .map_err(|err| git_err(HISTORY_REORDER_STEP, err))?;
    if behind > 0 {
        return Ok(refused(HistoryReorderRefusal::BehindUpstream));
    }
    if ahead < MIN_REORDERABLE_COMMITS {
        return Ok(refused(HistoryReorderRefusal::NoRange));
    }
    if let RebaseAvailability::BlockedByMergeCommit { merge_oid } =
        rebase_availability(repo_path, &upstream.target_sha, &branch.target_sha)?
    {
        return Ok(refused(HistoryReorderRefusal::MergeCommit { merge_oid }));
    }
    let plan = build_rebase_plan(repo_path, &upstream.target_sha, &branch.target_sha)?;
    let unpublished = unpublished_commits(repo_path, &branches, &branch.target_sha)?;
    let rows = plan
        .steps
        .iter()
        .map(|step| {
            let published =
                validated_oid(&step.commit_oid).map(|oid| !unpublished.contains(&oid))?;
            Ok(HistoryReorderRow {
                commit_oid: step.commit_oid.clone(),
                refusal: published.then_some(HistoryReorderRowRefusal::Published),
            })
        })
        .collect::<Result<Vec<_>, Error>>()?;
    Ok(HistoryReorderPreflight::Reorderable { plan, rows })
}

fn refused(reason: HistoryReorderRefusal) -> HistoryReorderPreflight {
    HistoryReorderPreflight::Refused { reason }
}

fn find_upstream<'a>(branches: &'a [BranchRef], upstream_name: &str) -> Option<&'a BranchRef> {
    branches.iter().find(|candidate| {
        !matches!(candidate.kind, RefKind::Tag)
            && (candidate.name == upstream_name || candidate.full_name == upstream_name)
    })
}

fn unpublished_commits(
    repo_path: &str,
    branches: &[BranchRef],
    head_sha: &str,
) -> Result<HashSet<Oid>, Error> {
    let repository = open_repository(repo_path)?;
    let mut walk = repository.revwalk().map_err(|err| git_err(HISTORY_REORDER_STEP, err))?;
    walk.push(validated_oid(head_sha)?).map_err(|err| git_err(HISTORY_REORDER_STEP, err))?;
    for remote in
        branches.iter().filter(|candidate| matches!(candidate.kind, RefKind::RemoteBranch))
    {
        hide_tip(&repository, &mut walk, &remote.target_sha)?;
    }
    walk.map(|oid| oid.map_err(|err| git_err(HISTORY_REORDER_STEP, err))).collect()
}

fn hide_tip(
    repository: &Repository,
    walk: &mut git2::Revwalk<'_>,
    target_sha: &str,
) -> Result<(), Error> {
    let tip = validated_oid(target_sha)?;
    repository.find_commit(tip).map_err(|err| git_err(HISTORY_REORDER_STEP, err))?;
    walk.hide(tip).map_err(|err| git_err(HISTORY_REORDER_STEP, err))
}
