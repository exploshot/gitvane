mod add;
mod address;
mod dirty;
mod gitdir_metadata;
pub(crate) mod gitmodules;
mod limits;
mod metadata;
mod safe_read;

pub use add::{add_submodule, set_submodule_url};
pub use address::{submodule_address, submodule_fetch_source};

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use git2::build::CheckoutBuilder;
use git2::{
    Config, ConfigLevel, ErrorCode, FetchOptions, Index, ObjectType, Oid, Remote, RemoteCallbacks,
    Repository, RepositoryOpenFlags, Submodule, SubmoduleIgnore, SubmoduleUpdate,
    SubmoduleUpdateOptions, Tree, TreeWalkResult,
};
use shared_errors::{CheckoutFilterRefusal, Error, SubmoduleRemovalRefusal, SubmoduleUrlRefusal};
use shared_types::{
    SubmoduleCheckout, SubmoduleDirty, SubmoduleEntry, SubmoduleHead, SubmoduleIndexPin,
    SubmoduleInspection, SubmoduleIssue, SubmoduleIssueReason, SubmoduleListing, SubmoduleMetadata,
    SubmoduleOpenFailure, SubmodulePin, SubmodulePresence, SubmoduleRefusal, SubmoduleTruncation,
    SubmoduleUrl, is_relative_address,
};

use crate::GitEnvironmentPolicy;
use crate::checkout_filters::require_unfiltered_checkout;
use crate::credentials::{CredentialSource, MissingCredentialSource, RemoteIntent};
use crate::pathspecs::PathspecSet;
use crate::remotes::{
    RemoteEndpoint, RemoteSession, SshContext, TransportCheckpointPhase, classify_remote_url,
    download_and_disconnect, filesystem_remote_path, is_ssh, remote_base,
};
use crate::repository::{
    git_err, open_repository, open_repository_path, repository_directory_error,
};
use crate::scan_checkpoint::{SCAN_TIME_BUDGET, deadline_only, is_budget_exhausted, with_deadline};
use crate::submodules::dirty::scan_child_dirty;
use crate::submodules::gitmodules::{read_gitmodules, sanitized_url};
use crate::submodules::limits::{
    CANCEL_CHECK_INTERVAL, GITLINK_MODE, MAX_GITFILE_BYTES, MAX_HEAD_TREE_ENTRIES,
    MAX_INDEX_ENTRIES_SCANNED, MAX_SUBMODULE_ENTRIES, MAX_SUBMODULE_PATH_BYTES,
    MAX_SUBMODULE_PATH_DEPTH,
};
use crate::submodules::metadata::{
    Head, IndexRead, TreeDepthPolicy, read_head, read_index, tree_size, walk_bounded_tree,
};
use crate::submodules::safe_read::{
    BoundedRead, Located, OpenMode, PATH_SEPARATOR, Resolver, read_bounded, safe_components,
};

const GIT_DIRECTORY: &str = ".git";
const INDEX_STAGE_MASK: u16 = 0x3000;
const INDEX_STAGE_SHIFT: u16 = 12;
const UNKNOWN_PATH_REASON: &str = "submodule path is not present in this repository";
const SCAN_OPERATION: &str = "submodule scan";
const GITDIR_PREFIX: &str = "gitdir:";
const COMMONDIR_FILE: &str = "commondir";
const CANONICAL_ROOT_REASON: &str = "repository root cannot be canonicalized";
const NOT_CONFIGURED_REASON: &str = "submodule is not declared in .gitmodules";
const SUBMODULE_INIT_OPERATION: &str = "submodule_init";
const SUBMODULE_SYNC_OPERATION: &str = "submodule_sync";
const ACTIVE_PATTERNS_KEY: &str = "^submodule\\.active$";
const SUBMODULE_UPDATE_OPERATION: &str = "submodule_update";
const UPDATE_STRATEGY_NONE: &str = "none";
const SUBMODULE_CHECKOUT_OPERATION: &str = "submodule_checkout";
const SUBMODULE_COMMIT_INVALID_REASON: &str = "submodule commit id is not a valid object id";
const SUBMODULE_REMOVE_OPERATION: &str = "submodule_remove";
const SUBMODULE_URL_MISSING_REASON: &str = "submodule has no configured URL";
const SUBMODULE_DIRTY_REASON: &str = "submodule has uncommitted changes";
const SUBMODULE_WORKTREE_REMOVE_REASON: &str = "submodule worktree could not be removed";
const SUBMODULE_MODULES_REMOVE_REASON: &str = "submodule modules directory could not be removed";
const SUBMODULE_GITMODULES_FILE: &str = ".gitmodules";
const SUBMODULE_MODULES_DIR: &str = "modules";
const STORE_CONFIG_FILE: &str = "config";
const STORE_WORKTREE_CONFIG_FILE: &str = "config.worktree";
const STORE_INDEX_FILE: &str = "index";
const ORIGIN_URL_CONFIG_KEY: &str = "remote.origin.url";
const WORKTREE_CONFIG_KEY: &str = "core.worktree";
const WORKTREE_CONFIG_EXTENSION: &str = "extensions.worktreeconfig";
const SUBMODULE_STORE_FOREIGN: &str =
    "the stored repository of this submodule belongs to another folder; move it away first";
const SUBMODULE_STORE_STAGED: &str = "the stored repository of this submodule holds staged changes; commit or reset them there first";
const SUBMODULE_STORE_ADDRESS: &str =
    "the stored repository of this submodule records another address; run sync, then update again";
const SUBMODULE_CONFIG_PREFIX: &str = "submodule.";
const SUBMODULE_GITMODULES_SECTION_MARKER: u8 = b'[';
const SUBMODULE_GITMODULES_HEADER_KEYWORD: &[u8] = b"submodule";
const SUBMODULE_GITMODULES_READ_REASON: &str = "gitmodules file could not be read";
const SUBMODULE_GITMODULES_WRITE_REASON: &str = "gitmodules file could not be rewritten";
const NAME_CURRENT_COMPONENT: &str = ".";
const NAME_PARENT_COMPONENT: &str = "..";
const NAME_BACKSLASH_CHARACTER: char = '\\';
const CONFIG_KEY_SEPARATOR: char = '.';
const SUBMODULE_MODULES_ESCAPES_REASON: &str =
    "submodule modules directory resolves outside its parent";
const SUBMODULE_WORKTREE_REFUSED_REASON: &str = "submodule worktree path is unsafe to remove";
const SUBMODULE_WORKTREE_FOREIGN_REASON: &str =
    "submodule path holds unrelated files and was not removed";
const SUBMODULE_WORKTREE_ESCAPES_REASON: &str =
    "submodule worktree resolves outside the repository";
const SUBMODULE_HEAD_TREE_OPERATION: &str = "submodule_head_tree";
const SUBMODULE_DEFAULT_REMOTE: &str = "origin";
const SUBMODULE_URL_CONFIG_SUFFIX: &str = ".url";
const SUBMODULE_REMOTE_NAME_INVALID: &str = "submodule remote name is not UTF-8";
const SUBMODULE_INDEX_MISSING_REASON: &str = "submodule has no recorded commit";
const SUBMODULE_SOURCE_REWRITTEN_REASON: &str = "submodule source URL was rewritten";
const URL_CONFIG_PREFIX: &str = "url.";
const URL_REWRITE_KEY: &str = "insteadof";
const SUBMODULE_FETCH_REFS: [&str; 3] = [
    "+refs/heads/*:refs/remotes/origin/*",
    "+refs/tags/*:refs/tags/*",
    "+HEAD:refs/remotes/origin/HEAD",
];
const SUBMODULE_FETCH_TIME_BUDGET: Duration = Duration::from_secs(10);
const SUBMODULE_SSH_SOURCE_UNSUPPORTED: &str =
    "a bound SSH submodule source needs credentials this update does not carry";
const SUBMODULE_FETCH_TIMEOUT_REASON: &str = "submodule fetch exceeded its time budget";
const SUBMODULE_FOLDER_NOT_EMPTY: &str =
    "the submodule folder holds files and no repository; move them away first";
const SUBMODULE_AGENT_GITDIR: &str =
    "an agent can write this submodule's git directory; update it in your own checkout";
const UNUSABLE_GIT_ENTRY_KINDS: [std::io::ErrorKind; 4] = [
    std::io::ErrorKind::NotFound,
    std::io::ErrorKind::NotADirectory,
    std::io::ErrorKind::PermissionDenied,
    std::io::ErrorKind::InvalidData,
];
const SUBMODULE_GITDIR_UNOWNED_REASON: &str =
    "submodule Git directory is not owned by this repository";

struct Discovery<'repo> {
    configured: BTreeMap<String, Configured>,
    head_gitlinks: BTreeMap<String, Oid>,
    index_gitlinks: BTreeMap<String, IndexStages>,
    issues: Vec<SubmoduleIssue>,
    truncation: Option<SubmoduleTruncation>,
    index: Option<Index>,
    head_unborn: bool,
    head_tree: Option<Tree<'repo>>,
}

struct Configured {
    name: String,
    url: Option<SubmoduleUrl>,
    url_refusal: Option<SubmoduleUrlRefusal>,
}

#[derive(Default)]
struct IndexStages {
    staged: Option<Oid>,
    base: Option<Oid>,
    ours: Option<Oid>,
    theirs: Option<Oid>,
}

pub fn list_submodules<F>(repo_path: &str, checkpoint: F) -> Result<SubmoduleListing, Error>
where
    F: Fn() -> Result<(), Error>,
{
    match scan_submodules(repo_path, &checkpoint) {
        Err(error) if is_budget_exhausted(&error, SCAN_OPERATION) => Ok(SubmoduleListing {
            entries: Vec::new(),
            truncation: Some(SubmoduleTruncation::MetadataBudgetExhausted),
            issues: Vec::new(),
            address_base: address::address_base(&open_repository(repo_path)?)?,
        }),
        outcome => outcome,
    }
}

