use crate::agent_changes::is_internal;
use crate::agent_snapshot::{
    AGENT_AUTHOR_EMAIL, AGENT_AUTHOR_NAME, MICROVM_WORKTREE_GIT_DIRECTORY,
};
use crate::checkout_filters::require_unfiltered_checkout;
use rustix::fs::{AtFlags, Dir, Mode, OFlags, fstat, open, openat, statat};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};

use git2::{
    AttrCheckFlags, AttrValue, Delta, ErrorCode, FileMode, IndexAddOption, Repository,
    RepositoryState, Signature, build::CheckoutBuilder,
};
use serde::{Deserialize, Serialize};
use shared_errors::{AgentRunError, Error, InvalidRequestSite, StagedDeletionCause};
use shared_types::{AgentRunId, WorktreeId};

use crate::repository::git_err;
use crate::repository::{
    open_admitted_linked_worktree, open_admitted_linked_worktree_for_write, open_repository,
    open_repository_worktree, repository_identity,
};
use crate::staged_admin_removal::admin_modules_present;
use crate::status::worktree_ignored_path_count;
use crate::worktrees::{
    REMOVAL_STAGING_DIRECTORY, add_detached_agent_worktree, prune_agent_worktree_registration,
    remove_named_worktree, with_rollback, worktree_removal_status, worktree_state,
    worktree_state_without_status,
};

const WORKTREE_NAME_PREFIX: &str = "gitvane-agent-";
pub const AGENT_WORKTREE_DIRECTORY: &str = "gitvane-agent-worktrees";
pub(crate) const AGENT_CHECKOUT_DIRECTORY: &str = "checkout";
const ADMIN_WORKTREES_DIRECTORY: &str = "worktrees";
pub(crate) const ADMIN_MARKER_FILE: &str = "gitvane-agent-run";
const ADMIN_GITDIR_FILE: &str = "gitdir";
const WORKTREE_GIT_FILE: &str = ".git";
const GITDIR_PREFIX: &str = "gitdir: ";
const MARKER_VERSION: &str = "1";
const MAX_MARKER_BYTES: usize = 8192;
const MAX_BACKLINK_BYTES: u64 = 4096;
const ID_HEX_BYTES: usize = 32;
const MAX_REPOSITORY_ID_BYTES: usize = 4096;
const MAX_REPOSITORY_PATH_BYTES: usize = 4096;
const MAX_ROOT_PATH_BYTES: usize = 4096;
const WRITE_MARKER_STEP: &str = "write run marker";
const READ_MARKER_STEP: &str = "read run marker";
const REMOVE_CHECKOUT_STEP: &str = "remove run checkout";
const INSPECT_RECOVERY_STEP: &str = "inspect recovery data";
const CLEAN_REMOVAL_FORCE: u8 = 0;
#[cfg(unix)]
const MAX_ROLLBACK_DIRECTORY_DEPTH: usize = 128;
const VALIDATE_OPERATION: &str = "validate_agent_worktree_root";
const FILTER_OPERATION: &str = "inspect_agent_worktree_filters";
const COMMIT_CHANGES_OPERATION: &str = "commit_agent_worktree_changes";
const EVERY_PATH: [&str; 1] = ["*"];
const NESTED_GIT_ENTRY: &str = ".git";
const FILTER_ATTRIBUTE: &str = "filter";
const FILTER_SMUDGE: &str = "smudge";
const FILTER_PROCESS: &str = "process";
const FILTER_CONFIG_PREFIX: &str = "filter";
const FILTER_DRIVER_NOT_UTF8: &str = "filter driver is not UTF-8";
const REGULAR_FILE_MODE: u32 = 0o100000;
const FILE_TYPE_MASK: u32 = 0o170000;
#[cfg(unix)]
const ROOT_NOT_DIRECTORY: &str = "not a real directory";
#[cfg(unix)]
const ROOT_WRONG_OWNER: &str = "not owned by the effective user";
#[cfg(unix)]
const ROOT_WRITABLE_BY_OTHERS: &str = "writable by group or others";
const ROOT_CHANGED: &str = "directory identity changed";
const IDENTITY_PATH_MISMATCH: &str = "identity path does not match run directory";
const BUILDER_CHECKOUT_DIRECTORY: &str = "checkout";
const BUILDER_AUTHOR_NAME: &str = "GitVane";
const BUILDER_AUTHOR_EMAIL: &str = "gitvane@localhost";
const BUILDER_INITIAL_COMMIT: &str = "Initialize private builder";
#[cfg(unix)]
const OTHER_WRITE_BITS: u32 = 0o022;
pub const GUEST_SETUP_MERGE_STAGE_PREFIX: &str = ".gitvane-agent-merge-";
pub const GUEST_SETUP_MERGE_BUILDING: &str = "building";
pub const GUEST_SETUP_MERGE_NEXT: &str = "next";
pub const GUEST_SETUP_MERGE_OLD: &str = "old";
pub const GUEST_SETUP_MERGE_INSTALL: &str = "install";
pub const GUEST_SETUP_MERGE_DELETE: &str = "delete";
pub const GUEST_SETUP_MERGE_READY: &str = "ready";
pub const GUEST_SETUP_MERGE_SETTLED: &str = "settled";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentWorktreeIdentity {
    pub repository_id: String,
    pub worktree_id: WorktreeId,
    pub canonical_path: PathBuf,
    pub admin_identity: String,
}

