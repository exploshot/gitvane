use std::{
    collections::{BTreeMap, BTreeSet, HashMap, hash_map::Entry},
    ffi::{OsStr, OsString},
    fs,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::Duration,
};

use git2::{
    AttrCheckFlags, CheckoutNotificationType, Index, IndexEntry, Object, ObjectType, Oid,
    Repository, Tree, build::CheckoutBuilder,
};
use shared_errors::{CheckoutFilterRefusal, Error};

use crate::{
    GitEnvironmentPolicy,
    agent_worktrees::active_checkout_filter,
    external_filter::{
        FilterUse, cancellation, commit_index, finishing, with_clean_filters, with_filters,
    },
    git_environment::select_repository_location,
    open_change::{IndexLock, OpenChange, is_ending},
    path_identity::{decode, encode},
    repository::{git_err, open_repository_path},
    status::edited_paths,
    worktree_update::{
        Change, Changes, Version, bytes_path, filter_failure, is_gitlink, read_stat,
        update_worktree,
    },
};

const OPERATION: &str = "checkout_filters";
const RESTORED_COPY: &str = "restored";
const CHANGED_MEANWHILE: &str = "changed while the files were written, that version is at";
const CHANGED_COPY: &str = "changed";
const KEPT_PREFIX: &str = "gitvane-kept-";
const CHANGED_WHILE_COPIED: &str = "the file changed while it was copied";
const LEFT_AS_IT_IS: &str = "changed while the files were written, left as it is";
const EXECUTE_BITS: u32 = 0o111;
const FILE_TIMESTAMP_TICK: Duration = Duration::from_millis(10);
const IGNORE_CASE_KEY: &str = "core.ignorecase";
const WORKTREE_REQUIRED: &str = "filtered checkout requires a working directory";
const UNSUPPORTED_RECOVERY: &str = "filtered checkout path contains a symlink";
const FILTER_COMMAND_KEYS: &str = "^filter\\..*\\.(smudge|process)$";
const FILTER_SETTING_KEYS: &str = "^filter\\..*\\.(clean|smudge|process)$";
const FILTERABLE_MODES: [git2::FileMode; 2] =
    [git2::FileMode::Blob, git2::FileMode::BlobExecutable];
const NO_HEAD_ERRORS: [git2::ErrorCode; 2] =
    [git2::ErrorCode::UnbornBranch, git2::ErrorCode::NotFound];
const ABSENT_PATH_KINDS: [std::io::ErrorKind; 2] =
    [std::io::ErrorKind::NotFound, std::io::ErrorKind::NotADirectory];
const SHELL: &str = "sh";
const SHELL_COMMAND: &str = "-c";
const NO_PROMPTS: [(&str, &str); 3] =
    [("GIT_TERMINAL_PROMPT", "0"), ("GIT_ASKPASS", ""), ("SSH_ASKPASS", "")];

fn version(file: git2::DiffFile<'_>) -> Version {
    (file.id(), u32::from(file.mode()))
}

pub fn require_unfiltered_checkout<'repo>(
    repo: &'repo Repository,
    object: Option<&Object<'_>>,
    index: Option<&Index>,
    checkout: &CheckoutBuilder<'_>,
) -> Result<&'repo Repository, Error> {
    crate::checkout::require_no_folded_names_replaced(repo, object, index, Some(checkout))?;
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    if !has_filter_commands(repo)? {
        return Ok(repo);
    }
    let mut paths = BTreeSet::new();
    let Some(mut probe) = checkout.checkout_probe() else {
        return Ok(repo);
    };
    probe.notify_on(CheckoutNotificationType::UPDATED).notify(|_, path, _, target, _| {
        if let (Some(path), Some(target)) = (path, target)
            && FILTERABLE_MODES.contains(&target.mode())
        {
            paths.insert(path.to_path_buf());
        }
        true
    });
    let mut attributes = match index {
        Some(index) => detached_index(repo, index)?,
        None => Index::new_ext(repo.object_format()).map_err(|error| git_err(OPERATION, error))?,
    };
    if index.is_none() {
        let tree = match object {
            Some(object) => object.peel_to_tree(),
            None => repo.head().and_then(|head| head.peel_to_tree()),
        }
        .map_err(|error| git_err(OPERATION, error))?;
        attributes.read_tree(&tree).map_err(|error| git_err(OPERATION, error))?;
    }
    let result = if let Some(object) = object {
        repo.checkout_tree(object, Some(&mut probe))
    } else if index.is_some() {
        repo.checkout_index(Some(&mut attributes), Some(&mut probe))
    } else {
        repo.checkout_head(Some(&mut probe))
    };
    drop(probe);
    match result {
        Ok(()) => {}
        Err(error)
            if matches!(error.code(), git2::ErrorCode::Conflict | git2::ErrorCode::Uncommitted) =>
        {
            return Ok(repo);
        }
        Err(error) => return Err(git_err(OPERATION, error)),
    }
    if paths.is_empty() {
        return Ok(repo);
    }
    let target = open_repository_path(repo.path())?;
    target.set_config(&config).map_err(|error| git_err(OPERATION, error))?;
    target.set_index(&mut attributes).map_err(|error| git_err(OPERATION, error))?;
    for path in paths {
        for (repo, flags) in
            [(repo, AttrCheckFlags::FILE_THEN_INDEX), (&target, AttrCheckFlags::INDEX_ONLY)]
        {
            if let Some(driver) = active_checkout_filter(repo, &config, &path, flags)? {
                return Err(Error::CheckoutFilterUnavailable {
                    driver,
                    reason: if crate::agent_worktrees::is_managed_filter_worktree(repo)? {
                        CheckoutFilterRefusal::IsolatedWorktree
                    } else {
                        CheckoutFilterRefusal::Libgit2Checkout
                    },
                });
            }
        }
    }
    Ok(repo)
}

