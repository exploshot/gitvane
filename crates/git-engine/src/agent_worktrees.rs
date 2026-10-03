use std::fs::{self, OpenOptions};
use std::io::ErrorKind;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use git2::Repository;
use shared_errors::{AgentRunError, Error};
use shared_types::{AgentRunId, WorktreeDisposition, WorktreeId};

use crate::repository::{open_repository, open_repository_directory, repository_identity};
use crate::status::worktree_ignored_path_count;
use crate::worktrees::{add_detached_agent_worktree, get_worktree_state, remove_worktree};

const WORKTREE_NAME_PREFIX: &str = "gitvane-agent-";
const ADMIN_WORKTREES_DIRECTORY: &str = "worktrees";
const ADMIN_MARKER_FILE: &str = "gitvane-agent-run";
const MARKER_VERSION: &str = "1";
const MAX_MARKER_BYTES: usize = 8192;
const CLEAN_REMOVAL_FORCE: u8 = 0;
const VALIDATE_OPERATION: &str = "validate_agent_worktree_root";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentWorktreeIdentity {
    pub repository_id: String,
    pub run_id: AgentRunId,
    pub worktree_id: WorktreeId,
    pub canonical_path: PathBuf,
    pub admin_identity: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentWorktreeInspection {
    pub identity_matches: bool,
    pub dirty: bool,
    pub locked: bool,
    pub disposition: WorktreeDisposition,
}

pub fn create_agent_worktree(
    repo_path: &str,
    leased_root: &Path,
    run_id: AgentRunId,
    worktree_id: WorktreeId,
) -> Result<AgentWorktreeIdentity, Error> {
    let repo = open_repository(repo_path)?;
    let root = validated_root(&repo, leased_root)?;
    let name = worktree_name(run_id, worktree_id);
    let path = root.join(run_id.to_hex());
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_symlink() => return Err(invalid_request()),
        Ok(_) => return Err(changed(run_id)),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(changed(run_id)),
    }
    let path_text = path.to_str().ok_or_else(invalid_request)?;
    let repository_id = repository_id(repo_path)?;
    let identity = AgentWorktreeIdentity {
        repository_id,
        run_id,
        worktree_id,
        canonical_path: path.clone(),
        admin_identity: name.clone(),
    };
    let marker = marker_bytes(&identity)?;
    add_detached_agent_worktree(repo_path, &name, path_text)?;
    let result = write_marker(&repo, &identity, &marker)
        .and_then(|()| inspect_agent_worktree(repo_path, leased_root, &identity).map(|_| ()));
    if let Err(original) = result {
        if !safe_target_for_rollback(&path, run_id)? {
            return Err(original);
        }
        return match remove_worktree(repo_path, path_text, CLEAN_REMOVAL_FORCE) {
            Ok(_) => Err(original),
            Err(rollback) => Err(Error::WorktreeRollbackFailed {
                original: Box::new(original),
                rollback_detail: rollback.to_string(),
            }),
        };
    }
    Ok(identity)
}

fn safe_target_for_rollback(path: &Path, run_id: AgentRunId) -> Result<bool, Error> {
    let metadata = fs::symlink_metadata(path).map_err(|_| changed(run_id))?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Ok(false);
    }
    let canonical = path.canonicalize().map_err(|_| changed(run_id))?;
    Ok(canonical == path)
}

pub fn identify_agent_worktree(
    repo_path: &str,
    leased_root: &Path,
    run_id: AgentRunId,
) -> Result<AgentWorktreeIdentity, Error> {
    let repo = open_repository(repo_path)?;
    let root = validated_root(&repo, leased_root)?;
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
            run_id,
            worktree_id,
            canonical_path: root.join(run_id.to_hex()),
            admin_identity: name.to_owned(),
        });
    }
    let identity = found.ok_or_else(|| changed(run_id))?;
    inspect_agent_worktree(repo_path, leased_root, &identity)?;
    Ok(identity)
}

pub fn inspect_agent_worktree(
    repo_path: &str,
    leased_root: &Path,
    identity: &AgentWorktreeIdentity,
) -> Result<AgentWorktreeInspection, Error> {
    let repo = open_repository(repo_path)?;
    let root = validated_root(&repo, leased_root)?;
    let path = root.join(identity.run_id.to_hex());
    if identity.canonical_path != path
        || identity.admin_identity != worktree_name(identity.run_id, identity.worktree_id)
        || identity.repository_id != repository_id(repo_path)?
    {
        return Err(changed(identity.run_id));
    }
    let checkout = repo
        .workdir()
        .ok_or_else(invalid_request)?
        .canonicalize()
        .map_err(|_| changed(identity.run_id))?;
    if checkout == path {
        return Err(invalid_request());
    }
    let metadata = fs::symlink_metadata(&path).map_err(|_| changed(identity.run_id))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(changed(identity.run_id));
    }
    let canonical = path.canonicalize().map_err(|_| changed(identity.run_id))?;
    if canonical != path {
        return Err(changed(identity.run_id));
    }
    let worktree =
        repo.find_worktree(&identity.admin_identity).map_err(|_| changed(identity.run_id))?;
    if worktree.path() != path {
        return Err(changed(identity.run_id));
    }
    read_marker(&repo, identity)?;
    let path_text = path.to_str().ok_or_else(invalid_request)?;
    let state = get_worktree_state(repo_path, path_text).map_err(|_| changed(identity.run_id))?;
    if state.worktree.prunable || state.worktree.unavailable_reason.is_some() {
        return Err(changed(identity.run_id));
    }
    let linked = open_repository(path_text).map_err(|_| changed(identity.run_id))?;
    let expected_admin = repo
        .commondir()
        .canonicalize()
        .map_err(|_| changed(identity.run_id))?
        .join(ADMIN_WORKTREES_DIRECTORY)
        .join(&identity.admin_identity);
    if linked.path().canonicalize().map_err(|_| changed(identity.run_id))? != expected_admin {
        return Err(changed(identity.run_id));
    }
    if linked.commondir().canonicalize().map_err(|_| changed(identity.run_id))?
        != repo.commondir().canonicalize().map_err(|_| changed(identity.run_id))?
    {
        return Err(changed(identity.run_id));
    }
    let ignored = worktree_ignored_path_count(&linked).map_err(|_| changed(identity.run_id))?;
    let dirty = !state.status.entries.is_empty() || ignored > 0;
    let disposition = if state.worktree.locked {
        WorktreeDisposition::RetainedUnknown
    } else if dirty {
        WorktreeDisposition::RetainedDirty
    } else {
        WorktreeDisposition::CleanRemovable
    };
    Ok(AgentWorktreeInspection {
        identity_matches: true,
        dirty,
        locked: state.worktree.locked,
        disposition,
    })
}

