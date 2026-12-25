use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use git2::{
    Index, ObjectType, Oid, Repository, Status, StatusOptions, Tree, build::CheckoutBuilder,
};
use shared_errors::{Error, UndoRejection};

use super::{git_error, object_error, rejected, unsupported};

const INDEX_NAME: &str = "index";
const INDEX_LOCK: &str = "index.lock";
const PREPARED_INDEX: &str = "prepared-index";
const BASELINE_INDEX: &str = "baseline-index";
const MIXED_FLAGS_EFFECT: &str =
    "mixed reset cannot preserve marked index entries at the target tree";
const ROLLBACK_INDEX: &str = "rollback-index";
const SYMLINK_INDEX: &str = "the repository index is a symbolic link";
const INDEX_REQUIRED: &str = "the repository index has no on-disk path";
const GITLINK_EFFECT: &str = "the changed paths contain a submodule";
const TRACKED_STAGES: Status = Status::from_bits_retain(
    Status::INDEX_NEW.bits()
        | Status::INDEX_MODIFIED.bits()
        | Status::INDEX_DELETED.bits()
        | Status::INDEX_RENAMED.bits()
        | Status::INDEX_TYPECHANGE.bits()
        | Status::CONFLICTED.bits(),
);

pub(super) struct Checkout {
    source: Oid,
    destination: Oid,
    paths: BTreeSet<PathBuf>,
    files: bool,
    mixed: bool,
    all: bool,
    index_path: Option<PathBuf>,
    index_before: Option<Vec<u8>>,
    staging: Option<tempfile::TempDir>,
    lock: Option<Lock>,
    started: bool,
    saved_index: bool,
    remove_index: bool,
    expected_index: Option<Oid>,
}

struct Lock(PathBuf);

impl Drop for Lock {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_file(&self.0)
            && error.kind() != ErrorKind::NotFound
        {
            tracing::warn!(%error, path = %self.0.display(), "undo lock cleanup failed");
        }
    }
}

fn io_error(path: &Path, error: std::io::Error) -> Error {
    crate::ref_ledger::io_error(super::OPERATION, path, error)
}

fn tree(repo: &Repository, oid: Option<Oid>) -> Result<Tree<'_>, Error> {
    match oid {
        Some(oid) => repo.find_commit(oid).and_then(|commit| commit.tree()).map_err(object_error),
        None => super::empty_tree(repo),
    }
}

fn overlaps(left: &Path, right: &Path) -> bool {
    left.components().zip(right.components()).all(|(left, right)| {
        let (left, right) = (left.as_os_str(), right.as_os_str());
        left.eq_ignore_ascii_case(right)
            || !(left.is_ascii() && right.is_ascii())
                && left.to_string_lossy().to_lowercase() == right.to_string_lossy().to_lowercase()
    })
}

fn add_delta_paths(paths: &mut BTreeSet<PathBuf>, delta: git2::DiffDelta<'_>) {
    for file in [delta.old_file(), delta.new_file()] {
        if let Some(path) = file.path() {
            paths.insert(path.to_path_buf());
        }
    }
}

fn unversioned(status: Status) -> bool {
    status == Status::WT_NEW || status.contains(Status::IGNORED)
}

fn local_changes(
    repo: &Repository,
    paths: &BTreeSet<PathBuf>,
    mixed: bool,
    all: bool,
) -> Result<(), Error> {
    let mut options = StatusOptions::new();
    options
        .include_untracked(true)
        .include_ignored(true)
        .recurse_untracked_dirs(true)
        .recurse_ignored_dirs(true)
        .update_index(false);
    let index = repo.index().map_err(git_error)?;
    let statuses = repo.statuses(Some(&mut options)).map_err(git_error)?;
    let mut blocked = BTreeSet::new();
    for entry in statuses.iter() {
        let staged = entry.status().intersects(TRACKED_STAGES);
        let intent = index
            .get_path(Path::new(OsStr::from_bytes(entry.path_bytes())), 0)
            .is_some_and(|entry| {
                entry.flags_extended & git2::IndexEntryExtendedFlag::INTENT_TO_ADD.bits() != 0
            });
        if mixed && (!staged || intent) {
            continue;
        }
        let mut candidates = BTreeSet::from([PathBuf::from(OsStr::from_bytes(entry.path_bytes()))]);
        for delta in [entry.head_to_index(), entry.index_to_workdir()].into_iter().flatten() {
            add_delta_paths(&mut candidates, delta);
        }
        for path in candidates {
            if (all && !unversioned(entry.status()))
                || mixed
                || paths.iter().any(|changed| overlaps(changed, &path))
            {
                blocked.insert(path);
            }
        }
    }
    if !mixed {
        let index = repo.index().map_err(git_error)?;
        let mut hidden: BTreeSet<Vec<u8>> =
            index.iter().filter(crate::merge_cleanup::is_hidden).map(|entry| entry.path).collect();
        hidden.extend(crate::discard::marked_changes(repo, &index)?);
        for path in hidden {
            let path = PathBuf::from(OsStr::from_bytes(&path));
            if all || paths.iter().any(|changed| overlaps(changed, &path)) {
                blocked.insert(path);
            }
        }
    }
    if !blocked.is_empty() {
        return Err(rejected(UndoRejection::LocalChanges {
            total: blocked.len(),
            paths: blocked.into_iter().map(|path| path.display().to_string()).collect(),
        }));
    }
    Ok(())
}