pub(crate) struct GuardedCheckout<'repo> {
    repo: &'repo Repository,
    changes: Option<Changes>,
    also_written: Vec<(PathBuf, Oid)>,
}

pub(crate) fn guarded_checkout<'repo>(
    repo: &'repo Repository,
    object: Option<&Object<'_>>,
    index: Option<&Index>,
    checkout: &CheckoutBuilder<'_>,
) -> Result<GuardedCheckout<'repo>, Error> {
    let changes = with_clean_filters(repo, GitEnvironmentPolicy::ScrubInherited, || {
        match require_unfiltered_checkout(repo, object, index, checkout) {
            Err(Error::CheckoutFilterUnavailable {
                reason: CheckoutFilterRefusal::Libgit2Checkout,
                ..
            }) => planned_changes(repo, object, index, checkout).map(Some),
            gated => gated.map(|_| None),
        }
    })?;
    Ok(GuardedCheckout { repo, changes, also_written: Vec::new() })
}

impl GuardedCheckout<'_> {
    pub(crate) fn also_writing(mut self, also_written: Vec<(PathBuf, Oid)>) -> Self {
        self.also_written = also_written;
        self
    }

    pub(crate) fn run(self, write: impl FnOnce() -> Result<(), Error>) -> Result<(), Error> {
        match self.changes {
            None => write(),
            Some(changes) => with_checkout_filters(self.repo, &changes, &self.also_written, write),
        }
    }
}

pub(crate) fn with_checkout_filters(
    repo: &Repository,
    changes: &Changes,
    also_written: &[(PathBuf, Oid)],
    write: impl FnOnce() -> Result<(), Error>,
) -> Result<(), Error> {
    let environment = GitEnvironmentPolicy::ScrubInherited;
    restoring_on_failure(repo, changes, environment, also_written, || {
        with_filters(repo, environment, FilterUse::Checkout, &|| Ok(()), write)
            .map_err(filter_failure)
    })?;
    refresh_stamps(repo, changes.keys().map(Vec::as_slice));
    Ok(())
}

// Without a fresh stamp every status runs the clean program again.
pub(crate) fn refresh_stamps<'a>(repo: &Repository, paths: impl Iterator<Item = &'a [u8]>) {
    let paths: Vec<String> = paths.map(encode).collect();
    let refreshed = has_filter_commands(repo).and_then(|filtered| {
        if filtered {
            refresh_index(repo, GitEnvironmentPolicy::ScrubInherited, &paths)
        } else {
            Ok(())
        }
    });
    if let Err(error) = refreshed {
        tracing::warn!(%error, "file times were not refreshed");
    }
}

pub(crate) fn detached_index(repo: &Repository, index: &Index) -> Result<Index, Error> {
    let mut copy =
        Index::new_ext(repo.object_format()).map_err(|error| git_err(OPERATION, error))?;
    for entry in index.iter() {
        copy.add(&entry).map_err(|error| git_err(OPERATION, error))?;
    }
    Ok(copy)
}