fn scan_submodules(
    repo_path: &str,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<SubmoduleListing, Error> {
    let bounded = with_deadline(checkpoint, SCAN_TIME_BUDGET, SCAN_OPERATION);
    let checkpoint: &dyn Fn() -> Result<(), Error> = &bounded;
    checkpoint()?;
    let repository = open_repository(repo_path)?;
    let workdir = canonical_workdir(&repository)?;
    let mut discovery = discover(&repository, &workdir, checkpoint)?;

    let mut paths: Vec<String> = discovery.configured.keys().cloned().collect();
    for path in discovery.head_gitlinks.keys().chain(discovery.index_gitlinks.keys()) {
        paths.push(path.clone());
    }
    paths.sort();
    paths.dedup();
    if paths.len() > MAX_SUBMODULE_ENTRIES {
        paths.truncate(MAX_SUBMODULE_ENTRIES);
        discovery.truncation.get_or_insert(SubmoduleTruncation::EntryBudgetExhausted);
    }

    let tree = discovery.head_tree.as_ref();
    let mut resolver = Resolver::new(&workdir);
    let mut entries = Vec::with_capacity(paths.len());
    for path in paths {
        checkpoint()?;
        entries.push(entry_for(
            &repository,
            &discovery,
            tree,
            discovery.index.as_ref(),
            &mut resolver,
            &workdir,
            path,
        )?);
    }

    Ok(SubmoduleListing {
        entries,
        truncation: discovery.truncation,
        issues: discovery.issues,
        address_base: address::address_base(&repository)?,
    })
}

pub fn inspect_submodule<F>(
    repo_path: &str,
    path: &str,
    checkpoint: F,
) -> Result<SubmoduleInspection, Error>
where
    F: Fn() -> Result<(), Error>,
{
    let bounded = with_deadline(&checkpoint, SCAN_TIME_BUDGET, SCAN_OPERATION);
    let checkpoint: &dyn Fn() -> Result<(), Error> = &bounded;
    checkpoint()?;
    let repository = open_repository(repo_path)?;
    let workdir = canonical_workdir(&repository)?;
    let Some(exact) = normalized_path(path) else {
        return Err(Error::Validation { reason: UNKNOWN_PATH_REASON.to_string() });
    };

    let discovery = discover(&repository, &workdir, checkpoint)?;
    if !discovery.configured.contains_key(&exact)
        && !discovery.head_gitlinks.contains_key(&exact)
        && !discovery.index_gitlinks.contains_key(&exact)
    {
        return Err(Error::Validation { reason: UNKNOWN_PATH_REASON.to_string() });
    }

    let tree = discovery.head_tree.as_ref();
    let mut resolver = Resolver::new(&workdir);
    let entry = entry_for(
        &repository,
        &discovery,
        tree,
        discovery.index.as_ref(),
        &mut resolver,
        &workdir,
        exact.clone(),
    )?;

    checkpoint()?;
    let checkout = match &entry.presence {
        SubmodulePresence::Missing => SubmoduleCheckout::Missing,
        SubmodulePresence::Empty | SubmodulePresence::NotARepository => {
            SubmoduleCheckout::NotARepository
        }
        SubmodulePresence::Refused { reason } => SubmoduleCheckout::Refused { reason: *reason },
        SubmodulePresence::Present => {
            open_child(&repository, &workdir, &exact, &entry, &mut resolver, checkpoint)?
        }
    };

    let update_disabled = matches!(entry.metadata, SubmoduleMetadata::Configured { .. })
        && !matches!(entry.presence, SubmodulePresence::Refused { .. })
        && update_disabled_at(&repository, &exact)?;

    Ok(SubmoduleInspection { entry, checkout, update_disabled })
}

// Local metadata only; child clone/checkout is a later slice.
pub fn init_submodule(repo_path: &str, path: &str) -> Result<(), Error> {
    let repository = open_repository(repo_path)?;
    let workdir = canonical_workdir(&repository)?;
    let Some(exact) = normalized_path(path) else {
        return Err(Error::Validation { reason: UNKNOWN_PATH_REASON.to_string() });
    };
    let bounded = deadline_only(SCAN_TIME_BUDGET, SCAN_OPERATION);
    let checkpoint: &dyn Fn() -> Result<(), Error> = &bounded;
    let discovery = discover(&repository, &workdir, checkpoint)?;
    let configured = configured_entry(&discovery, &exact)?;
    require_usable_url(SUBMODULE_INIT_OPERATION, &exact, configured)?;
    let mut submodule = repository
        .find_submodule(&configured.name)
        .map_err(|error| git_err(SUBMODULE_INIT_OPERATION, error))?;
    let relative = submodule
        .url()
        .map_err(|error| git_err(SUBMODULE_INIT_OPERATION, error))?
        .is_some_and(is_relative_address);
    if relative {
        return address::record_missing_url(&repository, &submodule, &configured.name);
    }
    submodule.init(false).map_err(|error| git_err(SUBMODULE_INIT_OPERATION, error))
}

pub fn submodule_refusal_text(reason: SubmoduleRefusal) -> &'static str {
    match reason {
        SubmoduleRefusal::PathEscapesWorktree => "the path escapes the worktree",
        SubmoduleRefusal::PathIsSymlink => "the path is a symbolic link",
        SubmoduleRefusal::PathIsNotDirectory => "the path is not a directory",
        SubmoduleRefusal::PathUnreadable => "the path could not be read",
        SubmoduleRefusal::GitdirIsSymlink => "the Git directory is a symbolic link",
        SubmoduleRefusal::GitdirEscapesRepository => "the Git directory escapes the repository",
        SubmoduleRefusal::GitdirUnreadable => "the Git directory could not be read",
        SubmoduleRefusal::WorkdirNotOwnedByChild => "the working directory is not owned",
    }
}

fn configured_entry<'a>(discovery: &'a Discovery<'_>, path: &str) -> Result<&'a Configured, Error> {
    discovery
        .configured
        .get(path)
        .ok_or_else(|| Error::Validation { reason: NOT_CONFIGURED_REASON.to_string() })
}

// Refuse a side effect libgit2 would drive from a rejected url.
fn require_usable_url(
    operation: &'static str,
    path: &str,
    configured: &Configured,
) -> Result<(), Error> {
    match configured.url_refusal {
        Some(reason) => {
            Err(Error::SubmoduleUrlUnusable { operation, path: path.to_string(), reason })
        }
        None => Ok(()),
    }
}

fn configured_name(
    repository: &Repository,
    workdir: &Path,
    path: &str,
    operation: &'static str,
) -> Result<String, Error> {
    let bounded = deadline_only(SCAN_TIME_BUDGET, SCAN_OPERATION);
    let checkpoint: &dyn Fn() -> Result<(), Error> = &bounded;
    let discovery = discover(repository, workdir, checkpoint)?;
    let configured = configured_entry(&discovery, path)?;
    require_usable_url(operation, path, configured)?;
    Ok(configured.name.clone())
}

// local .git/config sync only; remote fetch stays out of scope.
pub fn sync_submodule_url(repo_path: &str, path: &str) -> Result<(), Error> {
    sync_pinned_url(repo_path, path, None)
}

fn sync_pinned_url(repo_path: &str, path: &str, pin: Option<&str>) -> Result<(), Error> {
    let repository = open_repository(repo_path)?;
    let workdir = canonical_workdir(&repository)?;
    let Some(exact) = normalized_path(path) else {
        return Err(Error::Validation { reason: UNKNOWN_PATH_REASON.to_string() });
    };
    let name = configured_name(&repository, &workdir, &exact, SUBMODULE_SYNC_OPERATION)?;
    let mut submodule = repository
        .find_submodule(&name)
        .map_err(|error| git_err(SUBMODULE_SYNC_OPERATION, error))?;
    let folder = workdir.join(&exact);
    let store = match has_git_entry(&folder)? {
        true => None,
        false => stored_module(&repository, &name, &exact)?,
    };
    if let Some(store) = &store {
        require_store_of_folder(store, &folder)?;
    }
    address::publish_url(&repository, &mut submodule, &name, &exact, store.as_deref(), pin)
}

pub fn checkout_submodule_commit(
    repo_path: &str,
    path: &str,
    commit_oid: &str,
) -> Result<(), Error> {
    let repository = open_repository(repo_path)?;
    let workdir = canonical_workdir(&repository)?;
    let Some(exact) = normalized_path(path) else {
        return Err(Error::Validation { reason: UNKNOWN_PATH_REASON.to_string() });
    };
    let name = configured_name(&repository, &workdir, &exact, SUBMODULE_CHECKOUT_OPERATION)?;
    require_owned_child_gitdir(&repository, &workdir, &exact)?;
    let isolated = require_no_agent_git_directory(&repository, &workdir, &exact)?;
    let oid = crate::validation::parse_repository_oid(&repository, commit_oid)
        .map_err(|_| Error::Validation { reason: SUBMODULE_COMMIT_INVALID_REASON.to_owned() })?;
    let child = repository
        .find_submodule(&name)
        .and_then(|submodule| submodule.open())
        .map_err(|error| git_err(SUBMODULE_CHECKOUT_OPERATION, error))?;
    let commit =
        child.find_commit(oid).map_err(|error| git_err(SUBMODULE_CHECKOUT_OPERATION, error))?;
    let _change = crate::open_change::OpenChange::begin(SUBMODULE_CHECKOUT_OPERATION)?;
    if isolated {
        check_out_without_filters(&child, &commit)?;
    } else {
        crate::checkout::safe_checkout(
            &child,
            commit.as_object(),
            commit_oid,
            crate::GitEnvironmentPolicy::ScrubInherited,
        )?;
    }
    child.set_head_detached(oid).map_err(|error| git_err(SUBMODULE_CHECKOUT_OPERATION, error))
}

pub fn update_submodule_to_recorded_commit<F>(
    repo_path: &str,
    path: &str,
    bound_source: Option<&str>,
    checkpoint: F,
) -> Result<(), Error>
where
    F: Fn() -> Result<(), Error>,
{
    update_submodule_with_credentials(
        repo_path,
        path,
        bound_source,
        &MissingCredentialSource,
        |_| checkpoint(),
    )
}

pub fn update_submodule_with_credentials<F>(
    repo_path: &str,
    path: &str,
    bound_source: Option<&str>,
    credentials: &dyn CredentialSource,
    phase_checkpoint: F,
) -> Result<(), Error>
where
    F: Fn(TransportCheckpointPhase) -> Result<(), Error>,
{
    let repository = open_repository(repo_path)?;
    let Some(exact) = normalized_path(path) else {
        return Err(Error::Validation { reason: UNKNOWN_PATH_REASON.to_string() });
    };
    let folder = canonical_workdir(&repository)?.join(exact);
    let linked = has_git_entry(&folder)?;
    let updated =
        update_submodule_in_place(repo_path, path, bound_source, credentials, phase_checkpoint);
    if updated.is_err() && !linked {
        take_back_link(&folder)?;
    }
    updated
}

fn update_submodule_in_place<F>(
    repo_path: &str,
    path: &str,
    bound_source: Option<&str>,
    credentials: &dyn CredentialSource,
    phase_checkpoint: F,
) -> Result<(), Error>
where
    F: Fn(TransportCheckpointPhase) -> Result<(), Error>,
{
    phase_checkpoint(TransportCheckpointPhase::BeforeDispatch)?;
    let checkpoint = || phase_checkpoint(TransportCheckpointPhase::FetchBeforeTipUpdate);
    let repository = open_repository(repo_path)?;
    let workdir = canonical_workdir(&repository)?;
    let Some(exact) = normalized_path(path) else {
        return Err(Error::Validation { reason: UNKNOWN_PATH_REASON.to_string() });
    };
    let name = configured_name(&repository, &workdir, &exact, SUBMODULE_UPDATE_OPERATION)?;
    let mut submodule = repository
        .find_submodule(&name)
        .map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error))?;
    require_owned_child_gitdir(&repository, &workdir, &exact)?;
    let isolated = require_no_agent_git_directory(&repository, &workdir, &exact)?;
    let url = resolved_submodule_url(&repository, &submodule)?;
    let endpoint = classify_remote_url(&url, Some(remote_base(&repository)))?;
    let source = match bound_source {
        Some(source) => source,
        None => &url,
    };
    let relinked = relink_module_store(&repository, &workdir, &name, &exact, &url, source)?;
    match bound_source {
        Some(source) => {
            let status = repository
                .submodule_status(&name, SubmoduleIgnore::Unspecified)
                .map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error))?;
            let child = workdir.join(&exact);
            let missing_checkout = match child.symlink_metadata() {
                Ok(_) => false,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
                Err(error) => return Err(repository_directory_error(&child, error)),
            };
            update_submodule_from_bound_source(
                &repository,
                &mut submodule,
                &exact,
                source,
                !relinked && (missing_checkout || status.is_wd_uninitialized()),
                isolated,
                &checkpoint,
            )
        }
        None => {
            require_parent_source_url(&repository, &url)?;
            if matches!(endpoint, RemoteEndpoint::Local) {
                let source_path = filesystem_remote_path(&url, Some(remote_base(&repository)))?
                    .ok_or_else(|| Error::Validation {
                        reason: SUBMODULE_URL_MISSING_REASON.to_owned(),
                    })?;
                let source = source_path.to_str().ok_or_else(|| {
                    Error::RepositoryPathUnavailable { path: source_path.clone() }
                })?;
                let status = repository
                    .submodule_status(&name, SubmoduleIgnore::Unspecified)
                    .map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error))?;
                let child = workdir.join(&exact);
                let missing_checkout = match child.symlink_metadata() {
                    Ok(_) => false,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
                    Err(error) => return Err(repository_directory_error(&child, error)),
                };
                return update_submodule_from_bound_source(
                    &repository,
                    &mut submodule,
                    &exact,
                    source,
                    !relinked && (missing_checkout || status.is_wd_uninitialized()),
                    isolated,
                    &checkpoint,
                );
            }
            if let Some(source) = submodule_update_source(repo_path, path)?
                && source != url
            {
                return Err(source_rewritten());
            }
            match submodule.open() {
                Ok(child) => {
                    require_no_source_rewrite(&child, &url)?;
                    download_missing_recorded_objects(&child, &submodule, &url, credentials)?;
                    checkpoint()?;
                    return check_out_recorded(&submodule, isolated);
                }
                Err(error) if error.code() == ErrorCode::NotFound => {
                    let folder = workdir.join(&exact);
                    require_real_parent(&folder)?;
                    require_empty_folder(&folder)?;
                    std::fs::create_dir_all(&folder)
                        .map_err(|error| repository_directory_error(&folder, error))?;
                }
                Err(error) => return Err(git_err(SUBMODULE_UPDATE_OPERATION, error)),
            }
            checkpoint()?;
            if !is_ssh(&url)? {
                let mut options = SubmoduleUpdateOptions::new();
                options.checkout(without_checkout());
                match submodule.update(false, Some(&mut options)) {
                    Ok(()) => return check_out_recorded(&submodule, isolated),
                    Err(error) => {
                        let classified = RemoteSession::classifier(
                            &url,
                            &MissingCredentialSource,
                            Some(remote_base(&repository)),
                        )?
                        .error(SUBMODULE_UPDATE_OPERATION, error);
                        if !matches!(classified, Error::Authentication { .. }) {
                            return Err(classified);
                        }
                        relink_module_store(&repository, &workdir, &name, &exact, &url, source)?;
                    }
                }
            }
            submodule.reload(true).map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error))?;
            let context = SshContext::new(&repository, GitEnvironmentPolicy::ScrubInherited);
            let session = RemoteSession::open(&url, credentials, RemoteIntent::Fetch, context)?;
            let remote = repository
                .remote_anonymous(&url)
                .map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error))?;
            let (callbacks, proxy) = session.connection_options(&remote, RemoteIntent::Fetch)?;
            let mut fetch = FetchOptions::new();
            fetch.remote_callbacks(callbacks).proxy_options(proxy);
            let mut options = SubmoduleUpdateOptions::new();
            options.fetch(fetch).checkout(without_checkout());
            submodule.update(false, Some(&mut options)).map_err(|error| {
                let error = session.error(SUBMODULE_UPDATE_OPERATION, error);
                match error {
                    Error::Authentication { host, username } if !session.credential_attempted() => {
                        Error::MissingCredential { host, username }
                    }
                    error => error,
                }
            })?;
            session.release()?;
            check_out_recorded(&submodule, isolated)
        }
    }
}

