use crate::lore::LoreRepository;
use crate::repository_scope::{
    GrantSource, RepositoryScope, RestoredGrant, ScopeSnapshot, repository_identity_from_directory,
};
use serde::Serialize;
use shared_errors::{Error, Result};
use shared_types::RepositoryIdentityError;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

const OPEN_OPERATION: &str = "open_repository";
const PATH_NOT_UTF8: &str = "repository path is not UTF-8";
const LOCK_POISONED: &str = "repository grant lock is poisoned";
const MULTIPLE_STALE_GRANTS: &str = "multiple stale repository grants at path";
const GRANT_EPOCH_EXHAUSTED: &str = "repository grant epoch is exhausted";

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryGrantView {
    pub identity: String,
    pub canonical_path: String,
    pub granted_at_unix_seconds: i64,
    pub active: bool,
    pub identity_changed: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryGrantList {
    pub grants: Vec<RepositoryGrantView>,
    pub unreadable_count: usize,
}

#[derive(Default)]
struct GrantLedger {
    epochs: HashMap<String, u64>,
    latest: u64,
}

impl GrantLedger {
    fn touch(&mut self, identity: &str) -> Result<u64> {
        let epoch = self
            .latest
            .checked_add(1)
            .ok_or_else(|| Error::Validation { reason: GRANT_EPOCH_EXHAUSTED.to_owned() })?;
        self.latest = epoch;
        self.epochs.insert(identity.to_owned(), epoch);
        Ok(epoch)
    }

    fn is_current(&self, identity: &str, epoch: u64) -> bool {
        self.epochs.get(identity) == Some(&epoch)
    }
}

fn lock_grants() -> Result<MutexGuard<'static, GrantLedger>> {
    static LOCK: OnceLock<Mutex<GrantLedger>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(GrantLedger::default()))
        .lock()
        .map_err(|_| Error::Ipc { detail: LOCK_POISONED.to_owned() })
}

enum PriorDurableGrant {
    Recorded(Option<store::AuthorizedRepositoryGrant>),
    Rekeyed { recorded_identity: String, canonical_path: String },
}

pub struct GrantRollback {
    identity: String,
    epoch: u64,
    scope: ScopeSnapshot,
    durable: PriorDurableGrant,
}