impl Checkout {
    pub(super) fn prepare(
        repo: &Repository,
        source: Option<Oid>,
        destination: Option<Oid>,
        files: bool,
        mixed: bool,
        all: bool,
    ) -> Result<Self, Error> {
        let before = tree(repo, source)?;
        let after = tree(repo, destination)?;
        Self::prepare_trees(repo, before, after, Effect { files, mixed, all, indexes: None })
    }

    pub(super) fn prepare_saved_index(
        repo: &Repository,
        expected: Option<&str>,
        target: Option<&str>,
    ) -> Result<Self, Error> {
        let mut result = Self::prepare(repo, None, None, false, false, false)?;
        let index = repo.index().map_err(git_error)?;
        let path = index.path().ok_or_else(|| unsupported(INDEX_REQUIRED))?;
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_symlink() => return Err(unsupported(SYMLINK_INDEX)),
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(io_error(path, error)),
        }
        let mut lock = path.as_os_str().to_os_string();
        lock.push(".lock");
        let lock = PathBuf::from(lock);
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock)
            .map_err(|error| io_error(&lock, error))?;
        result.lock = Some(Lock(lock));
        let current = match fs::read(path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => return Err(io_error(path, error)),
        };
        let parent = path.parent().ok_or_else(|| unsupported(INDEX_REQUIRED))?;
        let staging = tempfile::tempdir_in(parent).map_err(|error| io_error(parent, error))?;
        let expected_path = staging.path().join(BASELINE_INDEX);
        if let Some(expected) = expected {
            let blob = repo
                .find_blob(Oid::from_str(expected).map_err(object_error)?)
                .map_err(object_error)?;
            fs::write(&expected_path, blob.content())
                .map_err(|error| io_error(&expected_path, error))?;
        }
        let saved = Index::open_ext(&expected_path, repo.object_format()).map_err(git_error)?;
        if crate::split_changes::index_entries(&index)
            != crate::split_changes::index_entries(&saved)
        {
            return Err(rejected(UndoRejection::EntryChanged));
        }
        if let Some(target) = target {
            let blob = repo
                .find_blob(Oid::from_str(target).map_err(object_error)?)
                .map_err(object_error)?;
            let prepared = staging.path().join(PREPARED_INDEX);
            fs::write(&prepared, blob.content()).map_err(|error| io_error(&prepared, error))?;
        }
        result.saved_index = true;
        result.remove_index = target.is_none();
        result.index_path = Some(path.to_path_buf());
        result.index_before = current;
        result.staging = Some(staging);
        Ok(result)
    }

    pub(super) fn prepare_stash(repo: &Repository, stash: Oid, redo: bool) -> Result<Self, Error> {
        let commit = repo.find_commit(stash).map_err(object_error)?;
        let head =
            commit.parent(STASH_HEAD_PARENT).and_then(|commit| commit.tree()).map_err(git_error)?;
        let staged = commit
            .parent(STASH_INDEX_PARENT)
            .and_then(|commit| commit.tree())
            .map_err(git_error)?;
        let mut files = Index::new_ext(repo.object_format()).map_err(git_error)?;
        files.read_tree(&commit.tree().map_err(git_error)?).map_err(git_error)?;
        if commit.parent_count() > STASH_TRACKED_PARENTS {
            let untracked = commit
                .parent(STASH_UNTRACKED_PARENT)
                .and_then(|commit| commit.tree())
                .map_err(git_error)?;
            let mut index = Index::new_ext(repo.object_format()).map_err(git_error)?;
            index.read_tree(&untracked).map_err(git_error)?;
            for entry in index.iter() {
                files.add(&entry).map_err(git_error)?;
            }
        }
        let saved =
            repo.find_tree(files.write_tree_to(repo).map_err(git_error)?).map_err(git_error)?;
        let indexes = if redo { (staged.id(), head.id()) } else { (head.id(), staged.id()) };
        let (before, after) = if redo { (saved, head) } else { (head, saved) };
        Self::prepare_trees(
            repo,
            before,
            after,
            Effect { files: true, mixed: false, all: true, indexes: Some(indexes) },
        )
    }

    fn prepare_trees(
        repo: &Repository,
        before: Tree<'_>,
        after: Tree<'_>,
        effect: Effect,
    ) -> Result<Self, Error> {
        let Effect { files, mixed, all, indexes } = effect;
        let mut paths = BTreeSet::new();
        if files || mixed {
            let diff =
                repo.diff_tree_to_tree(Some(&before), Some(&after), None).map_err(git_error)?;
            for delta in diff.deltas() {
                if [delta.old_file(), delta.new_file()]
                    .iter()
                    .any(|file| file.mode() == git2::FileMode::Commit)
                {
                    return Err(unsupported(GITLINK_EFFECT));
                }
                add_delta_paths(&mut paths, delta);
            }
        }
        if let Some((before, after)) = indexes {
            let before = repo.find_tree(before).map_err(git_error)?;
            let after = repo.find_tree(after).map_err(git_error)?;
            for delta in repo
                .diff_tree_to_tree(Some(&before), Some(&after), None)
                .map_err(git_error)?
                .deltas()
            {
                if [delta.old_file(), delta.new_file()]
                    .iter()
                    .any(|file| file.mode() == git2::FileMode::Commit)
                {
                    return Err(unsupported(GITLINK_EFFECT));
                }
                add_delta_paths(&mut paths, delta);
            }
        }
        let mut result = Self {
            source: before.id(),
            destination: after.id(),
            paths,
            files,
            mixed,
            all,
            index_path: None,
            index_before: None,
            staging: None,
            lock: None,
            started: false,
            saved_index: false,
            remove_index: false,
            expected_index: indexes.map(|(before, _)| before),
        };
        if !files && !mixed {
            return Ok(result);
        }
        if result.paths.is_empty() && !mixed && indexes.is_none() {
            if all {
                local_changes(repo, &result.paths, false, true)?;
            }
            return Ok(result);
        }
        let index = repo.index().map_err(git_error)?;
        let index_path = index.path().ok_or_else(|| unsupported(INDEX_REQUIRED))?.to_path_buf();
        match fs::symlink_metadata(&index_path) {
            Ok(metadata) if metadata.is_symlink() => return Err(unsupported(SYMLINK_INDEX)),
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(io_error(&index_path, error)),
        }
        let parent = index_path.parent().ok_or_else(|| unsupported(INDEX_REQUIRED))?;
        let lock_path = if index_path.file_name() == Some(OsStr::new(INDEX_NAME)) {
            parent.join(INDEX_LOCK)
        } else {
            let mut name = index_path.as_os_str().to_os_string();
            name.push(".lock");
            PathBuf::from(name)
        };
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
            .map_err(|error| io_error(&lock_path, error))?;
        result.lock = Some(Lock(lock_path));
        let mut index = repo.index().map_err(git_error)?;
        index.read(true).map_err(git_error)?;
        result.index_before = match fs::read(&index_path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => return Err(io_error(&index_path, error)),
        };
        result.require_clean(repo)?;
        let staging = tempfile::tempdir_in(parent).map_err(|error| io_error(parent, error))?;
        let staged_path = staging.path().join(PREPARED_INDEX);
        let mut staged = Index::open_ext(&staged_path, repo.object_format()).map_err(git_error)?;
        if let Some((_, target)) = indexes {
            staged.read_tree(&repo.find_tree(target).map_err(git_error)?).map_err(git_error)?;
        } else if mixed {
            staged.read_tree(&after).map_err(git_error)?;
            preserve_mixed_entries(&index, &mut staged)?;
        } else {
            for entry in index.iter() {
                let path = Path::new(OsStr::from_bytes(&entry.path));
                if !result.paths.contains(path) {
                    staged.add(&entry).map_err(git_error)?;
                }
            }
            for path in &result.paths {
                match after.get_path(path) {
                    Ok(entry) if entry.kind() != Some(ObjectType::Tree) => {
                        staged
                            .add(&crate::discard::index_entry(
                                path.as_os_str().as_bytes().to_vec(),
                                entry.id(),
                                entry.filemode() as u32,
                            ))
                            .map_err(git_error)?;
                    }
                    Ok(_) => {}
                    Err(error) if error.code() == git2::ErrorCode::NotFound => {}
                    Err(error) => return Err(git_error(error)),
                }
            }
        }
        staged.write().map_err(git_error)?;
        result.staging = Some(staging);
        result.index_path = Some(index_path);
        Ok(result)
    }

    fn checkout(&self, repo: &Repository, source: Oid, destination: Oid) -> Result<(), Error> {
        if !self.files || self.paths.is_empty() {
            return Ok(());
        }
        let baseline = repo.find_tree(source).map_err(object_error)?;
        let target = repo.find_tree(destination).map_err(object_error)?;
        crate::checkout::require_no_decomposed_names_replaced(
            repo,
            target.as_object(),
            super::OPERATION,
        )?;
        let mut checkout = CheckoutBuilder::new();
        checkout
            .safe()
            .baseline(&baseline)
            .update_index(false)
            .overwrite_ignored(false)
            .disable_pathspec_match(true);
        for path in &self.paths {
            checkout.path(path.as_path()).map_err(git_error)?;
        }
        let mut original = repo.index().map_err(git_error)?;
        if self.expected_index.is_some() {
            let staging = self.staging.as_ref().ok_or_else(|| unsupported(INDEX_REQUIRED))?;
            let mut baseline_index =
                Index::open_ext(&staging.path().join(BASELINE_INDEX), repo.object_format())
                    .map_err(git_error)?;
            baseline_index.read_tree(&baseline).map_err(git_error)?;
            baseline_index.write().map_err(git_error)?;
            repo.set_index(&mut baseline_index).map_err(git_error)?;
        }
        let result = checkout_target(repo, target.as_object(), &mut checkout);
        if self.expected_index.is_some() {
            let restored = repo.set_index(&mut original).map_err(git_error);
            return match result {
                Ok(()) => restored,
                Err(error) => Err(crate::worktrees::with_rollback(error, restored)),
            };
        }
        result
    }

    fn require_clean(&self, repo: &Repository) -> Result<(), Error> {
        if self.saved_index {
            return Ok(());
        }
        match self.expected_index {
            Some(index) => require_snapshot(repo, self.source, index, &self.paths),
            None => local_changes(repo, &self.paths, self.mixed, self.all),
        }
    }

    pub(super) fn apply(&mut self, repo: &Repository) -> Result<(), Error> {
        if let Some(index_path) = &self.index_path {
            let current = match fs::read(index_path) {
                Ok(bytes) => Some(bytes),
                Err(error) if error.kind() == ErrorKind::NotFound => None,
                Err(error) => return Err(io_error(index_path, error)),
            };
            if current != self.index_before {
                return Err(rejected(UndoRejection::EntryChanged));
            }
            self.require_clean(repo)?;
        }
        self.started = true;
        self.checkout(repo, self.source, self.destination)?;
        if let (Some(staging), Some(index_path)) = (&self.staging, &self.index_path) {
            if self.remove_index {
                fs::remove_file(index_path).map_err(|error| io_error(index_path, error))?;
            } else {
                fs::rename(staging.path().join(PREPARED_INDEX), index_path)
                    .map_err(|error| io_error(index_path, error))?;
            }
        }
        Ok(())
    }

    pub(super) fn restore(&self, repo: &Repository) -> Result<(), Error> {
        if !self.started {
            return Ok(());
        }
        let files = self.checkout(repo, self.destination, self.source);
        let index = (|| {
            if let (Some(staging), Some(index_path)) = (&self.staging, &self.index_path) {
                match &self.index_before {
                    Some(bytes) => {
                        let rollback = staging.path().join(ROLLBACK_INDEX);
                        fs::write(&rollback, bytes).map_err(|error| io_error(&rollback, error))?;
                        fs::rename(&rollback, index_path)
                            .map_err(|error| io_error(index_path, error))?;
                    }
                    None => match fs::remove_file(index_path) {
                        Ok(()) => {}
                        Err(error) if error.kind() == ErrorKind::NotFound => {}
                        Err(error) => return Err(io_error(index_path, error)),
                    },
                }
            }
            Ok(())
        })();
        match files {
            Ok(()) => index,
            Err(error) => Err(crate::worktrees::with_rollback(error, index)),
        }
    }
}

