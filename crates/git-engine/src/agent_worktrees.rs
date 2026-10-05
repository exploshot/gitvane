use std::fs::{self, File};
use std::io::ErrorKind;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use git2::Repository;
use shared_errors::{AgentRunError, Error};
use shared_types::{AgentRunId, WorktreeId};

use crate::repository::{open_repository, open_repository_directory, repository_identity};
use crate::status::worktree_ignored_path_count;
use crate::worktrees::{add_detached_agent_worktree, get_worktree_state, remove_worktree};

const WORKTREE_NAME_PREFIX: &str = "gitvane-agent-";
const ADMIN_WORKTREES_DIRECTORY: &str = "worktrees";
const ADMIN_MARKER_FILE: &str = "gitvane-agent-run";
const MARKER_VERSION: &str = "1";
const MAX_MARKER_BYTES: usize = 8192;
const ID_HEX_BYTES: usize = 32;
const MAX_REPOSITORY_ID_BYTES: usize = 4096;
const MAX_REPOSITORY_PATH_BYTES: usize = 4096;
const MAX_ROOT_PATH_BYTES: usize = 4096;
const CLEAN_REMOVAL_FORCE: u8 = 0;
const VALIDATE_OPERATION: &str = "validate_agent_worktree_root";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentWorktreeIdentity {
    pub repository_id: String,
    pub worktree_id: WorktreeId,
    pub canonical_path: PathBuf,
    pub admin_identity: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentWorktreeInspection {
    pub identity_matches: bool,
    pub dirty: bool,
    pub locked: bool,
}

pub fn create_agent_worktree(
    repo_path: &str,
    lease_worktree_path: &Path,
    run_id: AgentRunId,
    worktree_id: WorktreeId,
) -> Result<AgentWorktreeIdentity, Error> {
    create_agent_worktree_inner(repo_path, lease_worktree_path, run_id, worktree_id, || {})
}

#[cfg(feature = "test-support")]
pub fn create_agent_worktree_with_hook(
    repo_path: &str,
    lease_worktree_path: &Path,
    run_id: AgentRunId,
    worktree_id: WorktreeId,
    before_mutation: impl FnOnce(),
) -> Result<AgentWorktreeIdentity, Error> {
    create_agent_worktree_inner(
        repo_path,
        lease_worktree_path,
        run_id,
        worktree_id,
        before_mutation,
    )
}

fn create_agent_worktree_inner(
    repo_path: &str,
    lease_worktree_path: &Path,
    run_id: AgentRunId,
    worktree_id: WorktreeId,
    before_mutation: impl FnOnce(),
) -> Result<AgentWorktreeIdentity, Error> {
    validate_repo_path(repo_path)?;
    let repo = open_repository(repo_path)?;
    let root = RootPin::open(&repo, lease_worktree_path, run_id)?;
    let name = worktree_name(run_id, worktree_id);
    let path = root.path.join(run_id.to_hex());
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_symlink() => return Err(invalid_request()),
        Ok(_) => {
            let existing = identify_agent_worktree(repo_path, lease_worktree_path, run_id)?;
            if existing.worktree_id == worktree_id {
                return Ok(existing);
            }
            return Err(changed(run_id));
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(changed(run_id)),
    }
    let path_text = path.to_str().ok_or_else(invalid_request)?;
    let repository_id = repository_id(repo_path)?;
    let identity = AgentWorktreeIdentity {
        repository_id,
        worktree_id,
        canonical_path: path.clone(),
        admin_identity: name.clone(),
    };
    let marker = marker_bytes(&identity, run_id)?;
    before_mutation();
    root.check(run_id)?;
    add_detached_agent_worktree(repo_path, &name, path_text)?;
    root.check(run_id)?;
    write_marker(&repo, &identity, run_id, &marker)?;
    inspect_agent_worktree(repo_path, lease_worktree_path, &identity)?;
    Ok(identity)
}

pub fn identify_agent_worktree(
    repo_path: &str,
    lease_worktree_path: &Path,
    run_id: AgentRunId,
) -> Result<AgentWorktreeIdentity, Error> {
    validate_repo_path(repo_path)?;
    let repo = open_repository(repo_path)?;
    let root = RootPin::open(&repo, lease_worktree_path, run_id)?;
    let prefix = format!("{WORKTREE_NAME_PREFIX}{run_id}-");
    let names = repo.worktrees().map_err(|_| changed(run_id))?;
    let mut found = None;
    for name in names.iter() {
        let name = name.map_err(|_| changed(run_id))?.ok_or_else(|| changed(run_id))?;
        let Some(worktree_hex) = name.strip_prefix(&prefix) else {
            continue;
        };
        let worktree_id =
            WorktreeId::try_from(worktree_hex.to_owned()).map_err(|_| changed(run_id))?;
        if found.is_some() {
            return Err(changed(run_id));
        }
        found = Some(AgentWorktreeIdentity {
            repository_id: repository_id(repo_path)?,
            worktree_id,
            canonical_path: root.path.join(run_id.to_hex()),
            admin_identity: name.to_owned(),
        });
    }
    let identity = found.ok_or_else(|| changed(run_id))?;
    root.check(run_id)?;
    inspect_agent_worktree(repo_path, lease_worktree_path, &identity)?;
    Ok(identity)
}

pub fn inspect_agent_worktree(
    repo_path: &str,
    lease_worktree_path: &Path,
    identity: &AgentWorktreeIdentity,
) -> Result<AgentWorktreeInspection, Error> {
    validate_repo_path(repo_path)?;
    let run_id = identity_run_id(identity)?;
    let repo = open_repository(repo_path)?;
    let root = RootPin::open(&repo, lease_worktree_path, run_id)?;
    let path = root.path.join(run_id.to_hex());
    if identity.canonical_path != path
        || identity.admin_identity != worktree_name(run_id, identity.worktree_id)
        || identity.repository_id != repository_id(repo_path)?
    {
        return Err(changed(run_id));
    }
    let checkout =
        repo.workdir().ok_or_else(invalid_request)?.canonicalize().map_err(|_| changed(run_id))?;
    if checkout == path {
        return Err(invalid_request());
    }
    let metadata = fs::symlink_metadata(&path).map_err(|_| changed(run_id))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(changed(run_id));
    }
    let canonical = path.canonicalize().map_err(|_| changed(run_id))?;
    if canonical != path {
        return Err(changed(run_id));
    }
    let worktree = repo.find_worktree(&identity.admin_identity).map_err(|_| changed(run_id))?;
    if worktree.path() != path {
        return Err(changed(run_id));
    }
    read_marker(&repo, identity, run_id)?;
    let path_text = path.to_str().ok_or_else(invalid_request)?;
    let state = get_worktree_state(repo_path, path_text).map_err(|_| changed(run_id))?;
    if state.worktree.prunable || state.worktree.unavailable_reason.is_some() {
        return Err(changed(run_id));
    }
    let linked = open_repository(path_text).map_err(|_| changed(run_id))?;
    let expected_admin = repo
        .commondir()
        .canonicalize()
        .map_err(|_| changed(run_id))?
        .join(ADMIN_WORKTREES_DIRECTORY)
        .join(&identity.admin_identity);
    if linked.path().canonicalize().map_err(|_| changed(run_id))? != expected_admin {
        return Err(changed(run_id));
    }
    if linked.commondir().canonicalize().map_err(|_| changed(run_id))?
        != repo.commondir().canonicalize().map_err(|_| changed(run_id))?
    {
        return Err(changed(run_id));
    }
    let ignored = worktree_ignored_path_count(&linked).map_err(|_| changed(run_id))?;
    let dirty = !state.status.entries.is_empty() || ignored > 0;
    root.check(run_id)?;
    Ok(AgentWorktreeInspection { identity_matches: true, dirty, locked: state.worktree.locked })
}