fn planned_changes(
    repo: &Repository,
    object: Option<&Object<'_>>,
    index: Option<&Index>,
    checkout: &CheckoutBuilder<'_>,
) -> Result<Changes, Error> {
    let mut changes = Changes::new();
    let Some(mut probe) = checkout.checkout_probe() else {
        return Ok(changes);
    };
    probe.notify_on(CheckoutNotificationType::UPDATED).notify(|_, path, baseline, target, _| {
        if let Some(path) = path {
            let change = Change { old: baseline.map(version), new: target.map(version) };
            changes.insert(path.as_os_str().as_bytes().to_vec(), change);
        }
        true
    });
    let probed = match (object, index) {
        (Some(object), _) => repo.checkout_tree(object, Some(&mut probe)),
        (None, Some(index)) => {
            repo.checkout_index(Some(&mut detached_index(repo, index)?), Some(&mut probe))
        }
        (None, None) => repo.checkout_head(Some(&mut probe)),
    };
    drop(probe);
    probed.map_err(|error| git_err(OPERATION, error))?;
    add_removals(repo, object, index, &mut changes)?;
    Ok(changes)
}

// libgit2 reports no removal to a checkout's notify callback, and a
// failing program must leave removed files in place. NGG-4444.
fn add_removals(
    repo: &Repository,
    object: Option<&Object<'_>>,
    index: Option<&Index>,
    changes: &mut Changes,
) -> Result<(), Error> {
    let target = match (object, index) {
        (Some(object), _) => object.peel_to_tree(),
        (None, None) => repo.head().and_then(|head| head.peel_to_tree()),
        (None, Some(_)) => return Ok(()),
    }
    .map_err(|error| git_err(OPERATION, error))?;
    let diff = repo
        .diff_tree_to_index(Some(&target), None, None)
        .map_err(|error| git_err(OPERATION, error))?;
    for delta in diff.deltas().filter(|delta| delta.status() == git2::Delta::Added) {
        let file = delta.new_file();
        if let Some(path) = file.path_bytes() {
            let change = Change { old: Some((file.id(), u32::from(file.mode()))), new: None };
            changes.entry(path.to_vec()).or_insert(change);
        }
    }
    Ok(())
}

// Runs the programs before a reference moves, so that a failing one
// leaves everything as it was. NGG-4444.
pub(crate) fn require_working_filters(repo: &Repository, from: Oid, to: Oid) -> Result<(), Error> {
    let failed = |error| git_err(OPERATION, error);
    if crate::agent_worktrees::is_managed_filter_worktree(repo)? {
        let target = repo.find_object(to, None).map_err(failed)?;
        let mut checkout = CheckoutBuilder::new();
        checkout.force();
        require_unfiltered_checkout(repo, Some(&target), None, &checkout)?;
        return Ok(());
    }
    if !has_filter_commands(repo)? {
        return Ok(());
    }
    let tree = |oid| repo.find_commit(oid).and_then(|commit| commit.tree()).map_err(failed);
    let diff =
        repo.diff_tree_to_tree(Some(&tree(from)?), Some(&tree(to)?), None).map_err(failed)?;
    let environment = GitEnvironmentPolicy::ScrubInherited;
    with_filters(repo, environment, FilterUse::Checkout, &|| Ok(()), || {
        for delta in diff.deltas() {
            let file = delta.new_file();
            if let Some(path) = file.path()
                && FILTERABLE_MODES.contains(&file.mode())
            {
                let blob = repo.find_blob(file.id()).map_err(failed)?;
                repo.filter_to_worktree(path, &blob).map_err(failed)?;
            }
        }
        Ok(())
    })
    .map_err(filter_failure)
}

pub(crate) fn requires_filters(repo: &Repository, object: &Object<'_>) -> Result<bool, Error> {
    let mut checkout = CheckoutBuilder::new();
    checkout.force();
    match require_unfiltered_checkout(repo, Some(object), None, &checkout) {
        Err(Error::CheckoutFilterUnavailable {
            reason: CheckoutFilterRefusal::Libgit2Checkout,
            ..
        }) => Ok(true),
        gated => {
            gated?;
            Ok(false)
        }
    }
}

