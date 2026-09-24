use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use git2::build::CheckoutBuilder;
use git2::{
    CherrypickOptions, ErrorCode, Oid, Repository, RepositoryState, WorktreeAddOptions,
    WorktreePruneOptions,
};
use sha2::{Digest, Sha256};
use shared_errors::{Error, StackRejection};
use shared_types::{StackOperationId, StackResolutionTier};

use super::refs::{
    base_ref, branch_ref, delete_ref, delete_repause_intent, pick_ref, ref_tip, repause_intent,
    secondary_ref, write_pause_site, write_repause_intent,
};
use super::replay::{
    commit_like, conflicted_paths, is_join_merge, line_commits, merge_commit_like, replay_commits,
    Halt, HaltCause, Replay, ReplayContext, RestackLine,
};
use super::synthetic_anchor::Anchors;
use crate::repository::git_err;
use crate::stack_graph::rejected;

const OPERATION: &str = "stack_restack_pause";
const PAUSE_NAME_PREFIX: &str = "ngg-restack-";
const PAUSE_NAME_DIGEST_BYTES: usize = 12;
const PAUSE_NAME_FIELD_SEPARATOR: &[u8] = b"\0";
const PAUSE_SITE_OCCUPIED: &str = "restack pause worktree path is already occupied";
const PICK_OUTSIDE_LINE: &str = "paused commit is not part of the branch being restacked";
const NEXT_COMMIT: usize = 1;
const PAUSE_PATH_NOT_UTF8: &str = "restack pause worktree path is not valid UTF-8";
const PAUSE_SECONDARY_MISMATCH: &str =
    "paused secondary tip does not match the join shape of the branch being restacked";

pub(super) struct PauseSite {
    name: String,
    path: PathBuf,
}

impl PauseSite {
    pub fn new(worktree_root: &Path, operation_id: &StackOperationId, branch_name: &str) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(operation_id.as_str().as_bytes());
        hasher.update(PAUSE_NAME_FIELD_SEPARATOR);
        hasher.update(branch_name.as_bytes());
        let digest: String = hasher
            .finalize()
            .iter()
            .take(PAUSE_NAME_DIGEST_BYTES)
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let name = format!("{PAUSE_NAME_PREFIX}{digest}");
        let path = worktree_root.join(&name);
        Self { name, path }
    }

    pub fn path_string(&self) -> Result<String, Error> {
        self.path
            .to_str()
            .map(str::to_string)
            .ok_or_else(|| Error::Validation { reason: PAUSE_PATH_NOT_UTF8.to_string() })
    }
}

pub(super) struct Materialized {
    pub worktree_path: String,
    pub conflicted_paths: Vec<String>,
}

pub(super) enum Resolution {
    Resolved { tip: Oid, tier: StackResolutionTier },
    Paused { conflicted_paths: Vec<String>, cause: HaltCause },
}

pub(super) fn materialize(
    repository: &Repository,
    worktree_root: &Path,
    operation_id: &StackOperationId,
    line: &RestackLine,
    halt: &Halt,
) -> Result<Materialized, Error> {
    let site = PauseSite::new(worktree_root, operation_id, &line.branch_name);
    fs::create_dir_all(worktree_root).map_err(fs_err)?;
    if path_occupied(&site.path)? {
        return Err(Error::Worktree {
            operation: OPERATION,
            detail: PAUSE_SITE_OCCUPIED.to_string(),
        });
    }
    match create_site(repository, &site, operation_id, line, halt) {
        Ok(materialized) => Ok(materialized),
        Err(error) => {
            remove(repository, worktree_root, operation_id, &line.branch_name)?;
            Err(error)
        }
    }
}

fn create_site(
    repository: &Repository,
    site: &PauseSite,
    operation_id: &StackOperationId,
    line: &RestackLine,
    halt: &Halt,
) -> Result<Materialized, Error> {
    let base = repository.find_commit(halt.base).map_err(|err| git_err(OPERATION, err))?;
    let transient =
        repository.branch(&site.name, &base, false).map_err(|err| git_err(OPERATION, err))?;
    let worktree = {
        let mut options = WorktreeAddOptions::new();
        options.reference(Some(transient.get()));
        repository
            .worktree(&site.name, &site.path, Some(&options))
            .map_err(|err| git_err(OPERATION, err))?
    };
    let isolated =
        Repository::open_from_worktree(&worktree).map_err(|err| git_err(OPERATION, err))?;
    isolated.set_head_detached(halt.base).map_err(|err| git_err(OPERATION, err))?;
    drop(transient);
    delete_ref(repository, &branch_ref(&site.name))?;
    let conflicted_paths = {
        let picked_commit =
            repository.find_commit(halt.picked).map_err(|err| git_err(OPERATION, err))?;
        if is_join_merge(line, &picked_commit) {
            merge_into(&isolated, halt.secondary_tip.ok_or_else(join_tip_missing)?)?
        } else {
            pick_into(&isolated, halt.picked)?
        }
    };
    write_pause_site(
        repository,
        operation_id,
        &line.branch_name,
        halt.picked,
        halt.base,
        halt.secondary_tip,
    )?;
    Ok(Materialized { worktree_path: site.path_string()?, conflicted_paths })
}

