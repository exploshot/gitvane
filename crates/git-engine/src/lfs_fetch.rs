use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::Duration;

use git2::{Config, ErrorCode, FileMode, Oid, Repository};
use shared_errors::{Error, LfsDownloadRefusal};

use crate::GitEnvironmentPolicy;
use crate::external_filter::quoted;
use crate::git_environment::optional_config;
use crate::lfs_pointer::{LfsObject, lfs_storage_root, store_object, stored_object};
use crate::lfs_server::{LfsPermission, LfsServer, configured_file_addresses};
use crate::remotes::{fetch_url, filesystem_remote_path, remote_base};
use crate::repository::git_err;
use crate::status::SparsePatterns;
use crate::validation::is_absent;

const OPERATION: &str = "lfs_fetch";
const LFS_CONFIG_FILE: &str = ".lfsconfig";
const MAX_LFS_CONFIG_BYTES: usize = 64 * 1024;
const FETCH_INCLUDE: &str = "lfs.fetchinclude";
const FETCH_EXCLUDE: &str = "lfs.fetchexclude";
const IGNORE_CASE: &str = "core.ignorecase";
const PATTERN_SEPARATOR: char = ',';
const SKIP_VARIABLE: &str = "GIT_LFS_SKIP_SMUDGE";
const EXTENSION_PREFIX: &str = "lfs.extension.";
const EXTENSION_KEYS: &str = "^lfs\\.extension\\.";
const EXTENSION_CLEAN: &str = "clean";
const EXTENSION_SMUDGE: &str = "smudge";
const EXTENSION_PRIORITY: &str = "priority";
const POINTER_EXTENSION_PREFIX: &str = "ext-";
const POINTER_HASH_PREFIX: &str = "sha256:";
pub(crate) const MAX_FETCHED_BYTES: u64 = 1024 * 1024 * 1024;
const FREE_SPACE_RESERVE: u64 = 256 * 1024 * 1024;
const WAIT_STEP: Duration = Duration::from_millis(20);
const NO_SOURCE: &str = "no Git LFS download is configured";
const SOURCE_CONFIGURED: &str = "the Git LFS download is configured already";
const SOURCE_FAILED: &str = "the Git LFS download ended unexpectedly";
const NOT_UTF8: &str = "the repository path is not valid UTF-8";
const INVALID_EXTENSION: &str = "is not a usable Git LFS extension";
const INVALID_PRIORITY: &str = "has a priority that is not a number from 0";
const SHARED_PRIORITY: &str = "has the priority of another Git LFS extension";
const LOWEST_PRIORITY: u32 = 0;
const PATH_PLACEHOLDER: &str = "%f";
const WORD_SEPARATOR: &str = " ";
const PATTERN_MARKERS: [char; 2] = ['!', '#'];
const DIRECTORY_SEPARATOR: char = '/';
const ESCAPE: char = '\\';
const NOT_A_FILE: &str = "the Git LFS configuration is not a regular file";
const CONFIG_TOO_LARGE: &str = "the Git LFS configuration is too large";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LfsFile {
    pub path: PathBuf,
    pub blob_oid: String,
    pub object: LfsObject,
}

pub struct LeftPointer {
    pub file: LfsFile,
    pub reason: Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MissingObject {
    pub(crate) object: LfsObject,
    pub(crate) paths: u64,
}

#[derive(Debug, Clone, Copy)]
struct FreeSpace {
    store: u64,
    other_worktree: Option<u64>,
}

impl FreeSpace {
    fn measure(repo: &Repository) -> Result<Self, Error> {
        let root = lfs_storage_root(repo)?;
        let store = if root.exists() { root.as_path() } else { repo.commondir() };
        let device = |path: &Path| std::fs::metadata(path).map(|found| found.dev());
        let other_worktree = match repo.workdir().filter(|worktree| worktree.exists()) {
            Some(worktree)
                if device(worktree).map_err(failed)? != device(store).map_err(failed)? =>
            {
                Some(free_bytes(worktree)?)
            }
            _ => None,
        };
        Ok(Self { store: free_bytes(store)?, other_worktree })
    }