pub(crate) fn switch_would_overwrite(repo: &Repository, from: Oid, to: Oid) -> Result<bool, Error> {
    let tree = |oid| {
        repo.find_commit(oid)
            .and_then(|commit| commit.tree())
            .map_err(|error| git_err(OPERATION, error))
    };
    let diff = repo
        .diff_tree_to_tree(Some(&tree(from)?), Some(&tree(to)?), None)
        .map_err(|error| git_err(OPERATION, error))?;
    let paths: Vec<PathBuf> = diff
        .deltas()
        .flat_map(|delta| [delta.old_file().path(), delta.new_file().path()])
        .flatten()
        .map(Path::to_path_buf)
        .collect();
    if tracked_changes(repo, &paths)? {
        return Ok(true);
    }
    let added: Vec<&Path> = diff
        .deltas()
        .filter(|delta| delta.status() == git2::Delta::Added)
        .filter_map(|delta| delta.new_file().path())
        .collect();
    if added.is_empty() {
        return Ok(false);
    }
    let mut checkout = CheckoutBuilder::new();
    checkout.dry_run().update_index(false).overwrite_ignored(false).disable_pathspec_match(true);
    for path in added {
        checkout.path(path).map_err(|error| git_err(OPERATION, error))?;
    }
    match repo.checkout_tree(tree(to)?.as_object(), Some(&mut checkout)) {
        Ok(()) => Ok(false),
        Err(error) if error.code() == git2::ErrorCode::Conflict => Ok(true),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

pub(crate) fn materialize(
    repo: &Repository,
    object: &Object<'_>,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let tree = object.peel_to_tree().map_err(|error| git_err(OPERATION, error))?;
    let previous = match repo.head() {
        Ok(head) => Some(head.peel_to_tree().map_err(|error| git_err(OPERATION, error))?),
        Err(error) if NO_HEAD_ERRORS.contains(&error.code()) => None,
        Err(error) => return Err(git_err(OPERATION, error)),
    };
    update_worktree(repo, previous.as_ref(), &tree, environment, &[], &BTreeSet::new())
}

pub(crate) fn materialize_from(
    repo: &Repository,
    previous: Option<&Tree<'_>>,
    tree: &Tree<'_>,
    environment: GitEnvironmentPolicy,
    conflicts: &[crate::tree_merge::ConflictStages],
    occupants: &BTreeSet<Vec<u8>>,
) -> Result<(), Error> {
    crate::checkout::require_no_folded_names_replaced(repo, Some(tree.as_object()), None, None)?;
    update_worktree(repo, previous, tree, environment, conflicts, occupants)
}

pub(crate) fn write_filtered<'a>(
    repo: &Repository,
    baseline: &git2::Tree<'_>,
    tree: &git2::Tree<'_>,
    paths: impl Iterator<Item = &'a Path>,
) -> Result<(), Error> {
    let failed = |error| git_err(OPERATION, error);
    let mut stopped = Ok(());
    let mut checkout = CheckoutBuilder::new();
    checkout
        .force()
        .cancellable_progress(|_, _, _| {
            if stopped.is_ok() {
                stopped = cancellation();
            }
            stopped.is_ok()
        })
        .refresh(false)
        .write_index(false)
        .disable_pathspec_match(true)
        .baseline(baseline);
    for path in paths {
        checkout.path(path).map_err(failed)?;
    }
    let written = repo.checkout_tree(tree.as_object(), Some(&mut checkout));
    drop(checkout);
    stopped?;
    written.map_err(failed)
}

enum Before {
    Absent,
    Directory,
    OtherName,
    Saved(PathBuf),
}

type Backup = BTreeMap<String, Before>;

fn is_gitlink_or_absent(version: Option<Version>) -> bool {
    version.is_none() || is_gitlink(version)
}

// A path backs up only when at least one side is a real file; a path that
// is a gitlink on every side it has (or absent on the other) is a
// submodule boundary, not plain file content to restore. See NGG-4248 (F1).
fn touches_content(change: &Change) -> bool {
    !(is_gitlink_or_absent(change.old) && is_gitlink_or_absent(change.new))
}

pub(crate) fn restoring_on_failure(
    repo: &Repository,
    changes: &Changes,
    environment: GitEnvironmentPolicy,
    also_written: &[(PathBuf, Oid)],
    write: impl FnOnce() -> Result<(), Error>,
) -> Result<(), Error> {
    let _change = OpenChange::begin(OPERATION)?;
    let directory =
        tempfile::Builder::new().prefix(KEPT_PREFIX).tempdir_in(repo.path()).map_err(io_error)?;
    let mut backup = Backup::new();
    let mut files = HashMap::new();
    for (path, change) in changes {
        cancellation()?;
        if !touches_content(change) {
            continue;
        }
        let relative = encode(path);
        if backup.contains_key(&relative) {
            continue;
        }
        let path = crate::validation::validated_diff_index_entry_path(repo, &relative)?;
        let saved = directory.path().join(backup.len().to_string());
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() || metadata.is_symlink() => {
                let known = files.entry((metadata.dev(), metadata.ino()));
                if let Entry::Occupied(known) = &known {
                    let known: &String = known.get();
                    if !is_name_on_disk(repo, &relative)? {
                        backup.insert(relative, Before::OtherName);
                        continue;
                    }
                    if !is_name_on_disk(repo, known)? {
                        backup.insert(known.clone(), Before::OtherName);
                    }
                }
                known.insert_entry(relative.clone());
                copy_entry(&path, &saved).map_err(io_error)?;
                backup.insert(relative, Before::Saved(saved));
            }
            Ok(metadata) if metadata.is_dir() => {
                backup.insert(relative, Before::Directory);
            }
            Ok(_) => {}
            Err(error) if ABSENT_PATH_KINDS.contains(&error.kind()) => {
                backup.insert(relative, Before::Absent);
            }
            Err(error) => return Err(io_error(error)),
        }
    }
    let staged = staged_ids(repo, changes)?;
    if let Err(error) = write() {
        if staged_ids(repo, changes)? != staged {
            return Err(error);
        }
        let ignores_case = ignores_case(repo)?;
        let written = written_ids(changes, also_written, ignores_case);
        let (failures, set_aside) =
            put_back(repo, &backup, &written, environment, ignores_case, directory.path());
        if !failures.is_empty() {
            return Err(Error::CheckoutFilterPartial {
                detail: format!(
                    "{error}; {}; backup: {}",
                    [failures, set_aside].concat().join("; "),
                    directory.keep().display()
                ),
            });
        }
        let error = reporting_set_aside(error, set_aside, directory);
        if cancellation().is_err() {
            return Err(error);
        }
        let paths: Vec<_> = backup.into_keys().collect();
        return Err(match refresh_index(repo, environment, &paths) {
            Ok(()) => error,
            Err(cleanup) => error.with_cleanup(cleanup),
        });
    }
    Ok(())
}