fn without_checkout() -> CheckoutBuilder<'static> {
    let mut checkout = CheckoutBuilder::new();
    checkout.dry_run();
    checkout
}

fn holds_files(folder: &Path) -> Result<bool, Error> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(repository_directory_error(folder, error)),
    };
    for entry in entries {
        let entry = entry.map_err(|error| repository_directory_error(folder, error))?;
        if entry.file_name() != GIT_DIRECTORY {
            return Ok(true);
        }
    }
    Ok(false)
}

fn require_empty_folder(folder: &Path) -> Result<(), Error> {
    if holds_files(folder)? {
        return Err(Error::Validation { reason: SUBMODULE_FOLDER_NOT_EMPTY.to_owned() });
    }
    Ok(())
}

fn holds_agent_marker(outer: &Path) -> Result<bool, Error> {
    let entry = outer.join(GIT_DIRECTORY);
    let git_directory = match std::fs::read_to_string(&entry) {
        Ok(text) => match text.trim_end().strip_prefix(GITDIR_PREFIX) {
            Some(value) => outer.join(value.trim()),
            None => return Ok(false),
        },
        Err(error) if error.kind() == std::io::ErrorKind::IsADirectory => entry,
        Err(error) if UNUSABLE_GIT_ENTRY_KINDS.contains(&error.kind()) => return Ok(false),
        Err(error) => return Err(repository_directory_error(&entry, error)),
    };
    let marker = git_directory.join(crate::agent_worktrees::ADMIN_MARKER_FILE);
    match marker.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(error) if UNUSABLE_GIT_ENTRY_KINDS.contains(&error.kind()) => Ok(false),
        Err(error) => Err(repository_directory_error(&marker, error)),
    }
}

fn link_git_directory(folder: &Path, git_directory: &Path) -> Result<(), Error> {
    std::fs::create_dir_all(folder).map_err(|error| repository_directory_error(folder, error))?;
    let link = folder.join(GIT_DIRECTORY);
    let canonical = git_directory
        .canonicalize()
        .map_err(|error| repository_directory_error(git_directory, error))?;
    let target = canonical
        .to_str()
        .ok_or_else(|| Error::RepositoryPathUnavailable { path: canonical.clone() })?;
    std::fs::write(&link, format!("{GITDIR_PREFIX} {target}\n"))
        .map_err(|error| repository_directory_error(&link, error))
}

fn move_git_directory(folder: &Path, git_directory: &Path) -> Result<(), Error> {
    let failed = |error| repository_directory_error(git_directory, error);
    if let Some(parent) = git_directory.parent() {
        std::fs::create_dir_all(parent).map_err(failed)?;
    }
    std::fs::rename(folder.join(GIT_DIRECTORY), git_directory).map_err(failed)?;
    link_git_directory(folder, git_directory)
}

fn has_git_entry(folder: &Path) -> Result<bool, Error> {
    let entry = folder.join(GIT_DIRECTORY);
    match entry.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(false)
        }
        Err(error) => Err(repository_directory_error(&entry, error)),
    }
}

fn take_back_link(folder: &Path) -> Result<(), Error> {
    if !has_git_entry(folder)? {
        return Ok(());
    }
    let link = folder.join(GIT_DIRECTORY);
    let failed = |error| repository_directory_error(&link, error);
    if link.symlink_metadata().map_err(failed)?.is_file() && !holds_files(folder)? {
        std::fs::remove_file(&link).map_err(failed)?;
    }
    Ok(())
}

fn stored_module(
    repository: &Repository,
    name: &str,
    path: &str,
) -> Result<Option<PathBuf>, Error> {
    let modules = repository.path().join(SUBMODULE_MODULES_DIR);
    let declared =
        repository.submodules().map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error))?;
    let taken = declared.iter().any(|other| other.name_bytes() == path.as_bytes());
    let fallback = (!taken).then(|| modules.join(path));
    for store in std::iter::once(modules.join(name)).chain(fallback) {
        let config = store.join(STORE_CONFIG_FILE);
        match config.symlink_metadata() {
            Ok(_) => return Ok(Some(store)),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) => {}
            Err(error) => return Err(repository_directory_error(&config, error)),
        }
    }
    Ok(None)
}

fn require_real_parent(folder: &Path) -> Result<(), Error> {
    for parent in folder.ancestors() {
        match parent.canonicalize() {
            Ok(real) if real == parent => return Ok(()),
            Ok(_) => {
                return Err(Error::Validation {
                    reason: SUBMODULE_GITDIR_UNOWNED_REASON.to_owned(),
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(repository_directory_error(parent, error)),
        }
    }
    Ok(())
}

fn relink_module_store(
    repository: &Repository,
    workdir: &Path,
    name: &str,
    path: &str,
    url: &str,
    source: &str,
) -> Result<bool, Error> {
    let folder = workdir.join(path);
    if has_git_entry(&folder)? {
        return Ok(false);
    }
    let Some(store) = stored_module(repository, name, path)? else {
        return Ok(false);
    };
    require_real_parent(&folder)?;
    require_empty_folder(&folder)?;
    require_parent_source_url(repository, source)?;
    link_git_directory(&folder, &store)?;
    require_owned_child_gitdir(repository, workdir, path)?;
    require_store_address(repository, &store, url, source)?;
    adopt_module_store(&store, &folder)?;
    Ok(true)
}

fn require_store_address(
    repository: &Repository,
    store: &Path,
    url: &str,
    source: &str,
) -> Result<(), Error> {
    let failed = |error| git_err(SUBMODULE_UPDATE_OPERATION, error);
    let config = Config::open(&store.join(STORE_CONFIG_FILE)).map_err(failed)?;
    let origin = match config.get_string(ORIGIN_URL_CONFIG_KEY) {
        Ok(origin) => origin,
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(()),
        Err(error) => return Err(failed(error)),
    };
    if origin == url || origin == source {
        return Ok(());
    }
    match filesystem_remote_path(url, Some(remote_base(repository)))? {
        Some(local) if local == Path::new(&origin) => Ok(()),
        _ => Err(Error::Validation { reason: SUBMODULE_STORE_ADDRESS.to_owned() }),
    }
}

fn require_store_of_folder(store: &Path, folder: &Path) -> Result<Option<Config>, Error> {
    let failed = |error| git_err(SUBMODULE_UPDATE_OPERATION, error);
    let shared = Config::open(&store.join(STORE_CONFIG_FILE)).map_err(failed)?;
    let layered = match shared.get_bool(WORKTREE_CONFIG_EXTENSION) {
        Ok(layered) => layered,
        Err(error) if error.code() == ErrorCode::NotFound => false,
        Err(error) => return Err(failed(error)),
    };
    let layer = layered.then_some(STORE_WORKTREE_CONFIG_FILE);
    for file in layer.into_iter().chain([STORE_CONFIG_FILE]) {
        let config = Config::open(&store.join(file)).map_err(failed)?;
        let recorded = match config.get_path(WORKTREE_CONFIG_KEY) {
            Ok(recorded) => store.join(recorded),
            Err(error) if error.code() == ErrorCode::NotFound => continue,
            Err(error) => return Err(failed(error)),
        };
        return match recorded.canonicalize() {
            Ok(real) if real == folder => Ok(None),
            Ok(_) => Err(Error::Validation { reason: SUBMODULE_STORE_FOREIGN.to_owned() }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Some(config)),
            Err(error) => Err(repository_directory_error(&recorded, error)),
        };
    }
    Ok(None)
}

fn require_nothing_staged(store: &Path) -> Result<(), Error> {
    let failed = |error| git_err(SUBMODULE_UPDATE_OPERATION, error);
    let index = store.join(STORE_INDEX_FILE);
    match index.symlink_metadata() {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(repository_directory_error(&index, error)),
    }
    let child = Repository::open_bare(store).map_err(failed)?;
    let head = match child.head() {
        Ok(head) => Some(head.peel_to_tree().map_err(failed)?),
        Err(error) if error.code() == ErrorCode::UnbornBranch => None,
        Err(error) => return Err(failed(error)),
    };
    let staged = child.diff_tree_to_index(head.as_ref(), None, None).map_err(failed)?;
    if staged.deltas().len() > 0 {
        return Err(Error::Validation { reason: SUBMODULE_STORE_STAGED.to_owned() });
    }
    Ok(())
}

fn require_work_folder(folder: &Path) -> Result<(), Error> {
    let child = open_repository_path(folder)?;
    let real = child
        .workdir()
        .map(Path::canonicalize)
        .transpose()
        .map_err(|error| repository_directory_error(folder, error))?;
    if real.as_deref() != Some(folder) {
        return Err(Error::Validation { reason: SUBMODULE_STORE_FOREIGN.to_owned() });
    }
    Ok(())
}

fn adopt_module_store(store: &Path, folder: &Path) -> Result<(), Error> {
    let moved = require_store_of_folder(store, folder)?;
    require_nothing_staged(store)?;
    if let Some(mut config) = moved {
        let target = folder
            .to_str()
            .ok_or_else(|| Error::RepositoryPathUnavailable { path: folder.to_path_buf() })?;
        config
            .set_str(WORKTREE_CONFIG_KEY, target)
            .map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error))?;
    }
    require_work_folder(folder)?;
    let index = store.join(STORE_INDEX_FILE);
    match std::fs::remove_file(&index) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(repository_directory_error(&index, error)),
    }
}

fn require_no_agent_git_directory(
    repository: &Repository,
    workdir: &Path,
    path: &str,
) -> Result<bool, Error> {
    let refused = || Error::Validation { reason: SUBMODULE_AGENT_GITDIR.to_owned() };
    if !crate::agent_worktrees::is_managed_filter_worktree(repository)? {
        for outer in workdir.ancestors().skip(1) {
            if holds_agent_marker(outer)? {
                return Err(refused());
            }
        }
        return Ok(false);
    }
    let folder = workdir.join(path);
    match folder.join(GIT_DIRECTORY).symlink_metadata() {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(repository_directory_error(&folder, error)),
    }
    let child = open_repository_path(&folder)?;
    let modules = repository.path().join(SUBMODULE_MODULES_DIR);
    let modules = match modules.canonicalize() {
        Ok(modules) => modules,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Err(refused()),
        Err(error) => return Err(repository_directory_error(&modules, error)),
    };
    let git_directory = child
        .path()
        .canonicalize()
        .map_err(|error| repository_directory_error(child.path(), error))?;
    if !git_directory.starts_with(modules) {
        return Err(refused());
    }
    Ok(true)
}