pub fn recover_agent_worktree_microvm_gitdir(
    persisted_identity: &str,
    run_id: AgentRunId,
    started: bool,
) -> Result<(), Error> {
    if !persisted_identity.starts_with('{') {
        let prefix = format!("{WORKTREE_NAME_PREFIX}{run_id}-");
        let suffix = persisted_identity.strip_prefix(&prefix).ok_or_else(|| changed(run_id))?;
        let worktree_id = WorktreeId::try_from(suffix.to_owned()).map_err(|_| changed(run_id))?;
        if worktree_name(run_id, worktree_id) != persisted_identity {
            return Err(changed(run_id));
        }
        return Ok(());
    }
    let identity: AgentWorktreeIdentity =
        serde_json::from_str(persisted_identity).map_err(|_| changed(run_id))?;
    if identity_run_id(&identity)? != run_id {
        return Err(changed(run_id));
    }
    let path = &identity.canonical_path;
    let path_text = path.to_str().ok_or_else(invalid_request)?;
    let repo = open_admitted_linked_worktree(path, VALIDATE_OPERATION)?;
    let root = RootPin::open(&repo, run_id, false)?;
    if root.checkout_path(run_id) != *path
        || repo.path().file_name() != Some(std::ffi::OsStr::new(&identity.admin_identity))
        || repository_id(path_text)? != identity.repository_id
    {
        return Err(changed(run_id));
    }
    read_marker(&repo, &identity, run_id)?;
    root.check(run_id)?;
    root.check_run(run_id)?;
    let settled = if started {
        recover_abandoned_guest_setup_merges(path)?;
        let installed = recovery_artifact_present(
            &path.join(crate::agent_snapshot::MICROVM_WORKTREE_GIT_DIRECTORY),
            run_id,
        )?;
        let journal = recovery_artifact_present(
            &repo.path().join(crate::agent_snapshot::RECONCILE_JOURNAL_DIRECTORY),
            run_id,
        )?;
        if installed || journal {
            crate::agent_snapshot::reconcile_microvm_worktree_gitdir(path)
        } else {
            crate::agent_snapshot::discard_unstarted_microvm_worktree_gitdir(path)
        }
    } else {
        crate::agent_snapshot::discard_unstarted_microvm_worktree_gitdir(path)
    };
    settled?;
    match fs::remove_file(path.join(crate::agent_snapshot::MICROVM_MOUNT_NONCE_FILE)) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            Err(stage_error(path, &error.to_string()))
        }
        _ => Ok(()),
    }
}

fn recover_abandoned_guest_setup_merges(worktree: &Path) -> Result<(), Error> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let directory = open(worktree, flags, Mode::empty())
        .map_err(|error| stage_error(worktree, &error.to_string()))?;
    let mut stages = Vec::new();
    for entry in
        Dir::read_from(&directory).map_err(|error| stage_error(worktree, &error.to_string()))?
    {
        let entry = entry.map_err(|error| stage_error(worktree, &error.to_string()))?;
        if !entry.file_name().to_bytes().starts_with(GUEST_SETUP_MERGE_STAGE_PREFIX.as_bytes()) {
            continue;
        }
        let name = entry
            .file_name()
            .to_str()
            .map_err(|error| stage_error(worktree, &error.to_string()))?;
        stages.push(name.to_owned());
    }
    stages.sort();
    for name in stages {
        let Some(suffix) = name.strip_prefix(GUEST_SETUP_MERGE_STAGE_PREFIX) else {
            continue;
        };
        let stage = worktree.join(&name);
        if !valid_guest_setup_merge_suffix(suffix) {
            return Err(stage_error(&stage, "invalid stage name"));
        }
        let handle = openat(&directory, name.as_str(), flags, Mode::empty())
            .map_err(|error| stage_error(&stage, &error.to_string()))?;
        let metadata = fstat(&handle).map_err(|error| stage_error(&stage, &error.to_string()))?;
        let bound = statat(&directory, name.as_str(), AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|error| stage_error(&stage, &error.to_string()))?;
        if metadata.st_dev != bound.st_dev || metadata.st_ino != bound.st_ino {
            return Err(stage_error(&stage, "stage identity changed"));
        }
        #[cfg(target_os = "linux")]
        let device = metadata.st_dev;
        #[cfg(not(target_os = "linux"))]
        let device = metadata.st_dev as u64;
        let identity = (device, metadata.st_ino);
        crate::staged_directory_removal::remove_staged_directory_tree_no_follow(&stage, identity)
            .map_err(|error| {
            let path = error
                .get_ref()
                .and_then(|source| {
                    source.downcast_ref::<crate::staged_directory_removal::GuestStageEntryError>()
                })
                .map_or(stage.as_path(), |source| source.path.as_path());
            stage_error(path, &error.to_string())
        })?;
    }
    Ok(())
}

fn valid_guest_setup_merge_suffix(suffix: &str) -> bool {
    let Some((pid, sequence)) = suffix.split_once('-') else {
        return false;
    };
    !pid.is_empty()
        && !sequence.is_empty()
        && pid.bytes().all(|byte| byte.is_ascii_digit())
        && sequence.bytes().all(|byte| byte.is_ascii_digit())
        && pid.parse::<u64>().is_ok_and(|value| value > 0)
        && sequence.parse::<u64>().is_ok_and(|value| value > 0)
}

fn stage_error(path: &Path, detail: &str) -> Error {
    Error::WorktreeStagedDeletionFailed {
        staging_path: path.to_path_buf(),
        detail: detail.to_owned(),
        cause: StagedDeletionCause::Other,
    }
}

fn recovery_artifact_present(path: &Path, run_id: AgentRunId) -> Result<bool, Error> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(agent_worktree_disk_error(run_id, INSPECT_RECOVERY_STEP, path, error)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentWorktreeInspection {
    pub identity_matches: bool,
    pub dirty: bool,
    pub locked: bool,
}

pub fn refuse_filtered_agent_worktree(path: &Path) -> Result<(), Error> {
    let repo = open_repository_worktree(path, FILTER_OPERATION)?;
    let index = repo.index().map_err(|error| git_err(FILTER_OPERATION, error))?;
    let config = repo.config().map_err(|error| git_err(FILTER_OPERATION, error))?;
    let mut affected = BTreeMap::<String, usize>::new();
    for entry in index.iter() {
        if entry.mode & FILE_TYPE_MASK != REGULAR_FILE_MODE {
            continue;
        }
        let path = std::str::from_utf8(&entry.path).map_err(|error| Error::Git {
            operation: FILTER_OPERATION,
            detail: error.to_string(),
        })?;
        if let Some(driver) = active_checkout_filter(
            &repo,
            &config,
            Path::new(path),
            AttrCheckFlags::FILE_THEN_INDEX,
        )? {
            *affected.entry(driver).or_default() += 1;
        }
    }
    if let Some((driver, path_count)) = affected.into_iter().next() {
        return Err(Error::AgentRun {
            reason: AgentRunError::FilteredWorktreeUnavailable { driver, path_count },
        });
    }
    Ok(())
}

pub(crate) fn active_checkout_filter(
    repo: &Repository,
    config: &git2::Config,
    path: &Path,
    flags: AttrCheckFlags,
) -> Result<Option<String>, Error> {
    let value = repo
        .get_attr_bytes(path, FILTER_ATTRIBUTE, flags)
        .map_err(|error| git_err(FILTER_OPERATION, error))?;
    let driver = match AttrValue::from_bytes(value) {
        AttrValue::String(driver) => driver,
        AttrValue::Bytes(_) => {
            return Err(Error::Git {
                operation: FILTER_OPERATION,
                detail: FILTER_DRIVER_NOT_UTF8.to_owned(),
            });
        }
        AttrValue::True | AttrValue::False | AttrValue::Unspecified => return Ok(None),
    };
    for kind in [FILTER_SMUDGE, FILTER_PROCESS] {
        match config.get_entry(&format!("{FILTER_CONFIG_PREFIX}.{driver}.{kind}")) {
            Ok(_) => return Ok(Some(driver.to_owned())),
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(git_err(FILTER_OPERATION, error)),
        }
    }
    Ok(None)
}

pub(crate) fn is_managed_filter_worktree(repo: &Repository) -> Result<bool, Error> {
    match fs::symlink_metadata(repo.path().join(ADMIN_MARKER_FILE)) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(Error::Git { operation: FILTER_OPERATION, detail: error.to_string() }),
    }
}