pub struct TrackedOpen {
    pub canonical: PathBuf,
    pub rollback: GrantRollback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantRollbackOutcome {
    Restored,
    Superseded,
}

pub fn open_repository(
    store: &store::SqlStore,
    scope: &RepositoryScope,
    path: &Path,
) -> Result<PathBuf> {
    Ok(open_repository_tracked(store, scope, path)?.canonical)
}

pub fn open_repository_tracked(
    store: &store::SqlStore,
    scope: &RepositoryScope,
    path: &Path,
) -> Result<TrackedOpen> {
    let canonical = path.canonicalize().map_err(|error| Error::Repo {
        operation: OPEN_OPERATION,
        path: Some(path.to_path_buf()),
        detail: error.to_string(),
    })?;
    let canonical = match LoreRepository::containing(&canonical) {
        Some(lore) => lore.root().to_path_buf(),
        None => canonical,
    };
    let identity = repository_identity_from_directory(&canonical)?;
    let text =
        canonical.to_str().ok_or_else(|| Error::Validation { reason: PATH_NOT_UTF8.to_owned() })?;
    let mut ledger = lock_grants()?;
    let grants = store::load_authorized_repositories(store, store::DurableGrantee::Gui)?.grants;
    let prior_scope = scope.snapshot_entry(&identity)?;
    let stale = grants
        .iter()
        .filter(|grant| grant.canonical_path == text && grant.identity != identity.as_str())
        .collect::<Vec<_>>();
    let identity_text = identity.as_str().to_owned();
    let (epoch, durable) = match stale.as_slice() {
        [] => {
            let prior = grants.iter().find(|grant| grant.identity == identity_text).cloned();
            let epoch = record_grant(
                &mut ledger,
                store,
                scope,
                identity,
                &canonical,
                store::DurableGrantee::Gui,
            )
            .map_err(engine_shared::explain_missing_repository)?;
            (epoch, PriorDurableGrant::Recorded(prior))
        }
        [old] => {
            let recorded_identity = old.identity.clone();
            let epoch = regrant_grant(
                &mut ledger,
                store,
                scope,
                &recorded_identity,
                identity,
                &canonical,
                GrantSource::UserDialog,
            )
            .map_err(engine_shared::explain_missing_repository)?;
            let canonical_path = text.to_owned();
            (epoch, PriorDurableGrant::Rekeyed { recorded_identity, canonical_path })
        }
        _ => return Err(Error::Validation { reason: MULTIPLE_STALE_GRANTS.to_owned() }),
    };
    let rollback = GrantRollback { identity: identity_text, epoch, scope: prior_scope, durable };
    Ok(TrackedOpen { canonical, rollback })
}

pub fn roll_back_open(
    store: &store::SqlStore,
    scope: &RepositoryScope,
    rollback: GrantRollback,
) -> Result<GrantRollbackOutcome> {
    let mut ledger = lock_grants()?;
    if !ledger.is_current(&rollback.identity, rollback.epoch) {
        return Ok(GrantRollbackOutcome::Superseded);
    }
    let grantee = store::DurableGrantee::Gui;
    match &rollback.durable {
        PriorDurableGrant::Recorded(Some(grant)) => {
            store::restore_authorized_repository(store, grantee, grant)?
        }
        PriorDurableGrant::Recorded(None) => {
            store::remove_authorized_repository(store, grantee, &rollback.identity)?;
        }
        PriorDurableGrant::Rekeyed { recorded_identity, canonical_path } => {
            store::rekey_authorized_repository(
                store,
                grantee,
                &rollback.identity,
                recorded_identity,
                canonical_path,
            )?
        }
    }
    scope.restore_entry(rollback.scope)?;
    ledger.touch(&rollback.identity)?;
    Ok(GrantRollbackOutcome::Restored)
}

fn regrant_grant(
    ledger: &mut GrantLedger,
    store: &store::SqlStore,
    scope: &RepositoryScope,
    recorded_identity: &str,
    identity: shared_types::RepositoryIdentity,
    canonical: &Path,
    source: GrantSource,
) -> Result<u64> {
    let text =
        canonical.to_str().ok_or_else(|| Error::Validation { reason: PATH_NOT_UTF8.to_owned() })?;
    let previous = scope.lookup(&identity)?;
    scope.grant_repository_identity(identity.clone(), canonical, source)?;
    let result = confirm_grant(scope, canonical).and_then(|()| {
        store::rekey_authorized_repository(
            store,
            store::DurableGrantee::Gui,
            recorded_identity,
            identity.as_str(),
            text,
        )
    });
    if let Err(error) = result {
        scope.remove_repository_grant(identity.as_str())?;
        if let Some(entry) = previous {
            scope.grant_repository_identity(identity, &entry.canonical, entry.granted)?;
        }
        return Err(error);
    }
    ledger.touch(identity.as_str())
}

pub fn record_repository_grant_for_grantee(
    store: &store::SqlStore,
    scope: &RepositoryScope,
    identity: shared_types::RepositoryIdentity,
    canonical: &Path,
    grantee: store::DurableGrantee,
) -> Result<()> {
    let mut ledger = lock_grants()?;
    record_grant(&mut ledger, store, scope, identity, canonical, grantee)?;
    Ok(())
}

fn confirm_grant(scope: &RepositoryScope, canonical: &Path) -> Result<()> {
    if scope.lore_repository(canonical)?.is_some() {
        return Ok(());
    }
    let admission = scope.admit(canonical)?;
    scope.validate_repository_admission(&admission)
}

fn record_grant(
    ledger: &mut GrantLedger,
    store: &store::SqlStore,
    scope: &RepositoryScope,
    identity: shared_types::RepositoryIdentity,
    canonical: &Path,
    grantee: store::DurableGrantee,
) -> Result<u64> {
    let text =
        canonical.to_str().ok_or_else(|| Error::Validation { reason: PATH_NOT_UTF8.to_owned() })?;
    let previous = scope.lookup(&identity)?;
    if previous.as_ref().is_some_and(|entry| {
        entry.canonical.as_path() == canonical && entry.granted == GrantSource::UserDialog
    }) {
        let needs_regrant = match confirm_grant(scope, canonical) {
            Ok(()) => false,
            Err(Error::RepositoryNotInSession { .. } | Error::RepositoryPathUnavailable { .. }) => {
                true
            }
            Err(error) => return Err(error),
        };
        if !needs_regrant {
            store::record_authorized_repository(store, grantee, identity.as_str(), text)?;
            return ledger.touch(identity.as_str());
        }
    }
    scope.grant_repository_identity(identity.clone(), canonical, GrantSource::UserDialog)?;
    let result = confirm_grant(scope, canonical).and_then(|()| {
        store::record_authorized_repository(store, grantee, identity.as_str(), text)
    });
    if let Err(error) = result {
        match previous {
            Some(entry) => {
                scope.grant_repository_identity(identity, &entry.canonical, entry.granted)?;
            }
            None => {
                scope.remove_repository_grant(identity.as_str())?;
            }
        }
        return Err(error);
    }
    ledger.touch(identity.as_str())
}

fn require_recorded_grant(store: &store::SqlStore, identity: &str, canonical: &Path) -> Result<()> {
    let text =
        canonical.to_str().ok_or_else(|| Error::Validation { reason: PATH_NOT_UTF8.to_owned() })?;
    let recorded = store::load_authorized_repositories(store, store::DurableGrantee::Gui)?
        .grants
        .iter()
        .any(|grant| grant.identity == identity && grant.canonical_path == text);
    if recorded {
        Ok(())
    } else {
        Err(Error::RepositoryNotInSession { path: Some(canonical.to_path_buf()) })
    }
}

fn lock_restoring_grant(
    store: &store::SqlStore,
    identity: &str,
    canonical: &Path,
    epoch: Option<u64>,
) -> Result<MutexGuard<'static, GrantLedger>> {
    let ledger = lock_grants()?;
    if ledger.epochs.get(identity).copied() != epoch {
        return Err(Error::RepositoryNotInSession { path: Some(canonical.to_path_buf()) });
    }
    require_recorded_grant(store, identity, canonical)?;
    Ok(ledger)
}

