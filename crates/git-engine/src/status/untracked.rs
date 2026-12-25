use std::collections::HashMap;
use std::ffi::OsStr;
use std::ops::Range;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use git2::{ErrorCode, Repository};
use shared_errors::Error;

use super::ignore_rules::{IGNORE_FILE, IgnoreLevel, Rules, SharedRules, read_rules};
use super::index_file::IndexFile;
use super::workers::{run_workers, worker_count};
use super::{Conventions, GITLINK_MODE, STATUS_FILE_OPERATION, UntrackedFilesMode, file_error};
use crate::repository::{git_err, saved_git_directory_is_repository};
use crate::wildmatch::same_bytes;

const GIT_ENTRY: &[u8] = b".git";
const GIT_FILE_PREFIX: &[u8] = b"gitdir: ";
const MAX_GIT_FILE_BYTES: u64 = 1024 * 1024;
const SEPARATOR: u8 = b'/';
const QUEUE_WAIT: Duration = Duration::from_millis(50);
const QUEUE_POISONED: &str = "the directory queue is unavailable";

struct Directory {
    path: Vec<u8>,
    tracked: Vec<Range<usize>>,
    ignore: Option<Arc<IgnoreLevel>>,
}

#[derive(Default)]
struct Queue {
    waiting: Vec<Directory>,
    active: usize,
}

#[derive(Default)]
struct TrackedChild {
    file: bool,
    submodule: bool,
    below: Vec<Range<usize>>,
}

struct Child {
    name: Vec<u8>,
    on_disk: PathBuf,
    kind: ChildKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChildKind {
    File,
    Directory,
}

struct Walk<'a> {
    workdir: &'a Path,
    git_dir: &'a Path,
    index: &'a IndexFile,
    shared: &'a SharedRules,
    hidden_rules: &'a HashMap<Vec<u8>, Vec<u8>>,
    conventions: Conventions,
    every_file: bool,
    include_ignored: bool,
    cancelled: &'a AtomicBool,
    queue: Mutex<Queue>,
    changed: Condvar,
}