pub fn validate_agent_worktree_directory(
    common: &File,
    directory: &File,
    common_path: &Path,
    identity: &AgentWorktreeIdentity,
) -> Result<(), Error> {
    let run_id = identity_run_id(identity)?;
    let directory_flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let file_flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let worktrees = openat(common, ADMIN_WORKTREES_DIRECTORY, directory_flags, Mode::empty())
        .map_err(|_| changed(run_id))?;
    let admin = openat(&worktrees, &identity.admin_identity, directory_flags, Mode::empty())
        .map_err(|_| changed(run_id))?;
    let gitfile = File::from(
        openat(directory, WORKTREE_GIT_FILE, file_flags, Mode::empty())
            .map_err(|_| changed(run_id))?,
    );
    let backlink = File::from(
        openat(&admin, ADMIN_GITDIR_FILE, file_flags, Mode::empty())
            .map_err(|_| changed(run_id))?,
    );
    let marker = File::from(
        openat(&admin, ADMIN_MARKER_FILE, file_flags, Mode::empty())
            .map_err(|_| changed(run_id))?,
    );
    let expected_gitfile = format!(
        "{GITDIR_PREFIX}{}",
        common_path.join(ADMIN_WORKTREES_DIRECTORY).join(&identity.admin_identity).display()
    );
    let expected_backlink = identity.canonical_path.join(WORKTREE_GIT_FILE);
    if !matches_backlink(gitfile, &expected_gitfile, run_id)?
        || !matches_backlink(backlink, &expected_backlink.to_string_lossy(), run_id)?
        || read_bounded(marker, MAX_MARKER_BYTES as u64, run_id)? != marker_bytes(identity, run_id)?
    {
        return Err(changed(run_id));
    }
    Ok(())
}

fn matches_backlink(file: File, expected: &str, run_id: AgentRunId) -> Result<bool, Error> {
    let bytes = read_bounded(file, MAX_BACKLINK_BYTES, run_id)?;
    let value = std::str::from_utf8(&bytes).map_err(|_| changed(run_id))?;
    Ok(value.trim_end_matches(['\n', '/']) == expected)
}

fn read_bounded(file: File, limit: u64, run_id: AgentRunId) -> Result<Vec<u8>, Error> {
    let metadata = file.metadata().map_err(|_| changed(run_id))?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(changed(run_id));
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).map_err(|_| changed(run_id))?;
    if bytes.len() as u64 != metadata.len() {
        return Err(changed(run_id));
    }
    Ok(bytes)
}

