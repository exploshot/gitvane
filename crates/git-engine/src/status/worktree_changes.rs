use std::ffi::OsStr;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use git2::{Config, ErrorCode, ObjectFormat, ObjectType, Oid, Repository, RepositoryOpenFlags};
use shared_errors::Error;
use shared_types::WorkingTreeStatus;

use super::index_file::{Entry, IndexFile, Stat};
use super::stat_memory::{Refreshed, RefreshedStats, is_settled, known, replace, settled_seconds};
use super::workers::{run_workers, worker_count};
use super::{
    BlobHasher, Conventions, EXECUTABLE_MODE, FILE_MODE, GITLINK_MODE, LINK_MODE,
    STATUS_BLOB_OPERATION, STATUS_CONFIG_OPERATION, STATUS_FILE_OPERATION, STATUSES_OPERATION,
    UntrackedFilesMode, bytes_path, file_error, file_type, status_entries,
};
use crate::external_filter::{FilterUse, cancelled_by, finishing, with_filters};
use crate::git_environment::{GitEnvironmentPolicy, optional_config};
use crate::repository::{git_err, open_repository_path};
use crate::validation::is_absent;

const SEPARATOR: u8 = b'/';
const OWNER_EXECUTES: u32 = 0o100;
const CONTENT_ITEMS_PER_WORKER: usize = 4;
const READ_BYTES: usize = 64 * 1024;
const BLOB_HEADER: &str = "blob ";
const SHARED_READ_BYTES: u64 = 64 * 1024 * 1024;
const MODULES_FILE: &str = ".gitmodules";
const MODULE_PATHS: &str = "^submodule\\..*\\.path$";
const PATH_SUFFIX: &str = ".path";
const IGNORE_SUFFIX: &str = ".ignore";
const IGNORE_KEY: &str = "diff.ignoreSubmodules";
const GIT_ENTRY: &str = ".git";
const HEAD: &str = "HEAD";
const LARGE_FILE_LOCK: &str = "the lock for large files is unavailable";

pub(super) struct WorktreeChange {
    pub(super) entry: usize,
    pub(super) status: WorkingTreeStatus,
    pub(super) added: Option<AddedFile>,
}

pub(super) struct AddedFile {
    pub(super) mode: u32,
    pub(super) id: Oid,
    pub(super) content: Vec<u8>,
}

enum Verdict {
    Clean,
    Refreshed(Stat),
    Changed(WorkingTreeStatus),
    Added(AddedFile),
    CompareContent,
    CompareSubmodule,
}

struct Scan<'a> {
    workdir: &'a Path,
    index: &'a IndexFile,
    conventions: Conventions,
    remembered: Option<&'a RefreshedStats>,
    format: ObjectFormat,
    empty: Oid,
    settled: u32,
    cancelled: &'a AtomicBool,
    only: Option<&'a [usize]>,
    large_file: Mutex<()>,
}