fn reporting_set_aside(
    error: Error,
    set_aside: Vec<String>,
    directory: tempfile::TempDir,
) -> Error {
    if set_aside.is_empty() {
        return error;
    }
    let kept = format!("{}; backup: {}", set_aside.join("; "), directory.keep().display());
    match error {
        Error::CheckoutFilterFailed { detail } => {
            Error::CheckoutFilterFailed { detail: format!("{detail}; {kept}") }
        }
        other => Error::CheckoutFilterPartial { detail: format!("{other}; {kept}") },
    }
}

type Written = HashMap<String, Vec<Oid>>;

pub(crate) fn ignores_case(repo: &Repository) -> Result<bool, Error> {
    let failed = |error| git_err(OPERATION, error);
    match repo.config().map_err(failed)?.get_bool(IGNORE_CASE_KEY) {
        Ok(ignores) => Ok(ignores),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(false),
        Err(error) => Err(failed(error)),
    }
}

fn written_ids(changes: &Changes, also_written: &[(PathBuf, Oid)], ignores_case: bool) -> Written {
    let targets = changes
        .iter()
        .filter_map(|(path, change)| {
            let (id, _mode) = change.new?;
            Some((bytes_path(path).to_path_buf(), id))
        })
        .chain(also_written.iter().cloned());
    let mut written = Written::new();
    for (path, id) in targets.filter(|(_, id)| !id.is_zero()) {
        written
            .entry(folded(&encode(path.as_os_str().as_bytes()), ignores_case))
            .or_default()
            .push(id);
    }
    written
}

fn folded(relative: &str, ignores_case: bool) -> String {
    if ignores_case { relative.to_lowercase() } else { relative.to_owned() }
}

type Copies<'backup> = HashMap<String, Vec<&'backup Path>>;

enum Found {
    Untouched,
    Written,
    Changed,
}

#[derive(PartialEq, Eq)]
enum Content {
    Link(Vec<u8>),
    File { bytes: Vec<u8>, executable: bool },
}

fn content_of(path: &Path) -> std::io::Result<Option<Content>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if ABSENT_PATH_KINDS.contains(&error.kind()) => return Ok(None),
        Err(error) => return Err(error),
    };
    if metadata.is_symlink() {
        return Ok(Some(Content::Link(fs::read_link(path)?.into_os_string().into_vec())));
    }
    if metadata.is_dir() {
        return Ok(None);
    }
    let executable = metadata.mode() & EXECUTE_BITS != 0;
    Ok(Some(Content::File { bytes: fs::read(path)?, executable }))
}

fn found_after_write(
    repo: &Repository,
    relative: &str,
    copies: &Copies<'_>,
    written: &Written,
    environment: GitEnvironmentPolicy,
    ignores_case: bool,
) -> Result<Found, Error> {
    let current = content_of(&recovery_path(repo, relative)?).map_err(io_error)?;
    let Some(current) = current else {
        return Ok(Found::Untouched);
    };
    let name = folded(relative, ignores_case);
    for copy in copies.get(&name).into_iter().flatten() {
        if content_of(copy).map_err(io_error)?.as_ref() == Some(&current) {
            return Ok(Found::Untouched);
        }
    }
    let (bytes, is_link) = match current {
        Content::Link(bytes) => (bytes, true),
        Content::File { bytes, .. } => (bytes, false),
    };
    if bytes.is_empty() {
        return Ok(Found::Written);
    }
    let Some(targets) = written.get(&name) else {
        return Ok(Found::Changed);
    };
    let is_target = |content: &[u8]| {
        Oid::hash_object_ext(ObjectType::Blob, content, repo.object_format())
            .map(|id| targets.contains(&id))
            .map_err(|error| git_err(OPERATION, error))
    };
    if is_target(&bytes)? {
        return Ok(Found::Written);
    }
    if is_link {
        return Ok(Found::Changed);
    }
    let path = PathBuf::from(OsString::from_vec(decode(relative)?));
    let stored = finishing(|| {
        with_clean_filters(repo, environment, || {
            repo.filter_to_odb(&path, &bytes).map_err(|error| git_err(OPERATION, error))
        })
    })?;
    Ok(if is_target(&stored)? { Found::Written } else { Found::Changed })
}