struct Effect {
    files: bool,
    mixed: bool,
    all: bool,
    indexes: Option<(Oid, Oid)>,
}

const STASH_HEAD_PARENT: usize = 0;
const STASH_INDEX_PARENT: usize = 1;
const STASH_TRACKED_PARENTS: usize = 2;
const STASH_UNTRACKED_PARENT: usize = 2;

fn require_snapshot(
    repo: &Repository,
    files: Oid,
    staged: Oid,
    affected: &BTreeSet<PathBuf>,
) -> Result<(), Error> {
    let mut expected = Index::new_ext(repo.object_format()).map_err(git_error)?;
    expected.read_tree(&repo.find_tree(files).map_err(object_error)?).map_err(git_error)?;
    let staged = repo.find_tree(staged).map_err(object_error)?;
    let index = repo.index().map_err(git_error)?;
    let mut options = git2::DiffOptions::new();
    options
        .include_untracked(true)
        .include_ignored(true)
        .recurse_untracked_dirs(true)
        .recurse_ignored_dirs(true)
        .update_index(false);
    let mut paths = BTreeSet::new();
    for delta in
        repo.diff_tree_to_index(Some(&staged), Some(&index), None).map_err(git_error)?.deltas()
    {
        add_delta_paths(&mut paths, delta);
    }
    crate::external_filter::with_clean_filters(
        repo,
        crate::GitEnvironmentPolicy::ScrubInherited,
        || {
            for delta in repo
                .diff_index_to_workdir(Some(&expected), Some(&mut options))
                .map_err(git_error)?
                .deltas()
            {
                if !matches!(delta.status(), git2::Delta::Ignored | git2::Delta::Untracked)
                    || [delta.old_file(), delta.new_file()]
                        .iter()
                        .filter_map(|file| file.path())
                        .any(|path| affected.iter().any(|changed| overlaps(changed, path)))
                {
                    add_delta_paths(&mut paths, delta);
                }
            }
            Ok(())
        },
    )?;
    for entry in index.iter().filter(crate::merge_cleanup::is_hidden) {
        paths.insert(PathBuf::from(OsStr::from_bytes(&entry.path)));
    }
    if !paths.is_empty() {
        return Err(rejected(UndoRejection::LocalChanges {
            total: paths.len(),
            paths: paths.into_iter().map(|path| path.display().to_string()).collect(),
        }));
    }
    Ok(())
}

