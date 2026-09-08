use std::fmt::Display;
use std::time::{SystemTime, UNIX_EPOCH};

use redb::{Database, ReadableTable, TableHandle};
use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};

use crate::schema::AUTHORIZED_REPOSITORY_TABLE;

pub const AUTHORIZED_REPOSITORY_ENCODING_VERSION: u8 = 1;
pub const AUTHORIZED_REPOSITORY_MAX_PATH_BYTES: usize = 4096;
pub const AUTHORIZED_REPOSITORY_MAX_IDENTITY_BYTES: usize = 1024;
pub const AUTHORIZED_REPOSITORY_RECORD_BUDGET_BYTES: usize = 8 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorizedRepositoryGrant {
    pub identity: String,
    pub canonical_path: String,
    pub granted_at_unix_seconds: i64,
}

pub fn record_authorized_repository(
    database: &Database,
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
    let value = encode_grant(&grant)?;
    let transaction = database.begin_write().map_err(grant_error("begin_write"))?;
    {
        let mut table = transaction
            .open_table(AUTHORIZED_REPOSITORY_TABLE)
            .map_err(grant_error("open_table"))?;
        table.insert(identity, value.as_slice()).map_err(grant_error("insert"))?;
    }
    transaction.commit().map_err(grant_error("commit"))
}

#[derive(Debug)]
pub struct AuthorizedRepositoryLoad {
    pub grants: Vec<AuthorizedRepositoryGrant>,
    pub recoveries: Vec<Error>,
}

pub fn load_authorized_repositories(database: &Database) -> Result<AuthorizedRepositoryLoad> {
    let transaction = database.begin_read().map_err(grant_error("begin_read"))?;
    let table =
        transaction.open_table(AUTHORIZED_REPOSITORY_TABLE).map_err(grant_error("open_table"))?;
    let mut load = AuthorizedRepositoryLoad { grants: Vec::new(), recoveries: Vec::new() };
    for entry in table.iter().map_err(grant_error("iter"))? {
        let (key, value) = entry.map_err(grant_error("read"))?;
        match decode_grant(key.value(), value.value()) {
            Ok(grant) => load.grants.push(grant),
            Err(recovery) => load.recoveries.push(recovery),
        }
    }
    Ok(load)
}

pub fn remove_authorized_repository(database: &Database, identity: &str) -> Result<bool> {
    validate_identity(identity)?;
    let transaction = database.begin_write().map_err(grant_error("begin_write"))?;
    let mut table =
        transaction.open_table(AUTHORIZED_REPOSITORY_TABLE).map_err(grant_error("open_table"))?;
    let removed = table.remove(identity).map_err(grant_error("remove"))?.is_some();
    drop(table);
    transaction.commit().map_err(grant_error("commit"))?;
    Ok(removed)
}

fn encode_grant(grant: &AuthorizedRepositoryGrant) -> Result<Vec<u8>> {
    let body = serde_json::to_vec(grant).map_err(grant_error("encode"))?;
    if body.len() + 1 > AUTHORIZED_REPOSITORY_RECORD_BUDGET_BYTES {
        return Err(invalid("authorized repository grant exceeds its size limit"));
    }
    let mut value = vec![AUTHORIZED_REPOSITORY_ENCODING_VERSION];
    value.extend(body);
    Ok(value)
}

fn decode_grant(identity: &str, value: &[u8]) -> Result<AuthorizedRepositoryGrant> {
    validate_identity(identity)?;
    if value.len() > AUTHORIZED_REPOSITORY_RECORD_BUDGET_BYTES
        || value.first() != Some(&AUTHORIZED_REPOSITORY_ENCODING_VERSION)
    {
        return Err(invalid("authorized repository grant has an unsupported encoding or size"));
    }
    let grant: AuthorizedRepositoryGrant = serde_json::from_slice(&value[1..])
        .map_err(|_| invalid("authorized repository grant record is corrupt"))?;
    if grant.identity != identity {
        return Err(invalid("authorized repository grant key does not match its identity"));
    }
    validate_path(&grant.canonical_path)?;
    Ok(grant)
}

fn validate_identity(identity: &str) -> Result<()> {
    if identity.is_empty()
        || identity.len() > AUTHORIZED_REPOSITORY_MAX_IDENTITY_BYTES
        || identity.chars().any(char::is_control)
    {
        return Err(invalid("authorized repository identity is invalid"));
    }
    Ok(())
}

fn validate_path(path: &str) -> Result<()> {
    if path.is_empty()
        || path.len() > AUTHORIZED_REPOSITORY_MAX_PATH_BYTES
        || path.chars().any(char::is_control)
    {
        return Err(invalid("authorized repository path is invalid"));
    }
    Ok(())
}

fn current_unix_seconds() -> Result<i64> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| Error::Store {
            operation: "current_unix_seconds",
            table: AUTHORIZED_REPOSITORY_TABLE.name().to_owned(),
            detail: error.to_string(),
        })?
        .as_secs();
    i64::try_from(elapsed).map_err(|error| Error::Store {
        operation: "current_unix_seconds",
        table: AUTHORIZED_REPOSITORY_TABLE.name().to_owned(),
        detail: error.to_string(),
    })
}

fn invalid(detail: &str) -> Error {
    Error::Store {
        operation: "authorized_repository_validation",
        table: AUTHORIZED_REPOSITORY_TABLE.name().to_owned(),
        detail: detail.to_owned(),
    }
}

fn grant_error<E: Display>(operation: &'static str) -> impl FnOnce(E) -> Error {
    move |error| Error::Store {
        operation,
        table: AUTHORIZED_REPOSITORY_TABLE.name().to_owned(),
        detail: error.to_string(),
    }
}
