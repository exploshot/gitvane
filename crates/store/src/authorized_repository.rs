use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};

use crate::SqlStore;
use crate::durable_blob::{self, grantee_key, grantee_prefix};
use crate::engine::{AUTHORIZED_REPOSITORIES, RecordVersion, WriteSet};
use crate::error::{store_err, store_failure};
use crate::sql::payload_bytes_of;

const SUBJECT: &str = AUTHORIZED_REPOSITORIES.name();

pub const AUTHORIZED_REPOSITORY_ENCODING_VERSION: u8 = 1;
pub const AUTHORIZED_REPOSITORY_MAX_PATH_BYTES: usize = 4096;
pub const AUTHORIZED_REPOSITORY_MAX_IDENTITY_BYTES: usize = 1024;
pub const AUTHORIZED_REPOSITORY_RECORD_BUDGET_BYTES: usize = 8 * 1024;
pub const AUTHORIZED_REPOSITORY_LIST_LIMIT: i64 = 4_096;

const VALIDATION_OPERATION: &str = "authorized_repository_validation";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DurableGrantee {
    Gui,
    Cli,
}

impl DurableGrantee {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Gui => "gui",
            Self::Cli => "cli",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorizedRepositoryGrant {
    pub identity: String,
    pub canonical_path: String,
    pub granted_at_unix_seconds: i64,
}

pub fn record_authorized_repository(
    store: &SqlStore,
    grantee: DurableGrantee,
    identity: &str,
    canonical_path: &str,
) -> Result<()> {
    validate_identity(identity)?;
    validate_path(canonical_path)?;
    let granted_at_unix_seconds = current_unix_seconds()?;
    let grant = AuthorizedRepositoryGrant {
        identity: identity.to_owned(),
        canonical_path: canonical_path.to_owned(),
        granted_at_unix_seconds,
    };
    write_grant(store, grantee, grant)
}

pub fn restore_authorized_repository(
    store: &SqlStore,
    grantee: DurableGrantee,
    grant: &AuthorizedRepositoryGrant,
) -> Result<()> {
    validate_identity(&grant.identity)?;
    validate_path(&grant.canonical_path)?;
    write_grant(store, grantee, grant.clone())
}

fn write_grant(
    store: &SqlStore,
    grantee: DurableGrantee,
    grant: AuthorizedRepositoryGrant,
) -> Result<()> {
    let value = encode_grant(&grant)?;
    let identity = grant.identity.clone();
    let durable = store.durable_handle();
    store.write_blocking(payload_bytes_of(&(&grant, &grantee, &identity, &value))?, move |_| {
        let key = grantee_key(grantee.as_str(), &identity);
        durable.commit_optimistic(|snapshot| {
            let existing = snapshot.version(&AUTHORIZED_REPOSITORIES, &key)?;
            if existing == RecordVersion::ABSENT
                && durable_blob::count(
                    snapshot,
                    &AUTHORIZED_REPOSITORIES,
                    &grantee_prefix(grantee.as_str()),
                )? >= AUTHORIZED_REPOSITORY_LIST_LIMIT.cast_unsigned()
            {
                return Err(store_failure(
                    VALIDATION_OPERATION,
                    SUBJECT,
                    "authorized repository grant limit reached",
                ));
            }
            let mut writes = WriteSet::new();
            durable_blob::put_versioned(
                &mut writes,
                &AUTHORIZED_REPOSITORIES,
                &key,
                &identity,
                &value,
                AUTHORIZED_REPOSITORY_RECORD_BUDGET_BYTES,
                existing,
            )?;
            Ok((writes, ()))
        })
    })
}

pub fn rekey_authorized_repository(
    store: &SqlStore,
    grantee: DurableGrantee,
    recorded_identity: &str,
    identity: &str,
    canonical_path: &str,
) -> Result<()> {
    validate_identity(recorded_identity)?;
    validate_identity(identity)?;
    validate_path(canonical_path)?;
    if recorded_identity == identity {
        return Err(store_failure(
            VALIDATION_OPERATION,
            SUBJECT,
            "authorized repository rekey requires a new identity",
        ));
    }
    let recorded_identity = recorded_identity.to_owned();
    let identity = identity.to_owned();
    let canonical_path = canonical_path.to_owned();
    let durable = store.durable_handle();
    store.write_blocking(
        payload_bytes_of(&(&canonical_path, &grantee, &identity, &recorded_identity))?,
        move |_| {
            let old_key = grantee_key(grantee.as_str(), &recorded_identity);
            let new_key = grantee_key(grantee.as_str(), &identity);
            durable.commit_optimistic(|snapshot| {
                let old = snapshot.get(&AUTHORIZED_REPOSITORIES, &old_key)?.ok_or_else(|| {
                    store_failure(
                        VALIDATION_OPERATION,
                        SUBJECT,
                        "recorded repository grant disappeared during restore",
                    )
                })?;
                let mut grant = decode_grant(&recorded_identity, &old.value.payload)?;
                if grant.canonical_path != canonical_path {
                    return Err(store_failure(
                        VALIDATION_OPERATION,
                        SUBJECT,
                        "recorded repository grant path changed during restore",
                    ));
                }
                if snapshot.version(&AUTHORIZED_REPOSITORIES, &new_key)? != RecordVersion::ABSENT {
                    return Err(store_failure(
                        VALIDATION_OPERATION,
                        SUBJECT,
                        "new repository grant identity already exists",
                    ));
                }
                grant.identity = identity.clone();
                let value = encode_grant(&grant)?;
                let mut writes = WriteSet::new();
                writes.delete_if(&AUTHORIZED_REPOSITORIES, &old_key, old.version)?;
                durable_blob::put_versioned(
                    &mut writes,
                    &AUTHORIZED_REPOSITORIES,
                    &new_key,
                    &identity,
                    &value,
                    AUTHORIZED_REPOSITORY_RECORD_BUDGET_BYTES,
                    RecordVersion::ABSENT,
                )?;
                Ok((writes, ()))
            })
        },
    )
}

#[derive(Debug)]
pub struct AuthorizedRepositoryLoad {
    pub grants: Vec<AuthorizedRepositoryGrant>,
    pub recoveries: Vec<Error>,
}

pub fn load_authorized_repositories(
    store: &SqlStore,
    grantee: DurableGrantee,
) -> Result<AuthorizedRepositoryLoad> {
    let snapshot = store.durable_handle().snapshot()?;
    let rows = durable_blob::list(
        &snapshot,
        &AUTHORIZED_REPOSITORIES,
        &grantee_prefix(grantee.as_str()),
        AUTHORIZED_REPOSITORY_LIST_LIMIT,
        AUTHORIZED_REPOSITORY_MAX_IDENTITY_BYTES,
        AUTHORIZED_REPOSITORY_RECORD_BUDGET_BYTES,
    )?;
    let mut load = AuthorizedRepositoryLoad { grants: Vec::new(), recoveries: Vec::new() };
    for row in rows {
        match decode_grant(&row.key, &row.payload) {
            Ok(grant) => load.grants.push(grant),
            Err(recovery) => load.recoveries.push(recovery),
        }
    }
    Ok(load)
}

pub fn remove_authorized_repository(
    store: &SqlStore,
    grantee: DurableGrantee,
    identity: &str,
) -> Result<bool> {
    validate_identity(identity)?;
    let identity = identity.to_owned();
    let durable = store.durable_handle();
    store.write_blocking(payload_bytes_of(&(&grantee, &identity))?, move |_| {
        durable
            .delete_if_present(&AUTHORIZED_REPOSITORIES, &grantee_key(grantee.as_str(), &identity))
    })
}

fn encode_grant(grant: &AuthorizedRepositoryGrant) -> Result<Vec<u8>> {
    let body = serde_json::to_vec(grant).map_err(store_err("encode", SUBJECT))?;
    if body.len() + 1 > AUTHORIZED_REPOSITORY_RECORD_BUDGET_BYTES {
        return Err(store_failure(
            VALIDATION_OPERATION,
            SUBJECT,
            "authorized repository grant exceeds its size limit",
        ));
    }
    let mut value = vec![AUTHORIZED_REPOSITORY_ENCODING_VERSION];
    value.extend(body);
    Ok(value)
}

pub(crate) fn decode_grant(identity: &str, value: &[u8]) -> Result<AuthorizedRepositoryGrant> {
    validate_identity(identity)?;
    if value.len() > AUTHORIZED_REPOSITORY_RECORD_BUDGET_BYTES
        || value.first() != Some(&AUTHORIZED_REPOSITORY_ENCODING_VERSION)
    {
        return Err(store_failure(
            VALIDATION_OPERATION,
            SUBJECT,
            "authorized repository grant has an unsupported encoding or size",
        ));
    }
    let grant: AuthorizedRepositoryGrant = serde_json::from_slice(&value[1..]).map_err(|_| {
        store_failure(
            VALIDATION_OPERATION,
            SUBJECT,
            "authorized repository grant record is corrupt",
        )
    })?;
    if grant.identity != identity {
        return Err(store_failure(
            VALIDATION_OPERATION,
            SUBJECT,
            "authorized repository grant key does not match its identity",
        ));
    }
    validate_path(&grant.canonical_path)?;
    Ok(grant)
}

fn validate_identity(identity: &str) -> Result<()> {
    if identity.is_empty()
        || identity.len() > AUTHORIZED_REPOSITORY_MAX_IDENTITY_BYTES
        || identity.chars().any(char::is_control)
    {
        return Err(store_failure(
            VALIDATION_OPERATION,
            SUBJECT,
            "authorized repository identity is invalid",
        ));
    }
    Ok(())
}

fn validate_path(path: &str) -> Result<()> {
    if path.is_empty()
        || path.len() > AUTHORIZED_REPOSITORY_MAX_PATH_BYTES
        || path.chars().any(char::is_control)
    {
        return Err(store_failure(
            VALIDATION_OPERATION,
            SUBJECT,
            "authorized repository path is invalid",
        ));
    }
    Ok(())
}

fn current_unix_seconds() -> Result<i64> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| Error::Store {
            operation: "current_unix_seconds",
            table: SUBJECT.to_owned(),
            detail: error.to_string(),
        })?
        .as_secs();
    i64::try_from(elapsed).map_err(|error| Error::Store {
        operation: "current_unix_seconds",
        table: SUBJECT.to_owned(),
        detail: error.to_string(),
    })
}