fn check_out_without_filters(child: &Repository, commit: &git2::Commit<'_>) -> Result<(), Error> {
    let failed = |error| git_err(SUBMODULE_UPDATE_OPERATION, error);
    let folder = child
        .workdir()
        .ok_or_else(|| Error::Validation { reason: SUBMODULE_GITDIR_UNOWNED_REASON.to_owned() })?;
    let recreate = child.index().map_err(failed)?.is_empty() || !holds_files(folder)?;
    let mut checkout = CheckoutBuilder::new();
    checkout.safe().overwrite_ignored(false).recreate_missing(recreate);
    match require_unfiltered_checkout(child, Some(commit.as_object()), None, &checkout) {
        Err(Error::CheckoutFilterUnavailable { driver, .. }) => {
            return Err(Error::CheckoutFilterUnavailable {
                driver,
                reason: CheckoutFilterRefusal::IsolatedWorktree,
            });
        }
        gated => gated?,
    }
    .checkout_tree(commit.as_object(), Some(&mut checkout))
    .map_err(failed)
}

fn check_out_recorded(submodule: &Submodule<'_>, isolated: bool) -> Result<(), Error> {
    let failed = |error| git_err(SUBMODULE_UPDATE_OPERATION, error);
    let recorded = submodule
        .index_id()
        .ok_or_else(|| Error::Validation { reason: SUBMODULE_INDEX_MISSING_REASON.to_owned() })?;
    let child = submodule.open().map_err(failed)?;
    let commit = child.find_commit(recorded).map_err(failed)?;
    if stands_on(&child, recorded)? {
        return Ok(());
    }
    let _change = crate::open_change::OpenChange::begin(SUBMODULE_UPDATE_OPERATION)?;
    materialize_commit(&child, &commit, isolated)?;
    child.set_head_detached(recorded).map_err(failed)
}

fn stands_on(child: &Repository, recorded: git2::Oid) -> Result<bool, Error> {
    let failed = |error| git_err(SUBMODULE_UPDATE_OPERATION, error);
    let head = match child.head() {
        Ok(head) => head.target(),
        Err(error) if error.code() == ErrorCode::UnbornBranch => return Ok(false),
        Err(error) => return Err(failed(error)),
    };
    let Some(folder) = child.workdir() else { return Ok(false) };
    Ok(head == Some(recorded) && !child.index().map_err(failed)?.is_empty() && holds_files(folder)?)
}

fn update_disabled(config: &Config, submodule: &Submodule<'_>, name: &str) -> Result<bool, Error> {
    match config.get_str(&format!("submodule.{name}.update")) {
        Ok(strategy) => Ok(strategy == UPDATE_STRATEGY_NONE),
        Err(error) if error.code() == ErrorCode::NotFound => {
            Ok(matches!(submodule.update_strategy(), SubmoduleUpdate::None))
        }
        Err(error) => Err(git_err(SUBMODULE_UPDATE_OPERATION, error)),
    }
}

pub fn submodule_update_disabled(repo_path: &str, path: &str) -> Result<bool, Error> {
    update_disabled_at(&open_repository(repo_path)?, path)
}

fn update_disabled_at(repository: &Repository, path: &str) -> Result<bool, Error> {
    let failed = |error| git_err(SUBMODULE_UPDATE_OPERATION, error);
    let config = repository.config().and_then(|mut config| config.snapshot()).map_err(failed)?;
    let submodule = match repository.find_submodule(path) {
        Ok(submodule) => submodule,
        Err(error) if matches!(error.code(), ErrorCode::NotFound | ErrorCode::Exists) => {
            return Ok(false);
        }
        Err(error) => return Err(failed(error)),
    };
    update_disabled(&config, &submodule, submodule.name().map_err(failed)?)
}

pub fn submodules_to_update(
    repo_path: &str,
    listing: &SubmoduleListing,
) -> Result<Vec<String>, Error> {
    let failed = |error| git_err(SUBMODULE_UPDATE_OPERATION, error);
    let repository = open_repository(repo_path)?;
    let config = repository.config().and_then(|mut config| config.snapshot()).map_err(failed)?;
    let mut patterns = Vec::new();
    let mut entries = config.entries(Some(ACTIVE_PATTERNS_KEY)).map_err(failed)?;
    while let Some(entry) = entries.next() {
        patterns.push(entry.map_err(failed)?.value().map_err(failed)?.to_owned());
    }
    let active = PathspecSet::parse(&patterns)?;
    let mut paths = Vec::new();
    for entry in &listing.entries {
        if matches!(entry.index_pin, SubmoduleIndexPin::Absent | SubmoduleIndexPin::NotGitlink) {
            continue;
        }
        if let SubmoduleMetadata::Configured { name, .. } = &entry.metadata {
            let submodule = repository.find_submodule(name).map_err(failed)?;
            if update_disabled(&config, &submodule, name)? {
                continue;
            }
            let selected = match config.get_bool(&format!("submodule.{name}.active")) {
                Ok(selected) => selected,
                Err(error) if error.code() == ErrorCode::NotFound => {
                    patterns.is_empty() || active.selects(&repository, entry.path.as_bytes())?
                }
                Err(error) => return Err(failed(error)),
            };
            if !selected {
                continue;
            }
        }
        paths.push(entry.path.clone());
    }
    Ok(paths)
}

fn materialize_commit(
    child: &Repository,
    commit: &git2::Commit<'_>,
    isolated: bool,
) -> Result<(), Error> {
    let failed = |error| git_err(SUBMODULE_UPDATE_OPERATION, error);
    let environment = GitEnvironmentPolicy::ScrubInherited;
    if isolated {
        check_out_without_filters(child, commit)
    } else if child.index().map_err(failed)?.is_empty() {
        let tree = commit.tree().map_err(failed)?;
        crate::checkout_filters::materialize_from(
            child,
            None,
            &tree,
            environment,
            &[],
            &BTreeSet::new(),
        )
    } else {
        crate::checkout::safe_checkout(
            child,
            commit.as_object(),
            &commit.id().to_string(),
            environment,
        )
    }
}

pub fn submodule_credential_identity(
    repo_path: &str,
    path: &str,
) -> Result<Option<crate::RemoteIdentity>, Error> {
    let repository = open_repository(repo_path)?;
    let workdir = canonical_workdir(&repository)?;
    let exact = normalized_path(path)
        .ok_or_else(|| Error::Validation { reason: UNKNOWN_PATH_REASON.to_owned() })?;
    let name = configured_name(&repository, &workdir, &exact, SUBMODULE_UPDATE_OPERATION)?;
    let submodule = repository
        .find_submodule(&name)
        .map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error))?;
    crate::remote_credential_identity(&resolved_submodule_url(&repository, &submodule)?)
}

fn resolved_submodule_url(
    repository: &Repository,
    submodule: &Submodule<'_>,
) -> Result<String, Error> {
    let failed = |error| git_err(SUBMODULE_UPDATE_OPERATION, error);
    let url = submodule
        .url()
        .map_err(failed)?
        .ok_or_else(|| Error::Validation { reason: SUBMODULE_URL_MISSING_REASON.to_owned() })?;
    if !is_relative_address(url) {
        return Ok(url.to_owned());
    }
    address::recorded_address(repository, url)
}

fn child_remote_name(child: &Repository) -> Result<String, Error> {
    let head = match child.head() {
        Ok(head) if head.is_branch() => head,
        Ok(_) => return Ok(SUBMODULE_DEFAULT_REMOTE.to_owned()),
        Err(error) if error.code() == ErrorCode::UnbornBranch => {
            return Ok(SUBMODULE_DEFAULT_REMOTE.to_owned());
        }
        Err(error) => return Err(git_err(SUBMODULE_UPDATE_OPERATION, error)),
    };
    let name = head
        .name()
        .map_err(|_| Error::Validation { reason: SUBMODULE_REMOTE_NAME_INVALID.to_string() })?;
    match child.branch_upstream_remote(name) {
        Ok(remote) => remote
            .as_str()
            .map(str::to_owned)
            .map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error)),
        Err(error) if error.code() == ErrorCode::NotFound => {
            Ok(SUBMODULE_DEFAULT_REMOTE.to_owned())
        }
        Err(error) => Err(git_err(SUBMODULE_UPDATE_OPERATION, error)),
    }
}

fn require_owned_child_gitdir(
    repository: &Repository,
    workdir: &Path,
    path: &str,
) -> Result<(), Error> {
    let child_path = workdir.join(path);
    match child_path.symlink_metadata() {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(Error::Validation { reason: SUBMODULE_GITDIR_UNOWNED_REASON.to_owned() });
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(repository_directory_error(&child_path, error)),
    }
    let child_workdir = match child_path.canonicalize() {
        Ok(canonical) if canonical.starts_with(workdir) && canonical != workdir => Some(canonical),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Ok(_) | Err(_) => {
            return Err(Error::Validation { reason: SUBMODULE_GITDIR_UNOWNED_REASON.to_owned() });
        }
    };
    let marker = child_path.join(GIT_DIRECTORY);
    match marker.symlink_metadata() {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(());
        }
        Err(_) => {
            return Err(Error::Validation { reason: SUBMODULE_GITDIR_UNOWNED_REASON.to_owned() });
        }
    }
    let child_workdir = child_workdir
        .ok_or_else(|| Error::Validation { reason: SUBMODULE_GITDIR_UNOWNED_REASON.to_owned() })?;
    let mut resolver = Resolver::new(workdir);
    let checkpoint = deadline_only(SCAN_TIME_BUDGET, SCAN_OPERATION);
    validated_gitdir(repository, &child_workdir, path, &mut resolver, &checkpoint)?
        .map_err(|_| Error::Validation { reason: SUBMODULE_GITDIR_UNOWNED_REASON.to_owned() })?;
    Ok(())
}

fn update_submodule_from_bound_source(
    repository: &Repository,
    submodule: &mut Submodule<'_>,
    path: &str,
    source: &str,
    uninitialized: bool,
    isolated: bool,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<(), Error> {
    let workdir = canonical_workdir(repository)?;
    let source_path = Path::new(source);
    let canonical = source_path
        .canonicalize()
        .map_err(|_| Error::RepositoryPathUnavailable { path: source_path.to_path_buf() })?;
    if canonical != source_path {
        return Err(Error::RepositoryPathUnavailable { path: source_path.to_path_buf() });
    }
    let recorded = submodule
        .index_id()
        .ok_or_else(|| Error::Validation { reason: SUBMODULE_INDEX_MISSING_REASON.to_owned() })?;
    if is_ssh(source)? {
        return Err(Error::RemoteTransport { reason: SUBMODULE_SSH_SOURCE_UNSUPPORTED });
    }
    checkpoint()?;
    let folder = workdir.join(path);
    let module = repository.path().join(SUBMODULE_MODULES_DIR).join(path);
    if uninitialized {
        require_parent_source_url(repository, source)?;
        let rewritten = Cell::new(false);
        let deadline = Instant::now() + SUBMODULE_FETCH_TIME_BUDGET;
        let failure = Rc::new(Cell::new(None));
        let cloned = {
            let mut builder = git2::build::RepoBuilder::new();
            builder.clone_local(git2::build::CloneLocal::None);
            builder.with_checkout(without_checkout());
            let mut callbacks = RemoteCallbacks::new();
            let transfer_failure = Rc::clone(&failure);
            callbacks.transfer_progress(move |_| {
                fetch_checkpoint(deadline, checkpoint, &transfer_failure)
            });
            let sideband_failure = Rc::clone(&failure);
            callbacks.sideband_progress(move |_| {
                fetch_checkpoint(deadline, checkpoint, &sideband_failure)
            });
            let mut options = FetchOptions::new();
            options.remote_callbacks(callbacks);
            builder.fetch_options(options);
            builder.remote_create(|child, name, url| {
                let remote = child.remote(name, url)?;
                if url != source || remote.url()? != source {
                    rewritten.set(true);
                    return Err(git2::Error::from_str(SUBMODULE_SOURCE_REWRITTEN_REASON));
                }
                Ok(remote)
            });
            builder.clone(source, &folder)
        };
        if rewritten.get() {
            return Err(source_rewritten());
        }
        if let Some(error) = failure.take() {
            return Err(error);
        }
        cloned.map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error))?;
        if isolated {
            move_git_directory(&folder, &module)?;
        }
        submodule.reload(true).map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error))?;
        checkpoint()?;
        if Instant::now() >= deadline {
            return Err(Error::Validation { reason: SUBMODULE_FETCH_TIMEOUT_REASON.to_owned() });
        }
    } else {
        let child = submodule.open().map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error))?;
        match child.find_commit(recorded) {
            Ok(_) => {}
            Err(error) if error.code() == ErrorCode::NotFound => {
                require_parent_source_url(repository, source)?;
                require_no_source_rewrite(&child, source)?;
                let mut remote = child
                    .remote_anonymous(source)
                    .map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error))?;
                require_bound_source_url(&remote, source)?;
                download_bound_source(&mut remote, checkpoint)?;
            }
            Err(error) => return Err(git_err(SUBMODULE_UPDATE_OPERATION, error)),
        }
    }
    checkpoint()?;
    check_out_recorded(submodule, isolated)
}