pub fn remove_clean_agent_worktree(
    repo_path: &str,
    lease_worktree_path: &Path,
    identity: &AgentWorktreeIdentity,
) -> Result<(), Error> {
    remove_clean_agent_worktree_inner(repo_path, lease_worktree_path, identity, || {})
}

#[cfg(feature = "test-support")]
pub fn remove_clean_agent_worktree_with_hook(
    repo_path: &str,
    lease_worktree_path: &Path,
    identity: &AgentWorktreeIdentity,
    before_mutation: impl FnOnce(),
) -> Result<(), Error> {
    remove_clean_agent_worktree_inner(repo_path, lease_worktree_path, identity, before_mutation)
}

fn remove_clean_agent_worktree_inner(
    repo_path: &str,
    lease_worktree_path: &Path,
    identity: &AgentWorktreeIdentity,
    before_mutation: impl FnOnce(),
) -> Result<(), Error> {
    let run_id = identity_run_id(identity)?;
    let repo = open_repository(repo_path)?;
    let root = RootPin::open(&repo, lease_worktree_path, run_id)?;
    let inspection = inspect_agent_worktree(repo_path, lease_worktree_path, identity)?;
    let path_text = identity.canonical_path.to_str().ok_or_else(invalid_request)?;
    if inspection.locked {
        return Err(Error::WorktreeRemoveLocked { worktree_path: path_text.to_owned() });
    }
    if inspection.dirty {
        return Err(Error::WorktreeRemoveDirty { worktree_path: path_text.to_owned() });
    }
    before_mutation();
    root.check(run_id)?;
    let result = remove_worktree(repo_path, path_text, CLEAN_REMOVAL_FORCE);
    root.check(run_id)?;
    result.map_err(|error| match error {
        Error::WorktreeRemoveDirty { .. }
        | Error::WorktreeRemoveIgnored { .. }
        | Error::WorktreeRemoveLocked { .. }
        | Error::WorktreeStagedDeletionFailed { .. }
        | Error::WorktreeRemovalPartiallySucceeded { .. }
        | Error::WorktreeRollbackFailed { .. } => error,
        _ => changed(run_id),
    })?;
    Ok(())
}