pub(super) fn resolve(
    repository: &Repository,
    anchors: &mut Anchors<'_>,
    worktree_root: &Path,
    operation_id: &StackOperationId,
    lines: &[RestackLine],
    line: &RestackLine,
) -> Result<Resolution, Error> {
    let site = PauseSite::new(worktree_root, operation_id, &line.branch_name);
    let not_paused =
        || rejected(StackRejection::RestackNodeNotPaused { branch_name: line.branch_name.clone() });
    let mut picked =
        ref_tip(repository, &pick_ref(operation_id, &line.branch_name))?.ok_or_else(not_paused)?;
    let base =
        ref_tip(repository, &base_ref(operation_id, &line.branch_name))?.ok_or_else(not_paused)?;
    let mut secondary_tip = ref_tip(repository, &secondary_ref(operation_id, &line.branch_name))?;
    if secondary_tip.is_some() != line.secondary_parent.is_some() {
        return Err(join_tip_missing());
    }
    let worktree = match repository.find_worktree(&site.name) {
        Ok(worktree) => worktree,
        Err(err) if err.code() == ErrorCode::NotFound => return Err(not_paused()),
        Err(err) => return Err(git_err(OPERATION, err)),
    };
    let isolated =
        Repository::open_from_worktree(&worktree).map_err(|err| git_err(OPERATION, err))?;
    let mut head = isolated
        .head()
        .and_then(|head| head.peel_to_commit())
        .map_err(|err| git_err(OPERATION, err))?;
    if head.id() != base {
        match repause_intent(repository, operation_id, &line.branch_name)? {
            Some((pending_pick, pending_base, pending_secondary)) if head.id() == pending_base => {
                if isolated.state() == RepositoryState::Clean {
                    let mut checkout = CheckoutBuilder::new();
                    checkout.force().remove_untracked(true);
                    isolated
                        .checkout_head(Some(&mut checkout))
                        .map_err(|err| git_err(OPERATION, err))?;
                    apply_pause_pick(&isolated, line, pending_pick, pending_secondary)?;
                }
                write_pause_site(
                    repository,
                    operation_id,
                    &line.branch_name,
                    pending_pick,
                    pending_base,
                    pending_secondary,
                )?;
                delete_repause_intent(repository, operation_id, &line.branch_name)?;
                picked = pending_pick;
                secondary_tip = pending_secondary;
                head = isolated
                    .head()
                    .and_then(|head| head.peel_to_commit())
                    .map_err(|err| git_err(OPERATION, err))?;
            }
            _ => {
                return Err(rejected(StackRejection::RestackPauseHeadMoved {
                    branch_name: line.branch_name.clone(),
                    expected_oid: base.to_string(),
                    observed_oid: head.id().to_string(),
                }));
            }
        }
    } else {
        delete_repause_intent(repository, operation_id, &line.branch_name)?;
    }
    let mut index = isolated.index().map_err(|err| git_err(OPERATION, err))?;
    if index.has_conflicts() {
        return Err(rejected(StackRejection::RestackResolutionUnfinished {
            branch_name: line.branch_name.clone(),
            conflicted_paths: conflicted_paths(&index)?,
        }));
    }
    let tree = index.write_tree().map_err(|err| git_err(OPERATION, err))?;
    let picked_commit = repository.find_commit(picked).map_err(|err| git_err(OPERATION, err))?;
    let parent = repository.find_commit(head.id()).map_err(|err| git_err(OPERATION, err))?;
    let resolved = if is_join_merge(line, &picked_commit) {
        let joined = secondary_tip.ok_or_else(join_tip_missing)?;
        let secondary_commit =
            repository.find_commit(joined).map_err(|err| git_err(OPERATION, err))?;
        merge_commit_like(repository, &picked_commit, tree, &parent, &secondary_commit)?
    } else {
        commit_like(repository, &picked_commit, tree, &parent)?
    };
    let commits = line_commits(repository, lines, line)?;
    let position = commits
        .iter()
        .position(|oid| *oid == picked)
        .ok_or_else(|| Error::Validation { reason: PICK_OUTSIDE_LINE.to_string() })?;
    let start = position + NEXT_COMMIT;
    match replay_commits(
        ReplayContext { repository, anchors, lines, line },
        &commits,
        start,
        resolved,
        secondary_tip,
    )? {
        Replay::Replayed { tip, tier } => Ok(Resolution::Resolved { tip, tier }),
        Replay::Halted(halt) => {
            write_repause_intent(
                repository,
                operation_id,
                &line.branch_name,
                halt.picked,
                halt.base,
                halt.secondary_tip,
            )?;
            isolated.cleanup_state().map_err(|err| git_err(OPERATION, err))?;
            isolated.set_head_detached(halt.base).map_err(|err| git_err(OPERATION, err))?;
            let mut checkout = CheckoutBuilder::new();
            checkout.force().remove_untracked(true);
            isolated.checkout_head(Some(&mut checkout)).map_err(|err| git_err(OPERATION, err))?;
            let paths = apply_pause_pick(&isolated, line, halt.picked, halt.secondary_tip)?;
            write_pause_site(
                repository,
                operation_id,
                &line.branch_name,
                halt.picked,
                halt.base,
                halt.secondary_tip,
            )?;
            delete_repause_intent(repository, operation_id, &line.branch_name)?;
            Ok(Resolution::Paused { conflicted_paths: paths, cause: halt.cause })
        }
    }
}

