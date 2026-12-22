use crate::jobs::{GitOperationKind, GitScheduler};
use shared_types::endpoint::parse_repository_endpoint;
use shared_types::{
    RebaseRecoveryEntry, RepositoryEndpoint, RepositoryIdentity, RepositoryIdentityError,
};
use std::collections::{HashMap, HashSet};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
#[cfg(unix)]
use std::sync::RwLockReadGuard;
use std::sync::RwLockWriteGuard;
use std::sync::{Arc, RwLock};

#[cfg(unix)]
use std::os::fd::{AsFd, OwnedFd};

const REPOSITORY_SCOPE_LOCK_POISONED: &str = "repository scope lock is poisoned";
const REPOSITORY_GRANT_GENERATION_EXHAUSTED: &str = "repository grant generation is exhausted";

const REPOSITORY_SCOPE_IDENTITY_OPERATION: &str = "repository_scope_identity";
const REPOSITORY_SCOPE_METADATA_OPERATION: &str = "repository_scope_metadata";

const REPOSITORY_PATH_NOT_UTF8: &str = "repository path is not UTF-8";
const RECORDED_REPOSITORY_IDENTITY_INVALID: &str = "recorded repository identity is invalid";

const GIT_DIRECTORY: &str = ".git";

pub fn repository_identity_from_directory(
    path: &Path,
) -> shared_errors::Result<RepositoryIdentity> {
    RepositoryIdentity::from_directory(path).map_err(map_repository_identity_error)
}

fn map_repository_identity_error(error: RepositoryIdentityError) -> shared_errors::Error {
    match error {
        RepositoryIdentityError::Metadata { path, kind, detail } => {
            if matches!(kind, std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) {
                shared_errors::Error::RepositoryNotFound { path }
            } else if let Some(unavailable) = unavailable_path_error(&path, kind) {
                unavailable
            } else {
                shared_errors::Error::Repo {
                    operation: REPOSITORY_SCOPE_IDENTITY_OPERATION,
                    path: Some(path),
                    detail,
                }
            }
        }
        RepositoryIdentityError::NotUtf8 { .. } => {
            shared_errors::Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_string() }
        }
        RepositoryIdentityError::MalformedRecorded => shared_errors::Error::Validation {
            reason: RECORDED_REPOSITORY_IDENTITY_INVALID.to_owned(),
        },
    }
}

pub fn classify_registered_repository_metadata_error(
    path: &Path,
    error: std::io::Error,
    registered: bool,
) -> shared_errors::Error {
    if !registered {
        return refuse_repository(path);
    }
    if let Some(unavailable) = unavailable_path_error(path, error.kind()) {
        return unavailable;
    }
    classify_authorized_repository_path_error(path, error, REPOSITORY_SCOPE_METADATA_OPERATION)
}

fn unavailable_path_error(path: &Path, kind: std::io::ErrorKind) -> Option<shared_errors::Error> {
    match kind {
        std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => {
            Some(shared_errors::Error::RepositoryPathUnavailable { path: path.to_path_buf() })
        }
        std::io::ErrorKind::PermissionDenied => {
            Some(shared_errors::Error::PreviewSourceUnavailable {
                path: path.to_path_buf(),
                reason: shared_errors::PreviewSourceUnavailableReason::PermissionDenied,
            })
        }
        _ => None,
    }
}

fn classify_authorized_repository_path_error(
    path: &Path,
    error: std::io::Error,
    operation: &'static str,
) -> shared_errors::Error {
    if let Some(unavailable) = unavailable_path_error(path, error.kind()) {
        return unavailable;
    }
    shared_errors::Error::Repo {
        operation,
        path: Some(path.to_path_buf()),
        detail: error.to_string(),
    }
}

#[cfg(unix)]
fn pin_resolved_common_directory(
    common: &Path,
    resolved: &git_engine::RepositoryMetadata,
    file: std::fs::File,
) -> shared_errors::Result<std::fs::File> {
    if resolved.common() != common || !resolved.matches_common_directory(&file)? {
        return Err(refuse_repository(common));
    }
    Ok(file)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantSource {
    HostConfiguration,
    UserDialog,
    RestoredGrant,
    LinkedWorktree,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeEntry {
    pub endpoint: RepositoryEndpoint,
    pub canonical: PathBuf,
    pub granted: GrantSource,
}

#[derive(Debug, Clone)]
struct VersionedScopeEntry {
    entry: ScopeEntry,
    generation: u64,
    granted_common: Option<PathBuf>,
    granted_metadata: Option<git_engine::RepositoryMetadata>,
    #[cfg(unix)]
    pin: std::sync::Arc<std::fs::File>,
    #[cfg(unix)]
    common_pin: Option<std::sync::Arc<std::fs::File>>,
}

struct PreparedScopeEntry {
    identity: RepositoryIdentity,
    entry: ScopeEntry,
    granted_common: Option<PathBuf>,
    granted_metadata: Option<git_engine::RepositoryMetadata>,
    #[cfg(unix)]
    pin: std::sync::Arc<std::fs::File>,
    #[cfg(unix)]
    common_pin: Option<std::sync::Arc<std::fs::File>>,
}

pub struct ScopeSnapshot {
    identity: RepositoryIdentity,
    prior: Option<VersionedScopeEntry>,
}

#[derive(Debug, Default)]
struct RepositoryScopeState {
    entries: HashMap<RepositoryIdentity, VersionedScopeEntry>,
    generation: u64,
}

#[derive(Debug, Clone)]
struct AuthorizedGrant {
    identity: RepositoryIdentity,
    generation: u64,
    granted_common: Option<PathBuf>,
    granted_metadata: Option<git_engine::RepositoryMetadata>,
    source: GrantSource,
    #[cfg(unix)]
    pin: std::sync::Arc<std::fs::File>,
    #[cfg(unix)]
    common_pin: Option<std::sync::Arc<std::fs::File>>,
}
impl PartialEq for AuthorizedGrant {
    fn eq(&self, other: &Self) -> bool {
        let same = self.identity == other.identity
            && self.generation == other.generation
            && self.granted_common == other.granted_common
            && self.granted_metadata == other.granted_metadata
            && self.source == other.source;
        #[cfg(unix)]
        {
            same && std::sync::Arc::ptr_eq(&self.pin, &other.pin)
        }
        #[cfg(not(unix))]
        {
            same
        }
    }
}
impl Eq for AuthorizedGrant {}

#[derive(Debug, Default)]
pub struct RepositoryScope {
    entries: RwLock<RepositoryScopeState>,
    authority: std::sync::Arc<()>,
}

#[cfg(unix)]
pub struct CloneGrantGuard<'a> {
    _entries: RwLockReadGuard<'a, RepositoryScopeState>,
}

#[cfg(unix)]
impl RepositoryScope {
    pub fn guard_clone_destination(
        &self,
        destination: &Path,
        parent: &OwnedFd,
    ) -> shared_errors::Result<CloneGrantGuard<'_>> {
        let entries = self.entries.read().map_err(|_| scope_lock_poisoned())?;
        let parent_path = destination.parent().ok_or_else(invalid_clone_destination)?;
        let canonical_parent =
            parent_path.canonicalize().map_err(|_| invalid_clone_destination())?;
        let path_metadata = canonical_parent.metadata().map_err(|_| invalid_clone_destination())?;
        let descriptor = std::fs::File::from(
            parent.as_fd().try_clone_to_owned().map_err(|_| invalid_clone_destination())?,
        );
        let descriptor_metadata = descriptor.metadata().map_err(|_| invalid_clone_destination())?;
        if path_metadata.dev() != descriptor_metadata.dev()
            || path_metadata.ino() != descriptor_metadata.ino()
        {
            return Err(invalid_clone_destination());
        }
        let segment = destination.file_name().ok_or_else(invalid_clone_destination)?;
        let canonical_destination = canonical_parent.join(segment);
        if entries.entries.values().any(|grant| {
            canonical_destination.starts_with(&grant.entry.canonical)
                || grant.entry.canonical.starts_with(&canonical_destination)
        }) {
            return Err(invalid_clone_destination());
        }
        Ok(CloneGrantGuard { _entries: entries })
    }
}