pub(super) fn untracked_paths(
    repo: &Repository,
    workdir: &Path,
    index: &IndexFile,
    conventions: Conventions,
    mode: &UntrackedFilesMode,
    include_ignored: bool,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<Vec<u8>>, Error> {
    if matches!(mode, UntrackedFilesMode::No) {
        return Ok(Vec::new());
    }
    checkpoint()?;
    let shared = SharedRules::read(repo, conventions.ignore_case)?;
    let hidden_rules = hidden_ignore_files(repo, workdir, index)?;
    let cancelled = AtomicBool::new(false);
    let root = Directory {
        path: Vec::new(),
        tracked: std::iter::once(0..index.entries.len()).collect(),
        ignore: None,
    };
    let walk = Walk {
        workdir,
        git_dir: repo.path(),
        index,
        shared: &shared,
        hidden_rules: &hidden_rules,
        conventions,
        every_file: matches!(mode, UntrackedFilesMode::All),
        include_ignored,
        cancelled: &cancelled,
        queue: Mutex::new(Queue { waiting: vec![root], active: 0 }),
        changed: Condvar::new(),
    };
    let workers = vec![(); worker_count(usize::MAX)?];
    let found = run_workers(workers, &cancelled, checkpoint, |()| walk.run())?;
    let mut paths: Vec<_> = found.into_iter().flatten().collect();
    paths.sort_unstable();
    paths.dedup();
    Ok(paths)
}

fn hidden_ignore_files(
    repo: &Repository,
    workdir: &Path,
    index: &IndexFile,
) -> Result<HashMap<Vec<u8>, Vec<u8>>, Error> {
    let mut contents = HashMap::new();
    for entry in index.entries.iter().filter(|entry| entry.skip_worktree) {
        let Some(directory) = entry.path.strip_suffix(IGNORE_FILE) else {
            continue;
        };
        if !directory.is_empty() && directory.last() != Some(&SEPARATOR) {
            continue;
        }
        let path = workdir.join(OsStr::from_bytes(&entry.path));
        if std::fs::symlink_metadata(&path).is_ok() {
            continue;
        }
        match repo.find_blob(entry.id) {
            Ok(blob) => {
                contents.insert(directory.to_vec(), blob.content().to_vec());
            }
            Err(error) if error.code() == ErrorCode::NotFound => {
                tracing::warn!(path = %path.display(), "ignore rules are not on this computer");
            }
            Err(error) => return Err(git_err(STATUS_FILE_OPERATION, error)),
        }
    }
    Ok(contents)
}

impl Walk<'_> {
    fn run(&self) -> Result<Vec<Vec<u8>>, Error> {
        let mut found = Vec::new();
        while let Some(directory) = self.next()? {
            let below = self.visit(&directory, &mut found);
            let mut queue = self.queue.lock().map_err(|_| queue_error())?;
            queue.active -= 1;
            queue.waiting.extend(below?);
            drop(queue);
            self.changed.notify_all();
        }
        Ok(found)
    }

    fn next(&self) -> Result<Option<Directory>, Error> {
        let mut queue = self.queue.lock().map_err(|_| queue_error())?;
        loop {
            if self.cancelled.load(Ordering::Relaxed) {
                return Ok(None);
            }
            if let Some(directory) = queue.waiting.pop() {
                queue.active += 1;
                return Ok(Some(directory));
            }
            if queue.active == 0 {
                return Ok(None);
            }
            (queue, _) = self.changed.wait_timeout(queue, QUEUE_WAIT).map_err(|_| queue_error())?;
        }
    }

    fn visit(
        &self,
        directory: &Directory,
        found: &mut Vec<Vec<u8>>,
    ) -> Result<Vec<Directory>, Error> {
        let tracked = self.tracked_children(directory);
        let (children, ignore) = self.read(&directory.path, directory.ignore.as_ref())?;
        let mut below = Vec::new();
        for child in children {
            let known = tracked.get(&self.key(&child.name));
            let mut path = [directory.path.as_slice(), &child.name].concat();
            let is_directory = child.kind == ChildKind::Directory;
            if known.is_some_and(|known| known.submodule || (known.file && !is_directory)) {
                continue;
            }
            if self.ignores(ignore.as_ref(), &path, is_directory) {
                continue;
            }
            if !is_directory {
                found.push(path);
                continue;
            }
            let replaces_file = known.is_some_and(|known| known.file) && self.index.contains(&path);
            path.push(SEPARATOR);
            if let Some(known) = known.filter(|known| !known.below.is_empty()) {
                below.push(Directory {
                    path,
                    tracked: known.below.clone(),
                    ignore: ignore.clone(),
                });
            } else if self.is_nested_repository(&child.on_disk)? {
                found.extend((!replaces_file).then_some(path));
            } else if self.every_file {
                below.push(Directory { path, tracked: Vec::new(), ignore: ignore.clone() });
            } else if !replaces_file && self.has_visible_file(&path, ignore.as_ref())? {
                found.push(path);
            }
        }
        Ok(below)
    }

    fn ignores(&self, level: Option<&Arc<IgnoreLevel>>, path: &[u8], directory: bool) -> bool {
        !self.include_ignored && self.shared.ignores(level, path, directory)
    }

    fn has_visible_file(
        &self,
        directory: &[u8],
        ignore: Option<&Arc<IgnoreLevel>>,
    ) -> Result<bool, Error> {
        let mut waiting = vec![(directory.to_vec(), ignore.cloned())];
        while let Some((directory, ignore)) = waiting.pop() {
            if self.cancelled.load(Ordering::Relaxed) {
                return Ok(false);
            }
            let (children, ignore) = self.read(&directory, ignore.as_ref())?;
            for child in children {
                let mut path = [directory.as_slice(), &child.name].concat();
                let is_directory = child.kind == ChildKind::Directory;
                if self.ignores(ignore.as_ref(), &path, is_directory) {
                    continue;
                }
                if !is_directory || self.is_nested_repository(&child.on_disk)? {
                    return Ok(true);
                }
                path.push(SEPARATOR);
                waiting.push((path, ignore.clone()));
            }
        }
        Ok(false)
    }

    fn tracked_children(&self, directory: &Directory) -> HashMap<Vec<u8>, TrackedChild> {
        let base = directory.path.len();
        let mut children: HashMap<Vec<u8>, TrackedChild> = HashMap::new();
        for range in &directory.tracked {
            let mut at = range.start;
            while at < range.end {
                let entry = &self.index.entries[at];
                let path = &entry.path;
                match path[base..].iter().position(|byte| *byte == SEPARATOR) {
                    Some(length) => {
                        let below = self.index.under(at..range.end, &path[..=base + length]);
                        at = below.end;
                        let name = &path[base..base + length];
                        children.entry(self.key(name)).or_default().below.push(below);
                    }
                    None => {
                        let child = children.entry(self.key(&path[base..])).or_default();
                        if entry.mode == GITLINK_MODE {
                            child.submodule = true;
                        } else {
                            child.file = true;
                        }
                        at += 1;
                    }
                }
            }
        }
        children
    }

    fn key(&self, name: &[u8]) -> Vec<u8> {
        if self.conventions.ignore_case { name.to_ascii_lowercase() } else { name.to_vec() }
    }

    fn read(
        &self,
        directory: &[u8],
        ignore: Option<&Arc<IgnoreLevel>>,
    ) -> Result<(Vec<Child>, Option<Arc<IgnoreLevel>>), Error> {
        let absolute = self.workdir.join(OsStr::from_bytes(directory));
        let mut children = Vec::new();
        let mut rules = None;
        let entries = match std::fs::read_dir(&absolute) {
            Ok(entries) => entries,
            Err(error) if crate::validation::is_absent(&error) => {
                return Ok((children, ignore.cloned()));
            }
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                tracing::warn!(%error, path = %absolute.display(), "directory was not read");
                return Ok((children, ignore.cloned()));
            }
            Err(error) => return Err(file_error(&absolute, error)),
        };
        for entry in entries {
            let entry = entry.map_err(|error| file_error(&absolute, error))?;
            let name = entry.file_name().into_vec();
            if same_bytes(&name, GIT_ENTRY, self.conventions.ignore_case) {
                continue;
            }
            let kind = match entry.file_type() {
                Ok(kind) => kind,
                Err(error) if is_out_of_reach(&error) => continue,
                Err(error) => return Err(file_error(&entry.path(), error)),
            };
            if name == IGNORE_FILE && kind.is_file() {
                rules = Some(read_rules(&entry.path(), directory.len(), false)?);
            }
            let kind = if kind.is_dir() {
                ChildKind::Directory
            } else if kind.is_file() || kind.is_symlink() {
                ChildKind::File
            } else {
                continue;
            };
            children.push(Child {
                name: self.conventions.repository_name(name)?,
                on_disk: entry.path(),
                kind,
            });
        }
        if rules.is_none() {
            rules = self
                .hidden_rules
                .get(directory)
                .map(|content| Rules::parse(content, directory.len()));
        }
        let ignore = match rules {
            Some(rules) => Some(IgnoreLevel::below(ignore.cloned(), rules)),
            None => ignore.cloned(),
        };
        Ok((children, ignore))
    }

    fn is_nested_repository(&self, directory: &Path) -> Result<bool, Error> {
        let git_entry = directory.join(OsStr::from_bytes(GIT_ENTRY));
        let metadata = match std::fs::symlink_metadata(&git_entry) {
            Ok(metadata) => metadata,
            Err(error) if is_out_of_reach(&error) => return Ok(false),
            Err(error) => return Err(file_error(&git_entry, error)),
        };
        if git_entry == self.git_dir {
            return Ok(false);
        }
        if !metadata.is_file() {
            return Ok(saved_git_directory_is_repository(&git_entry));
        }
        if metadata.len() > MAX_GIT_FILE_BYTES {
            return Ok(false);
        }
        let content = match std::fs::read(&git_entry) {
            Ok(content) => content,
            Err(error) => {
                tracing::warn!(%error, path = %git_entry.display(), "repository link was not read");
                return Ok(true);
            }
        };
        let Some(target) = content.strip_prefix(GIT_FILE_PREFIX) else {
            return Ok(false);
        };
        let target = directory.join(OsStr::from_bytes(target.trim_ascii_end()));
        Ok(saved_git_directory_is_repository(&target))
    }
}

fn is_out_of_reach(error: &std::io::Error) -> bool {
    crate::validation::is_absent(error) || error.kind() == std::io::ErrorKind::PermissionDenied
}

fn queue_error() -> Error {
    Error::Git { operation: STATUS_FILE_OPERATION, detail: QUEUE_POISONED.to_owned() }
}
