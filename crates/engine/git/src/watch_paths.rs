use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use git2::{ErrorCode, Index, Repository};
use shared_errors::Error;

use crate::change_token::{CONFIG_ENTRIES, REF_ENTRIES, WORKTREE_ENTRIES};
use crate::repository::{git_err, open_repository};
use crate::status::RULE_FILES;
use crate::worktrees::REMOVAL_STAGING_PREFIX;

const LOCK_SUFFIX: &str = ".lock";
const INDEX_LOCK_FILE_NAME: &str = "index.lock";
const INDEX_ENTRY: &str = "index";
const GIT_ENTRY: &str = ".git";
const JUJUTSU_LOCK_PATH: &str = ".jj/working_copy/working_copy.lock";
const JUJUTSU_OPERATIONS_PATH: &str = ".jj/repo/op_heads/heads";
const LISTED_WORKTREE_ENTRIES: [&str; 3] = ["HEAD", "gitdir", "locked"];
pub(crate) const WORKTREE_METADATA_DIRECTORY: &str = "worktrees";
const STATUS_REFRESH_FILE_NAME: &str = "gitvane-status-refresh";
const LEASE_FILE_PREFIX: &str = "gitvane-lease";
const LEASE_TEMP_PREFIX: &str = ".gitvane-lease-";
const BULK_GIT_STORES: [&str; 5] = ["objects", "logs", "lfs", "modules", "rr-cache"];
const INDEX_PATH_SEPARATOR: u8 = b'/';
const OPERATION: &str = "repository_watch_paths";