    fn without(self, missing: &MissingObject) -> Option<Self> {
        let size = missing.object.size();
        let written = size.checked_mul(missing.paths)?;
        Some(match self.other_worktree {
            Some(worktree) => Self {
                store: self.store.checked_sub(size)?,
                other_worktree: Some(worktree.checked_sub(written)?),
            },
            None => Self {
                store: self.store.checked_sub(size.checked_add(written)?)?,
                other_worktree: None,
            },
        })
    }
}

pub(crate) fn free_bytes(path: &Path) -> Result<u64, Error> {
    let space = rustix::fs::statvfs(path).map_err(failed)?;
    Ok(space.f_bavail.saturating_mul(space.f_frsize).saturating_sub(FREE_SPACE_RESERVE))
}

pub type FailedObjects = Vec<(LfsObject, Error)>;

pub trait LfsObjectSource: Send + Sync {
    fn fetch(
        &self,
        server: &Arc<LfsServer>,
        objects: &[LfsObject],
        stopped: &AtomicBool,
    ) -> Result<FailedObjects, Error>;

    fn left_as_pointers(&self, repo_path: &Path, files: Vec<LeftPointer>);

    fn upload(
        &self,
        _server: &Arc<LfsServer>,
        _objects: &[LfsObject],
        _stopped: &AtomicBool,
    ) -> Result<FailedObjects, Error> {
        Err(refused(LfsDownloadRefusal::TransferUnsupported))
    }

    fn missing(
        &self,
        _server: &Arc<LfsServer>,
        _objects: &[LfsObject],
        _stopped: &AtomicBool,
    ) -> Result<Vec<LfsObject>, Error> {
        Err(refused(LfsDownloadRefusal::TransferUnsupported))
    }