fn download_missing_recorded_objects(
    child: &Repository,
    submodule: &Submodule<'_>,
    url: &str,
    credentials: &dyn CredentialSource,
) -> Result<(), Error> {
    let recorded = submodule
        .index_id()
        .ok_or_else(|| Error::Validation { reason: SUBMODULE_INDEX_MISSING_REASON.to_owned() })?;
    match child.find_commit(recorded) {
        Ok(_) => return Ok(()),
        Err(error) if error.code() == ErrorCode::NotFound => {}
        Err(error) => return Err(git_err(SUBMODULE_UPDATE_OPERATION, error)),
    }
    if !is_ssh(url)? {
        let mut anonymous = child
            .remote_anonymous(url)
            .map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error))?;
        let Err(error) = anonymous.download(&SUBMODULE_FETCH_REFS, None) else {
            return Ok(());
        };
        let classified =
            RemoteSession::classifier(url, &MissingCredentialSource, Some(remote_base(child)))?
                .error(SUBMODULE_UPDATE_OPERATION, error);
        if !matches!(classified, Error::Authentication { .. }) {
            return Err(classified);
        }
    }
    let context = SshContext::new(child, GitEnvironmentPolicy::ScrubInherited);
    let session = RemoteSession::open(url, credentials, RemoteIntent::Fetch, context)?;
    let mut authenticated =
        child.remote_anonymous(url).map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error))?;
    let (callbacks, proxy) = session.connection_options(&authenticated, RemoteIntent::Fetch)?;
    let mut fetch = FetchOptions::new();
    fetch.remote_callbacks(callbacks).proxy_options(proxy);
    let (downloaded, closed) =
        download_and_disconnect(&mut authenticated, &SUBMODULE_FETCH_REFS, fetch);
    downloaded.map_err(|error| match session.error(SUBMODULE_UPDATE_OPERATION, error) {
        Error::Authentication { host, username } if !session.credential_attempted() => {
            Error::MissingCredential { host, username }
        }
        error => error,
    })?;
    closed.map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error))?;
    session.release()
}

fn download_bound_source(
    remote: &mut Remote<'_>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<(), Error> {
    checkpoint()?;
    let deadline = Instant::now() + SUBMODULE_FETCH_TIME_BUDGET;
    let failure = Rc::new(Cell::new(None));
    let mut callbacks = RemoteCallbacks::new();
    let transfer_failure = Rc::clone(&failure);
    callbacks.transfer_progress(move |_| fetch_checkpoint(deadline, checkpoint, &transfer_failure));
    let sideband_failure = Rc::clone(&failure);
    callbacks.sideband_progress(move |_| fetch_checkpoint(deadline, checkpoint, &sideband_failure));
    let mut options = FetchOptions::new();
    options.remote_callbacks(callbacks);
    let (outcome, closed) = download_and_disconnect(remote, &SUBMODULE_FETCH_REFS, options);
    if let Some(error) = failure.take() {
        return Err(error);
    }
    outcome.and(closed).map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error))?;
    checkpoint()?;
    if Instant::now() >= deadline {
        return Err(Error::Validation { reason: SUBMODULE_FETCH_TIMEOUT_REASON.to_owned() });
    }
    Ok(())
}

fn fetch_checkpoint(
    deadline: Instant,
    checkpoint: &dyn Fn() -> Result<(), Error>,
    failure: &Cell<Option<Error>>,
) -> bool {
    match checkpoint() {
        Err(error) => {
            failure.set(Some(error));
            false
        }
        Ok(()) if Instant::now() >= deadline => {
            failure
                .set(Some(Error::Validation { reason: SUBMODULE_FETCH_TIMEOUT_REASON.to_owned() }));
            false
        }
        Ok(()) => true,
    }
}

fn require_parent_source_url(repository: &Repository, source: &str) -> Result<(), Error> {
    require_no_source_rewrite(repository, source)?;
    let remote = repository
        .remote_anonymous(source)
        .map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error))?;
    require_bound_source_url(&remote, source)
}

fn require_no_source_rewrite(repository: &Repository, source: &str) -> Result<(), Error> {
    let config = repository.config().map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error))?;
    let mut entries =
        config.entries(None).map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error))?;
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error))?;
        let name = entry.name().map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error))?;
        let Some((section, key)) = name.rsplit_once('.') else {
            continue;
        };
        if !section.starts_with(URL_CONFIG_PREFIX) || !key.eq_ignore_ascii_case(URL_REWRITE_KEY) {
            continue;
        }
        if !entry.has_value() {
            return Err(source_rewritten());
        }
        let value = entry.value().map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error))?;
        if source.starts_with(value) {
            return Err(source_rewritten());
        }
    }
    Ok(())
}

fn require_bound_source_url(remote: &Remote<'_>, source: &str) -> Result<(), Error> {
    let resolved = remote.url().map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error))?;
    if resolved != source {
        return Err(source_rewritten());
    }
    Ok(())
}

fn source_rewritten() -> Error {
    Error::Validation { reason: SUBMODULE_SOURCE_REWRITTEN_REASON.to_owned() }
}

pub fn submodule_update_source(repo_path: &str, path: &str) -> Result<Option<String>, Error> {
    let repository = open_repository(repo_path)?;
    let workdir = canonical_workdir(&repository)?;
    let Some(exact) = normalized_path(path) else {
        return Err(Error::Validation { reason: UNKNOWN_PATH_REASON.to_string() });
    };
    let name = configured_name(&repository, &workdir, &exact, SUBMODULE_UPDATE_OPERATION)?;
    let submodule = repository
        .find_submodule(&name)
        .map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error))?;
    submodule
        .url()
        .map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error))?
        .ok_or_else(|| Error::Validation { reason: SUBMODULE_URL_MISSING_REASON.to_string() })?;
    require_owned_child_gitdir(&repository, &workdir, &exact)?;
    match submodule.open() {
        Ok(child) => {
            let remote_name = child_remote_name(&child)?;
            match child.find_remote(&remote_name) {
                Ok(remote) => {
                    let url =
                        remote.url().map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error))?;
                    Ok(Some(url.to_owned()))
                }
                Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
                Err(error) => Err(git_err(SUBMODULE_UPDATE_OPERATION, error)),
            }
        }
        Err(error) if error.code() == ErrorCode::NotFound => {
            let config =
                repository.config().map_err(|error| git_err(SUBMODULE_UPDATE_OPERATION, error))?;
            let key = format!("{SUBMODULE_CONFIG_PREFIX}{name}{SUBMODULE_URL_CONFIG_SUFFIX}");
            match config.get_string(&key) {
                Ok(url) => Ok(Some(url)),
                Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
                Err(error) => Err(git_err(SUBMODULE_UPDATE_OPERATION, error)),
            }
        }
        Err(error) => Err(git_err(SUBMODULE_UPDATE_OPERATION, error)),
    }
}

fn missing_gitmodules_section(path: &str) -> Error {
    Error::SubmoduleRemovalRefused {
        path: path.to_string(),
        reason: SubmoduleRemovalRefusal::GitmodulesSectionMissing,
    }
}

// read-only header-match check, run before any deletion so a refusal leaves the
// child worktree and index untouched.
fn require_gitmodules_section_present(
    workdir: &Path,
    path: &str,
    name: &str,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<(), Error> {
    let (_, contents) = open_gitmodules_bounded(workdir, path, checkpoint, false)?;
    if gitmodules_section_exists(&contents, name) {
        Ok(())
    } else {
        Err(missing_gitmodules_section(path))
    }
}

fn open_gitmodules_bounded(
    workdir: &Path,
    path: &str,
    checkpoint: &dyn Fn() -> Result<(), Error>,
    writable: bool,
) -> Result<(std::fs::File, Vec<u8>), Error> {
    let mut resolver = Resolver::new(workdir);
    let mode = if writable { OpenMode::ReadWrite } else { OpenMode::Read };
    let located = resolver.locate(SUBMODULE_GITMODULES_FILE, mode);
    let file = match located {
        Located::Opened(file) => file,
        Located::Absent => return Err(missing_gitmodules_section(path)),
        Located::Symlink | Located::Refused | Located::Unreadable => {
            return Err(Error::Validation { reason: SUBMODULE_GITMODULES_READ_REASON.to_string() });
        }
    };
    let contents = match read_bounded(&file, limits::MAX_GITMODULES_BYTES, checkpoint)? {
        BoundedRead::Complete(contents) => contents,
        BoundedRead::TooLarge | BoundedRead::Unreadable => {
            return Err(Error::Validation { reason: SUBMODULE_GITMODULES_READ_REASON.to_string() });
        }
    };
    Ok((file, contents))
}

fn gitmodules_section_exists(contents: &[u8], name: &str) -> bool {
    let mut remainder = contents;
    while !remainder.is_empty() {
        let (line, _terminator, rest) = split_gitmodules_line(remainder);
        let trimmed = trim_ascii_whitespace(line);
        if trimmed.first() == Some(&SUBMODULE_GITMODULES_SECTION_MARKER)
            && gitmodules_header_matches(trimmed, name)
        {
            return true;
        }
        remainder = rest;
    }
    false
}

// A name may itself contain '.' or '/'; peel the trailing
// key component instead of assuming the section has exactly two parts.
fn submodule_config_section_matches(entry_name: &str, name: &str) -> bool {
    let Some(remainder) = entry_name.strip_prefix(SUBMODULE_CONFIG_PREFIX) else {
        return false;
    };
    let Some((section, key)) = remainder.rsplit_once(CONFIG_KEY_SEPARATOR) else {
        return false;
    };
    section == name && !key.is_empty()
}

fn matching_submodule_config_keys(config: &Config, name: &str) -> Result<Vec<String>, Error> {
    let mut entries =
        config.entries(None).map_err(|error| git_err(SUBMODULE_REMOVE_OPERATION, error))?;
    let mut keys = Vec::new();
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(|error| git_err(SUBMODULE_REMOVE_OPERATION, error))?;
        let entry_name =
            entry.name().map_err(|error| git_err(SUBMODULE_REMOVE_OPERATION, error))?;
        if submodule_config_section_matches(entry_name, name) {
            keys.push(entry_name.to_string());
        }
    }
    Ok(keys)
}

fn skip_ascii_ws(input: &[u8]) -> &[u8] {
    let mut idx = 0;
    while idx < input.len() && input[idx].is_ascii_whitespace() {
        idx += 1;
    }
    &input[idx..]
}

fn strip_ci_prefix<'a>(input: &'a [u8], prefix: &[u8]) -> Option<&'a [u8]> {
    if input.len() < prefix.len() {
        return None;
    }
    let (head, tail) = input.split_at(prefix.len());
    if head.eq_ignore_ascii_case(prefix) { Some(tail) } else { None }
}