pub fn repository_watch_paths(repo_path: &str) -> Result<Vec<PathBuf>, Error> {
    let mut roots = BTreeSet::new();
    roots.insert(crate::repository_identity(repo_path)?);
    for worktree in crate::list_worktrees(repo_path)? {
        if worktree.prunable || worktree.unavailable_reason.is_some() {
            continue;
        }
        roots.insert(Path::new(&worktree.path).canonicalize().map_err(io_error)?);
    }
    Ok(roots.into_iter().collect())
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepositoryWatchImpact {
    pub repository: bool,
    pub every_checkout: bool,
    pub current: bool,
    pub checkouts: BTreeSet<PathBuf>,
    pub walk: bool,
    pub paths: BTreeSet<PathBuf>,
}

impl RepositoryWatchImpact {
    pub fn everything() -> Self {
        Self { repository: true, every_checkout: true, ..Self::default() }
    }

    pub fn is_none(&self) -> bool {
        !self.repository && self.checkouts.is_empty()
    }

    pub fn touches_checkout(&self) -> bool {
        self.repository || self.current
    }

    pub fn named_paths(&self) -> Option<&BTreeSet<PathBuf>> {
        let named = !self.repository && !self.walk && self.current && !self.paths.is_empty();
        named.then_some(&self.paths)
    }

    pub fn merge(&mut self, other: Self) {
        self.repository |= other.repository;
        self.every_checkout |= other.every_checkout;
        self.current |= other.current;
        self.walk |= other.walk;
        self.paths.extend(other.paths);
        self.checkouts.extend(other.checkouts);
    }
}

struct WatchedWorktree {
    root: PathBuf,
    git_dir: PathBuf,
    current: bool,
    repository: Repository,
}

impl WatchedWorktree {
    fn impact(&self, path: &Path) -> Result<RepositoryWatchImpact, Error> {
        let relative = path
            .strip_prefix(&self.root)
            .map_err(|_| invalid("watch event escaped its worktree"))?;
        if relative.as_os_str().is_empty() || relative == Path::new(GIT_ENTRY) {
            return Ok(RepositoryWatchImpact::everything());
        }
        if relative == Path::new(JUJUTSU_LOCK_PATH) {
            return Ok(RepositoryWatchImpact::default());
        }
        if relative.starts_with(JUJUTSU_OPERATIONS_PATH) {
            return Ok(RepositoryWatchImpact { repository: true, ..self.touched() });
        }
        match self.is_unignored_or_indexed(relative) {
            Ok(false) if self.is_live_rule_file(relative)? => {
                Ok(RepositoryWatchImpact { walk: true, ..self.touched() })
            }
            Ok(false) => Ok(RepositoryWatchImpact::default()),
            Ok(true) => {
                let mut impact = self.touched();
                if self.current {
                    impact.paths.insert(relative.to_path_buf());
                }
                Ok(impact)
            }
            Err(Error::Git { .. }) => Ok(RepositoryWatchImpact::everything()),
            Err(error) => Err(error),
        }
    }

    fn touched(&self) -> RepositoryWatchImpact {
        RepositoryWatchImpact {
            current: self.current,
            checkouts: BTreeSet::from([self.root.clone()]),
            ..RepositoryWatchImpact::default()
        }
    }

    fn is_live_rule_file(&self, relative: &Path) -> Result<bool, Error> {
        let file = relative.file_name().and_then(OsStr::to_str);
        if !file.is_some_and(|file| RULE_FILES.contains(&file)) {
            return Ok(false);
        }
        match relative.parent().filter(|parent| !parent.as_os_str().is_empty()) {
            Some(parent) => self
                .repository
                .status_should_ignore(parent)
                .map(|ignored| !ignored)
                .map_err(|error| git_err(OPERATION, error)),
            None => Ok(true),
        }
    }

    fn is_unignored_or_indexed(&self, relative: &Path) -> Result<bool, Error> {
        if !self
            .repository
            .status_should_ignore(relative)
            .map_err(|error| git_err(OPERATION, error))?
        {
            return Ok(true);
        }
        let mut index = self.repository.index().map_err(|error| git_err(OPERATION, error))?;
        if !crate::own_head::is_borrowed(&self.repository) {
            index.read(false).map_err(|error| git_err(OPERATION, error))?;
        }
        indexes_at_or_under(&index, relative)
    }
}

fn indexes_at_or_under(index: &Index, relative: &Path) -> Result<bool, Error> {
    let prefix = relative.as_os_str().as_encoded_bytes();
    let start = match index.find_prefix(prefix) {
        Ok(position) => position,
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(false),
        Err(error) => return Err(git_err(OPERATION, error)),
    };
    Ok((start..index.len())
        .map_while(|position| index.get(position))
        .take_while(|entry| entry.path.starts_with(prefix))
        .any(|entry| matches!(entry.path.get(prefix.len()), None | Some(&INDEX_PATH_SEPARATOR))))
}

pub struct RepositoryWatchRelevance {
    git_dirs: Vec<PathBuf>,
    worktrees: Vec<WatchedWorktree>,
    unknown_metadata_relevant: bool,
}

impl RepositoryWatchRelevance {
    pub fn with_unknown_metadata_relevant(mut self) -> Self {
        self.unknown_metadata_relevant = true;
        self
    }

    pub fn affects_repository(&self, paths: &[PathBuf]) -> Result<bool, Error> {
        self.impact(paths).map(|impact| !impact.is_none())
    }

    pub fn impact(&self, paths: &[PathBuf]) -> Result<RepositoryWatchImpact, Error> {
        if paths.is_empty() {
            return Ok(RepositoryWatchImpact::everything());
        }
        let mut impact = RepositoryWatchImpact::default();
        for path in paths {
            impact.merge(self.path_impact(path)?);
        }
        Ok(impact)
    }

    fn path_impact(&self, path: &Path) -> Result<RepositoryWatchImpact, Error> {
        let git_dir = self
            .git_dirs
            .iter()
            .filter(|directory| path.starts_with(directory))
            .max_by_key(|directory| directory.components().count());
        let worktree = self
            .worktrees
            .iter()
            .filter(|worktree| path.starts_with(&worktree.root))
            .max_by_key(|worktree| worktree.root.components().count());
        match (git_dir, worktree) {
            (Some(directory), Some(worktree))
                if worktree.root.components().count() > directory.components().count() =>
            {
                worktree.impact(path)
            }
            (Some(directory), _) => self.metadata_impact(directory, path),
            (None, Some(worktree)) => worktree.impact(path),
            (None, None) => Ok(RepositoryWatchImpact::everything()),
        }
    }

    fn metadata_impact(
        &self,
        directory: &Path,
        path: &Path,
    ) -> Result<RepositoryWatchImpact, Error> {
        let relative = path
            .strip_prefix(directory)
            .map_err(|_| invalid("watch event escaped its git directory"))?;
        let relevant = !is_read_artifact(relative)
            && (is_git_state_path(relative)
                || (self.unknown_metadata_relevant && !is_bulk_git_store(relative)));
        if !relevant {
            return Ok(RepositoryWatchImpact::default());
        }
        let owner = self.worktrees.iter().find(|worktree| worktree.git_dir == directory);
        if let (Some(worktree), Some(entry)) = (owner, entry_of(&WORKTREE_ENTRIES, relative)) {
            let repository = entry != INDEX_ENTRY
                && (worktree.current || LISTED_WORKTREE_ENTRIES.contains(&entry));
            return Ok(RepositoryWatchImpact { repository, walk: true, ..worktree.touched() });
        }
        if let Some(root) = owner.and_then(|main| unregistered_checkout(&main.repository, relative))
        {
            return Ok(RepositoryWatchImpact {
                checkouts: BTreeSet::from([root]),
                ..RepositoryWatchImpact::default()
            });
        }
        if entry_of(&REF_ENTRIES, relative).is_some() {
            return Ok(RepositoryWatchImpact {
                repository: true,
                ..RepositoryWatchImpact::default()
            });
        }
        Ok(RepositoryWatchImpact::everything())
    }
}

fn unregistered_checkout(repository: &Repository, relative: &Path) -> Option<PathBuf> {
    let registration = relative.parent()?;
    let staged = relative.file_name()? == INDEX_ENTRY
        && registration.parent()? == Path::new(WORKTREE_METADATA_DIRECTORY);
    if !staged {
        return None;
    }
    let worktree = repository.find_worktree(registration.file_name()?.to_str()?).ok()?;
    worktree.path().canonicalize().ok()
}

fn is_read_artifact(relative: &Path) -> bool {
    let metadata = if relative.starts_with(WORKTREE_METADATA_DIRECTORY) {
        let mut components = relative.components();
        if components.nth(1).is_none() {
            return false;
        }
        components.as_path()
    } else {
        relative
    };
    metadata.to_str().is_some_and(|name| {
        name == INDEX_LOCK_FILE_NAME
            || name == STATUS_REFRESH_FILE_NAME
            || name.starts_with(LEASE_FILE_PREFIX)
            || name.starts_with(LEASE_TEMP_PREFIX)
    })
}

fn is_bulk_git_store(relative: &Path) -> bool {
    let staged_removal = relative
        .components()
        .next()
        .and_then(|first| first.as_os_str().to_str())
        .is_some_and(|name| name.starts_with(REMOVAL_STAGING_PREFIX));
    staged_removal
        || BULK_GIT_STORES
            .iter()
            .any(|store| relative.starts_with(store) && relative != Path::new(store))
}

fn is_git_state_path(relative: &Path) -> bool {
    relative.as_os_str().is_empty()
        || [&WORKTREE_ENTRIES[..], &CONFIG_ENTRIES[..], &REF_ENTRIES[..]]
            .into_iter()
            .any(|entries| entry_of(entries, relative).is_some())
}

fn entry_of(entries: &[&'static str], relative: &Path) -> Option<&'static str> {
    entries.iter().copied().find(|entry| {
        relative.starts_with(entry) || relative == Path::new(&format!("{entry}{LOCK_SUFFIX}"))
    })
}

// A write to a gitignored file or a non-state git-dir file (e.g.
// the gate's streamed gate.raw.log) must not invalidate the repository.
pub fn repository_watch_relevance(repo_path: &str) -> Result<RepositoryWatchRelevance, Error> {
    let mut git_dirs = vec![crate::repository_identity(repo_path)?];
    let mut worktrees = Vec::new();
    for worktree in crate::list_worktrees(repo_path)? {
        if worktree.prunable || worktree.unavailable_reason.is_some() {
            continue;
        }
        let repository = open_repository(&worktree.path)?;
        let root = Path::new(&worktree.path).canonicalize().map_err(io_error)?;
        let git_dir = repository.path().canonicalize().map_err(io_error)?;
        git_dirs.push(git_dir.clone());
        worktrees.push(WatchedWorktree { root, git_dir, current: worktree.is_current, repository });
    }
    Ok(RepositoryWatchRelevance { git_dirs, worktrees, unknown_metadata_relevant: false })
}

// Canonical rebase recovery/sequencer roots for every registered
// main and non-prunable linked worktree, for the remote watcher's content_roots.
pub fn repository_recovery_watch_roots(repo_path: &str) -> Result<Vec<PathBuf>, Error> {
    let mut roots = BTreeSet::new();
    for worktree in crate::list_worktrees(repo_path)? {
        if worktree.prunable || worktree.unavailable_reason.is_some() {
            continue;
        }
        let repo = open_repository(&worktree.path)?;
        let (recovery, sequencer) = crate::rebase::rebase_recovery_metadata_roots(&repo)?;
        roots.insert(recovery);
        roots.insert(sequencer);
    }
    Ok(roots.into_iter().collect())
}

// Canonical recovery ref root under the common dir, for watchers.
pub fn repository_recovery_ref_watch_root(repo_path: &str) -> Result<PathBuf, Error> {
    let common = crate::repository_identity(repo_path)?;
    Ok(common.join(crate::rebase::RECOVERY_REF_PREFIX))
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_string() }
}
fn io_error(error: std::io::Error) -> Error {
    Error::Git { operation: OPERATION, detail: error.to_string() }
}