type Seen = Option<(bool, bool, Oid)>;

fn seen_at(repo: &Repository, path: &Path) -> Result<Seen, Error> {
    let Some(content) = content_of(path).map_err(io_error)? else {
        return Ok(None);
    };
    let (is_link, is_executable, bytes) = match content {
        Content::Link(bytes) => (true, false, bytes),
        Content::File { bytes, executable } => (false, executable, bytes),
    };
    let id = Oid::hash_object_ext(ObjectType::Blob, &bytes, repo.object_format())
        .map_err(|error| git_err(OPERATION, error))?;
    Ok(Some((is_link, is_executable, id)))
}

pub(crate) fn move_aside(path: &Path, copy: &Path) -> std::io::Result<()> {
    match fs::rename(path, copy) {
        Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {
            copy_entry(path, copy)?;
            if content_of(path)? == content_of(copy)? {
                Ok(())
            } else {
                Err(std::io::Error::other(CHANGED_WHILE_COPIED))
            }
        }
        moved => moved,
    }
}

struct Aside<'a> {
    repo: &'a Repository,
    directory: &'a Path,
    kept: Vec<String>,
}

impl Aside<'_> {
    fn may_restore(
        &mut self,
        relative: &str,
        before: &Before,
        found: &Found,
        seen: &Seen,
    ) -> Result<bool, Error> {
        let path = recovery_path(self.repo, relative)?;
        let now = seen_at(self.repo, &path)?;
        if now.is_none() {
            return Ok(true);
        }
        if now == *seen {
            match found {
                Found::Untouched => return Ok(matches!(before, Before::OtherName)),
                Found::Written => return Ok(true),
                Found::Changed => {}
            }
        }
        if is_ending() {
            tracing::error!(
                path = %path.display(),
                backup = %self.directory.display(),
                "a file changed during a cancelled write was left as it is"
            );
            return Err(Error::Validation { reason: LEFT_AS_IT_IS.to_owned() });
        }
        let copy = self.directory.join(format!("{CHANGED_COPY}-{}", self.kept.len()));
        move_aside(&path, &copy).map_err(io_error)?;
        self.kept.push(format!("{relative}: {CHANGED_MEANWHILE}: {}", copy.display()));
        Ok(true)
    }
}

fn put_back(
    repo: &Repository,
    backup: &Backup,
    written: &Written,
    environment: GitEnvironmentPolicy,
    ignores_case: bool,
    directory: &Path,
) -> (Vec<String>, Vec<String>) {
    let mut failures = Vec::new();
    let mut note = |relative: &str, outcome: Result<(), Error>| {
        if let Err(error) = outcome {
            let copy = match backup.get(relative) {
                Some(Before::Saved(saved)) => format!(" (copy: {})", saved.display()),
                _ => String::new(),
            };
            failures.push(format!("{relative}: {error}{copy}"));
        }
    };
    let mut copies = Copies::new();
    for (relative, before) in backup {
        if let Before::Saved(saved) = before {
            copies.entry(folded(relative, ignores_case)).or_default().push(saved);
        }
    }
    let mut decided = Vec::new();
    for (relative, before) in backup {
        let found =
            recovery_path(repo, relative).and_then(|path| seen_at(repo, &path)).and_then(|seen| {
                found_after_write(repo, relative, &copies, written, environment, ignores_case)
                    .map(|found| (found, seen))
            });
        match found {
            Ok((found, seen)) => decided.push((relative, before, found, seen)),
            Err(error) => note(relative, Err(error)),
        }
    }
    let mut aside = Aside { repo, directory, kept: Vec::new() };
    for (relative, before, found, seen) in decided.iter().rev() {
        if matches!(before, Before::Saved(_)) {
            continue;
        }
        let removed = aside.may_restore(relative, before, found, seen).and_then(|may_restore| {
            if !may_restore {
                return Ok(());
            }
            let path = recovery_path(repo, relative)?;
            remove_written(&path).map_err(io_error)?;
            if matches!(before, Before::OtherName) {
                remove_empty_parents(&path).map_err(io_error)?;
            }
            Ok(())
        });
        note(relative, removed);
    }
    for (relative, before, found, seen) in &decided {
        let restored = match before {
            Before::Absent | Before::OtherName => continue,
            Before::Directory => recovery_path(repo, relative)
                .and_then(|path| fs::create_dir_all(path).map_err(io_error)),
            Before::Saved(saved) => {
                aside.may_restore(relative, before, found, seen).and_then(|may_restore| {
                    if may_restore {
                        let path = recovery_path(repo, relative)?;
                        replace_entry(saved, &path).map_err(io_error)?;
                    }
                    Ok(())
                })
            }
        };
        note(relative, restored);
    }
    (failures, aside.kept)
}