pub fn create_agent_worktree(
    repo_path: &str,
    run_id: AgentRunId,
    worktree_id: WorktreeId,
) -> Result<AgentWorktreeIdentity, Error> {
    validate_repo_path(repo_path)?;
    let repo = open_repository(repo_path)?;
    let root = RootPin::open(&repo, run_id, true)?;
    let name = worktree_name(run_id, worktree_id);
    let run_path = root.run_path(run_id);
    match fs::symlink_metadata(&run_path) {
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => {
            return Err(root_refused(&run_path, ROOT_NOT_DIRECTORY));
        }
        Ok(_) => {
            let existing = identify_agent_worktree(repo_path, run_id)?;
            if existing.worktree_id == worktree_id {
                return Ok(existing);
            }
            return Err(changed(run_id));
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(root_refused(&run_path, ROOT_CHANGED)),
    }
    let run_handle = root.create_run(run_id)?;
    let created = (|| {
        root.check_run_pin(run_id, &run_handle)?;
        let path = root.checkout_path(run_id);
        let path_text = path.to_str().ok_or_else(invalid_request)?;
        let repository_id = repository_id(repo_path)?;
        let identity = AgentWorktreeIdentity {
            repository_id,
            worktree_id,
            canonical_path: path.clone(),
            admin_identity: name.clone(),
        };
        let marker = marker_bytes(&identity, run_id)?;
        root.check_run_pin(run_id, &run_handle)?;
        add_detached_agent_worktree(repo_path, run_id, &name, path_text, &|| {
            root.check_run_pin(run_id, &run_handle)
        })?;
        root.check_run_pin(run_id, &run_handle)?;
        write_marker(&repo, &identity, run_id, &marker)?;
        root.check_run_pin(run_id, &run_handle)?;
        inspect_agent_worktree(repo_path, &identity)?;
        root.check_run_pin(run_id, &run_handle)?;
        Ok(identity)
    })();
    match created {
        Ok(identity) => Ok(identity),
        Err(error) => Err(with_rollback(
            error,
            rollback_created_worktree(&repo, &root, run_id, &run_handle, &name),
        )),
    }
}

pub fn create_private_builder_worktree(
    root: &Path,
    run_id: AgentRunId,
    worktree_id: WorktreeId,
) -> Result<(PathBuf, AgentWorktreeIdentity), Error> {
    let root = root.canonicalize().map_err(|_| invalid_request())?;
    if !root.is_absolute() {
        return Err(invalid_request());
    }
    let checkout = root.join(BUILDER_CHECKOUT_DIRECTORY);
    let repository = Repository::init(&checkout)
        .map_err(|error| git_err("create_private_builder_worktree", error))?;
    let tree_id = repository
        .index()
        .and_then(|mut index| index.write_tree())
        .map_err(|error| git_err("create_private_builder_worktree", error))?;
    let tree = repository
        .find_tree(tree_id)
        .map_err(|error| git_err("create_private_builder_worktree", error))?;
    let author = Signature::now(BUILDER_AUTHOR_NAME, BUILDER_AUTHOR_EMAIL)
        .map_err(|error| git_err("create_private_builder_worktree", error))?;
    repository
        .commit(Some("HEAD"), &author, &author, BUILDER_INITIAL_COMMIT, &tree, &[])
        .map_err(|error| git_err("create_private_builder_worktree", error))?;
    let checkout = checkout.canonicalize().map_err(|_| invalid_request())?;
    let path = checkout.to_str().ok_or_else(invalid_request)?;
    let identity = create_agent_worktree(path, run_id, worktree_id)?;
    Ok((checkout, identity))
}

pub fn position_agent_worktree(
    repo_path: &str,
    identity: &AgentWorktreeIdentity,
    base_oid: &str,
) -> Result<(), Error> {
    let inspection = inspect_agent_worktree(repo_path, identity)?;
    if inspection.dirty || inspection.locked {
        return Err(invalid_request());
    }
    let change = crate::open_change::OpenChange::begin("position_agent_worktree")?;
    let repo = open_admitted_linked_worktree(&identity.canonical_path, "position_agent_worktree")?;
    let oid =
        crate::validation::parse_repository_oid(&repo, base_oid).map_err(|_| invalid_request())?;
    let commit =
        repo.find_commit(oid).map_err(|error| git_err("position_agent_worktree", error))?;
    let mut checkout = CheckoutBuilder::new();
    checkout.safe().disable_filters(true);
    require_unfiltered_checkout(&repo, Some(commit.as_object()), None, &checkout)?
        .checkout_tree(commit.as_object(), Some(&mut checkout))
        .map_err(|error| git_err("position_agent_worktree", error))?;
    repo.set_head_detached(oid).map_err(|error| git_err("position_agent_worktree", error))?;
    change.complete();
    Ok(())
}

pub fn committed_agent_worktree_head(
    repo_path: &str,
    identity: &AgentWorktreeIdentity,
    base_oid: &str,
) -> Result<String, Error> {
    let inspection = inspect_agent_worktree(repo_path, identity)?;
    if inspection.locked || !pending_paths(identity)?.is_empty() {
        return Err(invalid_request());
    }
    committed_head(identity, base_oid)
}

pub fn commit_agent_worktree_changes(
    repo_path: &str,
    identity: &AgentWorktreeIdentity,
    message: &str,
    holds_secret: &dyn Fn(&[u8]) -> bool,
) -> Result<Option<String>, Error> {
    let inspection = inspect_agent_worktree(repo_path, identity)?;
    if inspection.locked {
        return Err(invalid_request());
    }
    refuse_nested_repositories(&identity.canonical_path)?;
    if !inspection.dirty {
        return Ok(None);
    }
    let failed = |error| git_err(COMMIT_CHANGES_OPERATION, error);
    let change = crate::open_change::OpenChange::begin(COMMIT_CHANGES_OPERATION)?;
    let (repo, _guard) = open_admitted_linked_worktree_for_write(
        &identity.canonical_path,
        COMMIT_CHANGES_OPERATION,
    )?;
    let mut outside_guest_git =
        |path: &Path, _: &[u8]| i32::from(is_internal(path.as_os_str().as_encoded_bytes()));
    let mut index = repo.index().map_err(failed)?;
    index
        .add_all(EVERY_PATH, IndexAddOption::DEFAULT, Some(&mut outside_guest_git))
        .map_err(failed)?;
    index.update_all(EVERY_PATH, Some(&mut outside_guest_git)).map_err(failed)?;
    let tree = repo.find_tree(index.write_tree().map_err(failed)?).map_err(failed)?;
    let head = repo.head().and_then(|head| head.peel_to_commit()).map_err(failed)?;
    refuse_secret_blobs(&repo, &head.tree().map_err(failed)?, &tree, holds_secret)?;
    index.write().map_err(failed)?;
    let committed = if head.tree_id() == tree.id() {
        None
    } else {
        let author = Signature::now(AGENT_AUTHOR_NAME, AGENT_AUTHOR_EMAIL).map_err(failed)?;
        let commit = repo
            .commit(Some("HEAD"), &author, &author, message, &tree, &[&head])
            .map_err(failed)?;
        Some(commit.to_string())
    };
    change.complete();
    Ok(committed)
}

pub fn agent_worktree_stands_at(
    identity: &AgentWorktreeIdentity,
    oid: &str,
) -> Result<bool, Error> {
    Ok(worktree_head(identity)?.to_string() == oid)
}

pub fn agent_worktree_unchanged(
    repo_path: &str,
    identity: &AgentWorktreeIdentity,
    base_oid: &str,
) -> Result<bool, Error> {
    inspect_agent_worktree(repo_path, identity)?;
    Ok(pending_paths(identity)?.is_empty() && worktree_head(identity)?.to_string() == base_oid)
}

pub fn uncommitted_agent_worktree_files(
    repo_path: &str,
    identity: &AgentWorktreeIdentity,
) -> Result<Option<Vec<String>>, Error> {
    if inspect_agent_worktree(repo_path, identity)?.locked {
        return Ok(None);
    }
    let paths = pending_paths(identity)?;
    Ok((!paths.is_empty()).then_some(paths))
}

fn pending_paths(identity: &AgentWorktreeIdentity) -> Result<Vec<String>, Error> {
    let repo = open_admitted_linked_worktree(&identity.canonical_path, "uncommitted_agent_files")?;
    Ok(crate::status::worktree_status_entries(&repo)?
        .into_iter()
        .map(|entry| entry.path)
        .filter(|path| !is_internal(path.as_bytes()))
        .collect())
}

fn refuse_nested_repositories(root: &Path) -> Result<(), Error> {
    let repo = open_admitted_linked_worktree(root, COMMIT_CHANGES_OPERATION)?;
    let mut folders = vec![PathBuf::new()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(root.join(&folder)).map_err(|_| invalid_request())? {
            let entry = entry.map_err(|_| invalid_request())?;
            let path = folder.join(entry.file_name());
            if entry.file_name().eq_ignore_ascii_case(NESTED_GIT_ENTRY) {
                if folder.as_os_str().is_empty() {
                    continue;
                }
                return Err(Error::AgentRun { reason: AgentRunError::NestedRepositoryInChanges });
            }
            if entry.file_type().map_err(|_| invalid_request())?.is_dir()
                && path != Path::new(MICROVM_WORKTREE_GIT_DIRECTORY)
                && !repo
                    .is_path_ignored(&path)
                    .map_err(|error| git_err(COMMIT_CHANGES_OPERATION, error))?
            {
                folders.push(path);
            }
        }
    }
    Ok(())
}

fn refuse_secret_blobs(
    repo: &Repository,
    before: &git2::Tree<'_>,
    after: &git2::Tree<'_>,
    holds_secret: &dyn Fn(&[u8]) -> bool,
) -> Result<(), Error> {
    let failed = |error| git_err(COMMIT_CHANGES_OPERATION, error);
    let diff = repo.diff_tree_to_tree(Some(before), Some(after), None).map_err(failed)?;
    for delta in diff.deltas() {
        let file = delta.new_file();
        if delta.status() == Delta::Deleted || file.mode() == FileMode::Commit {
            continue;
        }
        if holds_secret(repo.find_blob(file.id()).map_err(failed)?.content()) {
            return Err(Error::AgentRun { reason: AgentRunError::CredentialInChanges });
        }
    }
    Ok(())
}

fn committed_head(identity: &AgentWorktreeIdentity, base_oid: &str) -> Result<String, Error> {
    let repo =
        open_admitted_linked_worktree(&identity.canonical_path, "committed_agent_worktree_head")?;
    let base =
        crate::validation::parse_repository_oid(&repo, base_oid).map_err(|_| invalid_request())?;
    let base_commit =
        repo.find_commit(base).map_err(|error| git_err("committed_agent_worktree_head", error))?;
    let head = repo
        .head()
        .map_err(|error| git_err("committed_agent_worktree_head", error))?
        .peel_to_commit()
        .map_err(|error| git_err("committed_agent_worktree_head", error))?;
    if head.id() == base
        || head.tree_id() == base_commit.tree_id()
        || !repo
            .graph_descendant_of(head.id(), base)
            .map_err(|error| git_err("committed_agent_worktree_head", error))?
    {
        return Err(invalid_request());
    }
    Ok(head.id().to_string())
}

pub fn identify_agent_worktree(
    repo_path: &str,
    run_id: AgentRunId,
) -> Result<AgentWorktreeIdentity, Error> {
    validate_repo_path(repo_path)?;
    let repo = open_repository(repo_path)?;
    let root = RootPin::open(&repo, run_id, false)?;
    let prefix = format!("{WORKTREE_NAME_PREFIX}{run_id}-");
    let names = repo.worktrees().map_err(|_| changed(run_id))?;
    let mut found = None;
    for name in names.iter() {
        let name = name.map_err(|_| changed(run_id))?;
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
            canonical_path: root.checkout_path(run_id),
            admin_identity: name.to_owned(),
        });
    }
    let identity = found.ok_or_else(|| changed(run_id))?;
    root.check(run_id)?;
    inspect_agent_worktree(repo_path, &identity)?;
    Ok(identity)
}

