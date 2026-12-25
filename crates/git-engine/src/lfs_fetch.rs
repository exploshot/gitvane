use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::Duration;

use git2::{Config, ConfigLevel, Oid, Repository};
use shared_errors::{Error, LfsDownloadRefusal};

use crate::GitEnvironmentPolicy;
use crate::git_environment::optional_config;
use crate::lfs_pointer::{LfsObject, lfs_storage_root, store_object, stored_object};
use crate::lfs_server::{LfsServer, configured_file_addresses};
use crate::remotes::{fetch_url, filesystem_remote_path};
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
const MAX_FETCHED_BYTES: u64 = 1024 * 1024 * 1024;
const FREE_SPACE_RESERVE: u64 = 256 * 1024 * 1024;
const COPIES_PER_OBJECT: u64 = 2;
const WAIT_STEP: Duration = Duration::from_millis(20);
const NO_SOURCE: &str = "no Git LFS download is configured";
const SOURCE_CONFIGURED: &str = "the Git LFS download is configured already";
const SOURCE_FAILED: &str = "the Git LFS download ended unexpectedly";
const NOT_UTF8: &str = "the repository path is not valid UTF-8";
const INVALID_EXTENSION: &str = "is not a usable Git LFS extension";

pub struct LeftPointer {
    pub path: PathBuf,
    pub reason: Error,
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
}

impl FetchRules {
    fn read(repo: &Repository, config: &Config, targets: &[(PathBuf, Oid)]) -> Result<Self, Error> {
        let tracked = tracked_config(repo, targets)?;
        let folds = optional_config(config.get_bool(IGNORE_CASE), OPERATION)? == Some(true);
        let patterns = |key: &str| -> Result<Option<SparsePatterns>, Error> {
            let configured = match optional_config(config.get_string(key), OPERATION)? {
                Some(configured) => Some(configured),
                None => match &tracked {
                    Some(tracked) => optional_config(tracked.get_string(key), OPERATION)?,
                    None => None,
                },
            };
            Ok(configured.and_then(|list| {
                let lines: Vec<_> = list
                    .split(PATTERN_SEPARATOR)
                    .map(str::trim)
                    .filter(|pattern| !pattern.is_empty())
                    .collect();
                (!lines.is_empty())
                    .then(|| SparsePatterns::from_patterns(lines.join("\n").as_bytes(), folds))
            }))
        };
        let skips = std::env::var(SKIP_VARIABLE)
            .is_ok_and(|value| Config::parse_bool(value).is_ok_and(|skips| skips));
        let (include, exclude) = (patterns(FETCH_INCLUDE)?, patterns(FETCH_EXCLUDE)?);
        Ok(Self { include, exclude, skips, tracked })
    }

    fn declines(&self, path: &Path) -> bool {
        let path = path.as_os_str().as_encoded_bytes();
        self.skips
            || self.include.as_ref().is_some_and(|include| !include.contains(path))
            || self.exclude.as_ref().is_some_and(|exclude| exclude.contains(path))
    }
}

fn tracked_config(repo: &Repository, targets: &[(PathBuf, Oid)]) -> Result<Option<Config>, Error> {
    let target = targets.iter().find(|(path, _)| path == Path::new(LFS_CONFIG_FILE));
    let content = match target {
        Some((_, id)) => committed_config(repo, *id)?,
        None => match worktree_config(repo)? {
            Some(content) => Some(content),
            None => match repo.head().and_then(|head| head.peel_to_tree()) {
                Ok(tree) => match tree.get_name(LFS_CONFIG_FILE) {
                    Some(entry) => committed_config(repo, entry.id())?,
                    None => None,
                },
                Err(error) => {
                    tracing::debug!(%error, "no commit holds a Git LFS configuration");
                    None
                }
            },
        },
    };
    let Some(content) = content else { return Ok(None) };
    let mut config = Config::new().map_err(git_failure)?;
    let parsed = std::str::from_utf8(&content).map_err(failed).and_then(|text| {
        config.add_buffer_with_repo(text, ConfigLevel::App, None).map_err(git_failure)
    });
    match parsed {
        Ok(()) => Ok(Some(config)),
        Err(error) => {
            tracing::warn!(%error, "the tracked Git LFS configuration was not read");
            Ok(None)
        }
    }
}

fn committed_config(repo: &Repository, id: Oid) -> Result<Option<Vec<u8>>, Error> {
    let (size, _) = repo.odb().and_then(|odb| odb.read_header(id)).map_err(git_failure)?;
    if size > MAX_LFS_CONFIG_BYTES {
        tracing::warn!(size, "the tracked Git LFS configuration is too large");
        return Ok(None);
    }
    let object = repo.find_object(id, None).map_err(git_failure)?;
    Ok(object.as_blob().map(|blob| blob.content().to_vec()))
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
        Err(error) => {
            tracing::warn!(%error, "the Git LFS configuration was not read");
            return Ok(None);
        }
    };
    if !file.metadata().map_err(failed)?.is_file() {
        return Ok(None);
    }
    let mut content = Vec::new();
    file.take(MAX_LFS_CONFIG_BYTES as u64 + 1).read_to_end(&mut content).map_err(failed)?;
    if content.len() > MAX_LFS_CONFIG_BYTES {
        tracing::warn!("the Git LFS configuration is too large");
        return Ok(None);
    }
    Ok(Some(content))
}