struct RootPin {
    path: PathBuf,
    #[cfg(unix)]
    handle: File,
}

impl RootPin {
    fn open(repo: &Repository, lease_path: &Path, run_id: AgentRunId) -> Result<Self, Error> {
        if lease_path.file_name().and_then(|name| name.to_str()) != Some(run_id.to_hex().as_str()) {
            return Err(changed(run_id));
        }
        let root = lease_path.parent().ok_or_else(invalid_request)?;
        #[cfg(unix)]
        {
            use rustix::fs::{Mode, OFlags, open};

            let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let handle =
                File::from(open(root, flags, Mode::empty()).map_err(|_| invalid_request())?);
            let path = validated_root(repo, root, run_id)?;
            let pin = Self { path, handle };
            pin.check(run_id)?;
            Ok(pin)
        }
        #[cfg(not(unix))]
        {
            let _ = (repo, root);
            Err(changed(run_id))
        }
    }

    fn check(&self, run_id: AgentRunId) -> Result<(), Error> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;

            let held = self.handle.metadata().map_err(|_| changed(run_id))?;
            let current = fs::symlink_metadata(&self.path).map_err(|_| changed(run_id))?;
            if !current.is_dir()
                || current.file_type().is_symlink()
                || held.dev() != current.dev()
                || held.ino() != current.ino()
            {
                return Err(changed(run_id));
            }
            Ok(())
        }
        #[cfg(not(unix))]
        {
            Err(changed(run_id))
        }
    }
}

fn validated_root(repo: &Repository, root: &Path, run_id: AgentRunId) -> Result<PathBuf, Error> {
    let root_text = root.to_str().ok_or_else(invalid_request)?;
    if !root.is_absolute()
        || root_text.len() > MAX_ROOT_PATH_BYTES
        || root_text.chars().any(char::is_control)
        || root_text.split('/').any(|component| matches!(component, "." | ".."))
    {
        return Err(invalid_request());
    }
    let metadata = fs::symlink_metadata(root).map_err(|_| invalid_request())?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(invalid_request());
    }
    let canonical = root.canonicalize().map_err(|_| invalid_request())?;
    let checkout = repo
        .workdir()
        .ok_or_else(invalid_request)?
        .canonicalize()
        .map_err(|_| invalid_request())?;
    let common = repo.commondir().canonicalize().map_err(|_| invalid_request())?;
    let main = open_repository_directory(&common, VALIDATE_OPERATION)?;
    if let Some(main_workdir) = main.workdir() {
        let main_checkout = main_workdir.canonicalize().map_err(|_| invalid_request())?;
        if canonical.starts_with(&main_checkout) || main_checkout.starts_with(&canonical) {
            return Err(invalid_request());
        }
    }
    if canonical.starts_with(&checkout)
        || checkout.starts_with(&canonical)
        || canonical.starts_with(&common)
        || common.starts_with(&canonical)
    {
        return Err(invalid_request());
    }
    let names = repo.worktrees().map_err(|_| changed(run_id))?;
    for name in names.iter() {
        let name = name.map_err(|_| changed(run_id))?.ok_or_else(|| changed(run_id))?;
        let worktree = repo.find_worktree(name).map_err(|_| changed(run_id))?;
        match worktree.path().canonicalize() {
            Ok(linked) if canonical.starts_with(&linked) => return Err(invalid_request()),
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => return Err(changed(run_id)),
        }
    }
    Ok(canonical)
}

fn validate_repo_path(repo_path: &str) -> Result<(), Error> {
    let path = Path::new(repo_path);
    if repo_path.is_empty()
        || repo_path.len() > MAX_REPOSITORY_PATH_BYTES
        || repo_path.chars().any(char::is_control)
        || !path.is_absolute()
        || repo_path.split('/').any(|component| matches!(component, "." | ".."))
    {
        return Err(invalid_request());
    }
    Ok(())
}