pub fn inspect_agent_worktree(
    repo_path: &str,
    identity: &AgentWorktreeIdentity,
) -> Result<AgentWorktreeInspection, Error> {
    inspect_agent_worktree_pinned(repo_path, identity).map(|(inspection, _)| inspection)
}

pub fn inspect_agent_worktree_pinned(
    repo_path: &str,
    identity: &AgentWorktreeIdentity,
) -> Result<(AgentWorktreeInspection, File), Error> {
    pinned_inspection(repo_path, identity, Contents::Read)
}

pub(crate) fn verify_agent_worktree(
    repo_path: &str,
    identity: &AgentWorktreeIdentity,
) -> Result<(), Error> {
    pinned_inspection(repo_path, identity, Contents::Skipped).map(|_| ())
}

#[derive(Clone, Copy)]
enum Contents {
    Read,
    Skipped,
}

fn pinned_inspection(
    repo_path: &str,
    identity: &AgentWorktreeIdentity,
    contents: Contents,
) -> Result<(AgentWorktreeInspection, File), Error> {
    validate_repo_path(repo_path)?;
    let run_id = identity_run_id(identity)?;
    let repo = open_repository(repo_path)?;
    let root = RootPin::open(&repo, run_id, false)?;
    let path = root.checkout_path(run_id);
    if identity.canonical_path != path {
        return Err(root_refused(&identity.canonical_path, IDENTITY_PATH_MISMATCH));
    }
    if identity.admin_identity != worktree_name(run_id, identity.worktree_id)
        || identity.repository_id != repository_id(repo_path)?
    {
        return Err(changed(run_id));
    }
    let checkout =
        repo.workdir().ok_or_else(invalid_request)?.canonicalize().map_err(|_| changed(run_id))?;
    if checkout == path {
        return Err(invalid_request());
    }
    root.check_run(run_id)?;
    #[cfg(unix)]
    let run_handle = root.pin_run(run_id)?;
    #[cfg(unix)]
    check_directory(&path, false)?;
    #[cfg(unix)]
    let checkout_handle = root.pin_checkout(run_id, &run_handle)?;
    #[cfg(not(unix))]
    let checkout_handle = File::open(&path).map_err(|_| changed(run_id))?;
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
    let state = match contents {
        Contents::Read => worktree_state(&repo, &worktree)?,
        Contents::Skipped => worktree_state_without_status(&repo, &worktree)?,
    };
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
    let dirty = match contents {
        Contents::Read => {
            let ignored = worktree_ignored_path_count(&linked, false)?;
            !state.status.entries.is_empty() || ignored > 0
        }
        Contents::Skipped => false,
    };
    root.check(run_id)?;
    #[cfg(unix)]
    root.check_run_pin(run_id, &run_handle)?;
    #[cfg(unix)]
    check_pinned_directory(&path, &checkout_handle)?;
    Ok((
        AgentWorktreeInspection { identity_matches: true, dirty, locked: state.worktree.locked },
        checkout_handle,
    ))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AgentWorktreeHoldings {
    pub commits: usize,
    pub files: usize,
    pub ignored: usize,
    pub nested: bool,
    pub operation: bool,
}

impl AgentWorktreeHoldings {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

pub fn agent_worktree_holdings(
    repo_path: &str,
    identity: &AgentWorktreeIdentity,
) -> Result<AgentWorktreeHoldings, Error> {
    inspect_agent_worktree(repo_path, identity)?;
    let linked =
        open_admitted_linked_worktree(&identity.canonical_path, "agent_worktree_holdings")?;
    let fail = |error| git_err("agent_worktree_holdings", error);
    let mut walk = linked.revwalk().map_err(fail)?;
    walk.push_head().map_err(fail)?;
    for entry in linked.reflog("HEAD").map_err(fail)?.iter() {
        walk.push(entry.id_new()).map_err(fail)?;
    }
    walk.push_glob("refs/worktree/*").map_err(fail)?;
    walk.push_glob("refs/bisect/*").map_err(fail)?;
    walk.hide_glob("refs/heads/*").map_err(fail)?;
    walk.hide_glob("refs/tags/*").map_err(fail)?;
    walk.hide_glob("refs/remotes/*").map_err(fail)?;
    let commits = walk.try_fold(0, |count, oid| oid.map(|_| count + 1).map_err(fail))?;
    let (nested, modified, untracked) =
        worktree_removal_status(&linked, &identity.canonical_path, None)?;
    Ok(AgentWorktreeHoldings {
        commits,
        files: modified + untracked,
        ignored: worktree_ignored_path_count(&linked, false)?,
        nested: nested.is_some() || admin_modules_present(linked.path())?,
        operation: linked.state() != RepositoryState::Clean,
    })
}

pub fn remove_clean_agent_worktree(
    repo_path: &str,
    identity: &AgentWorktreeIdentity,
) -> Result<(), Error> {
    remove_agent_worktree(repo_path, identity, CLEAN_REMOVAL_FORCE, None)
}

pub fn remove_unheld_agent_worktree(
    repo_path: &str,
    identity: &AgentWorktreeIdentity,
) -> Result<(), Error> {
    let head = worktree_head(identity)?;
    if !agent_worktree_holdings(repo_path, identity)?.is_empty() {
        let worktree_path = identity.canonical_path.display().to_string();
        return Err(Error::WorktreeRemoveDirty { worktree_path });
    }
    remove_agent_worktree(repo_path, identity, CLEAN_REMOVAL_FORCE, Some(head))
}

fn worktree_head(identity: &AgentWorktreeIdentity) -> Result<git2::Oid, Error> {
    let linked = open_admitted_linked_worktree(&identity.canonical_path, "agent_worktree_head")?;
    linked
        .head()
        .and_then(|head| head.peel_to_commit())
        .map(|commit| commit.id())
        .map_err(|error| git_err("agent_worktree_head", error))
}

fn remove_agent_worktree(
    repo_path: &str,
    identity: &AgentWorktreeIdentity,
    force: u8,
    expected_head: Option<git2::Oid>,
) -> Result<(), Error> {
    validate_repo_path(repo_path)?;
    let run_id = identity_run_id(identity)?;
    let repo = open_repository(repo_path)?;
    let root = RootPin::open(&repo, run_id, false)?;
    #[cfg(unix)]
    let run_handle = root.pin_run(run_id)?;
    let inspection = inspect_agent_worktree(repo_path, identity)?;
    let path_text = identity.canonical_path.to_str().ok_or_else(invalid_request)?;
    if inspection.locked {
        return Err(Error::WorktreeRemoveLocked { worktree_path: path_text.to_owned() });
    }
    if inspection.dirty && force == CLEAN_REMOVAL_FORCE {
        return Err(Error::WorktreeRemoveDirty { worktree_path: path_text.to_owned() });
    }
    root.check(run_id)?;
    root.check_run(run_id)?;
    #[cfg(unix)]
    root.check_run_pin(run_id, &run_handle)?;
    if let Some(expected) = expected_head
        && worktree_head(identity)? != expected
    {
        return Err(Error::WorktreeRemoveDirty { worktree_path: path_text.to_owned() });
    }
    let result = remove_named_worktree(repo_path, path_text, &identity.admin_identity, force);
    result.map_err(|error| match error {
        Error::WorktreeRemoveDirty { .. }
        | Error::WorktreeRemoveDirtyCounts { .. }
        | Error::WorktreeRemoveIgnored { .. }
        | Error::WorktreeRemoveLocked { .. }
        | Error::WorktreeRemoveNested { .. }
        | Error::WorktreeStagedDeletionFailed { .. }
        | Error::WorktreeRemovalPartiallySucceeded { .. }
        | Error::WorktreeRollbackFailed { .. } => error,
        _ => changed(run_id),
    })?;
    root.check(run_id)?;
    #[cfg(unix)]
    {
        root.check_run_pin(run_id, &run_handle)?;
        match rustix::fs::unlinkat(
            &run_handle,
            REMOVAL_STAGING_DIRECTORY,
            rustix::fs::AtFlags::REMOVEDIR,
        ) {
            Ok(()) | Err(rustix::io::Errno::NOENT) => {}
            Err(_) => return Err(root_refused(&root.run_path(run_id), ROOT_CHANGED)),
        }
        root.remove_run(run_id)?;
        root.check_removed_run_pin(run_id, &run_handle)?;
    }
    Ok(())
}

pub fn agent_worktree_path(repo_path: &str, run_id: AgentRunId) -> Result<PathBuf, Error> {
    validate_repo_path(repo_path)?;
    let repo = open_repository(repo_path)?;
    agent_run_path(&repo, run_id)
}

fn agent_run_path(repo: &Repository, run_id: AgentRunId) -> Result<PathBuf, Error> {
    let common = repo.commondir().canonicalize().map_err(|_| changed(run_id))?;
    Ok(common.join(AGENT_WORKTREE_DIRECTORY).join(run_id.to_hex()))
}

pub(crate) fn agent_checkout_path(repo: &Repository, run_id: AgentRunId) -> Result<PathBuf, Error> {
    Ok(agent_run_path(repo, run_id)?.join(AGENT_CHECKOUT_DIRECTORY))
}

fn rollback_created_worktree(
    repo: &Repository,
    root: &RootPin,
    run_id: AgentRunId,
    run_handle: &File,
    name: &str,
) -> Result<(), Error> {
    let registration = prune_agent_worktree_registration(repo, name, &root.checkout_path(run_id));
    #[cfg(unix)]
    {
        let checkout = remove_pinned_checkout(run_handle, run_id, &root.checkout_path(run_id));
        let directory = checkout.and_then(|()| {
            root.check_run_pin(run_id, run_handle)?;
            root.remove_run(run_id)?;
            root.check_removed_run_pin(run_id, run_handle)
        });
        registration?;
        directory
    }
    #[cfg(not(unix))]
    {
        let _ = (root, run_handle, registration);
        Err(changed(run_id))
    }
}

#[cfg(unix)]
fn remove_pinned_checkout(run_handle: &File, run_id: AgentRunId, path: &Path) -> Result<(), Error> {
    use rustix::fs::{AtFlags, FileType, Mode, OFlags, openat, statat, unlinkat};
    use rustix::io::Errno;

    let failed =
        |errno: Errno| agent_worktree_disk_error(run_id, REMOVE_CHECKOUT_STEP, path, errno.into());
    let info = match statat(run_handle, AGENT_CHECKOUT_DIRECTORY, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(info) => info,
        Err(Errno::NOENT) => return Ok(()),
        Err(errno) => return Err(failed(errno)),
    };
    if FileType::from_raw_mode(info.st_mode) == FileType::Directory {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let checkout =
            openat(run_handle, AGENT_CHECKOUT_DIRECTORY, flags, Mode::empty()).map_err(failed)?;
        remove_pinned_entries(&checkout, run_id, 0, path)?;
        unlinkat(run_handle, AGENT_CHECKOUT_DIRECTORY, AtFlags::REMOVEDIR).map_err(failed)?;
    } else {
        unlinkat(run_handle, AGENT_CHECKOUT_DIRECTORY, AtFlags::empty()).map_err(failed)?;
    }
    Ok(())
}

#[cfg(unix)]
fn remove_pinned_entries(
    directory: &OwnedFd,
    run_id: AgentRunId,
    depth: usize,
    path: &Path,
) -> Result<(), Error> {
    use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, openat, statat, unlinkat};

    let failed = |errno: rustix::io::Errno| {
        agent_worktree_disk_error(run_id, REMOVE_CHECKOUT_STEP, path, errno.into())
    };
    if depth >= MAX_ROLLBACK_DIRECTORY_DEPTH {
        return Err(changed(run_id));
    }
    for entry in Dir::read_from(directory).map_err(failed)? {
        let entry = entry.map_err(failed)?;
        let name = entry.file_name();
        if matches!(name.to_bytes(), b"." | b"..") {
            continue;
        }
        let info = statat(directory, name, AtFlags::SYMLINK_NOFOLLOW).map_err(failed)?;
        if FileType::from_raw_mode(info.st_mode) == FileType::Directory {
            let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let child = openat(directory, name, flags, Mode::empty()).map_err(failed)?;
            remove_pinned_entries(&child, run_id, depth + 1, path)?;
            unlinkat(directory, name, AtFlags::REMOVEDIR).map_err(failed)?;
        } else {
            unlinkat(directory, name, AtFlags::empty()).map_err(failed)?;
        }
    }
    Ok(())
}

struct RootPin {
    common: PathBuf,
    path: PathBuf,
    #[cfg(unix)]
    common_handle: File,
    #[cfg(unix)]
    handle: File,
}

impl RootPin {
    fn open(repo: &Repository, run_id: AgentRunId, create: bool) -> Result<Self, Error> {
        let common = repo.commondir().canonicalize().map_err(|_| changed(run_id))?;
        let path = common.join(AGENT_WORKTREE_DIRECTORY);
        validate_root_path(&path)?;
        #[cfg(unix)]
        {
            use rustix::fs::{Mode, OFlags, mkdirat, open, openat};
            use rustix::io::Errno;

            check_directory(&common, false)?;
            let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let common_handle = File::from(
                open(&common, flags, Mode::empty())
                    .map_err(|_| root_refused(&common, ROOT_CHANGED))?,
            );
            check_pinned_directory(&common, &common_handle)?;
            if create {
                match mkdirat(
                    &common_handle,
                    AGENT_WORKTREE_DIRECTORY,
                    Mode::from_raw_mode(PRIVATE_ROOT_MODE as _),
                ) {
                    Ok(()) | Err(Errno::EXIST) => {}
                    Err(_) => return Err(root_refused(&path, ROOT_CHANGED)),
                }
            }
            check_pinned_directory(&common, &common_handle)?;
            check_directory(&path, true)?;
            let handle = File::from(
                openat(&common_handle, AGENT_WORKTREE_DIRECTORY, flags, Mode::empty())
                    .map_err(|_| root_refused(&path, ROOT_CHANGED))?,
            );
            let pin = Self { common, path, common_handle, handle };
            pin.check(run_id)?;
            Ok(pin)
        }
        #[cfg(not(unix))]
        {
            let _ = (common, path, repo, create);
            Err(changed(run_id))
        }
    }

    fn run_path(&self, run_id: AgentRunId) -> PathBuf {
        self.path.join(run_id.to_hex())
    }

    fn checkout_path(&self, run_id: AgentRunId) -> PathBuf {
        self.run_path(run_id).join(AGENT_CHECKOUT_DIRECTORY)
    }

    #[cfg(unix)]
    fn create_run(&self, run_id: AgentRunId) -> Result<File, Error> {
        use rustix::fs::{Mode, OFlags, mkdirat, openat};

        let path = self.run_path(run_id);
        let name = run_id.to_hex();
        mkdirat(&self.handle, name.as_str(), Mode::from_raw_mode(PRIVATE_ROOT_MODE as _))
            .map_err(|_| root_refused(&path, ROOT_CHANGED))?;
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let Ok(handle) = openat(&self.handle, name.as_str(), flags, Mode::empty()) else {
            let original = root_refused(&path, ROOT_CHANGED);
            return Err(with_rollback(original, self.remove_run(run_id)));
        };
        Ok(File::from(handle))
    }

    #[cfg(not(unix))]
    fn create_run(&self, run_id: AgentRunId) -> Result<File, Error> {
        Err(changed(run_id))
    }

    #[cfg(unix)]
    fn remove_run(&self, run_id: AgentRunId) -> Result<(), Error> {
        use rustix::fs::{AtFlags, unlinkat};

        unlinkat(&self.handle, run_id.to_hex().as_str(), AtFlags::REMOVEDIR)
            .map_err(|_| root_refused(&self.run_path(run_id), ROOT_CHANGED))
    }

    fn check(&self, _run_id: AgentRunId) -> Result<(), Error> {
        #[cfg(unix)]
        {
            check_directory(&self.common, false)?;
            check_directory(&self.path, true)?;
            check_pinned_directory(&self.common, &self.common_handle)?;
            check_pinned_directory(&self.path, &self.handle)
        }
        #[cfg(not(unix))]
        {
            Err(changed(_run_id))
        }
    }

    fn check_run(&self, run_id: AgentRunId) -> Result<(), Error> {
        #[cfg(unix)]
        {
            self.check(run_id)?;
            check_directory(&self.run_path(run_id), true)
        }
        #[cfg(not(unix))]
        {
            Err(changed(run_id))
        }
    }

    fn pin_run(&self, run_id: AgentRunId) -> Result<File, Error> {
        #[cfg(unix)]
        {
            use rustix::fs::{Mode, OFlags, openat};

            let path = self.run_path(run_id);
            self.check_run(run_id)?;
            let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let name = run_id.to_hex();
            let handle = File::from(
                openat(&self.handle, name.as_str(), flags, Mode::empty())
                    .map_err(|_| root_refused(&path, ROOT_CHANGED))?,
            );
            self.check_run_pin(run_id, &handle)?;
            Ok(handle)
        }
        #[cfg(not(unix))]
        {
            Err(changed(run_id))
        }
    }

    fn check_run_pin(&self, run_id: AgentRunId, handle: &File) -> Result<(), Error> {
        #[cfg(unix)]
        {
            let path = self.run_path(run_id);
            self.check_run(run_id)?;
            check_pinned_directory(&path, handle)
        }
        #[cfg(not(unix))]
        {
            let _ = handle;
            Err(changed(run_id))
        }
    }

    #[cfg(unix)]
    fn pin_checkout(&self, run_id: AgentRunId, run_handle: &File) -> Result<File, Error> {
        use rustix::fs::{Mode, OFlags, openat};

        self.check_run_pin(run_id, run_handle)?;
        let path = self.checkout_path(run_id);
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let handle = File::from(
            openat(run_handle, AGENT_CHECKOUT_DIRECTORY, flags, Mode::empty())
                .map_err(|_| root_refused(&path, ROOT_CHANGED))?,
        );
        check_pinned_directory(&path, &handle)?;
        Ok(handle)
    }

    #[cfg(unix)]
    fn check_removed_run_pin(&self, run_id: AgentRunId, handle: &File) -> Result<(), Error> {
        let path = self.run_path(run_id);
        self.check(run_id)?;
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Ok(_) => {
                check_pinned_directory(&path, handle)?;
                Err(root_refused(&path, ROOT_CHANGED))
            }
            Err(_) => Err(root_refused(&path, ROOT_CHANGED)),
        }
    }
}