fn is_name_on_disk(repo: &Repository, relative: &str) -> Result<bool, Error> {
    let path = recovery_path(repo, relative)?;
    let depth = Path::new(OsStr::from_bytes(&decode(relative)?)).components().count();
    for entry in path.ancestors().take(depth) {
        let (Some(parent), Some(name)) = (entry.parent(), entry.file_name()) else {
            return Ok(false);
        };
        let mut is_listed = false;
        for listed in fs::read_dir(parent).map_err(io_error)? {
            is_listed |= listed.map_err(io_error)?.file_name() == name;
        }
        if !is_listed {
            return Ok(false);
        }
    }
    Ok(true)
}

fn remove_empty_parents(path: &Path) -> std::io::Result<()> {
    for parent in path.ancestors().skip(1) {
        match fs::remove_dir(parent) {
            Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => break,
            Err(error) if !ABSENT_PATH_KINDS.contains(&error.kind()) => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

fn remove_written(path: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => Ok(()),
        Ok(_) => fs::remove_file(path),
        Err(error) if ABSENT_PATH_KINDS.contains(&error.kind()) => Ok(()),
        Err(error) => Err(error),
    }
}

pub(crate) fn replace_entry(saved: &Path, path: &Path) -> std::io::Result<()> {
    let parent = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(parent)?;
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => remove_entry(path)?,
        Ok(_) => {}
        Err(error) if ABSENT_PATH_KINDS.contains(&error.kind()) => {}
        Err(error) => return Err(error),
    }
    match fs::rename(saved, path) {
        Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {
            let beside = tempfile::tempdir_in(parent)?;
            let copy = beside.path().join(RESTORED_COPY);
            copy_entry(saved, &copy)?;
            fs::rename(copy, path)
        }
        moved => moved,
    }
}

fn remove_entry(path: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => {
            for entry in fs::read_dir(path)? {
                let entry = entry?;
                if entry.file_type()?.is_dir() {
                    remove_entry(&entry.path())?;
                }
            }
            fs::remove_dir(path)
        }
        Ok(_) => fs::remove_file(path),
        Err(error) if ABSENT_PATH_KINDS.contains(&error.kind()) => Ok(()),
        Err(error) => Err(error),
    }
}

fn staged_ids(repo: &Repository, changes: &Changes) -> Result<Vec<Option<Oid>>, Error> {
    let mut index = repo.index().map_err(|error| git_err(OPERATION, error))?;
    index.read(true).map_err(|error| git_err(OPERATION, error))?;
    Ok(changes
        .keys()
        .map(|path| index.get_path(bytes_path(path), 0).map(|entry| entry.id))
        .collect())
}

pub(crate) fn recovery_path(repo: &Repository, relative: &str) -> Result<PathBuf, Error> {
    let path = crate::validation::validated_diff_index_entry_path(repo, relative)?;
    for ancestor in path.ancestors().skip(1) {
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) if metadata.is_symlink() => {
                return Err(Error::Validation {
                    reason: format!("{relative}: {UNSUPPORTED_RECOVERY}"),
                });
            }
            Ok(_) => {}
            Err(error) if ABSENT_PATH_KINDS.contains(&error.kind()) => {}
            Err(error) => return Err(io_error(error)),
        }
    }
    Ok(path)
}

pub(crate) fn conflicts_are_unmodified(
    repo: &Repository,
    paths: &[PathBuf],
) -> Result<bool, Error> {
    if paths.is_empty()
        || !has_filter_commands(repo)?
        || crate::agent_worktrees::is_managed_filter_worktree(repo)?
    {
        return Ok(false);
    }
    let index = repo.index().map_err(|error| git_err(OPERATION, error))?;
    if paths.iter().any(|path| index.get_path(path, 0).is_none()) {
        return Ok(false);
    }
    Ok(!tracked_changes(repo, paths)?)
}