pub fn remove_clean_agent_worktree(
    repo_path: &str,
    leased_root: &Path,
    identity: &AgentWorktreeIdentity,
) -> Result<(), Error> {
    let inspection = inspect_agent_worktree(repo_path, leased_root, identity)?;
    let path_text = identity.canonical_path.to_str().ok_or_else(invalid_request)?;
    if inspection.locked {
        return Err(Error::WorktreeRemoveLocked { worktree_path: path_text.to_owned() });
    }
    if inspection.dirty {
        return Err(Error::WorktreeRemoveDirty { worktree_path: path_text.to_owned() });
    }
    remove_worktree(repo_path, path_text, CLEAN_REMOVAL_FORCE)?;
    Ok(())
}

fn validated_root(repo: &Repository, root: &Path) -> Result<PathBuf, Error> {
    if !root.is_absolute()
        || root
            .components()
            .any(|component| matches!(component, Component::ParentDir | Component::CurDir))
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
    Ok(canonical)
}

fn repository_id(repo_path: &str) -> Result<String, Error> {
    repository_identity(repo_path)?.to_str().map(str::to_owned).ok_or_else(invalid_request)
}

fn worktree_name(run_id: AgentRunId, worktree_id: WorktreeId) -> String {
    format!("{WORKTREE_NAME_PREFIX}{run_id}-{worktree_id}")
}

fn marker_bytes(identity: &AgentWorktreeIdentity) -> Result<Vec<u8>, Error> {
    let marker = format!(
        "{MARKER_VERSION}\n{}\n{}\n{}\n",
        identity.run_id, identity.worktree_id, identity.repository_id
    );
    if marker.len() > MAX_MARKER_BYTES {
        return Err(invalid_request());
    }
    Ok(marker.into_bytes())
}

fn marker_path(repo: &Repository, identity: &AgentWorktreeIdentity) -> PathBuf {
    repo.commondir()
        .join(ADMIN_WORKTREES_DIRECTORY)
        .join(&identity.admin_identity)
        .join(ADMIN_MARKER_FILE)
}

fn write_marker(
    repo: &Repository,
    identity: &AgentWorktreeIdentity,
    marker: &[u8],
) -> Result<(), Error> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(marker_path(repo, identity))
        .map_err(|_| changed(identity.run_id))?;
    file.write_all(marker).map_err(|_| changed(identity.run_id))?;
    file.sync_all().map_err(|_| changed(identity.run_id))
}

fn read_marker(repo: &Repository, identity: &AgentWorktreeIdentity) -> Result<(), Error> {
    let path = marker_path(repo, identity);
    let admin = path.parent().ok_or_else(invalid_request)?;
    let admin_metadata = fs::symlink_metadata(admin).map_err(|_| changed(identity.run_id))?;
    if admin_metadata.file_type().is_symlink() || !admin_metadata.is_dir() {
        return Err(changed(identity.run_id));
    }
    let expected_admin = repo
        .commondir()
        .canonicalize()
        .map_err(|_| changed(identity.run_id))?
        .join(ADMIN_WORKTREES_DIRECTORY)
        .join(&identity.admin_identity);
    if admin.canonicalize().map_err(|_| changed(identity.run_id))? != expected_admin {
        return Err(changed(identity.run_id));
    }
    let metadata = fs::symlink_metadata(&path).map_err(|_| changed(identity.run_id))?;
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || metadata.len() > MAX_MARKER_BYTES as u64
    {
        return Err(changed(identity.run_id));
    }
    let mut bytes = Vec::new();
    let file = OpenOptions::new().read(true).open(&path).map_err(|_| changed(identity.run_id))?;
    file.take((MAX_MARKER_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| changed(identity.run_id))?;
    if bytes != marker_bytes(identity)? {
        return Err(changed(identity.run_id));
    }
    Ok(())
}

fn invalid_request() -> Error {
    Error::AgentRun { reason: AgentRunError::InvalidRequest }
}

fn changed(run_id: AgentRunId) -> Error {
    Error::AgentRun { reason: AgentRunError::WorktreeChanged { run_id: run_id.to_hex() } }
}