#[cfg(unix)]
const PRIVATE_ROOT_MODE: rustix::fs::RawMode = 0o700;

#[cfg(unix)]
fn root_refused(path: &Path, reason: &'static str) -> Error {
    Error::Repo {
        operation: VALIDATE_OPERATION,
        path: Some(path.to_path_buf()),
        detail: format!("{}: {reason}", path.display()),
    }
}

#[cfg(not(unix))]
const ROOT_NOT_DIRECTORY: &str = "not a real directory";

#[cfg(not(unix))]
fn root_refused(_path: &Path, _reason: &'static str) -> Error {
    invalid_request()
}

#[cfg(unix)]
fn check_directory(path: &Path, private: bool) -> Result<(), Error> {
    use std::os::unix::fs::MetadataExt;

    let metadata =
        fs::symlink_metadata(path).map_err(|_| root_refused(path, ROOT_NOT_DIRECTORY))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(root_refused(path, ROOT_NOT_DIRECTORY));
    }
    if metadata.uid() != rustix::process::geteuid().as_raw() {
        return Err(root_refused(path, ROOT_WRONG_OWNER));
    }
    if private && metadata.mode() & OTHER_WRITE_BITS != 0 {
        return Err(root_refused(path, ROOT_WRITABLE_BY_OTHERS));
    }
    Ok(())
}