    fn foreign_locks(
        &self,
        _server: &Arc<LfsServer>,
        _ref_name: &str,
        _stopped: &AtomicBool,
    ) -> Result<Option<Vec<LfsLock>>, Error> {
        Err(refused(LfsDownloadRefusal::TransferUnsupported))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LfsLock {
    pub path: String,
    pub owner: String,
}

static OBJECT_SOURCE: OnceLock<Arc<dyn LfsObjectSource>> = OnceLock::new();

pub fn configure_lfs_objects(source: Arc<dyn LfsObjectSource>) -> Result<(), Error> {
    OBJECT_SOURCE.set(source).map_err(|_| failed(SOURCE_CONFIGURED))
}

fn failed(detail: impl std::fmt::Display) -> Error {
    Error::Git { operation: OPERATION, detail: detail.to_string() }
}

fn git_failure(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}

fn refused(reason: LfsDownloadRefusal) -> Error {
    Error::LfsDownload { host: None, reason }
}

pub(crate) struct FetchRules {
    include: Option<SparsePatterns>,
    exclude: Option<SparsePatterns>,
    skips: bool,
    tracked: Option<Config>,
    unread: Option<Error>,
}

impl FetchRules {
    fn read(repo: &Repository, config: &Config, targets: &[(PathBuf, Oid)]) -> Result<Self, Error> {
        let (tracked, unread) = match tracked_config(repo, targets) {
            Ok(tracked) => (tracked, None),
            Err(error) => {
                tracing::warn!(%error, "the tracked Git LFS configuration was not read");
                (None, Some(refused(LfsDownloadRefusal::SettingsUnreadable)))
            }
        };
        let folds = optional_config(config.get_bool(IGNORE_CASE), OPERATION)? == Some(true);
        let patterns = |key: &str| -> Result<Option<SparsePatterns>, Error> {
            let configured = match optional_config(config.get_string(key), OPERATION)? {
                Some(configured) => Some(configured),
                None => match &tracked {
                    Some(tracked) => optional_config(tracked.get_string(key), OPERATION)?,
                    None => None,
                },
            };
            let configured = configured.filter(|list| !list.trim().is_empty());
            Ok(configured.map(|list| {
                let lines: Vec<_> = list
                    .split(PATTERN_SEPARATOR)
                    .map(str::trim)
                    .map(normalized)
                    .filter(|pattern| !pattern.is_empty())
                    .collect();
                SparsePatterns::from_patterns(lines.join("\n").as_bytes(), folds)
            }))
        };
        let skips = std::env::var(SKIP_VARIABLE)
            .is_ok_and(|value| Config::parse_bool(value).is_ok_and(|skips| skips));
        let (include, exclude) = (patterns(FETCH_INCLUDE)?, patterns(FETCH_EXCLUDE)?);
        Ok(Self { include, exclude, skips, tracked, unread })
    }

    fn declines(&self, path: &Path) -> bool {
        let path = path.as_os_str().as_encoded_bytes();
        self.skips
            || self.include.as_ref().is_some_and(|include| !include.contains(path))
            || self.exclude.as_ref().is_some_and(|exclude| exclude.contains(path))
    }
}

fn normalized(pattern: &str) -> String {
    let mut normalized = String::new();
    let mut characters = pattern.trim_end_matches(DIRECTORY_SEPARATOR).chars().peekable();
    while let Some(character) = characters.next() {
        let escaped = characters.next_if(|next| character == ESCAPE && !next.is_alphanumeric());
        if let Some(escaped) = escaped {
            normalized.extend([character, escaped]);
        } else if !matches!(character, DIRECTORY_SEPARATOR | ESCAPE) {
            normalized.push(character);
        } else if !normalized.ends_with(DIRECTORY_SEPARATOR) {
            normalized.push(DIRECTORY_SEPARATOR);
        }
    }
    if normalized.starts_with(PATTERN_MARKERS) {
        normalized.insert(0, ESCAPE);
    }
    normalized
}

pub(crate) fn tracked_config(
    repo: &Repository,
    targets: &[(PathBuf, Oid)],
) -> Result<Option<Config>, Error> {
    let target = targets.iter().find(|(path, _)| path == Path::new(LFS_CONFIG_FILE));
    let content = match target {
        Some((_, id)) => Some(committed_config(repo, *id)?),
        None => match worktree_config(repo)? {
            Some(content) => Some(content),
            None => recorded_config(repo)?.map(|id| committed_config(repo, id)).transpose()?,
        },
    };
    let Some(content) = content else { return Ok(None) };
    let text = std::str::from_utf8(&content).map_err(failed)?;
    Config::create_from_str(text).map(Some).map_err(git_failure)
}

fn recorded_config(repo: &Repository) -> Result<Option<Oid>, Error> {
    let regular = [i32::from(FileMode::Blob), i32::from(FileMode::BlobExecutable)];
    let checked = |id: Oid, mode: i32| {
        if regular.contains(&mode) { Ok(Some(id)) } else { Err(failed(NOT_A_FILE)) }
    };
    if !repo.is_bare() {
        let index = repo.index().map_err(git_failure)?;
        if let Some(entry) = index.get_path(Path::new(LFS_CONFIG_FILE), 0) {
            return checked(entry.id, i32::try_from(entry.mode).map_err(failed)?);
        }
    }
    let tree = match repo.head() {
        Ok(head) => head.peel_to_tree().map_err(git_failure)?,
        Err(error) if matches!(error.code(), ErrorCode::NotFound | ErrorCode::UnbornBranch) => {
            return Ok(None);
        }
        Err(error) => return Err(git_failure(error)),
    };
    match tree.get_name(LFS_CONFIG_FILE) {
        Some(entry) => checked(entry.id(), entry.filemode()),
        None => Ok(None),
    }
}

fn committed_config(repo: &Repository, id: Oid) -> Result<Vec<u8>, Error> {
    let (size, _) = repo.odb().and_then(|odb| odb.read_header(id)).map_err(git_failure)?;
    if size > MAX_LFS_CONFIG_BYTES {
        return Err(failed(CONFIG_TOO_LARGE));
    }
    repo.find_blob(id).map(|blob| blob.content().to_vec()).map_err(git_failure)
}

fn worktree_config(repo: &Repository) -> Result<Option<Vec<u8>>, Error> {
    let Some(root) = repo.workdir() else { return Ok(None) };
    let opened = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(root.join(LFS_CONFIG_FILE));
    let file = match opened {
        Ok(file) => file,
        Err(error) if is_absent(&error) => return Ok(None),
        Err(error) => return Err(failed(error)),
    };
    if !file.metadata().map_err(failed)?.is_file() {
        return Err(failed(NOT_A_FILE));
    }
    let mut content = Vec::new();
    file.take(MAX_LFS_CONFIG_BYTES as u64 + 1).read_to_end(&mut content).map_err(failed)?;
    if content.len() > MAX_LFS_CONFIG_BYTES {
        return Err(failed(CONFIG_TOO_LARGE));
    }
    Ok(Some(content))
}

pub(crate) struct Extension {
    pub(crate) name: String,
    clean: Option<String>,
    smudge: Option<String>,
    priority: u32,
}

impl Extension {
    pub(crate) fn clean(&self, path: &Path) -> Result<OsString, Error> {
        self.script(self.clean.as_deref(), path)
    }

    pub(crate) fn smudge(&self, path: &Path) -> Result<OsString, Error> {
        self.script(self.smudge.as_deref(), path)
    }

    fn script(&self, command: Option<&str>, path: &Path) -> Result<OsString, Error> {
        let mut script = OsString::new();
        for word in command.into_iter().flat_map(str::split_whitespace) {
            let pieces: Vec<_> = word.split(PATH_PLACEHOLDER).map(OsStr::new).collect();
            let word = pieces.join(path.as_os_str());
            script.push(quoted(&word));
            script.push(WORD_SEPARATOR);
        }
        if script.is_empty() {
            return Err(failed(format_args!("'{}' {INVALID_EXTENSION}", self.name)));
        }
        Ok(script)
    }
}

pub(crate) fn extensions(config: &Config) -> Result<Vec<Extension>, Error> {
    let mut names = BTreeSet::new();
    let mut entries = config.entries(Some(EXTENSION_KEYS)).map_err(git_failure)?;
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(git_failure)?;
        let key = entry.name().map_err(git_failure)?;
        if let Some((name, _)) =
            key.strip_prefix(EXTENSION_PREFIX).and_then(|name| name.rsplit_once('.'))
        {
            names.insert(name.to_owned());
        }
    }
    let mut extensions =
        names.into_iter().map(|name| extension(config, name)).collect::<Result<Vec<_>, _>>()?;
    extensions.sort_by_key(|extension| extension.priority);
    Ok(extensions)
}

pub(crate) fn extensions_in_order(config: &Config) -> Result<Vec<Extension>, Error> {
    let extensions = extensions(config)?;
    match extensions.windows(2).find(|pair| pair[0].priority == pair[1].priority) {
        Some(pair) => Err(failed(format_args!("'{}' {SHARED_PRIORITY}", pair[1].name))),
        None => Ok(extensions),
    }
}

fn extension(config: &Config, name: String) -> Result<Extension, Error> {
    if name.is_empty() || name.contains(char::is_whitespace) {
        return Err(failed(format_args!("'{name}' {INVALID_EXTENSION}")));
    }
    let value = |key: &str| {
        let key = format!("{EXTENSION_PREFIX}{name}.{key}");
        optional_config(config.get_string(&key), OPERATION)
    };
    let (clean, smudge) = (value(EXTENSION_CLEAN)?, value(EXTENSION_SMUDGE)?);
    let priority = match value(EXTENSION_PRIORITY)? {
        Some(priority) => priority
            .trim()
            .parse()
            .map_err(|_| failed(format_args!("'{name}' {INVALID_PRIORITY}")))?,
        None => LOWEST_PRIORITY,
    };
    Ok(Extension { clean, smudge, priority, name })
}

pub(crate) fn extension_line(order: usize, name: &str, hash: &str) -> String {
    format!("{POINTER_EXTENSION_PREFIX}{order}-{name} {POINTER_HASH_PREFIX}{hash}\n")
}

pub(crate) fn applied_extensions(pointer: &[u8]) -> Result<Vec<(String, String)>, Error> {
    let text = std::str::from_utf8(pointer).map_err(failed)?;
    let mut applied = text
        .lines()
        .filter_map(|line| line.strip_prefix(POINTER_EXTENSION_PREFIX))
        .map(|line| {
            let parsed = line.split_once(' ').and_then(|(key, hash)| {
                let (order, name) = key.split_once('-')?;
                let hash = hash.strip_prefix(POINTER_HASH_PREFIX)?;
                Some((order.parse::<u32>().ok()?, name.to_owned(), hash.to_owned()))
            });
            parsed.ok_or_else(|| refused(LfsDownloadRefusal::NotAPointer))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    applied.sort_by_key(|(order, ..)| std::cmp::Reverse(*order));
    Ok(applied.into_iter().map(|(_, name, hash)| (name, hash)).collect())
}

#[derive(Default)]
pub(crate) struct LfsFetches {
    rules: Option<FetchRules>,
    unavailable: HashMap<String, Error>,
    halted: Option<Error>,
    server: Option<Arc<LfsServer>>,
    permission: Option<LfsPermission>,
    left: BTreeMap<PathBuf, LeftPointer>,
}

impl LfsFetches {
    pub(crate) fn read_rules(
        &mut self,
        repo: &Repository,
        config: &Config,
        targets: &[(PathBuf, Oid)],
    ) -> Result<(), Error> {
        if self.rules.is_none() {
            let mut rules = FetchRules::read(repo, config, targets)?;
            self.halted = rules.unread.take();
            self.rules = Some(rules);
        }
        Ok(())
    }

    pub(crate) fn declines(&self, path: &Path) -> bool {
        self.rules.as_ref().is_some_and(|rules| rules.declines(path))
    }

    pub(crate) fn known_failure(&self, object: &LfsObject) -> Option<Error> {
        self.unavailable.get(object.oid()).or(self.halted.as_ref()).cloned()
    }

    pub(crate) fn fetch(
        &mut self,
        repo: &Repository,
        config: &Config,
        environment: GitEnvironmentPolicy,
        objects: Vec<MissingObject>,
        is_cancelled: &dyn Fn() -> bool,
    ) {
        let fetched = FreeSpace::measure(repo).and_then(|free| {
            let admitted = self.admit(objects, free);
            let (missing, failure) = copy_from_local_remotes(repo, config, admitted, is_cancelled)?;
            if missing.is_empty() || is_cancelled() {
                return Ok(Vec::new());
            }
            let server = self.server(repo, config, environment).map_err(|error| match failure {
                Some(failure) => failure,
                None => error,
            })?;
            fetch_objects(&server, &missing, is_cancelled)
        });
        match fetched {
            Ok(failed) => self
                .unavailable
                .extend(failed.into_iter().map(|(object, error)| (object.oid().to_owned(), error))),
            Err(error) => self.halted = Some(error),
        }
    }

    fn server(
        &mut self,
        repo: &Repository,
        config: &Config,
        environment: GitEnvironmentPolicy,
    ) -> Result<Arc<LfsServer>, Error> {
        if let Some(server) = &self.server {
            return Ok(Arc::clone(server));
        }
        let path = repository_root(repo).to_str().ok_or_else(|| failed(NOT_UTF8))?;
        let tracked = self.rules.as_ref().and_then(|rules| rules.tracked.as_ref());
        let server =
            LfsServer::resolve(repo, path, config, tracked, self.permission.clone(), environment)?;
        self.server = Some(Arc::clone(&server));
        Ok(server)
    }

    fn admit(&mut self, objects: Vec<MissingObject>, mut free: FreeSpace) -> Vec<LfsObject> {
        let mut admitted = Vec::new();
        for missing in objects {
            let refusal = if missing.object.size() > MAX_FETCHED_BYTES {
                LfsDownloadRefusal::TooLarge
            } else {
                match free.without(&missing) {
                    Some(remaining) => {
                        free = remaining;
                        admitted.push(missing.object);
                        continue;
                    }
                    None => LfsDownloadRefusal::StoreFull,
                }
            };
            self.unavailable.insert(missing.object.oid().to_owned(), refused(refusal));
        }
        admitted
    }

    pub(crate) fn permit(&mut self, permission: Option<LfsPermission>) {
        self.permission = permission;
    }

    pub(crate) fn leave(&mut self, file: LfsFile, reason: Error) {
        self.left.insert(file.path.clone(), LeftPointer { file, reason });
    }

    pub(crate) fn report(self, repo: &Repository) {
        if self.left.is_empty() {
            return;
        }
        let files: Vec<_> = self.left.into_values().collect();
        match OBJECT_SOURCE.get() {
            Some(source) => source.left_as_pointers(repository_root(repo), files),
            None => tracing::warn!(files = files.len(), "Git LFS files stayed pointers"),
        }
    }
}

pub(crate) fn repository_root(repo: &Repository) -> &Path {
    match repo.workdir() {
        Some(root) => root,
        None => repo.path(),
    }
}

fn fetch_objects(
    server: &Arc<LfsServer>,
    missing: &[LfsObject],
    is_cancelled: &dyn Fn() -> bool,
) -> Result<FailedObjects, Error> {
    with_source(is_cancelled, |source, stopped| source.fetch(server, missing, stopped))
}

pub(crate) fn with_source<T: Send>(
    is_cancelled: &dyn Fn() -> bool,
    work: impl FnOnce(&dyn LfsObjectSource, &AtomicBool) -> Result<T, Error> + Send,
) -> Result<T, Error> {
    let source = OBJECT_SOURCE.get().ok_or_else(|| failed(NO_SOURCE))?;
    let stopped = AtomicBool::new(false);
    thread::scope(|scope| {
        let (running, ended) = mpsc::channel::<()>();
        let stopped = &stopped;
        let worker = scope.spawn(move || {
            let _running = running;
            work(source.as_ref(), stopped)
        });
        while matches!(ended.recv_timeout(WAIT_STEP), Err(RecvTimeoutError::Timeout)) {
            if is_cancelled() {
                stopped.store(true, Ordering::Relaxed);
            }
        }
        worker.join().map_err(|_| failed(SOURCE_FAILED))?
    })
}

fn copy_from_local_remotes(
    repo: &Repository,
    config: &Config,
    mut missing: Vec<LfsObject>,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<(Vec<LfsObject>, Option<Error>), Error> {
    let mut addresses = configured_file_addresses(repo, config)?;
    for name in &repo.remotes().map_err(git_failure)? {
        let remote = repo.find_remote(name.map_err(git_failure)?).map_err(git_failure)?;
        addresses.push(fetch_url(&remote)?.to_owned());
    }
    let mut failure = None;
    for address in addresses {
        let source = match local_source(repo, &address) {
            Ok(Some(source)) => source,
            Ok(None) => continue,
            Err(error) => {
                failure = Some(error);
                continue;
            }
        };
        let mut absent = Vec::new();
        for object in missing {
            if is_cancelled() {
                return Ok((Vec::new(), None));
            }
            match stored_object(&source, &object)? {
                Some(content) => store_object(repo, &object, &content)?,
                None => absent.push(object),
            }
        }
        missing = absent;
    }
    Ok((missing, failure))
}

pub(crate) fn local_source(repo: &Repository, address: &str) -> Result<Option<Repository>, Error> {
    match filesystem_remote_path(address, Some(remote_base(repo)))? {
        Some(path) => Repository::open(path).map(Some).map_err(git_failure),
        None => Ok(None),
    }
}

#[cfg(test)]
#[path = "../tests/unit/lfs_fetch.rs"]
mod tests;