pub(super) fn worktree_changes(
    repo: &Repository,
    workdir: &Path,
    index: &IndexFile,
    conventions: Conventions,
    untracked: &UntrackedFilesMode,
    only: Option<&[usize]>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<WorktreeChange>, Error> {
    let cancelled = AtomicBool::new(false);
    let remembered = known(repo.path())?;
    let format = repo.object_format();
    let empty = Oid::hash_object_ext(ObjectType::Blob, &[], format)
        .map_err(|error| git_err(STATUS_BLOB_OPERATION, error))?;
    let scan = Scan {
        workdir,
        index,
        conventions,
        remembered: remembered.as_deref(),
        format,
        empty,
        settled: settled_seconds()?,
        cancelled: &cancelled,
        only,
        large_file: Mutex::new(()),
    };
    let mut verdicts = scan.stats(checkpoint)?;
    let mut submodules = Vec::new();
    let mut contents = Vec::new();
    for (entry, verdict) in &verdicts {
        match verdict {
            Verdict::CompareContent => contents.push(*entry),
            Verdict::CompareSubmodule => submodules.push(*entry),
            _ => {}
        }
    }
    verdicts.extend(scan.contents(repo, &contents, checkpoint)?);
    let mut changes = Vec::new();
    let mut refreshed = RefreshedStats::new();
    for (entry, verdict) in verdicts {
        let (status, added) = match verdict {
            Verdict::Refreshed(stat) => {
                let known = &index.entries[entry];
                let (id, mode) = (known.id, known.mode);
                refreshed.insert(known.path.clone(), Refreshed { id, mode, stat });
                continue;
            }
            Verdict::Changed(status) => (status, None),
            Verdict::Added(added) => (WorkingTreeStatus::Added, Some(added)),
            Verdict::Clean | Verdict::CompareContent | Verdict::CompareSubmodule => continue,
        };
        changes.push(WorktreeChange { entry, status, added });
    }
    if only.is_none() {
        replace(repo.path(), refreshed)?;
    }
    if !submodules.is_empty() {
        let ignored = IgnoredSubmodules::read(repo, workdir, index)?;
        for entry in submodules {
            checkpoint()?;
            let path = &index.entries[entry].path;
            let ignore = ignored.of(path)?;
            if submodule_changed(workdir, &index.entries[entry], ignore, untracked, checkpoint)? {
                changes.push(WorktreeChange {
                    entry,
                    status: WorkingTreeStatus::Modified,
                    added: None,
                });
            }
        }
    }
    Ok(changes)
}

impl Scan<'_> {
    fn stats(
        &self,
        checkpoint: &dyn Fn() -> Result<(), Error>,
    ) -> Result<Vec<(usize, Verdict)>, Error> {
        let count = match self.only {
            Some(only) => only.len(),
            None => self.index.entries.len(),
        };
        let workers = worker_count(count)?;
        let length = count.div_ceil(workers).max(1);
        let ranges = (0..count).step_by(length).map(|start| start..count.min(start + length));
        let found = run_workers(ranges.collect(), self.cancelled, checkpoint, |range| {
            let mut parents = Parents { workdir: self.workdir, real: Vec::new(), blocked: None };
            let mut verdicts = Vec::new();
            for chosen in range {
                let position = match self.only {
                    Some(only) => only[chosen],
                    None => chosen,
                };
                if self.cancelled.load(Ordering::Relaxed) {
                    break;
                }
                let entry = &self.index.entries[position];
                if entry.stage != 0 || (entry.assume_unchanged && !self.conventions.checks_assumed)
                {
                    continue;
                }
                match self.stat(entry, &mut parents)? {
                    Verdict::Clean => {}
                    verdict => verdicts.push((position, verdict)),
                }
            }
            Ok(verdicts)
        })?;
        Ok(found.into_iter().flatten().collect())
    }

    fn stat(&self, entry: &Entry, parents: &mut Parents<'_>) -> Result<Verdict, Error> {
        if entry.skip_worktree && !self.conventions.checks_skipped {
            return Ok(Verdict::Clean);
        }
        let path = self.workdir.join(OsStr::from_bytes(&entry.path));
        let metadata = if parents.reach(&entry.path)? {
            match std::fs::symlink_metadata(&path) {
                Ok(metadata) => Some(metadata),
                Err(error) if is_absent(&error) => None,
                Err(error) => {
                    tracing::warn!(%error, path = %path.display(), "file was not checked");
                    return Ok(Verdict::Clean);
                }
            }
        } else {
            None
        };
        let Some(metadata) = metadata else {
            return Ok(if entry.skip_worktree {
                Verdict::Clean
            } else {
                Verdict::Changed(WorkingTreeStatus::Deleted)
            });
        };
        if entry.mode == GITLINK_MODE {
            return Ok(if metadata.is_dir() {
                Verdict::CompareSubmodule
            } else {
                Verdict::Changed(WorkingTreeStatus::TypeChanged)
            });
        }
        if metadata.is_dir() {
            return Ok(Verdict::Changed(if repository_head(&path)?.is_some() {
                WorkingTreeStatus::TypeChanged
            } else {
                WorkingTreeStatus::Deleted
            }));
        }
        if entry.intent_to_add {
            return Ok(Verdict::CompareContent);
        }
        let mode = self.mode(entry, &metadata);
        if file_type(mode) != file_type(entry.mode) {
            return Ok(Verdict::Changed(WorkingTreeStatus::TypeChanged));
        }
        if mode != entry.mode {
            return Ok(Verdict::Changed(WorkingTreeStatus::Modified));
        }
        let stat = Stat::of(&metadata);
        if self.same_stat(&entry.stat, &stat)
            && !self.index.is_racy(&stat)
            && (stat.size != 0 || entry.id == self.empty)
        {
            return Ok(Verdict::Clean);
        }
        if entry.stat.size != 0 && entry.stat.size != stat.size {
            return Ok(Verdict::Changed(WorkingTreeStatus::Modified));
        }
        let verified = self.remembered.and_then(|remembered| remembered.get(&entry.path));
        Ok(match verified {
            Some(known) if known.id == entry.id && known.stat == stat => Verdict::Refreshed(stat),
            _ => Verdict::CompareContent,
        })
    }

    fn mode(&self, entry: &Entry, metadata: &std::fs::Metadata) -> u32 {
        if metadata.is_symlink() {
            return LINK_MODE;
        }
        if !self.conventions.symlinks && entry.mode == LINK_MODE {
            return LINK_MODE;
        }
        if !metadata.is_file() {
            return file_type(metadata.mode());
        }
        if !self.conventions.file_mode && file_type(entry.mode) == file_type(FILE_MODE) {
            return entry.mode;
        }
        if metadata.mode() & OWNER_EXECUTES == 0 { FILE_MODE } else { EXECUTABLE_MODE }
    }

    fn same_stat(&self, recorded: &Stat, current: &Stat) -> bool {
        let same_time = |recorded: (u32, u32), current: (u32, u32)| {
            recorded.0 == current.0
                && (recorded.1 == current.1 || recorded.1 == 0 || current.1 == 0)
        };
        recorded.size == current.size
            && same_time(recorded.mtime, current.mtime)
            && (self.conventions.minimal_stat
                || ((!self.conventions.trust_ctime || same_time(recorded.ctime, current.ctime))
                    && recorded.uid == current.uid
                    && recorded.gid == current.gid
                    && recorded.ino == current.ino))
    }

    fn contents(
        &self,
        repo: &Repository,
        entries: &[usize],
        checkpoint: &dyn Fn() -> Result<(), Error>,
    ) -> Result<Vec<(usize, Verdict)>, Error> {
        if entries.is_empty() {
            return Ok(Vec::new());
        }
        let count = worker_count(usize::MAX)?.min(entries.len().div_ceil(CONTENT_ITEMS_PER_WORKER));
        let workers = (0..count)
            .map(|_| worker_repository(repo, self.workdir))
            .collect::<Result<Vec<_>, _>>()?;
        let next = AtomicUsize::new(0);
        let found = run_workers(workers, self.cancelled, checkpoint, |repo| {
            let scrubbed = GitEnvironmentPolicy::ScrubInherited;
            let stopped = cancelled_by(self.cancelled);
            let compare = || {
                let mut verdicts = Vec::new();
                while !self.cancelled.load(Ordering::Relaxed) {
                    let Some(position) = entries.get(next.fetch_add(1, Ordering::Relaxed)) else {
                        break;
                    };
                    verdicts
                        .push((*position, self.content(&repo, &self.index.entries[*position])?));
                }
                Ok(verdicts)
            };
            finishing(|| with_filters(&repo, scrubbed, FilterUse::Compare, &stopped, compare))
        })?;
        Ok(found.into_iter().flatten().collect())
    }

    fn hash_file(&self, path: &Path) -> std::io::Result<Option<Oid>> {
        let mut file = std::fs::File::open(path)?;
        let length = file.metadata()?.len();
        let mut hasher = BlobHasher::new(self.format).map_err(std::io::Error::other)?;
        hasher.update(format!("{BLOB_HEADER}{length}\0").as_bytes());
        let mut buffer = vec![0; READ_BYTES];
        let mut seen = 0;
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 || self.cancelled.load(Ordering::Relaxed) {
                break;
            }
            seen += read as u64;
            hasher.update(&buffer[..read]);
        }
        let id = Oid::from_bytes(&hasher.finalize()).map_err(std::io::Error::other)?;
        Ok((seen == length).then_some(id))
    }

    fn content(&self, repo: &Repository, entry: &Entry) -> Result<Verdict, Error> {
        let path = self.workdir.join(OsStr::from_bytes(&entry.path));
        let deleted = Ok(Verdict::Changed(WorkingTreeStatus::Deleted));
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if is_absent(&error) => return deleted,
            Err(error) => return Err(file_error(&path, error)),
        };
        let mode = self.mode(entry, &metadata);
        if ![FILE_MODE, EXECUTABLE_MODE, LINK_MODE].contains(&mode) {
            return Ok(Verdict::Changed(WorkingTreeStatus::TypeChanged));
        }
        let single = (metadata.len() > SHARED_READ_BYTES).then(|| self.large_file.lock());
        let _single = single.transpose().map_err(|_| Error::Git {
            operation: STATUSES_OPERATION,
            detail: LARGE_FILE_LOCK.to_owned(),
        })?;
        let blob_error = |error| git_err(STATUS_BLOB_OPERATION, error);
        let relative = bytes_path(&entry.path);
        let changes_content =
            mode != LINK_MODE && repo.has_filters_to_odb(relative).map_err(blob_error)?;
        let streamed = metadata.is_file() && !changes_content && !entry.intent_to_add;
        let read = if metadata.is_symlink() {
            std::fs::read_link(&path)
                .map(|target| FileContent::Bytes(target.into_os_string().into_encoded_bytes()))
        } else if streamed {
            self.hash_file(&path).map(FileContent::Hashed)
        } else {
            std::fs::read(&path).map(FileContent::Bytes)
        };
        let read = match read {
            Ok(read) => read,
            Err(error) if is_absent(&error) => return deleted,
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                return Ok(Verdict::Changed(WorkingTreeStatus::Modified));
            }
            Err(error) => return Err(file_error(&path, error)),
        };
        let id = match read {
            FileContent::Hashed(None) => return Ok(Verdict::Changed(WorkingTreeStatus::Modified)),
            FileContent::Hashed(Some(id)) => id,
            FileContent::Bytes(raw) => {
                let content = if changes_content {
                    repo.filter_to_odb(relative, &raw).map_err(blob_error)?
                } else {
                    raw
                };
                let id = Oid::hash_object_ext(ObjectType::Blob, &content, self.format)
                    .map_err(blob_error)?;
                if entry.intent_to_add {
                    return Ok(Verdict::Added(AddedFile { mode, id, content }));
                }
                id
            }
        };
        if id != entry.id {
            return Ok(Verdict::Changed(WorkingTreeStatus::Modified));
        }
        let stat = Stat::of(&metadata);
        Ok(if is_settled(&stat, self.settled) { Verdict::Refreshed(stat) } else { Verdict::Clean })
    }
}