#[cfg(unix)]
fn check_pinned_directory(path: &Path, handle: &File) -> Result<(), Error> {
    use std::os::unix::fs::MetadataExt;

    let held = handle.metadata().map_err(|_| root_refused(path, ROOT_CHANGED))?;
    let current = fs::symlink_metadata(path).map_err(|_| root_refused(path, ROOT_CHANGED))?;
    if held.dev() != current.dev() || held.ino() != current.ino() {
        return Err(root_refused(path, ROOT_CHANGED));
    }
    Ok(())
}

fn validate_root_path(root: &Path) -> Result<(), Error> {
    let root_text = root.to_str().ok_or_else(invalid_request)?;
    if !root.is_absolute()
        || root_text.len() > MAX_ROOT_PATH_BYTES
        || root_text.chars().any(char::is_control)
        || root_text.split('/').any(|component| matches!(component, "." | ".."))
    {
        return Err(invalid_request());
    }
    Ok(())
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
    let path = marker_path(repo.commondir(), identity);
    let failed = |error| agent_worktree_disk_error(run_id, WRITE_MARKER_STEP, &path, error);
    file.write_all(marker).map_err(failed)?;
    file.sync_all().map_err(failed)
}

fn marker_path(common: &Path, identity: &AgentWorktreeIdentity) -> PathBuf {
    common.join(ADMIN_WORKTREES_DIRECTORY).join(&identity.admin_identity).join(ADMIN_MARKER_FILE)
}