pub(super) fn remove(
    repository: &Repository,
    worktree_root: &Path,
    operation_id: &StackOperationId,
    branch_name: &str,
) -> Result<(), Error> {
    let site = PauseSite::new(worktree_root, operation_id, branch_name);
    match repository.find_worktree(&site.name) {
        Ok(worktree) => {
            let mut options = WorktreePruneOptions::new();
            options.valid(true).working_tree(true).locked(true);
            worktree.prune(Some(&mut options)).map_err(|err| git_err(OPERATION, err))?;
        }
        Err(err) if err.code() == ErrorCode::NotFound => {}
        Err(err) => return Err(git_err(OPERATION, err)),
    }
    if path_occupied(&site.path)? {
        fs::remove_dir_all(&site.path).map_err(fs_err)?;
    }
    delete_ref(repository, &branch_ref(&site.name))?;
    delete_ref(repository, &pick_ref(operation_id, branch_name))?;
    delete_ref(repository, &base_ref(operation_id, branch_name))?;
    delete_ref(repository, &secondary_ref(operation_id, branch_name))?;
    delete_repause_intent(repository, operation_id, branch_name)
}

fn apply_pause_pick(
    isolated: &Repository,
    line: &RestackLine,
    picked: Oid,
    secondary_tip: Option<Oid>,
) -> Result<Vec<String>, Error> {
    let commit = isolated.find_commit(picked).map_err(|err| git_err(OPERATION, err))?;
    if is_join_merge(line, &commit) {
        merge_into(isolated, secondary_tip.ok_or_else(join_tip_missing)?)
    } else {
        pick_into(isolated, picked)
    }
}

pub(super) fn pause_path(
    worktree_root: &Path,
    operation_id: &StackOperationId,
    branch_name: &str,
) -> Result<String, Error> {
    PauseSite::new(worktree_root, operation_id, branch_name).path_string()
}

fn pick_into(isolated: &Repository, picked: Oid) -> Result<Vec<String>, Error> {
    let commit = isolated.find_commit(picked).map_err(|err| git_err(OPERATION, err))?;
    let mut checkout = CheckoutBuilder::new();
    checkout.safe().allow_conflicts(true).conflict_style_merge(true);
    let mut options = CherrypickOptions::new();
    options.checkout_builder(checkout);
    isolated.cherrypick(&commit, Some(&mut options)).map_err(|err| git_err(OPERATION, err))?;
    let index = isolated.index().map_err(|err| git_err(OPERATION, err))?;
    conflicted_paths(&index)
}

fn merge_into(isolated: &Repository, secondary_tip: Oid) -> Result<Vec<String>, Error> {
    let annotated =
        isolated.find_annotated_commit(secondary_tip).map_err(|err| git_err(OPERATION, err))?;
    let mut checkout = CheckoutBuilder::new();
    checkout.safe().allow_conflicts(true).conflict_style_merge(true);
    isolated
        .merge(&[&annotated], None, Some(&mut checkout))
        .map_err(|err| git_err(OPERATION, err))?;
    let index = isolated.index().map_err(|err| git_err(OPERATION, err))?;
    conflicted_paths(&index)
}

pub(super) fn path_occupied(path: &Path) -> Result<bool, Error> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
        Err(err) => Err(fs_err(err)),
    }
}

fn fs_err(err: std::io::Error) -> Error {
    Error::Worktree { operation: OPERATION, detail: err.to_string() }
}

fn join_tip_missing() -> Error {
    Error::Validation { reason: PAUSE_SECONDARY_MISMATCH.to_string() }
}