fn tracked_changes(repo: &Repository, paths: &[PathBuf]) -> Result<bool, Error> {
    match repo.head() {
        Ok(_) => {}
        Err(error) if NO_HEAD_ERRORS.contains(&error.code()) => return Ok(true),
        Err(error) => return Err(git_err(OPERATION, error)),
    }
    let selected: BTreeSet<&Path> = paths.iter().map(PathBuf::as_path).collect();
    Ok(edited_paths(repo, true)?.iter().any(|path| {
        Path::new(OsStr::from_bytes(path)).ancestors().any(|ancestor| selected.contains(ancestor))
    }))
}

pub(crate) fn refresh_index(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    paths: &[String],
) -> Result<(), Error> {
    let Some((mut index, lock)) = IndexLock::try_take(repo, OPERATION)? else {
        tracing::debug!("the index is locked, file times were not refreshed");
        return Ok(());
    };
    with_clean_filters(repo, environment, || {
        for path in paths {
            let relative = PathBuf::from(OsString::from_vec(decode(path)?));
            let target = recovery_path(repo, path)?;
            let Some(mut entry) = index.get_path(&relative, 0) else {
                continue;
            };
            let metadata = match fs::symlink_metadata(&target) {
                Ok(metadata) if metadata.is_file() => metadata,
                Ok(_) => continue,
                Err(error) if ABSENT_PATH_KINDS.contains(&error.kind()) => continue,
                Err(error) => return Err(io_error(error)),
            };
            if !stamp_matches(&entry, &metadata) {
                let content = fs::read(&target).map_err(io_error)?;
                let stored = repo
                    .filter_to_odb(&relative, &content)
                    .and_then(|stored| {
                        Oid::hash_object_ext(ObjectType::Blob, &stored, repo.object_format())
                    })
                    .map_err(|error| git_err(OPERATION, error))?;
                if stored != entry.id {
                    continue;
                }
            }
            read_stat(&mut entry, &metadata);
            index.add(&entry).map_err(|error| git_err(OPERATION, error))?;
        }
        Ok(())
    })?;
    settle_file_timestamps();
    commit_index(repo, environment, lock)
}

// A clean program may answer differently each time, so an index written in
// the same tick as its files must not send them through it again. NGG-4444.
pub(crate) fn settle_file_timestamps() {
    thread::sleep(FILE_TIMESTAMP_TICK);
}

fn stamp_matches(entry: &IndexEntry, metadata: &fs::Metadata) -> bool {
    entry.file_size == metadata.len() as u32
        && entry.ino == metadata.ino() as u32
        && entry.ctime.seconds() == metadata.ctime() as i32
        && entry.ctime.nanoseconds() == metadata.ctime_nsec() as u32
        && entry.mtime.seconds() == metadata.mtime() as i32
        && entry.mtime.nanoseconds() == metadata.mtime_nsec() as u32
}

pub(crate) fn has_filter_commands(repo: &Repository) -> Result<bool, Error> {
    has_config_entry(repo, FILTER_COMMAND_KEYS)
}

pub(crate) fn has_filter_settings(repo: &Repository) -> Result<bool, Error> {
    has_config_entry(repo, FILTER_SETTING_KEYS)
}

fn has_config_entry(repo: &Repository, pattern: &str) -> Result<bool, Error> {
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    let mut entries = config.entries(Some(pattern)).map_err(|error| git_err(OPERATION, error))?;
    Ok(entries.next().transpose().map_err(|error| git_err(OPERATION, error))?.is_some())
}

fn copy_entry(source: &Path, target: &Path) -> std::io::Result<()> {
    if fs::symlink_metadata(source)?.is_symlink() {
        std::os::unix::fs::symlink(fs::read_link(source)?, target)
    } else {
        fs::copy(source, target).map(|_| ())
    }
}

fn io_error(error: std::io::Error) -> Error {
    Error::Git { operation: OPERATION, detail: error.to_string() }
}

pub(crate) fn spawn_filter(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    script: &OsStr,
) -> Result<Child, Error> {
    let source = crate::rebase::private_clone_source(repo)?;
    let repo = match &source {
        Some(source) => source,
        None => repo,
    };
    filter_command(repo, environment, script)?.stderr(Stdio::piped()).spawn().map_err(io_error)
}

pub(crate) fn filter_command(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    script: &OsStr,
) -> Result<Command, Error> {
    let mut command = shared_types::child_environment::command(SHELL);
    select_repository_location(&mut command, repo, environment)?;
    command
        .arg(SHELL_COMMAND)
        .arg(script)
        .envs(NO_PROMPTS)
        .current_dir(
            repo.workdir()
                .ok_or_else(|| Error::Validation { reason: WORKTREE_REQUIRED.to_owned() })?,
        )
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    Ok(command)
}