fn read_marker(
    repo: &Repository,
    identity: &AgentWorktreeIdentity,
    run_id: AgentRunId,
) -> Result<(), Error> {
    let file = open_marker(repo, identity, run_id, false)?;
    let path = marker_path(repo.commondir(), identity);
    let failed = |error| agent_worktree_disk_error(run_id, READ_MARKER_STEP, &path, error);
    let metadata = file.metadata().map_err(failed)?;
    if !metadata.is_file() || metadata.len() > MAX_MARKER_BYTES as u64 {
        return Err(changed(run_id));
    }
    let mut bytes = Vec::new();
    file.take((MAX_MARKER_BYTES + 1) as u64).read_to_end(&mut bytes).map_err(failed)?;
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
    use rustix::io::Errno;

    let directory_flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let step = if create { WRITE_MARKER_STEP } else { READ_MARKER_STEP };
    let path = marker_path(repo.commondir(), identity);
    let failed = |errno: Errno| {
        if !create && errno == Errno::NOENT {
            return changed(run_id);
        }
        agent_worktree_disk_error(run_id, step, &path, errno.into())
    };
    let common_path = repo
        .commondir()
        .canonicalize()
        .map_err(|error| agent_worktree_disk_error(run_id, step, &path, error))?;
    let common = open(&common_path, directory_flags, Mode::empty()).map_err(failed)?;
    let worktrees = openat(&common, ADMIN_WORKTREES_DIRECTORY, directory_flags, Mode::empty())
        .map_err(failed)?;
    let admin = openat(&worktrees, &identity.admin_identity, directory_flags, Mode::empty())
        .map_err(failed)?;
    let file_flags = if create {
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC
    } else {
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC
    };
    let descriptor =
        openat(&admin, ADMIN_MARKER_FILE, file_flags, Mode::RUSR | Mode::WUSR).map_err(failed)?;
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
    Error::invalid_agent_run(InvalidRequestSite::AgentWorktreeRequest)
}

pub fn agent_worktree_disk_error(
    run_id: AgentRunId,
    step: &'static str,
    path: &Path,
    error: std::io::Error,
) -> Error {
    let replaced = matches!(
        error.kind(),
        ErrorKind::AlreadyExists
            | ErrorKind::NotADirectory
            | ErrorKind::IsADirectory
            | ErrorKind::DirectoryNotEmpty
    ) || error.raw_os_error() == Some(rustix::io::Errno::LOOP.raw_os_error());
    if replaced {
        return changed(run_id);
    }
    Error::WorkingFile {
        operation: step,
        path: path.display().to_string(),
        detail: error.kind().to_string(),
    }
}

fn changed(run_id: AgentRunId) -> Error {
    Error::AgentRun { reason: AgentRunError::WorktreeChanged { run_id: run_id.to_hex() } }
}