fn parse_quoted_subsection(input: &[u8]) -> Option<(Vec<u8>, &[u8])> {
    if input.first() != Some(&b'"') {
        return None;
    }
    let mut value = Vec::new();
    let mut offset = 1;
    while offset < input.len() {
        match input[offset] {
            b'\\' if offset + 1 < input.len() => {
                value.push(input[offset + 1]);
                offset += 2;
            }
            b'"' => return Some((value, &input[offset + 1..])),
            other => {
                value.push(other);
                offset += 1;
            }
        }
    }
    None
}

fn header_tail_is_comment_or_empty(rest: &[u8]) -> bool {
    let rest = skip_ascii_ws(rest);
    rest.is_empty() || matches!(rest.first(), Some(b';') | Some(b'#'))
}

// Matches `[submodule "name"]` and dotted `[submodule.name]`
// forms, arbitrary inner whitespace, and a trailing comment.
fn gitmodules_header_matches(trimmed: &[u8], name: &str) -> bool {
    let Some(rest) = trimmed.strip_prefix(b"[") else {
        return false;
    };
    let rest = skip_ascii_ws(rest);
    let Some(rest) = strip_ci_prefix(rest, SUBMODULE_GITMODULES_HEADER_KEYWORD) else {
        return false;
    };
    match rest.first() {
        Some(byte) if byte.is_ascii_whitespace() => {
            let rest = skip_ascii_ws(rest);
            let Some((subsection, rest)) = parse_quoted_subsection(rest) else {
                return false;
            };
            let rest = skip_ascii_ws(rest);
            let Some(rest) = rest.strip_prefix(b"]") else {
                return false;
            };
            subsection == name.as_bytes() && header_tail_is_comment_or_empty(rest)
        }
        Some(b'.') => {
            let rest = &rest[1..];
            let end = match rest.iter().position(|b| b.is_ascii_whitespace() || *b == b']') {
                Some(index) => index,
                None => rest.len(),
            };
            let (subsection, rest) = rest.split_at(end);
            let rest = skip_ascii_ws(rest);
            let Some(rest) = rest.strip_prefix(b"]") else {
                return false;
            };
            !subsection.is_empty()
                && subsection.eq_ignore_ascii_case(name.as_bytes())
                && header_tail_is_comment_or_empty(rest)
        }
        _ => false,
    }
}