fn repository_id(repo_path: &str) -> Result<String, Error> {
    let value =
        repository_identity(repo_path)?.to_str().map(str::to_owned).ok_or_else(invalid_request)?;
    if value.trim().is_empty()
        || value.len() > MAX_REPOSITORY_ID_BYTES
        || value.chars().any(char::is_control)
    {
        return Err(invalid_request());
    }
    Ok(value)
}

fn worktree_name(run_id: AgentRunId, worktree_id: WorktreeId) -> String {
    format!("{WORKTREE_NAME_PREFIX}{run_id}-{worktree_id}")
}

fn identity_run_id(identity: &AgentWorktreeIdentity) -> Result<AgentRunId, Error> {
    if identity.admin_identity.len() != WORKTREE_NAME_PREFIX.len() + ID_HEX_BYTES * 2 + 1 {
        return Err(invalid_request());
    }
    let suffix =
        identity.admin_identity.strip_prefix(WORKTREE_NAME_PREFIX).ok_or_else(invalid_request)?;
    let (run_hex, worktree_hex) = suffix.split_once('-').ok_or_else(invalid_request)?;
    let run_id = AgentRunId::try_from(run_hex.to_owned())?;
    let worktree_id = WorktreeId::try_from(worktree_hex.to_owned())?;
    if worktree_id != identity.worktree_id {
        return Err(changed(run_id));
    }
    Ok(run_id)
}

fn marker_bytes(identity: &AgentWorktreeIdentity, run_id: AgentRunId) -> Result<Vec<u8>, Error> {
    let marker = format!(
        "{MARKER_VERSION}\n{}\n{}\n{}\n",
        run_id, identity.worktree_id, identity.repository_id
    );
    if marker.len() > MAX_MARKER_BYTES {
        return Err(invalid_request());
    }
    Ok(marker.into_bytes())
}

fn write_marker(
    repo: &Repository,
    identity: &AgentWorktreeIdentity,
    run_id: AgentRunId,
    marker: &[u8],
) -> Result<(), Error> {
    let mut file = open_marker(repo, identity, run_id, true)?;
    file.write_all(marker).map_err(|_| changed(run_id))?;
    file.sync_all().map_err(|_| changed(run_id))
}

fn read_marker(
    repo: &Repository,
    identity: &AgentWorktreeIdentity,
    run_id: AgentRunId,
) -> Result<(), Error> {
    let file = open_marker(repo, identity, run_id, false)?;
    let metadata = file.metadata().map_err(|_| changed(run_id))?;
    if !metadata.is_file() || metadata.len() > MAX_MARKER_BYTES as u64 {
        return Err(changed(run_id));
    }
    let mut bytes = Vec::new();
    file.take((MAX_MARKER_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| changed(run_id))?;
    if bytes != marker_bytes(identity, run_id)? {
        return Err(changed(run_id));
    }
    Ok(())
}

#[cfg(unix)]
fn open_marker(
    repo: &Repository,
    identity: &AgentWorktreeIdentity,
    run_id: AgentRunId,
    create: bool,
) -> Result<File, Error> {
    use rustix::fs::{Mode, OFlags, open, openat};

    let directory_flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let common_path = repo.commondir().canonicalize().map_err(|_| changed(run_id))?;
    let common = open(&common_path, directory_flags, Mode::empty()).map_err(|_| changed(run_id))?;
    let worktrees = openat(&common, ADMIN_WORKTREES_DIRECTORY, directory_flags, Mode::empty())
        .map_err(|_| changed(run_id))?;
    let admin = openat(&worktrees, &identity.admin_identity, directory_flags, Mode::empty())
        .map_err(|_| changed(run_id))?;
    let file_flags = if create {
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC
    } else {
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC
    };
    let descriptor = openat(&admin, ADMIN_MARKER_FILE, file_flags, Mode::RUSR | Mode::WUSR)
        .map_err(|_| changed(run_id))?;
    Ok(File::from(descriptor))
}

#[cfg(not(unix))]
fn open_marker(
    _repo: &Repository,
    _identity: &AgentWorktreeIdentity,
    run_id: AgentRunId,
    _create: bool,
) -> Result<File, Error> {
    Err(changed(run_id))
}

fn invalid_request() -> Error {
    Error::AgentRun { reason: AgentRunError::InvalidRequest }
}

fn changed(run_id: AgentRunId) -> Error {
    Error::AgentRun { reason: AgentRunError::WorktreeChanged { run_id: run_id.to_hex() } }
}
