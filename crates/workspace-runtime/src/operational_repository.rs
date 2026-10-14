use crate::repository_scope::{
    GrantSource, RepositoryScope, RestoredGrant, repository_identity_from_directory,
};
use serde::Serialize;
use shared_errors::{Error, Result};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

const OPEN_OPERATION: &str = "open_repository";
const PATH_NOT_UTF8: &str = "repository path is not UTF-8";
const LOCK_POISONED: &str = "repository grant lock is poisoned";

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

fn grant_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

pub fn open_repository(
    store: &store::SqlStore,
    scope: &RepositoryScope,
    path: &Path,
) -> Result<PathBuf> {
    let canonical = path.canonicalize().map_err(|error| Error::Repo {
        operation: OPEN_OPERATION,
        path: Some(path.to_path_buf()),
        detail: error.to_string(),
    })?;
    let identity = repository_identity_from_directory(&canonical)?;
    let text =
        canonical.to_str().ok_or_else(|| Error::Validation { reason: PATH_NOT_UTF8.to_owned() })?;
    let stale = store::load_authorized_repositories(store, store::DurableGrantee::Gui)?
        .grants
        .into_iter()
        .filter(|grant| grant.canonical_path == text && grant.identity != identity.as_str())
        .collect::<Vec<_>>();
    match stale.as_slice() {
        [] => record_repository_grant(store, scope, identity, &canonical)?,
        [old] => regrant_repository_grant(store, scope, &old.identity, identity, &canonical)?,
        _ => {
            return Err(Error::Validation {
                reason: "multiple stale repository grants at path".to_owned(),
            });
        }
    }
    Ok(canonical)
}

pub fn regrant_repository_grant(
    store: &store::SqlStore,
    scope: &RepositoryScope,
    recorded_identity: &str,
    identity: shared_types::RepositoryIdentity,
    canonical: &Path,
) -> Result<()> {
    regrant_repository_grant_with_source(
        store,
        scope,
        recorded_identity,
        identity,
        canonical,
        GrantSource::UserDialog,
    )
}