#[cfg(unix)]
fn invalid_clone_destination() -> shared_errors::Error {
    shared_errors::Error::RemoteClone {
        reason: shared_errors::RemoteCloneRefusal::InvalidDestination,
    }
}

impl RepositoryScope {
    pub fn insert(
        &self,
        identity: RepositoryIdentity,
        entry: ScopeEntry,
    ) -> shared_errors::Result<Option<ScopeEntry>> {
        if entry.granted == GrantSource::LinkedWorktree {
            return Err(refuse_repository(&entry.canonical));
        }
        self.insert_with_common(identity, entry, None)
    }

    fn insert_with_common(
        &self,
        identity: RepositoryIdentity,
        entry: ScopeEntry,
        granted_common: Option<PathBuf>,
    ) -> shared_errors::Result<Option<ScopeEntry>> {
        let prepared = Self::prepare_entry(identity, entry, granted_common)?;
        let mut entries = self.entries.write().map_err(|_| scope_lock_poisoned())?;
        Self::insert_prepared(&mut entries, prepared)
    }

    fn prepare_entry(
        identity: RepositoryIdentity,
        entry: ScopeEntry,
        granted_common: Option<PathBuf>,
    ) -> shared_errors::Result<PreparedScopeEntry> {
        #[cfg(unix)]
        let pin = {
            let (opened_identity, file) = RepositoryIdentity::open_directory(&entry.canonical)
                .map_err(map_repository_identity_error)?;
            if opened_identity != identity {
                return Err(refuse_repository(&entry.canonical));
            }
            std::sync::Arc::new(file)
        };
        #[cfg(unix)]
        let (granted_metadata, common_pin) = match granted_common.as_deref() {
            Some(common) => {
                let source =
                    entry.canonical.to_str().ok_or_else(|| refuse_repository(&entry.canonical))?;
                let (resolved, file) = git_engine::repository_metadata_with_common_pin(source)?;
                let file = pin_resolved_common_directory(common, &resolved, file)
                    .map_err(|_| refuse_repository(&entry.canonical))?;
                (Some(resolved), Some(std::sync::Arc::new(file)))
            }
            None => (None, None),
        };
        #[cfg(not(unix))]
        let granted_metadata = granted_common
            .as_deref()
            .map(|common| {
                let source =
                    entry.canonical.to_str().ok_or_else(|| refuse_repository(&entry.canonical))?;
                let resolved = git_engine::repository_metadata(source)?;
                if resolved.common() != common {
                    return Err(refuse_repository(&entry.canonical));
                }
                Ok(resolved)
            })
            .transpose()?;
        Ok(PreparedScopeEntry {
            identity,
            entry,
            granted_common,
            granted_metadata,
            #[cfg(unix)]
            pin,
            #[cfg(unix)]
            common_pin,
        })
    }

    fn insert_prepared(
        entries: &mut RwLockWriteGuard<'_, RepositoryScopeState>,
        mut prepared: PreparedScopeEntry,
    ) -> shared_errors::Result<Option<ScopeEntry>> {
        #[cfg(unix)]
        if let Some(fresh) = prepared.common_pin.as_ref()
            && prepared.granted_common.is_some()
            && let Some(shared) = entries.entries.values().find_map(|existing| {
                (existing.granted_common == prepared.granted_common)
                    .then_some(existing.common_pin.as_ref())
                    .flatten()
            })
            && same_directory(shared, fresh).map_err(|error| {
                classify_authorized_repository_path_error(
                    &prepared.entry.canonical,
                    error,
                    REPOSITORY_SCOPE_IDENTITY_OPERATION,
                )
            })?
        {
            prepared.common_pin = Some(std::sync::Arc::clone(shared));
        }
        let generation = entries.generation.checked_add(1).ok_or_else(|| {
            shared_errors::Error::Ipc { detail: REPOSITORY_GRANT_GENERATION_EXHAUSTED.to_string() }
        })?;
        entries.generation = generation;
        Ok(entries
            .entries
            .insert(
                prepared.identity,
                VersionedScopeEntry {
                    entry: prepared.entry,
                    generation,
                    granted_common: prepared.granted_common,
                    granted_metadata: prepared.granted_metadata,
                    #[cfg(unix)]
                    pin: prepared.pin,
                    #[cfg(unix)]
                    common_pin: prepared.common_pin,
                },
            )
            .map(|previous| previous.entry))
    }

    fn authorization(
        &self,
        identity: &RepositoryIdentity,
    ) -> shared_errors::Result<Option<AuthorizedGrant>> {
        let entries = self.entries.read().map_err(|_| scope_lock_poisoned())?;
        Ok(entries.entries.get(identity).map(|value| AuthorizedGrant {
            identity: identity.clone(),
            generation: value.generation,
            granted_common: value.granted_common.clone(),
            granted_metadata: value.granted_metadata.clone(),
            source: value.entry.granted,
            #[cfg(unix)]
            pin: std::sync::Arc::clone(&value.pin),
            #[cfg(unix)]
            common_pin: value.common_pin.clone(),
        }))
    }

    pub fn lookup(
        &self,
        identity: &RepositoryIdentity,
    ) -> shared_errors::Result<Option<ScopeEntry>> {
        let entries = self.entries.read().map_err(|_| scope_lock_poisoned())?;
        Ok(entries.entries.get(identity).map(|value| value.entry.clone()))
    }

    pub fn snapshot_entry(
        &self,
        identity: &RepositoryIdentity,
    ) -> shared_errors::Result<ScopeSnapshot> {
        let entries = self.entries.read().map_err(|_| scope_lock_poisoned())?;
        Ok(ScopeSnapshot {
            identity: identity.clone(),
            prior: entries.entries.get(identity).cloned(),
        })
    }