pub(crate) struct Extension {
    pub(crate) name: String,
    pub(crate) clean: String,
    pub(crate) smudge: String,
    priority: i64,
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

fn extension(config: &Config, name: String) -> Result<Extension, Error> {
    let invalid = || failed(format_args!("'{name}' {INVALID_EXTENSION}"));
    let value = |key: &str| {
        let key = format!("{EXTENSION_PREFIX}{name}.{key}");
        optional_config(config.get_string(&key), OPERATION)
    };
    let command =
        |key: &str| value(key)?.filter(|command| !command.trim().is_empty()).ok_or_else(invalid);
    let (clean, smudge) = (command(EXTENSION_CLEAN)?, command(EXTENSION_SMUDGE)?);
    let priority = match value(EXTENSION_PRIORITY)? {
        Some(priority) => priority.trim().parse().map_err(|_| invalid())?,
        None => 0,
    };
    if name.is_empty() || name.contains(char::is_whitespace) {
        return Err(invalid());
    }
    Ok(Extension { name, clean, smudge, priority })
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
    left: BTreeMap<PathBuf, Error>,
}

impl LfsFetches {
    pub(crate) fn read_rules(
        &mut self,
        repo: &Repository,
        config: &Config,
        targets: &[(PathBuf, Oid)],
    ) -> Result<(), Error> {
        if self.rules.is_none() {
            self.rules = Some(FetchRules::read(repo, config, targets)?);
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
        objects: Vec<LfsObject>,
        is_cancelled: &dyn Fn() -> bool,
    ) {
        let fetched = free_space(repo).and_then(|free| {
            let admitted = self.admit(objects, free);
            let missing = copy_from_local_remotes(repo, config, admitted, is_cancelled)?;
            if missing.is_empty() || is_cancelled() {
                return Ok(Vec::new());
            }
            fetch_objects(&self.server(repo, config, environment)?, &missing, is_cancelled)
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
        let server = LfsServer::resolve(repo, path, config, tracked, environment)?;
        self.server = Some(Arc::clone(&server));
        Ok(server)
    }

    fn admit(&mut self, objects: Vec<LfsObject>, free: u64) -> Vec<LfsObject> {
        let mut available = free.saturating_sub(FREE_SPACE_RESERVE);
        let mut admitted = Vec::new();
        for object in objects {
            let refusal = if object.size() > MAX_FETCHED_BYTES {
                LfsDownloadRefusal::TooLarge
            } else {
                match available.checked_sub(object.size() * COPIES_PER_OBJECT) {
                    Some(remaining) => {
                        available = remaining;
                        admitted.push(object);
                        continue;
                    }
                    None => LfsDownloadRefusal::StoreFull,
                }
            };
            self.unavailable.insert(object.oid().to_owned(), refused(refusal));
        }
        admitted
    }

    pub(crate) fn leave(&mut self, path: &Path, reason: Error) {
        self.left.insert(path.to_path_buf(), reason);
    }

    pub(crate) fn report(self, repo: &Repository) {
        if self.left.is_empty() {
            return;
        }
        let files: Vec<_> =
            self.left.into_iter().map(|(path, reason)| LeftPointer { path, reason }).collect();
        match OBJECT_SOURCE.get() {
            Some(source) => source.left_as_pointers(repository_root(repo), files),
            None => tracing::warn!(files = files.len(), "Git LFS files stayed pointers"),
        }
    }
}

fn repository_root(repo: &Repository) -> &Path {
    match repo.workdir() {
        Some(root) => root,
        None => repo.path(),
    }
}

fn free_space(repo: &Repository) -> Result<u64, Error> {
    let root = lfs_storage_root(repo)?;
    let measured = if root.exists() { root.as_path() } else { repo.commondir() };
    let space = rustix::fs::statvfs(measured).map_err(failed)?;
    Ok(space.f_bavail.saturating_mul(space.f_frsize))
}

fn fetch_objects(
    server: &Arc<LfsServer>,
    missing: &[LfsObject],
    is_cancelled: &dyn Fn() -> bool,
) -> Result<FailedObjects, Error> {
    let source = OBJECT_SOURCE.get().ok_or_else(|| failed(NO_SOURCE))?;
    let stopped = AtomicBool::new(false);
    thread::scope(|scope| {
        let (running, ended) = mpsc::channel::<()>();
        let stopped = &stopped;
        let worker = scope.spawn(move || {
            let _running = running;
            source.fetch(server, missing, stopped)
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
) -> Result<Vec<LfsObject>, Error> {
    let mut addresses = configured_file_addresses(repo, config)?;
    for name in &repo.remotes().map_err(git_failure)? {
        let remote = repo.find_remote(name.map_err(git_failure)?).map_err(git_failure)?;
        addresses.push(fetch_url(&remote)?.to_owned());
    }
    for address in addresses {
        let source = match local_source(repo, &address) {
            Ok(Some(source)) => source,
            Ok(None) => continue,
            Err(error) => {
                tracing::debug!(%error, "a remote offers no local Git LFS objects");
                continue;
            }
        };
        let mut absent = Vec::new();
        for object in missing {
            if is_cancelled() {
                return Ok(Vec::new());
            }
            match stored_object(&source, &object)? {
                Some(content) => store_object(repo, &object, &content)?,
                None => absent.push(object),
            }
        }
        missing = absent;
    }
    Ok(missing)
}

fn local_source(repo: &Repository, address: &str) -> Result<Option<Repository>, Error> {
    match filesystem_remote_path(address, repo.workdir())? {
        Some(path) => Repository::open(path).map(Some).map_err(git_failure),
        None => Ok(None),
    }
}
