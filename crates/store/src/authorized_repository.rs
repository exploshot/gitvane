use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};

use crate::SqlStore;
use crate::error::{store_err, store_failure};
use crate::sql::durable_records;
use crate::sql::error::write_transaction;
use crate::sql::payload_bytes_of;
use crate::sql::tables::DURABLE_AUTHORIZED_REPOSITORIES_TABLE;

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
    store.write_blocking(
        payload_bytes_of(&(&grant, &grantee, &identity, &value))?,
        move |connection| {
            write_transaction(
                connection,
                VALIDATION_OPERATION,
                DURABLE_AUTHORIZED_REPOSITORIES_TABLE,
                |connection| {
                    let existing = durable_records::security_exists(
                        connection,
                        DURABLE_AUTHORIZED_REPOSITORIES_TABLE,
                        grantee.as_str(),
                        &identity,
                    )?;
                    if !existing
                        && durable_records::security_count(
                            connection,
                            DURABLE_AUTHORIZED_REPOSITORIES_TABLE,
                            grantee.as_str(),
                        )? >= AUTHORIZED_REPOSITORY_LIST_LIMIT
                    {
                        return Err(store_failure(
                            VALIDATION_OPERATION,
                            DURABLE_AUTHORIZED_REPOSITORIES_TABLE,
                            "authorized repository grant limit reached",
                        ));
                    }
                    durable_records::security_put(
                        connection,
                        DURABLE_AUTHORIZED_REPOSITORIES_TABLE,
                        grantee.as_str(),
                        &identity,
                        &value,
                    )
                },
            )
        },
    )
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
            DURABLE_AUTHORIZED_REPOSITORIES_TABLE,
            "authorized repository rekey requires a new identity",
        ));
    }
    let recorded_identity = recorded_identity.to_owned();
    let identity = identity.to_owned();
    let canonical_path = canonical_path.to_owned();
    store.write_blocking(
        payload_bytes_of(&(&canonical_path, &grantee, &identity, &recorded_identity))?,
        move |connection| {
            write_transaction(
                connection,
                VALIDATION_OPERATION,
                DURABLE_AUTHORIZED_REPOSITORIES_TABLE,
                |connection| {
                    let old = durable_records::security_get(
                        connection,
                        DURABLE_AUTHORIZED_REPOSITORIES_TABLE,
                        grantee.as_str(),
                        &recorded_identity,
                    )?
                    .ok_or_else(|| {
                        store_failure(
                            VALIDATION_OPERATION,
                            DURABLE_AUTHORIZED_REPOSITORIES_TABLE,
                            "recorded repository grant disappeared during restore",
                        )
                    })?;
                    let mut grant = decode_grant(&recorded_identity, &old)?;
                    if grant.canonical_path != canonical_path {
                        return Err(store_failure(
                            VALIDATION_OPERATION,
                            DURABLE_AUTHORIZED_REPOSITORIES_TABLE,
                            "recorded repository grant path changed during restore",
                        ));
                    }
                    if durable_records::security_exists(
                        connection,
                        DURABLE_AUTHORIZED_REPOSITORIES_TABLE,
                        grantee.as_str(),
                        &identity,
                    )? {
                        return Err(store_failure(
                            VALIDATION_OPERATION,
                            DURABLE_AUTHORIZED_REPOSITORIES_TABLE,
                            "new repository grant identity already exists",
                        ));
                    }
                    grant.identity = identity.clone();
                    let value = encode_grant(&grant)?;
                    if !durable_records::security_remove(
                        connection,
                        DURABLE_AUTHORIZED_REPOSITORIES_TABLE,
                        grantee.as_str(),
                        &recorded_identity,
                    )? {
                        return Err(store_failure(
                            VALIDATION_OPERATION,
                            DURABLE_AUTHORIZED_REPOSITORIES_TABLE,
                            "recorded repository grant disappeared during restore",
                        ));
                    }
                    durable_records::security_put(
                        connection,
                        DURABLE_AUTHORIZED_REPOSITORIES_TABLE,
                        grantee.as_str(),
                        &identity,
                        &value,
                    )
                },
            )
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
    store.read_blocking(move |connection| {
        let rows = durable_records::security_list(
            connection,
            DURABLE_AUTHORIZED_REPOSITORIES_TABLE,
            grantee.as_str(),
            AUTHORIZED_REPOSITORY_LIST_LIMIT,
            AUTHORIZED_REPOSITORY_MAX_IDENTITY_BYTES,
            AUTHORIZED_REPOSITORY_RECORD_BUDGET_BYTES,
        )?;
        let mut load = AuthorizedRepositoryLoad { grants: Vec::new(), recoveries: Vec::new() };
        for row in rows {
            match decode_grant(&row.record_key, &row.payload) {
                Ok(grant) => load.grants.push(grant),
                Err(recovery) => load.recoveries.push(recovery),
            }
        }
        Ok(load)
    })
}

pub fn remove_authorized_repository(
    store: &SqlStore,
    grantee: DurableGrantee,
    identity: &str,
) -> Result<bool> {
    validate_identity(identity)?;
    let identity = identity.to_owned();
    store.write_blocking(payload_bytes_of(&(&grantee, &identity))?, move |connection| {
        durable_records::security_remove(
            connection,
            DURABLE_AUTHORIZED_REPOSITORIES_TABLE,
            grantee.as_str(),
            &identity,
        )
    })
}

fn encode_grant(grant: &AuthorizedRepositoryGrant) -> Result<Vec<u8>> {
    let body = serde_json::to_vec(grant)
        .map_err(store_err("encode", DURABLE_AUTHORIZED_REPOSITORIES_TABLE))?;
    if body.len() + 1 > AUTHORIZED_REPOSITORY_RECORD_BUDGET_BYTES {
        return Err(store_failure(
            VALIDATION_OPERATION,
            DURABLE_AUTHORIZED_REPOSITORIES_TABLE,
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
            DURABLE_AUTHORIZED_REPOSITORIES_TABLE,
            "authorized repository grant has an unsupported encoding or size",
        ));
    }
    let grant: AuthorizedRepositoryGrant = serde_json::from_slice(&value[1..]).map_err(|_| {
        store_failure(
            VALIDATION_OPERATION,
            DURABLE_AUTHORIZED_REPOSITORIES_TABLE,
            "authorized repository grant record is corrupt",
        )
    })?;
    if grant.identity != identity {
        return Err(store_failure(
            VALIDATION_OPERATION,
            DURABLE_AUTHORIZED_REPOSITORIES_TABLE,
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
            DURABLE_AUTHORIZED_REPOSITORIES_TABLE,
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
            DURABLE_AUTHORIZED_REPOSITORIES_TABLE,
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
            table: DURABLE_AUTHORIZED_REPOSITORIES_TABLE.to_owned(),
            detail: error.to_string(),
        })?
        .as_secs();
    i64::try_from(elapsed).map_err(|error| Error::Store {
        operation: "current_unix_seconds",
        table: DURABLE_AUTHORIZED_REPOSITORIES_TABLE.to_owned(),
        detail: error.to_string(),
    })
}
