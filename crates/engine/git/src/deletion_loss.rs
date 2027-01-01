use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use git2::{BranchType, DiffOptions, ErrorCode, Oid, ReferenceType, Repository};
use shared_errors::{Error, Result};
use shared_types::{DeletionLoss, DestructiveOperation, OperationConsequence};

use crate::branch_containment::range_walk;
use crate::branch_hygiene::landed_note;
use crate::checkout::{branch_merge_status, remote_branch_merge_status};
use crate::consequences::MAX_CONSEQUENCE_ENTRIES;
use crate::discard::unsavable_count;
use crate::ref_prefixes::{LOCAL_BRANCH_REF_PREFIX, REMOTE_BRANCH_REF_PREFIX};
use crate::repository::{git_err, open_repository};
use crate::reset::{bounded_commits, bounded_diff_paths, diff_paths};
use crate::validation::{validated_index_entry_path, validated_oid, validated_pathspec};

const OPERATION: &str = "preview_deletion";
const TAG_PREFIX: &str = "refs/tags/";
const HOLDER_PREFIXES: [&str; 3] = [LOCAL_BRANCH_REF_PREFIX, REMOTE_BRANCH_REF_PREFIX, TAG_PREFIX];

pub(crate) fn preview(
    repo_path: &str,
    operation: &DestructiveOperation,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<OperationConsequence> {
    let repo = open_repository(repo_path)?;
    let mut preview = OperationConsequence::unchanged(operation.clone());
    checkpoint()?;
    match operation {
        DestructiveOperation::DeleteBranches { branch_names, remote } => {
            branches(&repo, branch_names, remote.as_deref(), checkpoint, &mut preview)?;
        }
        DestructiveOperation::DeleteTag { name } => tag(&repo, name, &mut preview)?,
        DestructiveOperation::DropStash { oid } => stash(&repo, oid, &mut preview)?,
        DestructiveOperation::DiscardFiles { paths } => {
            files(&repo, paths, checkpoint, &mut preview)?;
        }
        _ => return Err(Error::Validation { reason: OPERATION.to_owned() }),
    }
    Ok(preview)
}

fn holders(repo: &Repository, excluded: &[String], remotes_only: bool) -> Result<Vec<Oid>> {
    let failed = |err| git_err(OPERATION, err);
    let mut holders = Vec::new();
    for reference in repo.references().map_err(failed)? {
        let reference = reference.map_err(failed)?;
        let name = String::from_utf8_lossy(reference.name_bytes()).into_owned();
        let held = if remotes_only {
            name.starts_with(REMOTE_BRANCH_REF_PREFIX)
        } else {
            HOLDER_PREFIXES.iter().any(|prefix| name.starts_with(prefix))
        };
        if !held || reference.kind() != Some(ReferenceType::Direct) || excluded.contains(&name) {
            continue;
        }
        match reference.peel_to_commit() {
            Ok(commit) => holders.push(commit.id()),
            Err(error)
                if matches!(
                    error.code(),
                    ErrorCode::NotFound | ErrorCode::InvalidSpec | ErrorCode::Peel
                ) => {}
            Err(error) => return Err(failed(error)),
        }
    }
    if !remotes_only
        && (crate::own_head::is_borrowed(repo) || repo.head_detached().map_err(failed)?)
    {
        holders.extend(crate::staging::head_commit(repo)?.map(|commit| commit.id()));
    }
    Ok(holders)
}

fn branches(
    repo: &Repository,
    names: &[String],
    remote: Option<&str>,
    checkpoint: &dyn Fn() -> Result<()>,
    preview: &mut OperationConsequence,
) -> Result<()> {
    let failed = |err| git_err(OPERATION, err);
    let mut tips = Vec::new();
    let mut merged = Some(true);
    for name in names {
        checkpoint()?;
        let (kind, full_name, lookup) = match remote {
            Some(remote) => (
                BranchType::Remote,
                format!("{REMOTE_BRANCH_REF_PREFIX}{remote}/{name}"),
                format!("{remote}/{name}"),
            ),
            None => (BranchType::Local, format!("{LOCAL_BRANCH_REF_PREFIX}{name}"), name.clone()),
        };
        let branch = repo.find_branch(&lookup, kind).map_err(failed)?;
        let tip = branch.get().peel_to_commit().map_err(failed)?.id();
        tips.push(tip);
        let mut one = match remote {
            Some(_) => remote_branch_merge_status(repo, tip, &full_name, OPERATION)?,
            None => branch_merge_status(repo, &branch, OPERATION)?.0,
        };
        if remote.is_none()
            && one == Some(false)
            && let Some(note) = landed_note(repo, name)?
        {
            preview.landed.push(note);
            one = Some(true);
        }
        merged = match (merged, one) {
            (Some(false), _) | (_, Some(false)) => Some(false),
            (Some(true), Some(true)) => Some(true),
            _ => None,
        };
        preview.deleted_refs.push(full_name);
    }
    let Some((first, rest)) = tips.split_first() else {
        return Err(Error::Validation { reason: OPERATION.to_owned() });
    };
    let walk = |hidden: &[Oid]| {
        let mut walk = range_walk(repo, *first, &[], hidden, OPERATION)?;
        for tip in rest {
            walk.push(*tip).map_err(failed)?;
        }
        Ok::<_, Error>(walk)
    };
    let lost = walk(&holders(repo, &preview.deleted_refs, false)?)?;
    (preview.discarded_commits, preview.truncated) = bounded_commits(repo, lost, OPERATION)?;
    checkpoint()?;
    let published = walk(&holders(repo, &preview.deleted_refs, true)?)?
        .next()
        .transpose()
        .map_err(failed)?
        .is_none();
    preview.loss = Some(DeletionLoss::Branches { merged, published });
    Ok(())
}

fn tag(repo: &Repository, name: &str, preview: &mut OperationConsequence) -> Result<()> {
    let failed = |err| git_err(OPERATION, err);
    let full_name = format!("{TAG_PREFIX}{name}");
    let reference = repo.find_reference(&full_name).map_err(failed)?;
    preview.deleted_refs.push(full_name);
    let commit_reachable = match reference.peel_to_commit() {
        Ok(commit) => {
            let hidden = holders(repo, &preview.deleted_refs, false)?;
            let walk = range_walk(repo, commit.id(), &[], &hidden, OPERATION)?;
            (preview.discarded_commits, preview.truncated) =
                bounded_commits(repo, walk, OPERATION)?;
            Some(preview.discarded_commits.is_empty())
        }
        Err(error) if matches!(error.code(), ErrorCode::InvalidSpec | ErrorCode::Peel) => None,
        Err(error) => return Err(failed(error)),
    };
    preview.loss = Some(DeletionLoss::Tag { commit_reachable });
    Ok(())
}

fn stash(repo: &Repository, oid: &str, preview: &mut OperationConsequence) -> Result<()> {
    let failed = |err| git_err(OPERATION, err);
    let commit = repo.find_commit(validated_oid(oid)?).map_err(failed)?;
    let base = commit.parent(0).and_then(|parent| parent.tree()).map_err(failed)?;
    let index = commit.parent(1).and_then(|parent| parent.tree()).map_err(failed)?;
    let worktree = commit.tree().map_err(failed)?;
    let mut paths = BTreeSet::new();
    let mut changes = vec![(Some(&base), worktree), (Some(&base), index)];
    if commit.parent_count() > 2 {
        changes.push((None, commit.parent(2).and_then(|parent| parent.tree()).map_err(failed)?));
    }
    for (old, new) in changes {
        let diff = repo.diff_tree_to_tree(old, Some(&new), None).map_err(failed)?;
        let (changed, truncated) = bounded_diff_paths(&diff)?;
        preview.truncated |= truncated;
        paths.extend(changed);
    }
    let hidden = holders(repo, &[], false)?;
    let only_copy = range_walk(repo, commit.id(), &[], &hidden, OPERATION)?
        .next()
        .transpose()
        .map_err(failed)?
        .is_some();
    preview.loss = Some(DeletionLoss::Stash { files: paths.len(), only_copy });
    Ok(())
}

fn files(
    repo: &Repository,
    paths: &[String],
    checkpoint: &dyn Fn() -> Result<()>,
    preview: &mut OperationConsequence,
) -> Result<()> {
    let failed = |err| git_err(OPERATION, err);
    let workdir =
        repo.workdir().ok_or_else(|| Error::Validation { reason: OPERATION.to_owned() })?;
    let mut options = DiffOptions::new();
    options.include_untracked(false).disable_pathspec_match(true).update_index(false);
    for path in paths {
        let spec = validated_pathspec(path)?;
        if !spec.is_empty() {
            validated_index_entry_path(repo, path)?;
        }
        options.pathspec(spec).map_err(failed)?;
    }
    let diff = crate::external_filter::comparing_edits(
        repo,
        crate::git_environment::GitEnvironmentPolicy::ScrubInherited,
        || repo.diff_index_to_workdir(None, Some(&mut options)).map_err(failed),
    )?;
    let changed = diff_paths(&diff);
    let mut bytes = 0_u64;
    for raw in changed.iter().take(MAX_CONSEQUENCE_ENTRIES) {
        checkpoint()?;
        match std::fs::symlink_metadata(workdir.join(Path::new(OsStr::from_bytes(raw)))) {
            Ok(metadata) => bytes = bytes.saturating_add(metadata.len()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(Error::Diff { detail: error.to_string() }),
        }
    }
    let unsaved = unsavable_count(repo, &changed, checkpoint)?;
    let (discarded_paths, paths_truncated) = bounded_diff_paths(&diff)?;
    preview.discarded_paths = discarded_paths;
    preview.truncated = paths_truncated || changed.len() > MAX_CONSEQUENCE_ENTRIES;
    preview.loss = Some(DeletionLoss::Files { files: changed.len(), bytes, unsaved });
    Ok(())
}