enum FileContent {
    Bytes(Vec<u8>),
    Hashed(Option<Oid>),
}

fn worker_repository(repo: &Repository, workdir: &Path) -> Result<Repository, Error> {
    let mut opened = open_repository_path(repo.path())?;
    opened.set_workdir(workdir, false).map_err(|error| git_err(STATUSES_OPERATION, error))?;
    Ok(opened)
}

struct Parents<'a> {
    workdir: &'a Path,
    real: Vec<u8>,
    blocked: Option<Vec<u8>>,
}

impl Parents<'_> {
    fn reach(&mut self, path: &[u8]) -> Result<bool, Error> {
        if self.blocked.as_ref().is_some_and(|blocked| path.starts_with(blocked)) {
            return Ok(false);
        }
        for (position, _) in path.iter().enumerate().filter(|(_, byte)| **byte == SEPARATOR) {
            let directory = &path[..=position];
            if self.real.starts_with(directory) {
                continue;
            }
            let absolute = self.workdir.join(OsStr::from_bytes(&path[..position]));
            let real = match std::fs::symlink_metadata(&absolute) {
                Ok(metadata) => metadata.is_dir(),
                Err(error) if is_absent(&error) => false,
                Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                    return Ok(true);
                }
                Err(error) => return Err(file_error(&absolute, error)),
            };
            if !real {
                self.blocked = Some(directory.to_vec());
                return Ok(false);
            }
            self.real = directory.to_vec();
        }
        Ok(true)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SubmoduleIgnore {
    Nothing,
    Untracked,
    Dirty,
    All,
}