pub fn restore_repository_grant_with_store(
    store: &store::SqlStore,
    scope: &RepositoryScope,
    recorded_identity: &str,
    canonical: &Path,
) -> Result<RestoredGrant> {
    let epoch = lock_grants()?.epochs.get(recorded_identity).copied();
    let restored =
        scope.restore_authorized_repository_grant(recorded_identity, canonical, || {
            lock_restoring_grant(store, recorded_identity, canonical, epoch)
        })?;
    #[cfg(target_os = "macos")]
    if restored == RestoredGrant::IdentityMismatch {
        let recorded = shared_types::RepositoryIdentity::parse_recorded(recorded_identity)
            .map_err(|error| Error::Validation { reason: identity_error_text(&error) })?;
        let live = repository_identity_from_directory(canonical)?;
        let live_canonical = canonical.canonicalize().map_err(|error| Error::Repo {
            operation: OPEN_OPERATION,
            path: Some(canonical.to_path_buf()),
            detail: error.to_string(),
        })?;
        if live_canonical == canonical && recorded.is_legacy_identity_for(&live) {
            let mut ledger = lock_restoring_grant(store, recorded_identity, canonical, epoch)?;
            return match regrant_grant(
                &mut ledger,
                store,
                scope,
                recorded_identity,
                live,
                canonical,
                GrantSource::RestoredGrant,
            ) {
                Ok(_) => Ok(RestoredGrant::Rekeyed),
                Err(error) if shared_errors::is_repository_unavailable_code(error.code()) => {
                    Ok(RestoredGrant::Unavailable(engine_git::repository_unavailable_reason(
                        canonical,
                    )))
                }
                Err(error) => Err(error),
            };
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = store;
    Ok(restored)
}

pub fn list_scoped_repository_grants(
    store: &store::SqlStore,
    scope: &RepositoryScope,
) -> Result<RepositoryGrantList> {
    let active = scope.granted_repository_identities()?;
    let load = store::load_authorized_repositories(store, store::DurableGrantee::Gui)?;
    let grants = load
        .grants
        .into_iter()
        .map(|grant| RepositoryGrantView {
            active: active.iter().any(|identity| identity == &grant.identity),
            identity_changed: false,
            identity: grant.identity,
            canonical_path: grant.canonical_path,
            granted_at_unix_seconds: grant.granted_at_unix_seconds,
        })
        .collect();
    Ok(RepositoryGrantList { grants, unreadable_count: load.recoveries.len() })
}

fn identity_error_text(error: &RepositoryIdentityError) -> String {
    match error {
        RepositoryIdentityError::Metadata { path, detail, .. } => {
            format!("{}: {detail}", path.display())
        }
        RepositoryIdentityError::NotUtf8 { .. } => "path is not UTF-8".into(),
        RepositoryIdentityError::MalformedRecorded => "recorded identity is malformed".into(),
    }
}

fn live_identity_differs(grant: &RepositoryGrantView) -> Result<bool> {
    match shared_types::RepositoryIdentity::from_directory(Path::new(&grant.canonical_path)) {
        Ok(identity) => Ok(identity.as_str() != grant.identity),
        Err(RepositoryIdentityError::Metadata {
            kind:
                std::io::ErrorKind::NotFound
                | std::io::ErrorKind::NotADirectory
                | std::io::ErrorKind::PermissionDenied,
            ..
        }) => Ok(false),
        Err(error) => Err(Error::Repo {
            operation: OPEN_OPERATION,
            path: Some(PathBuf::from(&grant.canonical_path)),
            detail: format!(
                "repository identity could not be read: {}",
                identity_error_text(&error)
            ),
        }),
    }
}

pub fn list_repository_grants(
    store: &store::SqlStore,
    scope: &RepositoryScope,
) -> Result<RepositoryGrantList> {
    let mut list = list_scoped_repository_grants(store, scope)?;
    for grant in list.grants.iter_mut().filter(|grant| !grant.active) {
        grant.identity_changed = live_identity_differs(grant)?;
    }
    Ok(list)
}

pub fn revoke_repository_grant(
    store: &store::SqlStore,
    scope: &RepositoryScope,
    identity: &str,
) -> Result<bool> {
    let mut ledger = lock_grants()?;
    let recorded =
        store::remove_authorized_repository(store, store::DurableGrantee::Gui, identity)?;
    let scoped = scope.remove_repository_grant(identity)?;
    ledger.touch(identity)?;
    Ok(scoped || recorded)
}