fn regrant_repository_grant_with_source(
    store: &store::SqlStore,
    scope: &RepositoryScope,
    recorded_identity: &str,
    identity: shared_types::RepositoryIdentity,
    canonical: &Path,
    source: GrantSource,
) -> Result<()> {
    let _guard =
        grant_lock().lock().map_err(|_| Error::Ipc { detail: LOCK_POISONED.to_owned() })?;
    let text =
        canonical.to_str().ok_or_else(|| Error::Validation { reason: PATH_NOT_UTF8.to_owned() })?;
    let previous = scope.lookup(&identity)?;
    scope.grant_repository_identity(identity.clone(), canonical, source)?;
    let result = scope.admit(canonical).and_then(|admission| {
        scope.validate_repository_admission(&admission)?;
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
    Ok(())
}

pub fn record_repository_grant(
    store: &store::SqlStore,
    scope: &RepositoryScope,
    identity: shared_types::RepositoryIdentity,
    canonical: &Path,
) -> Result<()> {
    record_repository_grant_for_grantee(
        store,
        scope,
        identity,
        canonical,
        store::DurableGrantee::Gui,
    )
}

pub fn record_repository_grant_for_grantee(
    store: &store::SqlStore,
    scope: &RepositoryScope,
    identity: shared_types::RepositoryIdentity,
    canonical: &Path,
    grantee: store::DurableGrantee,
) -> Result<()> {
    let _guard =
        grant_lock().lock().map_err(|_| Error::Ipc { detail: LOCK_POISONED.to_owned() })?;
    let text =
        canonical.to_str().ok_or_else(|| Error::Validation { reason: PATH_NOT_UTF8.to_owned() })?;
    let previous = scope.lookup(&identity)?;
    if previous.as_ref().is_some_and(|entry| {
        entry.canonical.as_path() == canonical && entry.granted == GrantSource::UserDialog
    }) {
        let needs_regrant = match scope
            .admit(canonical)
            .and_then(|admission| scope.validate_repository_admission(&admission))
        {
            Ok(()) => false,
            Err(Error::RepositoryNotInSession { .. } | Error::RepositoryPathUnavailable { .. }) => {
                true
            }
            Err(error) => return Err(error),
        };
        if !needs_regrant {
            return store::record_authorized_repository(store, grantee, identity.as_str(), text);
        }
    }
    scope.grant_repository_identity(identity.clone(), canonical, GrantSource::UserDialog)?;
    let result = scope.admit(canonical).and_then(|admission| {
        scope.validate_repository_admission(&admission)?;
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
    Ok(())
}

pub fn restore_repository_grant_with_store(
    store: &store::SqlStore,
    scope: &RepositoryScope,
    recorded_identity: &str,
    canonical: &Path,
) -> Result<RestoredGrant> {
    let restored = scope.restore_repository_grant(recorded_identity, canonical)?;
    #[cfg(target_os = "macos")]
    if restored == RestoredGrant::IdentityMismatch {
        let recorded = shared_types::RepositoryIdentity::parse_recorded(recorded_identity)
            .map_err(|error| Error::Validation { reason: format!("{error:?}") })?;
        let live = repository_identity_from_directory(canonical)?;
        let live_canonical = canonical.canonicalize().map_err(|error| Error::Repo {
            operation: OPEN_OPERATION,
            path: Some(canonical.to_path_buf()),
            detail: error.to_string(),
        })?;
        if live_canonical == canonical && recorded.is_legacy_identity_for(&live) {
            return match regrant_repository_grant_with_source(
                store,
                scope,
                recorded_identity,
                live,
                canonical,
                GrantSource::RestoredGrant,
            ) {
                Ok(()) => Ok(RestoredGrant::Rekeyed),
                Err(error) if shared_errors::is_repository_unavailable_code(error.code()) => {
                    Ok(RestoredGrant::Unavailable(git_engine::repository_unavailable_reason(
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

pub fn list_repository_grants(
    store: &store::SqlStore,
    scope: &RepositoryScope,
) -> Result<RepositoryGrantList> {
    let active = scope.granted_repository_identities()?;
    let load = store::load_authorized_repositories(store, store::DurableGrantee::Gui)?;
    let grants = load
        .grants
        .into_iter()
        .map(|grant| -> Result<RepositoryGrantView> {
            let is_active = active.iter().any(|identity| identity == &grant.identity);
            let identity_changed = if is_active {
                false
            } else {
                match shared_types::RepositoryIdentity::from_directory(Path::new(
                    &grant.canonical_path,
                )) {
                    Ok(identity) => identity.as_str() != grant.identity,
                    Err(shared_types::RepositoryIdentityError::Metadata {
                        kind:
                            std::io::ErrorKind::NotFound
                            | std::io::ErrorKind::NotADirectory
                            | std::io::ErrorKind::PermissionDenied,
                        ..
                    }) => false,
                    Err(error) => {
                        return Err(Error::Repo {
                            operation: OPEN_OPERATION,
                            path: Some(PathBuf::from(&grant.canonical_path)),
                            detail: format!("repository identity could not be read: {error:?}"),
                        });
                    }
                }
            };
            Ok(RepositoryGrantView {
                active: is_active,
                identity_changed,
                identity: grant.identity,
                canonical_path: grant.canonical_path,
                granted_at_unix_seconds: grant.granted_at_unix_seconds,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(RepositoryGrantList { grants, unreadable_count: load.recoveries.len() })
}

pub fn revoke_repository_grant(
    store: &store::SqlStore,
    scope: &RepositoryScope,
    identity: &str,
) -> Result<bool> {
    let _guard =
        grant_lock().lock().map_err(|_| Error::Ipc { detail: LOCK_POISONED.to_owned() })?;
    let recorded =
        store::remove_authorized_repository(store, store::DurableGrantee::Gui, identity)?;
    let scoped = scope.remove_repository_grant(identity)?;
    Ok(scoped || recorded)
}