    pub fn restore_entry(&self, snapshot: ScopeSnapshot) -> shared_errors::Result<()> {
        let mut entries = self.entries.write().map_err(|_| scope_lock_poisoned())?;
        match snapshot.prior {
            Some(prior) => entries.entries.insert(snapshot.identity, prior),
            None => entries.entries.remove(&snapshot.identity),
        };
        Ok(())
    }

    pub fn list(&self) -> shared_errors::Result<Vec<(RepositoryIdentity, ScopeEntry)>> {
        let entries = self.entries.read().map_err(|_| scope_lock_poisoned())?;
        Ok(entries
            .entries
            .iter()
            .map(|(identity, value)| (identity.clone(), value.entry.clone()))
            .collect())
    }

    fn list_with_granted_metadata(
        &self,
    ) -> shared_errors::Result<Vec<(ScopeEntry, Option<git_engine::RepositoryMetadata>)>> {
        let entries = self.entries.read().map_err(|_| scope_lock_poisoned())?;
        Ok(entries
            .entries
            .values()
            .map(|value| (value.entry.clone(), value.granted_metadata.clone()))
            .collect())
    }

    pub fn remove(
        &self,
        identity: &RepositoryIdentity,
    ) -> shared_errors::Result<Option<ScopeEntry>> {
        let mut entries = self.entries.write().map_err(|_| scope_lock_poisoned())?;
        Ok(entries.entries.remove(identity).map(|value| value.entry))
    }
}

fn scope_lock_poisoned() -> shared_errors::Error {
    shared_errors::Error::Ipc { detail: REPOSITORY_SCOPE_LOCK_POISONED.to_string() }
}

impl RepositoryScope {
    pub fn require_granted_common_directory(&self, common: &Path) -> shared_errors::Result<()> {
        let entries = self.entries.read().map_err(|_| scope_lock_poisoned())?;
        if entries.entries.values().any(|grant| grant.granted_common.as_deref() == Some(common)) {
            return Ok(());
        }
        Err(refuse_repository(common))
    }

    pub fn require_granted_repository_path(&self, path: &Path) -> shared_errors::Result<()> {
        let entries = self.entries.read().map_err(|_| scope_lock_poisoned())?;
        if entries.entries.values().any(|grant| grant.entry.canonical == path) {
            return Ok(());
        }
        let identity =
            RepositoryIdentity::from_directory(path).map_err(|_| refuse_repository(path))?;
        if entries.entries.contains_key(&identity) {
            return Ok(());
        }
        Err(refuse_repository(path))
    }

    pub fn validate_stored_repository_grant(
        &self,
        source: &Path,
        common: &Path,
    ) -> shared_errors::Result<()> {
        let entries = self.entries.read().map_err(|_| scope_lock_poisoned())?;
        if entries.entries.values().any(|grant| {
            grant.entry.canonical == source && grant.granted_common.as_deref() == Some(common)
        }) {
            return Ok(());
        }
        Err(refuse_repository(source))
    }

    pub fn granted_common_for_path(&self, path: &Path) -> shared_errors::Result<Option<PathBuf>> {
        let entries = self.entries.read().map_err(|_| scope_lock_poisoned())?;
        if let Some(grant) = entries.entries.values().find(|grant| grant.entry.canonical == path) {
            return Ok(grant.granted_common.clone());
        }
        let identity =
            RepositoryIdentity::from_directory(path).map_err(|_| refuse_repository(path))?;
        Ok(entries.entries.get(&identity).and_then(|grant| grant.granted_common.clone()))
    }

    pub fn has_grant_for_common_directory(
        &self,
        common_directory: &Path,
    ) -> shared_errors::Result<bool> {
        let entries = self.entries.read().map_err(|_| scope_lock_poisoned())?;
        Ok(entries.entries.values().any(|grant| {
            grant
                .granted_metadata
                .as_ref()
                .is_some_and(|metadata| metadata.common() == common_directory)
        }))
    }

    pub fn admitted_worktree_for_common_directory(
        &self,
        common_directory: &Path,
    ) -> shared_errors::Result<PathBuf> {
        let mut entries = self.list_with_granted_metadata()?;
        entries.sort_by(|(left, _), (right, _)| left.canonical.cmp(&right.canonical));
        let mut unreadable_grant = None;
        for (entry, granted_metadata) in entries {
            let Some(metadata) = granted_metadata else { continue };
            if metadata.common() != common_directory {
                continue;
            }
            let admission = match self.admit(&entry.canonical) {
                Ok(admission) => admission,
                Err(error) if shared_errors::is_repository_unavailable_code(error.code()) => {
                    unreadable_grant.get_or_insert_with(|| {
                        shared_errors::Error::RepositoryPathUnavailable {
                            path: entry.canonical.clone(),
                        }
                    });
                    continue;
                }
                Err(shared_errors::Error::RepositoryNotInSession { .. }) => continue,
                Err(error) => {
                    unreadable_grant.get_or_insert(error);
                    continue;
                }
            };
            if admission.common() == common_directory {
                match self.validate_repository_admission(&admission) {
                    Ok(()) => return Ok(admission.local().to_path_buf()),
                    Err(shared_errors::Error::RepositoryNotInSession { .. }) => continue,
                    Err(error) => return Err(error),
                }
            }
        }
        match unreadable_grant {
            Some(error) => Err(error),
            None => Err(shared_errors::Error::RepositoryNotInSession {
                path: Some(common_directory.to_path_buf()),
            }),
        }
    }