struct IgnoredSubmodules {
    config: Config,
    modules: Option<Config>,
    names: Vec<(String, Vec<u8>)>,
    unmerged: bool,
}

impl IgnoredSubmodules {
    fn read(repo: &Repository, workdir: &Path, index: &IndexFile) -> Result<Self, Error> {
        let config_error = |error| git_err(STATUS_CONFIG_OPERATION, error);
        let config = repo.config().map_err(config_error)?;
        let path = workdir.join(MODULES_FILE);
        let unmerged = index
            .entries
            .iter()
            .any(|entry| entry.stage != 0 && entry.path == MODULES_FILE.as_bytes());
        let modules = match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_file() && !unmerged => {
                Some(Config::open(&path).map_err(config_error)?)
            }
            Ok(_) => None,
            Err(error) if is_absent(&error) => None,
            Err(error) => return Err(file_error(&path, error)),
        };
        let mut names = Vec::new();
        if let Some(modules) = &modules {
            let mut entries = modules.entries(Some(MODULE_PATHS)).map_err(config_error)?;
            while let Some(entry) = entries.next() {
                let entry = entry.map_err(config_error)?;
                let name = entry.name().map_err(config_error)?;
                let Some(section) = name.strip_suffix(PATH_SUFFIX) else {
                    continue;
                };
                names.push((section.to_owned(), entry.value_bytes().to_vec()));
            }
        }
        Ok(Self { config, modules, names, unmerged })
    }

    fn of(&self, path: &[u8]) -> Result<SubmoduleIgnore, Error> {
        if self.unmerged {
            return Ok(SubmoduleIgnore::All);
        }
        let section = self.names.iter().find(|(_, known)| known.as_slice() == path);
        let mut value = None;
        if let Some((section, _)) = section {
            let key = format!("{section}{IGNORE_SUFFIX}");
            for config in std::iter::once(&self.config).chain(&self.modules) {
                if value.is_none() {
                    value = optional_config(config.get_string(&key), STATUS_CONFIG_OPERATION)?;
                }
            }
        }
        if value.is_none() {
            value = optional_config(self.config.get_string(IGNORE_KEY), STATUS_CONFIG_OPERATION)?;
        }
        Ok(match value.as_deref() {
            Some("all") => SubmoduleIgnore::All,
            Some("dirty") => SubmoduleIgnore::Dirty,
            Some("untracked") => SubmoduleIgnore::Untracked,
            _ => SubmoduleIgnore::Nothing,
        })
    }
}

