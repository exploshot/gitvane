use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use git2::{DiffOptions, ErrorCode, FileMode, Index, Oid, Repository, RepositoryState, Tree};
use shared_errors::{DiscardRejection, Error, render_conflict_location};
use shared_types::{DiscardCaptureOutcome, DiscardOperation};

use crate::GitEnvironmentPolicy;
use crate::discard::{DiscardRequest, Files, capture_around};
use crate::external_filter::comparing_edits;
use crate::repository::git_err;
use crate::reset::diff_paths;
use crate::status::OpenSequence;
use crate::tree_merge::rerere::{MAX_FILE_BYTES, read_optional};
use crate::validation::is_absent;

const HEAD_REF: &str = "HEAD";
const READ_SEQUENCE_OPERATION: &str = "read_sequence";
const SEQUENCE_TODO_PATH: &str = "sequencer/todo";
const SEQUENCE_PICK: &str = "pick";
const SEQUENCE_REVERT: &str = "revert";
const SEQUENCE_LAST_STEP_PATH: &str = "sequencer/abort-safety";
pub(crate) const SEQUENCE_START_PATH: &str = "sequencer/head";
const MAX_SEQUENCE_START_BYTES: u64 = 80;
const MAX_RECOVERY_PATH_CHARS: usize = 200;
const HAND_CHANGES_OPERATION: &str = "changes_by_hand";
const AUTO_MERGE_REF: &str = "AUTO_MERGE";
const INDEX_STAGE_MASK: u16 = 0x3000;
const FILE_TYPE_MASK: u32 = 0o170000;
const REGULAR_MODE: u32 = 0o100000;
const SKIP_WORKTREE_FLAG: u16 = 0x4000;
const IN_THE_WAY_OPERATION: &str = "changes_in_the_way";
const IN_THE_WAY: &str = "commit or stash first: local changes are in the way";

pub(crate) fn recovery_conflict_paths(
    operation: &'static str,
    index: &git2::Index,
) -> Result<Vec<String>, Error> {
    let failed = |error| git_err(operation, error);
    let mut paths = std::collections::BTreeSet::new();
    for conflict in index.conflicts().map_err(failed)? {
        let conflict = conflict.map_err(failed)?;
        for entry in [conflict.ancestor, conflict.our, conflict.their].into_iter().flatten() {
            paths.insert(String::from_utf8_lossy(&entry.path).into_owned());
        }
    }
    Ok(paths.into_iter().collect())
}