    pub fn granted_worktree_for_common_identity(
        &self,
        identity: &str,
    ) -> shared_errors::Result<Option<PathBuf>> {
        for (_, granted_metadata) in self.list_with_granted_metadata()? {
            let Some(metadata) = granted_metadata else { continue };
            match repository_identity_from_directory(metadata.common()) {
                Ok(common) if common.as_str() == identity => {
                    return self
                        .admitted_worktree_for_common_directory(metadata.common())
                        .map(Some);
                }
                Ok(_) => {}
                Err(error) if shared_errors::is_repository_unavailable_code(error.code()) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(None)
    }

    fn prepare_grant(
        identity: RepositoryIdentity,
        canonical: &Path,
        granted: GrantSource,
    ) -> shared_errors::Result<PreparedScopeEntry> {
        let text = canonical.to_str().ok_or_else(|| shared_errors::Error::Validation {
            reason: REPOSITORY_PATH_NOT_UTF8.to_string(),
        })?;
        let endpoint = parse_repository_endpoint(text)?;
        let granted_common = git_engine::repository_identity(text)?;
        if granted == GrantSource::LinkedWorktree {
            return Err(refuse_repository(canonical));
        }
        let entry = ScopeEntry { endpoint, canonical: canonical.to_path_buf(), granted };
        Self::prepare_entry(identity, entry, Some(granted_common))
    }

    pub fn grant_repository_identity(
        &self,
        identity: RepositoryIdentity,
        canonical: &Path,
        granted: GrantSource,
    ) -> shared_errors::Result<()> {
        let prepared = Self::prepare_grant(identity, canonical, granted)?;
        let mut entries = self.entries.write().map_err(|_| scope_lock_poisoned())?;
        Self::insert_prepared(&mut entries, prepared)?;
        Ok(())
    }

    pub fn try_grant_repository_identity(
        &self,
        identity: RepositoryIdentity,
        canonical: &Path,
        granted: GrantSource,
    ) -> shared_errors::Result<()> {
        let prepared = Self::prepare_grant(identity, canonical, granted)?;
        let mut entries = self.entries.try_write().map_err(|error| match error {
            std::sync::TryLockError::WouldBlock => shared_errors::Error::RepositoryScopeBusy,
            std::sync::TryLockError::Poisoned(_) => scope_lock_poisoned(),
        })?;
        Self::insert_prepared(&mut entries, prepared)?;
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoredGrant {
    Granted,
    Rekeyed,
    Unavailable(shared_types::RepositoryUnavailableReason),
    IdentityMismatch,
}

impl RepositoryScope {
    pub fn restore_repository_grant(
        &self,
        recorded_identity: &str,
        canonical: &Path,
    ) -> shared_errors::Result<RestoredGrant> {
        self.restore_authorized_repository_grant(recorded_identity, canonical, || Ok(()))
    }

    pub fn restore_authorized_repository_grant<Authorization>(
        &self,
        recorded_identity: &str,
        canonical: &Path,
        authorize: impl FnOnce() -> shared_errors::Result<Authorization>,
    ) -> shared_errors::Result<RestoredGrant> {
        let recorded = RepositoryIdentity::parse_recorded(recorded_identity)
            .map_err(map_repository_identity_error)?;
        match RepositoryIdentity::from_directory(canonical) {
            Ok(identity) if identity == recorded => {
                let prepared = match Self::prepare_grant(
                    identity.clone(),
                    canonical,
                    GrantSource::RestoredGrant,
                ) {
                    Ok(prepared) => prepared,
                    Err(error) if shared_errors::is_repository_unavailable_code(error.code()) => {
                        return Ok(RestoredGrant::Unavailable(
                            git_engine::repository_unavailable_reason(canonical),
                        ));
                    }
                    Err(error) => return Err(error),
                };
                let _authorization = authorize()?;
                let mut entries = self.entries.write().map_err(|_| scope_lock_poisoned())?;
                if !entries.entries.contains_key(&identity) {
                    Self::insert_prepared(&mut entries, prepared)?;
                }
                Ok(RestoredGrant::Granted)
            }
            Ok(_) => Ok(RestoredGrant::IdentityMismatch),
            Err(RepositoryIdentityError::Metadata { .. }) => {
                Ok(RestoredGrant::Unavailable(git_engine::repository_unavailable_reason(canonical)))
            }
            Err(error) => Err(map_repository_identity_error(error)),
        }
    }

    pub fn remove_repository_grant(&self, identity: &str) -> shared_errors::Result<bool> {
        let scope = self;
        let matching = scope
            .list()?
            .into_iter()
            .find(|(candidate, _)| candidate.as_str() == identity)
            .map(|(candidate, _)| candidate);
        match matching {
            Some(candidate) => Ok(scope.remove(&candidate)?.is_some()),
            None => Ok(false),
        }
    }

    pub fn granted_repository_identities(&self) -> shared_errors::Result<Vec<String>> {
        Ok(self.list()?.into_iter().map(|(identity, _)| identity.as_str().to_owned()).collect())
    }

    // NGG-293
    pub fn grant_linked_worktree(
        &self,
        common: &Path,
        worktree_path: &Path,
    ) -> shared_errors::Result<()> {
        let identity = RepositoryIdentity::from_directory(worktree_path)
            .map_err(|_| refuse_repository(worktree_path))?;
        if self.lookup(&identity)?.is_some_and(|entry| entry.granted != GrantSource::LinkedWorktree)
        {
            return Ok(());
        }
        let text = worktree_path.to_str().ok_or_else(|| shared_errors::Error::Validation {
            reason: REPOSITORY_PATH_NOT_UTF8.to_string(),
        })?;
        let worktree_common =
            git_engine::repository_identity(text).map_err(|_| refuse_repository(worktree_path))?;
        if worktree_common != common {
            return Err(refuse_repository(worktree_path));
        }
        registered_worktree(common, worktree_path)?;
        self.insert_linked_worktree(identity, common, worktree_path, text)
    }

    pub fn grant_linked_worktrees(
        &self,
        source: &Path,
        common: &Path,
        paths: &[&Path],
    ) -> shared_errors::Result<()> {
        if paths.is_empty() {
            return Ok(());
        }
        let source_text = source.to_str().ok_or_else(|| refuse_repository(source))?;
        let registered: HashSet<PathBuf> = git_engine::list_worktrees(source_text)?
            .into_iter()
            .filter(|worktree| !worktree.prunable)
            .map(|worktree| PathBuf::from(worktree.path))
            .collect();
        if let Some(path) = paths.iter().find(|path| !registered.contains(**path)) {
            return Err(refuse_repository(path));
        }
        self.grant_listed_linked_worktrees(source, common, paths)
    }

    pub fn grant_listed_linked_worktrees(
        &self,
        source: &Path,
        common: &Path,
        paths: &[&Path],
    ) -> shared_errors::Result<()> {
        let source_text = source.to_str().ok_or_else(|| refuse_repository(source))?;
        let source_common =
            git_engine::repository_identity(source_text).map_err(|_| refuse_repository(source))?;
        if source_common != common {
            return Err(refuse_repository(source));
        }
        let mut identities = HashSet::new();
        let mut prepared = Vec::with_capacity(paths.len());
        for path in paths {
            let identity = RepositoryIdentity::from_directory(path)
                .map_err(|error| refuse_identity_error(path, error))?;
            if self.lookup(&identity)?.is_some() || !identities.insert(identity.clone()) {
                continue;
            }
            let text = path.to_str().ok_or_else(|| refuse_repository(path))?;
            registered_worktree_metadata(common, path)?;
            let entry = ScopeEntry {
                endpoint: parse_repository_endpoint(text)?,
                canonical: path.to_path_buf(),
                granted: GrantSource::LinkedWorktree,
            };
            prepared.push(Self::prepare_entry(identity, entry, Some(common.to_path_buf()))?);
        }
        let mut entries = self.entries.write().map_err(|_| scope_lock_poisoned())?;
        let insert_count = prepared
            .iter()
            .filter(|prepared| !entries.entries.contains_key(&prepared.identity))
            .count();
        let insert_count = u64::try_from(insert_count).map_err(|_| shared_errors::Error::Ipc {
            detail: REPOSITORY_GRANT_GENERATION_EXHAUSTED.to_string(),
        })?;
        entries.generation.checked_add(insert_count).ok_or_else(|| shared_errors::Error::Ipc {
            detail: REPOSITORY_GRANT_GENERATION_EXHAUSTED.to_string(),
        })?;
        for prepared in prepared {
            if !entries.entries.contains_key(&prepared.identity) {
                Self::insert_prepared(&mut entries, prepared)?;
            }
        }
        Ok(())
    }

    fn insert_linked_worktree(
        &self,
        identity: RepositoryIdentity,
        common: &Path,
        worktree_path: &Path,
        text: &str,
    ) -> shared_errors::Result<()> {
        let endpoint = parse_repository_endpoint(text)?;
        let entry = ScopeEntry {
            endpoint,
            canonical: worktree_path.to_path_buf(),
            granted: GrantSource::LinkedWorktree,
        };
        let prepared = Self::prepare_entry(identity, entry, Some(common.to_path_buf()))?;
        let mut entries = self.entries.write().map_err(|_| scope_lock_poisoned())?;
        let stale_linked = entries.entries.get(&prepared.identity).is_some_and(|grant| {
            grant.entry.granted == GrantSource::LinkedWorktree
                && !(grant.entry.canonical == prepared.entry.canonical
                    && grant.granted_common == prepared.granted_common
                    && grant.granted_metadata == prepared.granted_metadata)
        });
        if stale_linked {
            entries.entries.remove(&prepared.identity);
        }
        if !entries.entries.contains_key(&prepared.identity) {
            Self::insert_prepared(&mut entries, prepared)?;
        }
        Ok(())
    }

    fn authorize_registered_repository(
        &self,
        path: &Path,
    ) -> shared_errors::Result<AuthorizedGrant> {
        let registered = || -> shared_errors::Result<bool> {
            Ok(self.list()?.iter().any(|(_, entry)| entry.canonical == path))
        };
        let metadata = match path.metadata() {
            Ok(metadata) => metadata,
            Err(error) => {
                return Err(classify_registered_repository_metadata_error(
                    path,
                    error,
                    registered()?,
                ));
            }
        };
        if !metadata.is_dir() {
            return Err(if registered()? {
                shared_errors::Error::RepositoryPathUnavailable { path: path.to_path_buf() }
            } else {
                refuse_repository(path)
            });
        }
        let identity = match RepositoryIdentity::from_directory(path) {
            Ok(identity) => identity,
            Err(error) => {
                return Err(if registered()? {
                    match map_repository_identity_error(error) {
                        shared_errors::Error::RepositoryNotFound { .. } => {
                            shared_errors::Error::RepositoryPathUnavailable {
                                path: path.to_path_buf(),
                            }
                        }
                        error => error,
                    }
                } else {
                    refuse_repository(path)
                });
            }
        };
        match self.authorization(&identity)? {
            Some(grant) => {
                if grant.source == GrantSource::LinkedWorktree {
                    let canonical = path.canonicalize().map_err(|_| refuse_repository(path))?;
                    let common =
                        grant.granted_common.as_deref().ok_or_else(|| refuse_repository(path))?;
                    let pointer =
                        canonical.join(GIT_DIRECTORY).symlink_metadata().map_err(|error| {
                            classify_authorized_repository_path_error(
                                &canonical,
                                error,
                                REPOSITORY_SCOPE_METADATA_OPERATION,
                            )
                        })?;
                    let intact = if pointer.is_dir() {
                        git_directory_is_common(common, &canonical)?
                    } else if pointer.is_file() {
                        git_engine::linked_worktree_registration_intact(common, &canonical)
                            .map_err(|error| unavailable_at(error, path))?
                    } else {
                        false
                    };
                    if !intact {
                        return Err(refuse_repository(path));
                    }
                }
                Ok(grant)
            }
            None => Err(refuse_repository(path)),
        }
    }

    fn authorize_retained_sequencer(&self, path: &Path) -> shared_errors::Result<AuthorizedGrant> {
        if !path.is_absolute()
            || path.components().any(|component| matches!(component, Component::ParentDir))
            || path.canonicalize().map_err(|_| refuse_repository(path))? != path
        {
            return Err(refuse_repository(path));
        }
        for (entry, granted_metadata) in self.list_with_granted_metadata()? {
            let Some(metadata) = granted_metadata else { continue };
            if !git_engine::is_retained_rebase_sequencer_path(metadata.common(), path) {
                continue;
            }
            let source = entry.canonical.to_str().ok_or_else(|| refuse_repository(path))?;
            match git_engine::with_repository_binding(&entry.canonical, &metadata, || {
                git_engine::repository_metadata(source)
            }) {
                Ok(_) => {}
                Err(error) if shared_errors::is_repository_unavailable_code(error.code()) => {
                    continue;
                }
                Err(error) => return Err(error),
            }
            let recoveries =
                git_engine::with_repository_binding(&entry.canonical, &metadata, || {
                    git_engine::list_rebase_recoveries(source)
                })?;
            let recorded = recoveries.entries.iter().any(|recovery| {
                matches!(recovery, RebaseRecoveryEntry::Available(state)
                    if state.execution.pause.as_ref().is_some_and(|pause|
                        Path::new(&pause.sequencer_path) == path))
            });
            if recorded {
                return self
                    .authorize_registered_repository(&entry.canonical)
                    .map_err(|_| refuse_repository(path));
            }
        }
        Err(refuse_repository(path))
    }

    fn authorize_repository(&self, path: &Path) -> shared_errors::Result<AuthorizedGrant> {
        match self.authorize_registered_repository(path) {
            Err(shared_errors::Error::RepositoryNotInSession { .. }) => {
                self.authorize_retained_sequencer(path)
            }
            result => result,
        }
    }

    fn unresolvable_worktree(&self, path: &Path, error: std::io::Error) -> shared_errors::Error {
        match self.is_listed_by_a_granted_repository(path) {
            Ok(true) => classify_authorized_repository_path_error(
                path,
                error,
                REPOSITORY_SCOPE_METADATA_OPERATION,
            ),
            Ok(false) => refuse_repository(path),
            Err(error) => error,
        }
    }

    fn is_listed_by_a_granted_repository(&self, path: &Path) -> shared_errors::Result<bool> {
        for (identity, entry) in self.list()? {
            match RepositoryIdentity::from_directory(&entry.canonical) {
                Ok(current) if current == identity => {}
                _ => continue,
            }
            let Some(grant) = self.authorization(&identity)? else { continue };
            let Some(bound) = grant.granted_common.as_deref() else { continue };
            let Some(source) = entry.canonical.to_str() else { continue };
            match git_engine::repository_identity(source) {
                Ok(current) if current == bound => {}
                Ok(_) => continue,
                Err(error) if shared_errors::is_repository_unavailable_code(error.code()) => {
                    continue;
                }
                Err(error) => return Err(error),
            }
            let registered = match git_engine::list_worktrees(source) {
                Ok(registered) => registered,
                Err(error) if shared_errors::is_repository_unavailable_code(error.code()) => {
                    continue;
                }
                Err(error) => return Err(error),
            };
            if registered.iter().any(|worktree| Path::new(&worktree.path) == path) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn listed_worktree_failure(
        &self,
        path: &Path,
        error: shared_errors::Error,
    ) -> shared_errors::Error {
        match self.is_listed_by_a_granted_repository(path) {
            Ok(true) if matches!(error, shared_errors::Error::PreviewSourceUnavailable { .. }) => {
                error
            }
            Ok(true) => {
                shared_errors::Error::RepositoryPathUnavailable { path: path.to_path_buf() }
            }
            Ok(false) => refuse_repository(path),
            Err(error) => error,
        }
    }

    fn grant_registered_worktree(&self, path: &Path) -> shared_errors::Result<()> {
        let canonical = match path.canonicalize() {
            Ok(canonical) => canonical,
            Err(error) => return Err(self.unresolvable_worktree(path, error)),
        };
        let target = canonical.to_str().ok_or_else(|| shared_errors::Error::Validation {
            reason: REPOSITORY_PATH_NOT_UTF8.to_owned(),
        })?;
        let common = git_engine::repository_identity(target)
            .map_err(|error| self.listed_worktree_failure(&canonical, error))?;
        let mut lookup_error = None;
        for (identity, entry) in self.list()? {
            let current = match RepositoryIdentity::from_directory(&entry.canonical) {
                Ok(current) => current,
                Err(RepositoryIdentityError::Metadata { .. }) => continue,
                Err(error) => return Err(map_repository_identity_error(error)),
            };
            if current != identity {
                continue;
            }
            let Some(grant) = self.authorization(&identity)? else { continue };
            if !matches!(grant.granted_common, Some(ref bound) if bound == &common) {
                continue;
            }
            let source = entry.canonical.to_str().ok_or_else(|| {
                shared_errors::Error::Validation { reason: REPOSITORY_PATH_NOT_UTF8.to_owned() }
            })?;
            let source_common = match git_engine::repository_identity(source) {
                Ok(source_common) => source_common,
                Err(error) => {
                    lookup_error.get_or_insert(error);
                    continue;
                }
            };
            if source_common != common {
                continue;
            }
            if entry.granted == GrantSource::LinkedWorktree {
                match registered_worktree(&source_common, &entry.canonical) {
                    Ok(()) => {}
                    Err(shared_errors::Error::RepositoryNotInSession { .. }) => continue,
                    Err(error) if shared_errors::is_repository_unavailable_code(error.code()) => {
                        lookup_error.get_or_insert(error);
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            }
            let registered = match git_engine::list_worktrees(source) {
                Ok(registered) => registered,
                Err(error) if shared_errors::is_repository_unavailable_code(error.code()) => {
                    lookup_error.get_or_insert(error);
                    continue;
                }
                Err(error) => return Err(error),
            };
            match registered.iter().find(|worktree| Path::new(&worktree.path) == canonical) {
                Some(worktree) if !worktree.prunable => {
                    return self.grant_linked_worktree(&common, &canonical);
                }
                Some(_) => {
                    return Err(shared_errors::Error::RepositoryPathUnavailable {
                        path: canonical,
                    });
                }
                None => {}
            }
        }
        if let Some(error) = lookup_error {
            let metadata = git_engine::repository_metadata(target)?;
            if metadata.gitdir() != metadata.common() {
                return Err(error);
            }
        }
        Err(refuse_repository(path))
    }
}

fn registered_worktree(common: &Path, canonical: &Path) -> shared_errors::Result<()> {
    registered_worktree_metadata(common, canonical)?;
    listed_worktree(canonical)
}

fn listed_worktree(canonical: &Path) -> shared_errors::Result<()> {
    let target = canonical.to_str().ok_or_else(|| refuse_repository(canonical))?;
    let registered = git_engine::list_worktrees(target).map_err(|error| match error {
        shared_errors::Error::Git { .. } => {
            shared_errors::Error::RepositoryPathUnavailable { path: canonical.to_path_buf() }
        }
        other => other,
    })?;
    match registered.iter().find(|worktree| Path::new(&worktree.path) == canonical) {
        Some(worktree) if !worktree.prunable => Ok(()),
        Some(_) => {
            Err(shared_errors::Error::RepositoryPathUnavailable { path: canonical.to_path_buf() })
        }
        None => Err(refuse_repository(canonical)),
    }
}

fn git_pointer_metadata(canonical: &Path) -> shared_errors::Result<std::fs::Metadata> {
    canonical.join(GIT_DIRECTORY).metadata().map_err(|error| {
        classify_authorized_repository_path_error(
            canonical,
            error,
            REPOSITORY_SCOPE_METADATA_OPERATION,
        )
    })
}

fn git_directory_is_common(common: &Path, canonical: &Path) -> shared_errors::Result<bool> {
    let directory = canonical.join(GIT_DIRECTORY).canonicalize().map_err(|error| {
        classify_authorized_repository_path_error(
            canonical,
            error,
            REPOSITORY_SCOPE_METADATA_OPERATION,
        )
    })?;
    Ok(directory == common)
}

fn registered_worktree_metadata(common: &Path, canonical: &Path) -> shared_errors::Result<()> {
    let target = canonical.to_str().ok_or_else(|| refuse_repository(canonical))?;
    let metadata = git_pointer_metadata(canonical)?;
    if metadata.is_dir() {
        if !git_directory_is_common(common, canonical)? {
            return Err(refuse_repository(canonical));
        }
    } else if !metadata.is_file() {
        return Err(refuse_repository(canonical));
    }
    let current = git_engine::repository_identity(target)?;
    if current != common {
        return Err(refuse_repository(canonical));
    }
    Ok(())
}

fn unavailable_at(error: shared_errors::Error, path: &Path) -> shared_errors::Error {
    match error {
        shared_errors::Error::RepositoryNotFound { .. }
        | shared_errors::Error::RepositoryPathUnavailable { .. } => {
            shared_errors::Error::RepositoryPathUnavailable { path: path.to_path_buf() }
        }
        other => other,
    }
}

fn refuse_identity_error(path: &Path, error: RepositoryIdentityError) -> shared_errors::Error {
    match error {
        RepositoryIdentityError::Metadata { kind, .. } => {
            match unavailable_path_error(path, kind) {
                Some(unavailable) => unavailable,
                None => refuse_repository(path),
            }
        }
        _ => refuse_repository(path),
    }
}

fn refuse_repository(path: &Path) -> shared_errors::Error {
    shared_errors::Error::RepositoryNotInSession { path: Some(path.to_path_buf()) }
}

#[cfg(unix)]
fn same_directory(left: &std::fs::File, right: &std::fs::File) -> std::io::Result<bool> {
    let left = left.metadata()?;
    let right = right.metadata()?;
    Ok(left.dev() == right.dev() && left.ino() == right.ino())
}

#[cfg(unix)]
fn retained_sequencer_open_error(path: &Path, error: rustix::io::Errno) -> shared_errors::Error {
    match error {
        rustix::io::Errno::LOOP | rustix::io::Errno::NOTDIR => refuse_repository(path),
        rustix::io::Errno::NOENT => {
            shared_errors::Error::RepositoryPathUnavailable { path: path.to_path_buf() }
        }
        _ => classify_authorized_repository_path_error(
            path,
            std::io::Error::from(error),
            REPOSITORY_SCOPE_IDENTITY_OPERATION,
        ),
    }
}

#[cfg(unix)]
fn pin_authorized_directory(
    path: &Path,
    canonical: &Path,
    grant: &AuthorizedGrant,
) -> shared_errors::Result<(RepositoryIdentity, std::fs::File)> {
    let (identity, directory) =
        RepositoryIdentity::open_directory(canonical).map_err(map_repository_identity_error)?;
    if identity == grant.identity {
        if same_directory(&directory, &grant.pin).map_err(|error| {
            classify_authorized_repository_path_error(
                path,
                error,
                REPOSITORY_SCOPE_IDENTITY_OPERATION,
            )
        })? {
            return Ok((identity, directory));
        }
        return Err(refuse_repository(path));
    }
    let common = grant.granted_common.as_deref().ok_or_else(|| refuse_repository(path))?;
    let common_pin = grant.common_pin.as_deref().ok_or_else(|| refuse_repository(path))?;
    if !git_engine::is_retained_rebase_sequencer_path(common, path) {
        return Err(refuse_repository(path));
    }
    let root_name =
        path.parent().and_then(Path::file_name).ok_or_else(|| refuse_repository(path))?;
    let sequencer_name = path.file_name().ok_or_else(|| refuse_repository(path))?;
    let flags = rustix::fs::OFlags::RDONLY
        | rustix::fs::OFlags::DIRECTORY
        | rustix::fs::OFlags::NOFOLLOW
        | rustix::fs::OFlags::CLOEXEC;
    let root = rustix::fs::openat(common_pin, root_name, flags, rustix::fs::Mode::empty())
        .map_err(|error| retained_sequencer_open_error(path, error))?;
    let authorized = rustix::fs::openat(&root, sequencer_name, flags, rustix::fs::Mode::empty())
        .map_err(|error| retained_sequencer_open_error(path, error))?;
    if !same_directory(&directory, &std::fs::File::from(authorized)).map_err(|error| {
        classify_authorized_repository_path_error(path, error, REPOSITORY_SCOPE_IDENTITY_OPERATION)
    })? {
        return Err(refuse_repository(path));
    }
    git_engine::verify_retained_rebase_sequencer_directory(&directory)
        .map_err(|_| refuse_repository(path))?;
    if !git_engine::verify_retained_rebase_sequencer_identity(common, path, &directory)
        .map_err(|_| shared_errors::Error::RepositoryPathUnavailable { path: path.to_path_buf() })?
    {
        return Err(shared_errors::Error::RepositoryPathUnavailable { path: path.to_path_buf() });
    }
    Ok((identity, directory))
}

#[derive(Debug, Clone)]
pub struct RepositoryAdmission {
    local: PathBuf,
    canonical: PathBuf,
    metadata: git_engine::RepositoryMetadata,
    grant: AuthorizedGrant,
    directory_identity: RepositoryIdentity,
    directory_pin: std::sync::Arc<std::fs::File>,
    #[cfg(unix)]
    gitdir_pin: std::sync::Arc<std::fs::File>,
    authority: std::sync::Arc<()>,
}

pub async fn admit_and_validate_scheduled_repository(
    scope: Arc<RepositoryScope>,
    scheduler: &GitScheduler,
    path: &Path,
) -> shared_errors::Result<Arc<RepositoryAdmission>> {
    let admission = Arc::new(scope.admit(path)?);
    let admission_scope = Arc::clone(&scope);
    let admitted = Arc::clone(&admission);
    scheduler
        .run(
            GitOperationKind::Read,
            None,
            Some(crate::jobs::named_job_for_scope("repository-admission", admission.common())?),
            move |_| {
                admission_scope.validate_repository_admission(&admitted)?;
                Ok(())
            },
        )
        .await?;
    Ok(admission)
}

impl RepositoryAdmission {
    #[cfg(unix)]
    pub fn pinned_gitdir(&self) -> shared_errors::Result<std::fs::File> {
        self.gitdir_pin.try_clone().map_err(|_| refuse_repository(&self.local))
    }

    pub fn matches_directory(&self, directory: &std::fs::File) -> shared_errors::Result<bool> {
        let expected = self.directory_pin.metadata().map_err(|_| refuse_repository(&self.local))?;
        let actual = directory.metadata().map_err(|_| refuse_repository(&self.local))?;
        Ok(expected.dev() == actual.dev() && expected.ino() == actual.ino())
    }
    pub fn local(&self) -> &Path {
        &self.local
    }
    pub fn canonical(&self) -> &Path {
        &self.canonical
    }
    pub fn identity(&self) -> &RepositoryIdentity {
        &self.grant.identity
    }
    pub fn same_grant(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.authority, &other.authority)
            && self.grant == other.grant
            && self.canonical == other.canonical
    }
    pub fn common(&self) -> &Path {
        self.metadata.common()
    }
    pub fn gitdir(&self) -> &Path {
        self.metadata.gitdir()
    }
    pub fn metadata(&self) -> &git_engine::RepositoryMetadata {
        &self.metadata
    }
    pub fn with_binding<T>(
        &self,
        operation: impl FnOnce() -> shared_errors::Result<T>,
    ) -> shared_errors::Result<T> {
        git_engine::with_repository_binding(&self.canonical, &self.metadata, operation)
    }

    pub fn with_checked_directory<T>(
        &self,
        operation: impl FnOnce(&std::fs::File) -> shared_errors::Result<T>,
    ) -> shared_errors::Result<T> {
        let unavailable =
            || shared_errors::Error::RepositoryPathUnavailable { path: self.local.clone() };
        let directory = std::fs::File::open(&self.canonical).map_err(|_| unavailable())?;
        if !self.matches_directory(&directory).map_err(|_| unavailable())? {
            return Err(unavailable());
        }
        self.with_binding(|| operation(&directory))
    }

    pub fn with_workdir_binding<T>(
        &self,
        operation: impl FnOnce(PathBuf) -> shared_errors::Result<T>,
    ) -> shared_errors::Result<T> {
        self.with_binding(|| operation(self.canonical.clone()))
    }
}

impl RepositoryScope {
    pub fn with_valid_admission<T>(
        &self,
        admission: &RepositoryAdmission,
        operation: impl FnOnce() -> shared_errors::Result<T>,
    ) -> shared_errors::Result<T> {
        self.validate_repository_admission(admission)?;
        let entries = self.entries.read().map_err(|_| scope_lock_poisoned())?;
        let current = entries.entries.get(&admission.grant.identity);
        if !current.is_some_and(|entry| {
            entry.generation == admission.grant.generation
                && entry.entry.granted == admission.grant.source
                && entry.granted_common == admission.grant.granted_common
        }) {
            return Err(refuse_repository(&admission.local));
        }
        operation()
    }

    pub fn admit(&self, path: &Path) -> shared_errors::Result<RepositoryAdmission> {
        self.admit_after_authorization(path, || {}, || {})
    }

    #[cfg(feature = "test-support")]
    pub fn admit_with_authorization_checkpoint(
        &self,
        path: &Path,
        checkpoint: impl FnOnce(),
    ) -> shared_errors::Result<RepositoryAdmission> {
        self.admit_after_authorization(path, checkpoint, || {})
    }

    #[cfg(feature = "test-support")]
    pub fn admit_with_metadata_checkpoint(
        &self,
        path: &Path,
        checkpoint: impl FnOnce(),
    ) -> shared_errors::Result<RepositoryAdmission> {
        self.admit_after_authorization(path, || {}, checkpoint)
    }

    fn admit_after_authorization(
        &self,
        path: &Path,
        checkpoint: impl FnOnce(),
        metadata_checkpoint: impl FnOnce(),
    ) -> shared_errors::Result<RepositoryAdmission> {
        let grant = match self.authorize_repository(path) {
            Ok(grant) => grant,
            Err(shared_errors::Error::RepositoryNotInSession { .. }) => {
                self.grant_registered_worktree(path)?;
                self.authorize_repository(path)?
            }
            Err(error) => return Err(error),
        };
        checkpoint();
        let canonical = path
            .canonicalize()
            .map_err(|error| classify_registered_repository_metadata_error(path, error, true))?;
        let text = canonical.to_str().ok_or_else(|| shared_errors::Error::Validation {
            reason: REPOSITORY_PATH_NOT_UTF8.to_owned(),
        })?;
        let reusable = RepositoryIdentity::from_directory(&canonical)
            .map_err(map_repository_identity_error)?
            == grant.identity;
        let metadata = match grant.granted_metadata.as_ref() {
            Some(pinned) if reusable => {
                if !pinned
                    .unchanged_on_disk(&canonical)
                    .map_err(|error| unavailable_at(error, path))?
                {
                    git_engine::repository_metadata(text)
                        .map_err(|error| unavailable_at(error, path))?;
                    return Err(self.changed_grant_error(&grant, path));
                }
                pinned.clone()
            }
            _ => git_engine::repository_metadata(text)
                .map_err(|error| unavailable_at(error, path))?,
        };
        metadata_checkpoint();
        #[cfg(unix)]
        let (directory_identity, directory_pin) =
            pin_authorized_directory(path, &canonical, &grant)?;
        #[cfg(not(unix))]
        let (directory_identity, directory_pin) = RepositoryIdentity::open_directory(&canonical)
            .map_err(map_repository_identity_error)?;
        if reusable != (directory_identity == grant.identity) {
            return Err(refuse_repository(path));
        }
        #[cfg(unix)]
        if let Some(common_pin) = grant.common_pin.as_deref()
            && !metadata.matches_common_directory(common_pin)?
            && (directory_identity == grant.identity
                || !git_engine::is_retained_rebase_sequencer_path(
                    grant.granted_common.as_deref().ok_or_else(|| refuse_repository(path))?,
                    &canonical,
                )
                || metadata.gitdir() != canonical.join(GIT_DIRECTORY).as_path()
                || metadata.common() != metadata.gitdir())
        {
            return Err(refuse_repository(path));
        }
        #[cfg(unix)]
        let gitdir_pin = {
            let descriptor = rustix::fs::open(
                metadata.gitdir(),
                rustix::fs::OFlags::RDONLY
                    | rustix::fs::OFlags::DIRECTORY
                    | rustix::fs::OFlags::NOFOLLOW
                    | rustix::fs::OFlags::CLOEXEC,
                rustix::fs::Mode::empty(),
            )
            .map_err(|error| {
                classify_authorized_repository_path_error(
                    path,
                    std::io::Error::from(error),
                    REPOSITORY_SCOPE_METADATA_OPERATION,
                )
            })?;
            let file = std::fs::File::from(descriptor);
            if !metadata.matches_gitdir_directory(&file)? {
                return Err(refuse_repository(path));
            }
            std::sync::Arc::new(file)
        };
        if RepositoryIdentity::from_directory(&canonical).map_err(map_repository_identity_error)?
            != directory_identity
        {
            return Err(refuse_repository(path));
        }
        Ok(RepositoryAdmission {
            local: path.to_path_buf(),
            canonical,
            metadata,
            grant,
            directory_identity,
            directory_pin: std::sync::Arc::new(directory_pin),
            #[cfg(unix)]
            gitdir_pin,
            authority: std::sync::Arc::clone(&self.authority),
        })
    }

    fn changed_grant_error(&self, grant: &AuthorizedGrant, path: &Path) -> shared_errors::Error {
        if grant.source != GrantSource::LinkedWorktree {
            return refuse_repository(path);
        }
        match self.remove_repository_grant(grant.identity.as_str()) {
            Ok(_) => shared_errors::Error::RepositoryPathUnavailable { path: path.to_path_buf() },
            Err(error) => error,
        }
    }

    pub fn validate_repository_admission(
        &self,
        admission: &RepositoryAdmission,
    ) -> shared_errors::Result<()> {
        self.validate_repository_admission_after_authorization(admission, || {})
    }

    #[cfg(feature = "test-support")]
    pub fn validate_repository_admission_with_authorization_checkpoint(
        &self,
        admission: &RepositoryAdmission,
        checkpoint: impl FnOnce(),
    ) -> shared_errors::Result<()> {
        self.validate_repository_admission_after_authorization(admission, checkpoint)
    }

    fn validate_repository_admission_after_authorization(
        &self,
        admission: &RepositoryAdmission,
        checkpoint: impl FnOnce(),
    ) -> shared_errors::Result<()> {
        if !std::sync::Arc::ptr_eq(&self.authority, &admission.authority) {
            return Err(refuse_repository(&admission.local));
        }
        let current_grant = self.authorize_repository(&admission.local)?;
        if current_grant != admission.grant {
            return Err(refuse_repository(&admission.local));
        }
        checkpoint();
        let current = admission.local.canonicalize().map_err(|error| {
            classify_registered_repository_metadata_error(&admission.local, error, true)
        })?;
        let metadata_unchanged = admission
            .metadata
            .unchanged_on_disk(&admission.canonical)
            .map_err(|error| unavailable_at(error, &admission.local))?;
        let directory_identity = RepositoryIdentity::from_directory(&admission.canonical)
            .map_err(map_repository_identity_error)?;
        if current != admission.canonical
            || !metadata_unchanged
            || directory_identity != admission.directory_identity
        {
            return Err(shared_errors::Error::RepositoryPathUnavailable {
                path: admission.local.clone(),
            });
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
#[path = "../tests/unit/directory_pins.rs"]
mod directory_pin_tests;