fn trim_ascii_whitespace(input: &[u8]) -> &[u8] {
    let mut start = 0;
    while start < input.len() && input[start].is_ascii_whitespace() {
        start += 1;
    }
    let mut end = input.len();
    while end > start && input[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    &input[start..end]
}

// Splits on '\n', keeping a preceding '\r' inside the
// terminator so CRLF and a missing final newline both round-trip exactly.
fn split_gitmodules_line(input: &[u8]) -> (&[u8], &[u8], &[u8]) {
    match input.iter().position(|byte| *byte == b'\n') {
        Some(index) => {
            let terminator_start =
                if index > 0 && input[index - 1] == b'\r' { index - 1 } else { index };
            (&input[..terminator_start], &input[terminator_start..=index], &input[index + 1..])
        }
        None => (input, &input[input.len()..], &input[input.len()..]),
    }
}

// Remove only header and key=value body lines; preserve
// blank lines, comments, line endings and missing final newline.
// libgit2's Config writer normalises these bytes.
fn prepare_gitmodules_rewrite(
    workdir: &Path,
    path: &str,
    name: &str,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<(std::fs::File, Vec<u8>), Error> {
    let (file, contents) = open_gitmodules_bounded(workdir, path, checkpoint, true)?;
    let mut changed = false;
    let mut in_target_section = false;
    let mut rewritten = Vec::with_capacity(contents.len());
    let mut remainder = contents.as_slice();
    while !remainder.is_empty() {
        let (line, terminator, rest) = split_gitmodules_line(remainder);
        let trimmed = trim_ascii_whitespace(line);
        let is_header = trimmed.first() == Some(&SUBMODULE_GITMODULES_SECTION_MARKER);
        if is_header {
            if gitmodules_header_matches(trimmed, name) {
                changed = true;
                in_target_section = true;
                remainder = rest;
                continue;
            }
            in_target_section = false;
        }
        if in_target_section && !is_header {
            let is_blank_or_comment =
                trimmed.is_empty() || matches!(trimmed.first(), Some(b';') | Some(b'#'));
            if is_blank_or_comment {
                rewritten.extend_from_slice(line);
                rewritten.extend_from_slice(terminator);
            }
        } else {
            rewritten.extend_from_slice(line);
            rewritten.extend_from_slice(terminator);
        }
        remainder = rest;
    }
    if !changed {
        return Err(missing_gitmodules_section(path));
    }
    Ok((file, rewritten))
}

fn write_gitmodules_rewrite(path: &Path, rewritten: &[u8]) -> Result<(), Error> {
    crate::atomic_write::publish(path, rewritten, false).map_err(|error| Error::Validation {
        reason: format!("{SUBMODULE_GITMODULES_WRITE_REASON}: {error}"),
    })
}

// Manual deinit sequence; vendored git2 has no deinit binding.
pub fn remove_submodule(repo_path: &str, path: &str) -> Result<(), Error> {
    let repository = open_repository(repo_path)?;
    let workdir = canonical_workdir(&repository)?;
    let Some(exact) = normalized_path(path) else {
        return Err(Error::Validation { reason: UNKNOWN_PATH_REASON.to_string() });
    };
    let bounded = deadline_only(SCAN_TIME_BUDGET, SCAN_OPERATION);
    let checkpoint: &dyn Fn() -> Result<(), Error> = &bounded;
    let discovery = discover(&repository, &workdir, checkpoint)?;
    let configured = configured_entry(&discovery, &exact)?;
    let name = configured.name.clone();
    let committed = discovery.head_gitlinks.contains_key(&exact);
    require_gitmodules_section_present(&workdir, &exact, &name, checkpoint)?;

    let mut resolver = Resolver::new(&workdir);
    let entry = entry_for(
        &repository,
        &discovery,
        discovery.head_tree.as_ref(),
        discovery.index.as_ref(),
        &mut resolver,
        &workdir,
        exact.clone(),
    )?;
    match entry.presence {
        SubmodulePresence::Present => {
            let checkout =
                open_child(&repository, &workdir, &exact, &entry, &mut resolver, checkpoint)?;
            if let SubmoduleCheckout::Available { dirty, .. } = checkout
                && !matches!(dirty, SubmoduleDirty::Clean)
            {
                return Err(Error::Validation { reason: SUBMODULE_DIRTY_REASON.to_string() });
            }
        }
        SubmodulePresence::NotARepository => {
            return Err(Error::Validation {
                reason: SUBMODULE_WORKTREE_FOREIGN_REASON.to_string(),
            });
        }
        SubmodulePresence::Refused { reason } => {
            return Err(Error::Validation {
                reason: format!(
                    "{SUBMODULE_WORKTREE_REFUSED_REASON}: {}",
                    submodule_refusal_text(reason)
                ),
            });
        }
        SubmodulePresence::Missing | SubmodulePresence::Empty => {}
    }

    let (gitmodules_file, rewritten_gitmodules) =
        prepare_gitmodules_rewrite(&workdir, &exact, &name, checkpoint)?;

    let child_workdir = workdir.join(&exact);
    let canonical_child = if child_workdir.exists() {
        let canonical_child = child_workdir.canonicalize().map_err(|error| Error::Validation {
            reason: format!("{SUBMODULE_WORKTREE_REMOVE_REASON}: {error}"),
        })?;
        if canonical_child == workdir || !canonical_child.starts_with(&workdir) {
            return Err(Error::Validation {
                reason: SUBMODULE_WORKTREE_ESCAPES_REASON.to_string(),
            });
        }
        Some(canonical_child)
    } else {
        None
    };

    let _change = crate::open_change::OpenChange::begin(SUBMODULE_REMOVE_OPERATION)?;
    drop(gitmodules_file);
    write_gitmodules_rewrite(&workdir.join(SUBMODULE_GITMODULES_FILE), &rewritten_gitmodules)?;
    remove_submodule_config_entries(&repository, &name)?;

    let mut index =
        repository.index().map_err(|error| git_err(SUBMODULE_REMOVE_OPERATION, error))?;
    index
        .remove_path(Path::new(&exact))
        .map_err(|error| git_err(SUBMODULE_REMOVE_OPERATION, error))?;
    if !committed {
        add::unstage_declaration(&repository, &workdir, &mut index, &rewritten_gitmodules)?;
    }
    index.write().map_err(|error| git_err(SUBMODULE_REMOVE_OPERATION, error))?;

    let owning_modules = module_roots(&repository)
        .map_err(|_| Error::Validation { reason: SUBMODULE_MODULES_ESCAPES_REASON.to_string() })?
        .into_iter()
        .map(|root| (root.join(&name), root))
        .find(|(directory, _)| directory.exists());
    if let Some((modules_dir, modules_root)) = owning_modules {
        let canonical_root = modules_root.canonicalize().map_err(|error| Error::Validation {
            reason: format!("{SUBMODULE_MODULES_REMOVE_REASON}: {error}"),
        })?;
        let canonical_dir = modules_dir.canonicalize().map_err(|error| Error::Validation {
            reason: format!("{SUBMODULE_MODULES_REMOVE_REASON}: {error}"),
        })?;
        if canonical_dir == canonical_root || !canonical_dir.starts_with(&canonical_root) {
            return Err(Error::Validation { reason: SUBMODULE_MODULES_ESCAPES_REASON.to_string() });
        }
        std::fs::remove_dir_all(&canonical_dir).map_err(|error| Error::Validation {
            reason: format!("{SUBMODULE_MODULES_REMOVE_REASON}: {error}"),
        })?;
    }

    if let Some(canonical_child) = canonical_child {
        std::fs::remove_dir_all(&canonical_child).map_err(|error| Error::Validation {
            reason: format!("{SUBMODULE_WORKTREE_REMOVE_REASON}: {error}"),
        })?;
    }

    Ok(())
}

// init_submodule writes submodule.<name>.* into .git/config.
fn remove_submodule_config_entries(repository: &Repository, name: &str) -> Result<(), Error> {
    let mut config = repository
        .config()
        .map_err(|error| git_err(SUBMODULE_REMOVE_OPERATION, error))?
        .open_level(ConfigLevel::Local)
        .map_err(|error| git_err(SUBMODULE_REMOVE_OPERATION, error))?;
    let keys = matching_submodule_config_keys(&config, name)?;
    for key in keys {
        config.remove(&key).map_err(|error| git_err(SUBMODULE_REMOVE_OPERATION, error))?;
    }
    Ok(())
}

fn canonical_workdir(repository: &Repository) -> Result<PathBuf, Error> {
    let workdir = repository.workdir().ok_or_else(|| Error::Validation {
        reason: shared_errors::BARE_REPOSITORY_SENTENCE.to_string(),
    })?;
    workdir.canonicalize().map_err(|error| Error::Repo {
        operation: CANONICAL_ROOT_REASON,
        path: None,
        detail: error.to_string(),
    })
}

fn discover<'repo>(
    repository: &'repo Repository,
    workdir: &Path,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Discovery<'repo>, Error> {
    let mut discovery = Discovery {
        configured: BTreeMap::new(),
        head_gitlinks: BTreeMap::new(),
        index_gitlinks: BTreeMap::new(),
        issues: Vec::new(),
        truncation: None,
        index: None,
        head_unborn: false,
        head_tree: None,
    };

    if let Some(read) = read_gitmodules(workdir, checkpoint, &mut discovery.issues)? {
        if read.truncated {
            discovery.truncation.get_or_insert(SubmoduleTruncation::MetadataBudgetExhausted);
        }
        for stanza in read.stanzas {
            checkpoint()?;
            collect_configured(&mut discovery, stanza);
        }
    }

    checkpoint()?;
    match read_head(repository)? {
        Head::Tree(tree) => {
            if !collect_head_gitlinks(repository, &tree, &mut discovery.head_gitlinks, checkpoint)?
            {
                discovery.truncation.get_or_insert(SubmoduleTruncation::HeadTreeBudgetExhausted);
            }
            discovery.head_tree = Some(tree);
        }
        Head::Unborn => discovery.head_unborn = true,
        Head::Unavailable => {
            discovery.issues.push(issue(None, SubmoduleIssueReason::HeadUnreadable))
        }
    }
    checkpoint()?;
    match read_index(repository, checkpoint)? {
        IndexRead::Available { index, .. } => {
            if !collect_index_gitlinks(&index, &mut discovery.index_gitlinks, checkpoint)? {
                discovery.truncation.get_or_insert(SubmoduleTruncation::IndexBudgetExhausted);
            }
            discovery.index = Some(index);
        }
        IndexRead::TooLarge => {
            discovery.truncation.get_or_insert(SubmoduleTruncation::IndexBudgetExhausted);
            discovery.issues.push(issue(None, SubmoduleIssueReason::IndexUnreadable));
        }
        IndexRead::Unavailable => {
            discovery.issues.push(issue(None, SubmoduleIssueReason::IndexUnreadable))
        }
    }

    Ok(discovery)
}

fn collect_configured(discovery: &mut Discovery<'_>, stanza: gitmodules::RawStanza) {
    let Some(raw_path) = stanza.path else {
        discovery.issues.push(issue(None, SubmoduleIssueReason::PathRejected));
        return;
    };
    if raw_path.len() > MAX_SUBMODULE_PATH_BYTES {
        discovery.issues.push(issue(None, SubmoduleIssueReason::PathTooLong));
        return;
    }
    let Some(path) = normalized_path(&raw_path) else {
        discovery.issues.push(issue(None, SubmoduleIssueReason::PathRejected));
        return;
    };
    if path.split(PATH_SEPARATOR).count() > MAX_SUBMODULE_PATH_DEPTH {
        discovery.issues.push(issue(Some(path), SubmoduleIssueReason::PathTooDeep));
        return;
    }
    if discovery.configured.contains_key(&path) {
        discovery.issues.push(issue(Some(path), SubmoduleIssueReason::DuplicatePath));
        return;
    }
    if !submodule_name_is_safe(&stanza.name) {
        discovery.issues.push(issue(Some(path), SubmoduleIssueReason::NameRejected));
        return;
    }
    let (url, url_refusal) = match stanza.url {
        Some(raw) => match sanitized_url(&raw) {
            Ok(url) => (Some(url), None),
            Err(reason) => {
                let refusal = match reason {
                    SubmoduleIssueReason::UrlUnsupportedForm => {
                        SubmoduleUrlRefusal::UnsupportedForm
                    }
                    _ => SubmoduleUrlRefusal::Rejected,
                };
                discovery.issues.push(issue(Some(path.clone()), reason));
                (None, Some(refusal))
            }
        },
        None => (None, Some(SubmoduleUrlRefusal::Missing)),
    };
    discovery.configured.insert(path, Configured { name: stanza.name, url, url_refusal });
}

fn collect_head_gitlinks(
    repository: &Repository,
    tree: &Tree<'_>,
    gitlinks: &mut BTreeMap<String, Oid>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<bool, Error> {
    let mut overflowed = false;
    let collected = Cell::new(gitlinks.len());
    let complete = walk_bounded_tree(
        repository,
        tree,
        MAX_HEAD_TREE_ENTRIES,
        TreeDepthPolicy::Skip,
        checkpoint,
        || collected.get() >= MAX_SUBMODULE_ENTRIES,
        |root, entry| {
            if entry.filemode() != GITLINK_MODE {
                return Ok(TreeWalkResult::Ok);
            }
            let Ok(name) = std::str::from_utf8(entry.name_bytes()) else {
                overflowed = true;
                return Ok(TreeWalkResult::Ok);
            };
            if let Some(path) = normalized_path(&format!("{root}{name}")) {
                gitlinks.insert(path, entry.id());
                collected.set(gitlinks.len());
            } else {
                overflowed = true;
            }
            Ok(TreeWalkResult::Ok)
        },
    )?;
    Ok(complete && !overflowed)
}

fn collect_index_gitlinks(
    index: &Index,
    gitlinks: &mut BTreeMap<String, IndexStages>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<bool, Error> {
    let scanned = index.len().min(MAX_INDEX_ENTRIES_SCANNED);
    for position in 0..scanned {
        if position % CANCEL_CHECK_INTERVAL == 0 {
            checkpoint()?;
        }
        let Some(entry) = index.get(position) else {
            return Ok(false);
        };
        if entry.mode as i32 != GITLINK_MODE {
            continue;
        }
        let Ok(raw_path) = std::str::from_utf8(&entry.path) else {
            continue;
        };
        let Some(path) = normalized_path(raw_path) else {
            continue;
        };
        if !gitlinks.contains_key(&path) && gitlinks.len() >= MAX_SUBMODULE_ENTRIES {
            return Ok(false);
        }
        let stages = gitlinks.entry(path).or_default();
        match (entry.flags & INDEX_STAGE_MASK) >> INDEX_STAGE_SHIFT {
            0 => stages.staged = Some(entry.id),
            1 => stages.base = Some(entry.id),
            2 => stages.ours = Some(entry.id),
            3 => stages.theirs = Some(entry.id),
            _ => {}
        }
    }
    Ok(index.len() <= MAX_INDEX_ENTRIES_SCANNED)
}

fn entry_for(
    repository: &Repository,
    discovery: &Discovery<'_>,
    head_tree: Option<&Tree<'_>>,
    index: Option<&Index>,
    resolver: &mut Resolver,
    workdir: &Path,
    path: String,
) -> Result<SubmoduleEntry, Error> {
    let metadata = match discovery.configured.get(&path) {
        Some(configured) => SubmoduleMetadata::Configured {
            name: configured.name.clone(),
            url: configured.url.clone(),
        },
        None => SubmoduleMetadata::Undeclared,
    };
    let head_pin = head_pin(repository, discovery, head_tree, &path)?;
    let index_pin = index_pin(index, &path);
    let presence = probe_presence(resolver, workdir, &path);
    Ok(SubmoduleEntry { path, metadata, head_pin, index_pin, presence })
}

fn head_pin(
    repository: &Repository,
    discovery: &Discovery<'_>,
    head_tree: Option<&Tree<'_>>,
    path: &str,
) -> Result<SubmodulePin, Error> {
    if let Some(oid) = discovery.head_gitlinks.get(path) {
        return Ok(SubmodulePin::Pinned { oid: oid.to_string() });
    }
    let Some(tree) = head_tree else {
        return Ok(if discovery.head_unborn {
            SubmodulePin::Unborn
        } else {
            SubmodulePin::Unavailable
        });
    };
    let mut current = tree.clone();
    let components: Vec<_> = path.split(PATH_SEPARATOR).collect();
    for (position, component) in components.iter().enumerate() {
        let (oid, mode, kind) = match current.get_name(component) {
            Some(entry) => (entry.id(), entry.filemode(), entry.kind()),
            None => return Ok(SubmodulePin::Absent),
        };
        if position + 1 == components.len() {
            return Ok(if mode == GITLINK_MODE {
                SubmodulePin::Pinned { oid: oid.to_string() }
            } else {
                SubmodulePin::NotGitlink
            });
        }
        if kind != Some(ObjectType::Tree) {
            return Ok(SubmodulePin::Absent);
        }
        if tree_size(repository, oid)?.is_none() {
            return Ok(SubmodulePin::Unavailable);
        }
        current = repository
            .find_tree(oid)
            .map_err(|error| git_err(SUBMODULE_HEAD_TREE_OPERATION, error))?;
    }
    Ok(SubmodulePin::Unavailable)
}

fn index_pin(index: Option<&Index>, path: &str) -> SubmoduleIndexPin {
    let Some(index) = index else {
        return SubmoduleIndexPin::Unavailable;
    };
    let path = Path::new(path);
    if let Some(entry) = index.get_path(path, 0) {
        return if entry.mode as i32 == GITLINK_MODE {
            SubmoduleIndexPin::Staged { oid: entry.id.to_string() }
        } else {
            SubmoduleIndexPin::NotGitlink
        };
    }
    let stages = [index.get_path(path, 1), index.get_path(path, 2), index.get_path(path, 3)];
    if stages.iter().any(Option::is_some) {
        let pin = |position: usize| {
            stages
                .get(position)
                .and_then(Option::as_ref)
                .filter(|entry| entry.mode as i32 == GITLINK_MODE)
                .map(|entry| entry.id.to_string())
        };
        return SubmoduleIndexPin::Conflicted { base: pin(0), ours: pin(1), theirs: pin(2) };
    }
    SubmoduleIndexPin::Absent
}

fn probe_presence(resolver: &mut Resolver, _workdir: &Path, path: &str) -> SubmodulePresence {
    let directory = match resolver.locate(path, OpenMode::Read) {
        Located::Opened(file) => file,
        Located::Absent => return SubmodulePresence::Missing,
        Located::Symlink => {
            return SubmodulePresence::Refused { reason: SubmoduleRefusal::PathIsSymlink };
        }
        Located::Refused => {
            return SubmodulePresence::Refused { reason: SubmoduleRefusal::PathEscapesWorktree };
        }
        Located::Unreadable => {
            return SubmodulePresence::Refused { reason: SubmoduleRefusal::PathUnreadable };
        }
    };
    match directory.metadata() {
        Ok(metadata) if metadata.file_type().is_dir() => {}
        Ok(_) => {
            return SubmodulePresence::Refused { reason: SubmoduleRefusal::PathIsNotDirectory };
        }
        Err(_) => return SubmodulePresence::Refused { reason: SubmoduleRefusal::PathUnreadable },
    }

    let marker = format!("{path}{PATH_SEPARATOR}{GIT_DIRECTORY}");
    match resolver.locate(&marker, OpenMode::Read) {
        Located::Opened(_) => SubmodulePresence::Present,
        Located::Symlink => {
            SubmodulePresence::Refused { reason: SubmoduleRefusal::GitdirIsSymlink }
        }
        Located::Refused => {
            SubmodulePresence::Refused { reason: SubmoduleRefusal::GitdirUnreadable }
        }
        Located::Unreadable => {
            SubmodulePresence::Refused { reason: SubmoduleRefusal::GitdirUnreadable }
        }
        Located::Absent => directory_presence(&directory),
    }
}

#[cfg(unix)]
fn directory_presence(directory: &std::fs::File) -> SubmodulePresence {
    let Ok(mut entries) = rustix::fs::Dir::read_from(directory) else {
        return SubmodulePresence::Refused { reason: SubmoduleRefusal::PathUnreadable };
    };
    while let Some(entry) = entries.read() {
        let Ok(entry) = entry else {
            return SubmodulePresence::Refused { reason: SubmoduleRefusal::PathUnreadable };
        };
        if entry.file_name().to_bytes() != b"." && entry.file_name().to_bytes() != b".." {
            return SubmodulePresence::NotARepository;
        }
    }
    SubmodulePresence::Empty
}

#[cfg(not(unix))]
fn directory_presence(_directory: &std::fs::File) -> SubmodulePresence {
    SubmodulePresence::Refused { reason: SubmoduleRefusal::PathUnreadable }
}

fn open_child(
    parent: &Repository,
    workdir: &Path,
    path: &str,
    entry: &SubmoduleEntry,
    resolver: &mut Resolver,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<SubmoduleCheckout, Error> {
    let Ok(child_workdir) = workdir.join(path).canonicalize() else {
        return Ok(SubmoduleCheckout::Refused { reason: SubmoduleRefusal::PathUnreadable });
    };
    if !child_workdir.starts_with(workdir) || child_workdir == workdir {
        return Ok(SubmoduleCheckout::Refused { reason: SubmoduleRefusal::PathEscapesWorktree });
    }
    let gitdir = match validated_gitdir(parent, &child_workdir, path, resolver, checkpoint)? {
        Ok(gitdir) => gitdir,
        Err(reason) => return Ok(SubmoduleCheckout::Refused { reason }),
    };
    checkpoint()?;
    let Ok(child) = Repository::open_ext(
        &gitdir,
        RepositoryOpenFlags::NO_SEARCH | RepositoryOpenFlags::NO_DOTGIT,
        std::iter::empty::<&Path>(),
    ) else {
        return Ok(SubmoduleCheckout::Unreadable {
            reason: SubmoduleOpenFailure::NotAGitRepository,
        });
    };
    if child.is_bare() {
        return Ok(SubmoduleCheckout::Unreadable { reason: SubmoduleOpenFailure::Bare });
    }
    match child.workdir() {
        Some(actual) => {
            let Ok(actual) = actual.canonicalize() else {
                return Ok(SubmoduleCheckout::Refused {
                    reason: SubmoduleRefusal::WorkdirNotOwnedByChild,
                });
            };
            if actual != child_workdir {
                return Ok(SubmoduleCheckout::Refused {
                    reason: SubmoduleRefusal::WorkdirNotOwnedByChild,
                });
            }
        }
        None => return Ok(SubmoduleCheckout::Unreadable { reason: SubmoduleOpenFailure::Bare }),
    }
    if !child_gitdir_contained(parent, &child, &child_workdir) {
        return Ok(SubmoduleCheckout::Refused {
            reason: SubmoduleRefusal::GitdirEscapesRepository,
        });
    }

    checkpoint()?;
    let head = match child_head(&child) {
        Ok(head) => head,
        Err(reason) => return Ok(SubmoduleCheckout::Unreadable { reason }),
    };
    let dirty = scan_child_dirty(&child, &child_workdir, checkpoint)?;
    let checked_out = head_oid(&head);

    Ok(SubmoduleCheckout::Available {
        workdir_path: child_workdir.to_string_lossy().to_string(),
        head,
        dirty,
        matches_head_pin: pin_matches(&entry.head_pin, checked_out.as_deref()),
        matches_index_pin: index_pin_matches(&entry.index_pin, checked_out.as_deref()),
    })
}

fn validated_gitdir(
    parent: &Repository,
    child_workdir: &Path,
    path: &str,
    resolver: &mut Resolver,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Result<PathBuf, SubmoduleRefusal>, Error> {
    let marker = format!("{path}{PATH_SEPARATOR}{GIT_DIRECTORY}");
    let file = match resolver.locate(&marker, OpenMode::Read) {
        Located::Opened(file) => file,
        Located::Symlink => return Ok(Err(SubmoduleRefusal::GitdirIsSymlink)),
        Located::Absent | Located::Refused | Located::Unreadable => {
            return Ok(Err(SubmoduleRefusal::GitdirUnreadable));
        }
    };
    let metadata = match file.metadata() {
        Ok(metadata) => metadata,
        Err(_) => return Ok(Err(SubmoduleRefusal::GitdirUnreadable)),
    };
    let module_roots = match module_roots(parent) {
        Ok(roots) => roots,
        Err(reason) => return Ok(Err(reason)),
    };
    let target = if metadata.is_dir() {
        child_workdir.join(GIT_DIRECTORY)
    } else if metadata.is_file() {
        let bytes = match read_bounded(&file, MAX_GITFILE_BYTES, checkpoint)? {
            BoundedRead::Complete(bytes) => bytes,
            BoundedRead::TooLarge | BoundedRead::Unreadable => {
                return Ok(Err(SubmoduleRefusal::GitdirUnreadable));
            }
        };
        let text = match std::str::from_utf8(&bytes) {
            Ok(text) => text.trim_end_matches(['\r', '\n']),
            Err(_) => return Ok(Err(SubmoduleRefusal::GitdirUnreadable)),
        };
        let Some(value) = text.strip_prefix(GITDIR_PREFIX).map(str::trim) else {
            return Ok(Err(SubmoduleRefusal::GitdirUnreadable));
        };
        if value.is_empty() || value.chars().any(char::is_control) {
            return Ok(Err(SubmoduleRefusal::GitdirUnreadable));
        }
        child_workdir.join(value)
    } else {
        return Ok(Err(SubmoduleRefusal::GitdirUnreadable));
    };
    let target = match owned_git_directory(&target, child_workdir, &module_roots) {
        Ok(target) => target,
        Err(reason) => return Ok(Err(reason)),
    };
    let mut config_root = target.clone();
    let mut child_resolver = Resolver::new(&target);
    match child_resolver.locate(COMMONDIR_FILE, OpenMode::Read) {
        Located::Opened(file) => {
            let bytes = match read_bounded(&file, MAX_GITFILE_BYTES, checkpoint)? {
                BoundedRead::Complete(bytes) => bytes,
                BoundedRead::TooLarge | BoundedRead::Unreadable => {
                    return Ok(Err(SubmoduleRefusal::GitdirUnreadable));
                }
            };
            let value = match std::str::from_utf8(&bytes) {
                Ok(value) => value.trim_end_matches(['\r', '\n']),
                Err(_) => return Ok(Err(SubmoduleRefusal::GitdirUnreadable)),
            };
            if value.is_empty() || value.chars().any(char::is_control) {
                return Ok(Err(SubmoduleRefusal::GitdirUnreadable));
            }
            config_root =
                match owned_git_directory(&target.join(value), child_workdir, &module_roots) {
                    Ok(root) => root,
                    Err(reason) => return Ok(Err(reason)),
                };
        }
        Located::Absent => {}
        Located::Symlink | Located::Refused | Located::Unreadable => {
            return Ok(Err(SubmoduleRefusal::GitdirUnreadable));
        }
    }
    let mut config_resolver = Resolver::new(&config_root);
    for name in ["config", "config.worktree"] {
        match config_resolver.locate(name, OpenMode::Read) {
            Located::Opened(file) => {
                let bytes = match read_bounded(&file, limits::MAX_GITMODULES_BYTES, checkpoint)? {
                    BoundedRead::Complete(bytes) => bytes,
                    BoundedRead::TooLarge | BoundedRead::Unreadable => {
                        return Ok(Err(SubmoduleRefusal::GitdirUnreadable));
                    }
                };
                let Ok(text) = std::str::from_utf8(&bytes) else {
                    return Ok(Err(SubmoduleRefusal::GitdirUnreadable));
                };
                if text
                    .lines()
                    .any(|line| line.trim_start().to_ascii_lowercase().starts_with("[include"))
                {
                    return Ok(Err(SubmoduleRefusal::GitdirUnreadable));
                }
            }
            Located::Absent => {}
            Located::Symlink | Located::Refused | Located::Unreadable => {
                return Ok(Err(SubmoduleRefusal::GitdirUnreadable));
            }
        }
    }
    Ok(Ok(target))
}

fn owned_git_directory(
    path: &Path,
    child: &Path,
    module_roots: &[PathBuf],
) -> Result<PathBuf, SubmoduleRefusal> {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::RootDir => normalized.push(component.as_os_str()),
            Component::Normal(value) => normalized.push(value),
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    return Err(SubmoduleRefusal::GitdirEscapesRepository);
                }
            }
            Component::Prefix(_) => return Err(SubmoduleRefusal::GitdirEscapesRepository),
        }
    }
    let owning_modules = module_roots
        .iter()
        .find(|modules| normalized.starts_with(modules) && normalized != **modules);
    let root = if normalized.starts_with(child) && normalized != child {
        child
    } else if let Some(modules) = owning_modules {
        let canonical_modules =
            modules.canonicalize().map_err(|_| SubmoduleRefusal::GitdirEscapesRepository)?;
        if canonical_modules != *modules {
            return Err(SubmoduleRefusal::GitdirEscapesRepository);
        }
        modules.as_path()
    } else {
        return Err(SubmoduleRefusal::GitdirEscapesRepository);
    };
    let relative = normalized
        .strip_prefix(root)
        .ok()
        .and_then(Path::to_str)
        .ok_or(SubmoduleRefusal::GitdirEscapesRepository)?;
    let mut resolver = Resolver::new(root);
    let file = gitdir_metadata::opened_file(resolver.locate(relative, OpenMode::Read))?;
    if !gitdir_metadata::is_directory(file.metadata())? {
        return Err(SubmoduleRefusal::GitdirEscapesRepository);
    }
    Ok(normalized)
}

fn child_gitdir_contained(parent: &Repository, child: &Repository, child_workdir: &Path) -> bool {
    let Ok(gitdir) = child.path().canonicalize() else {
        return false;
    };
    if gitdir.starts_with(child_workdir) {
        return true;
    }
    let Ok(roots) = module_roots(parent) else {
        return false;
    };
    roots.iter().any(|modules| match modules.canonicalize() {
        Ok(canonical) => canonical == *modules && gitdir.starts_with(&canonical),
        Err(_) => false,
    })
}

fn module_roots(parent: &Repository) -> Result<Vec<PathBuf>, SubmoduleRefusal> {
    [parent.commondir(), parent.path()]
        .into_iter()
        .map(|directory| {
            directory
                .canonicalize()
                .map(|canonical| canonical.join(SUBMODULE_MODULES_DIR))
                .map_err(|_| SubmoduleRefusal::GitdirUnreadable)
        })
        .collect()
}

fn child_head(child: &Repository) -> Result<SubmoduleHead, SubmoduleOpenFailure> {
    let head = match child.head() {
        Ok(head) => head,
        Err(error) if error.code() == git2::ErrorCode::UnbornBranch => {
            return Ok(SubmoduleHead::Unborn);
        }
        Err(_) => return Err(SubmoduleOpenFailure::HeadUnreadable),
    };
    let Some(oid) = head.target() else {
        return Err(SubmoduleOpenFailure::HeadUnreadable);
    };
    let Ok(detached) = child.head_detached() else {
        return Err(SubmoduleOpenFailure::HeadUnreadable);
    };
    if detached {
        return Ok(SubmoduleHead::Detached { oid: oid.to_string() });
    }
    match head.shorthand() {
        Ok(name) => Ok(SubmoduleHead::Branch { name: name.to_string(), oid: oid.to_string() }),
        Err(_) => Err(SubmoduleOpenFailure::HeadUnreadable),
    }
}

fn head_oid(head: &SubmoduleHead) -> Option<String> {
    match head {
        SubmoduleHead::Unborn => None,
        SubmoduleHead::Detached { oid } => Some(oid.clone()),
        SubmoduleHead::Branch { oid, .. } => Some(oid.clone()),
    }
}

fn pin_matches(pin: &SubmodulePin, checked_out: Option<&str>) -> Option<bool> {
    match (pin, checked_out) {
        (SubmodulePin::Pinned { oid }, Some(actual)) => Some(oid == actual),
        _ => None,
    }
}

fn index_pin_matches(pin: &SubmoduleIndexPin, checked_out: Option<&str>) -> Option<bool> {
    match (pin, checked_out) {
        (SubmoduleIndexPin::Staged { oid }, Some(actual)) => Some(oid == actual),
        _ => None,
    }
}

// Git allows `/` in a name (nested `.git/modules/` dirs);
// mirrors check_submodule_name in git's submodule-config.c.
fn submodule_name_is_safe(name: &str) -> bool {
    if name.is_empty() || name.starts_with(PATH_SEPARATOR) {
        return false;
    }
    name.split(PATH_SEPARATOR).all(|component| {
        !component.is_empty()
            && component != NAME_CURRENT_COMPONENT
            && component != NAME_PARENT_COMPONENT
            && !component.contains(NAME_BACKSLASH_CHARACTER)
            && !component.chars().any(char::is_control)
    })
}

fn normalized_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim_end_matches(PATH_SEPARATOR);
    if trimmed.len() > MAX_SUBMODULE_PATH_BYTES || trimmed.chars().any(char::is_control) {
        return None;
    }
    let components = safe_components(trimmed)?;
    if components.len() > MAX_SUBMODULE_PATH_DEPTH {
        return None;
    }
    for component in &components {
        if component.eq_ignore_ascii_case(GIT_DIRECTORY) {
            return None;
        }
    }
    Some(components.join(&PATH_SEPARATOR.to_string()))
}

fn issue(path: Option<String>, reason: SubmoduleIssueReason) -> SubmoduleIssue {
    SubmoduleIssue { path, reason }
}