fn preserve_mixed_entries(original: &Index, target: &mut Index) -> Result<(), Error> {
    for entry in original.iter() {
        let intent = entry.flags_extended & git2::IndexEntryExtendedFlag::INTENT_TO_ADD.bits() != 0;
        if !intent && !crate::merge_cleanup::is_hidden(&entry) {
            continue;
        }
        let path = Path::new(OsStr::from_bytes(&entry.path));
        match target.get_path(path, 0) {
            Some(destination)
                if !intent && destination.id == entry.id && destination.mode == entry.mode => {}
            None if intent => {
                if target
                    .iter()
                    .any(|other| overlaps(path, Path::new(OsStr::from_bytes(&other.path))))
                {
                    return Err(unsupported(MIXED_FLAGS_EFFECT));
                }
            }
            _ => return Err(unsupported(MIXED_FLAGS_EFFECT)),
        }
        target.add(&entry).map_err(git_error)?;
    }
    Ok(())
}

fn checkout_target(
    repo: &Repository,
    target: &git2::Object<'_>,
    checkout: &mut CheckoutBuilder<'_>,
) -> Result<(), Error> {
    crate::checkout_filters::require_unfiltered_checkout(repo, Some(target), None, checkout)?
        .checkout_tree(target, Some(checkout))
        .map_err(git_error)
}