pub(crate) fn recovery_paths_detail(detail: String, paths: &[String]) -> String {
    if paths.is_empty() {
        return detail;
    }
    let shown = paths
        .iter()
        .take(shared_errors::MAX_DISPLAYED_CONFLICT_PATHS)
        .map(|path| shared_types::text_safety::revealed(path, MAX_RECOVERY_PATH_CHARS, |_| false).0)
        .collect::<Vec<_>>()
        .join(", ");
    let total = paths.len();
    format!(
        "{detail}; blocking paths ({total} total, showing up to {}): {shown}; resolve and stage conflicts \
         or save local changes outside this operation, then retry continue or abort; \
         `gv conflicts list` lists unresolved conflicts",
        shared_errors::MAX_DISPLAYED_CONFLICT_PATHS
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PendingSequence {
    Pick,
    Revert,
}

pub(crate) fn repository_operation_in_progress(repo: &Repository) -> Result<bool, Error> {
    refuse_open_sequence(repo)?;
    Ok(repo.state() != RepositoryState::Clean)
}

pub(crate) fn changes_in_the_way(
    repo: &Repository,
    picked: &[(Oid, usize)],
) -> Result<Option<String>, Error> {
    let failed = |error| git_err(IN_THE_WAY_OPERATION, error);
    let head = crate::staging::head_commit(repo)?;
    let tree = head.map(|head| head.tree()).transpose().map_err(failed)?;
    let staged = repo.diff_tree_to_index(tree.as_ref(), None, None).map_err(failed)?;
    let mut blocking: BTreeSet<Vec<u8>> = staged
        .deltas()
        .filter_map(|delta| delta.new_file().path_bytes().map(<[u8]>::to_vec))
        .collect();
    let edited = crate::status::edited_paths(repo, false)?;
    let mut touched = BTreeSet::new();
    for (oid, parent) in picked {
        let commit = repo.find_commit(*oid).map_err(failed)?;
        let before = match commit.parents().nth(*parent) {
            Some(parent) => Some(parent.tree().map_err(failed)?),
            None => None,
        };
        let after = commit.tree().map_err(failed)?;
        let diff = repo.diff_tree_to_tree(before.as_ref(), Some(&after), None).map_err(failed)?;
        for delta in diff.deltas() {
            let sides = [delta.old_file(), delta.new_file()];
            let files = sides.iter().filter(|side| side.mode() != FileMode::Commit);
            touched.extend(files.filter_map(|side| side.path_bytes()).map(<[u8]>::to_vec));
        }
    }
    blocking.extend(edited.into_iter().filter(|path| touched.contains(path)));
    let blocking: Vec<String> =
        blocking.iter().map(|path| String::from_utf8_lossy(path).into_owned()).collect();
    Ok((!blocking.is_empty())
        .then(|| format!("{IN_THE_WAY}{}", render_conflict_location(&blocking))))
}

// Resolutions GitVane wrote itself join AUTO_MERGE, so they do not count as
// changed by hand. NGG-4427.
pub(crate) fn record_automatic_resolutions(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    paths: &[Vec<u8>],
) {
    if !paths.is_empty()
        && let Err(error) = write_automatic_resolutions(repo, environment, paths)
    {
        tracing::warn!(%error, "an automatic resolution will count as changed by hand");
    }
}

fn write_automatic_resolutions(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    paths: &[Vec<u8>],
) -> Result<(), Error> {
    let failed = |error| git_err(HAND_CHANGES_OPERATION, error);
    let automatic = match repo.refname_to_id(AUTO_MERGE_REF) {
        Ok(tree) => repo.find_tree(tree).map_err(failed)?,
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(()),
        Err(error) => return Err(failed(error)),
    };
    let Some(workdir) = repo.workdir() else {
        return Ok(());
    };
    let index = repo.index().map_err(failed)?;
    let mut recorded = Index::new_ext(repo.object_format()).map_err(failed)?;
    recorded.read_tree(&automatic).map_err(failed)?;
    for path in paths {
        let native = Path::new(OsStr::from_bytes(path));
        if let Some(entry) = index.get_path(native, 0) {
            recorded.add(&entry).map_err(failed)?;
        } else if let Some(mut entry) = recorded.get_path(native, 0)
            && entry.mode & FILE_TYPE_MASK == REGULAR_MODE
        {
            let Some(content) = read_optional(&workdir.join(native), MAX_FILE_BYTES)? else {
                continue;
            };
            let mut writer = repo.blob_writer(Some(native)).map_err(failed)?;
            writer.write_all(&content).map_err(|error| Error::Git {
                operation: HAND_CHANGES_OPERATION,
                detail: error.to_string(),
            })?;
            entry.id = writer.commit().map_err(failed)?;
            recorded.add(&entry).map_err(failed)?;
        }
    }
    let tree = recorded.write_tree_to(repo).map_err(failed)?;
    crate::operation_state::write_worktree_ref(
        repo,
        environment,
        crate::operation_state::WorktreeRef::AutoMerge,
        tree,
    )
}

// What an abort would lose: files that no longer hold what the merge or the
// picked commit left there. See NGG-4427.
pub(crate) fn changed_by_hand(
    repo: &mut Repository,
    environment: GitEnvironmentPolicy,
    every_edit_is_lost: bool,
) -> Result<BTreeSet<Vec<u8>>, Error> {
    let failed = |error| git_err(HAND_CHANGES_OPERATION, error);
    let automatic = match repo.refname_to_id(AUTO_MERGE_REF) {
        Ok(tree) => Some(tree),
        Err(error) if error.code() == ErrorCode::NotFound => None,
        Err(error) => return Err(failed(error)),
    };
    let untouched = match automatic {
        None if !every_edit_is_lost => {
            let mut untouched = crate::merge_discard::untouched_merge_paths(repo, environment)?;
            let path = repo.path().to_string_lossy().into_owned();
            let resolved = crate::merge::structurally_resolved_merge_paths(&path)?;
            untouched.extend(resolved.into_iter().map(String::into_bytes));
            Some(untouched)
        }
        _ => None,
    };
    let head = repo.head().and_then(|head| head.peel_to_tree()).map_err(failed)?;
    let baseline = match automatic {
        Some(tree) => repo.find_tree(tree).map_err(failed)?,
        None => head.clone(),
    };
    let index = crate::tree_switch::index_of_present_files(repo)?;
    let merged = repo.diff_tree_to_tree(Some(&head), Some(&baseline), None).map_err(failed)?;
    let staged = repo.diff_tree_to_index(Some(&head), Some(&index), None).map_err(failed)?;
    let mut candidates = diff_paths(&merged);
    candidates.extend(diff_paths(&staged));
    if every_edit_is_lost {
        candidates.extend(crate::status::edited_paths(repo, false)?);
    }
    if let Some(untouched) = untouched {
        candidates.retain(|path| !untouched.contains(path));
        return Ok(candidates);
    }
    if candidates.is_empty() {
        return Ok(candidates);
    }
    let mut expected = Index::new_ext(repo.object_format()).map_err(failed)?;
    expected.read_tree(&baseline).map_err(failed)?;
    let mut options = DiffOptions::new();
    options
        .update_index(false)
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .ignore_submodules(true)
        .disable_pathspec_match(true);
    for path in &candidates {
        options.pathspec(path.as_slice()).map_err(failed)?;
    }
    let edited = comparing_edits(repo, environment, || {
        repo.diff_index_to_workdir(Some(&expected), Some(&mut options))
            .map(|diff| diff_paths(&diff))
            .map_err(failed)
    })?;
    let unmerged: BTreeSet<Vec<u8>> = index
        .iter()
        .filter(|entry| entry.flags & INDEX_STAGE_MASK != 0)
        .map(|entry| entry.path)
        .collect();
    candidates.retain(|path| {
        let native = Path::new(OsStr::from_bytes(path));
        let held = |index: &Index| index.get_path(native, 0).map(|entry| (entry.id, entry.mode));
        let outside_cone = index
            .get_path(native, 0)
            .is_some_and(|entry| entry.flags_extended & SKIP_WORKTREE_FLAG != 0);
        (edited.contains(path) && !outside_cone)
            || (!unmerged.contains(path) && held(&index) != held(&expected))
    });
    Ok(candidates)
}

#[derive(Debug, Clone, Default)]
pub struct AbortChoice {
    pub keep_changes: bool,
    pub confirm_without_backup: bool,
    pub confirmed_unsaved_paths: Vec<String>,
}

// The files are saved with the discarded changes before the abort runs.
pub(crate) fn abort_keeping<T>(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    choice: &AbortChoice,
    operation: DiscardOperation,
    changed: &BTreeSet<Vec<u8>>,
    target: &Tree<'_>,
    abort: impl FnOnce() -> Result<T, Error>,
) -> Result<(T, DiscardCaptureOutcome), Error> {
    if changed.is_empty() {
        return abort().map(|value| (value, DiscardCaptureOutcome::default()));
    }
    if !choice.keep_changes {
        let paths = changed.iter().map(|path| String::from_utf8_lossy(path).into_owned());
        let reason = DiscardRejection::ChangesByHand { paths: paths.collect() };
        return Err(Error::Discard { reason });
    }
    let mut after = Files::new();
    for path in changed {
        let native = Path::new(OsStr::from_bytes(path));
        if let Some(entry) = crate::tree_switch::optional_tree_entry(target, native)? {
            after.insert(path.clone(), (entry.id(), entry.filemode() as u32));
        }
    }
    let request = DiscardRequest {
        operation,
        workdir_paths: changed.clone(),
        staged_paths: changed.clone(),
        after,
        environment,
        confirm_without_backup: choice.confirm_without_backup,
        confirmed_unsaved_paths: choice.confirmed_unsaved_paths.clone(),
    };
    capture_around(repo, request, abort)
}

pub(crate) fn refuse_open_sequence(repo: &Repository) -> Result<(), Error> {
    if pending_sequence(repo)?.is_some() {
        let path = repo.path().display();
        return Err(Error::Validation {
            reason: format!(
                "a cherry-pick or revert is still open in {path}: continue it, forget the sequence \
                 (--quit, keeps HEAD and files) or abort it first"
            ),
        });
    }
    Ok(())
}

pub(crate) fn pending_sequence(repo: &Repository) -> Result<Option<PendingSequence>, Error> {
    if repo.state() != RepositoryState::Clean {
        return Ok(None);
    }
    let Some(todo) = sequence_file_start(repo, SEQUENCE_TODO_PATH)? else {
        return Ok(None);
    };
    Ok(match todo.split_whitespace().next() {
        Some(SEQUENCE_PICK) => Some(PendingSequence::Pick),
        Some(SEQUENCE_REVERT) => Some(PendingSequence::Revert),
        _ => None,
    })
}

pub(crate) fn open_sequence(repo: &Repository) -> Result<Option<OpenSequence>, Error> {
    if pending_sequence(repo)?.is_none() {
        return Ok(None);
    }
    let Some(start) = sequence_file_start(repo, SEQUENCE_START_PATH)? else {
        return Ok(Some(OpenSequence::StartMissing));
    };
    if sequence_head_moved(repo)? {
        return Ok(Some(OpenSequence::HeadMoved));
    }
    let failed = |error| git_err(READ_SEQUENCE_OPERATION, error);
    let head = repo.head().and_then(|head| head.peel_to_commit()).map_err(failed)?;
    let tree = head.tree().map_err(failed)?;
    let staged = repo.diff_tree_to_index(Some(&tree), None, None).map_err(failed)?;
    Ok(Some(if start.trim() != head.id().to_string() || staged.deltas().len() > 0 {
        OpenSequence::AbortDiscards
    } else {
        OpenSequence::AbortKeeps
    }))
}

pub(crate) fn sequence_head_moved(repo: &Repository) -> Result<bool, Error> {
    let Some(expected) = sequence_file_start(repo, SEQUENCE_LAST_STEP_PATH)? else {
        return Ok(repo.path().join(SEQUENCE_START_PATH).exists());
    };
    match repo.refname_to_id(HEAD_REF) {
        Ok(head) => Ok(head.to_string() != expected.trim()),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(true),
        Err(error) => Err(git_err(READ_SEQUENCE_OPERATION, error)),
    }
}

pub(crate) fn sequence_file_start(repo: &Repository, name: &str) -> Result<Option<String>, Error> {
    let failed = |error: std::io::Error| Error::Git {
        operation: READ_SEQUENCE_OPERATION,
        detail: error.to_string(),
    };
    let file = match File::open(repo.path().join(name)) {
        Ok(file) => file,
        Err(error) if is_absent(&error) => return Ok(None),
        Err(error) => return Err(failed(error)),
    };
    let mut start = Vec::new();
    file.take(MAX_SEQUENCE_START_BYTES).read_to_end(&mut start).map_err(failed)?;
    Ok(Some(String::from_utf8_lossy(&start).into_owned()))
}