fn submodule_changed(
    workdir: &Path,
    entry: &Entry,
    ignore: SubmoduleIgnore,
    untracked: &UntrackedFilesMode,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<bool, Error> {
    if ignore == SubmoduleIgnore::All {
        return Ok(false);
    }
    let path = workdir.join(OsStr::from_bytes(&entry.path));
    let (module, head) = match repository_head(&path) {
        Ok(Some(found)) => found,
        Ok(None) => return Ok(false),
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "submodule was not read");
            return Ok(true);
        }
    };
    if head != entry.id {
        return Ok(true);
    }
    if ignore == SubmoduleIgnore::Dirty {
        return Ok(false);
    }
    let mode =
        if ignore == SubmoduleIgnore::Untracked || matches!(untracked, UntrackedFilesMode::No) {
            UntrackedFilesMode::No
        } else {
            super::untracked_files_mode(&module)?
        };
    Ok(!status_entries(&module, &mode, true, checkpoint)?.is_empty())
}

pub(crate) fn repository_head(path: &Path) -> Result<Option<(Repository, Oid)>, Error> {
    let git_entry = path.join(GIT_ENTRY);
    match std::fs::symlink_metadata(&git_entry) {
        Ok(_) => {}
        Err(error) if is_absent(&error) => return Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            tracing::warn!(%error, path = %git_entry.display(), "repository was not read");
            return Ok(None);
        }
        Err(error) => return Err(file_error(&git_entry, error)),
    }
    let opened = Repository::open_ext(path, RepositoryOpenFlags::NO_SEARCH, &[] as &[&OsStr]);
    let repository = match opened {
        Ok(repository) if repository.is_bare() && !repository.path().ends_with(GIT_ENTRY) => {
            return Ok(None);
        }
        Ok(repository) => repository,
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
        Err(error) => return Err(git_err(STATUS_FILE_OPERATION, error)),
    };
    match repository.refname_to_id(HEAD) {
        Ok(head) => Ok(Some((repository, head))),
        Err(error) if matches!(error.code(), ErrorCode::NotFound | ErrorCode::UnbornBranch) => {
            Ok(None)
        }
        Err(error) => Err(git_err(STATUS_FILE_OPERATION, error)),
    }
}
