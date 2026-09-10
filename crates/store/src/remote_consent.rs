use std::fmt::Display;
use std::time::{SystemTime, UNIX_EPOCH};

use redb::{Database, ReadableTable, ReadableTableMetadata, TableHandle};
use shared_errors::{Error, Result};
use shared_types::remote_consent::{
    RemoteDeploymentConsentGrant, RemoteDeploymentConsentRequest, MAX_REMOTE_CONSENT_KEY_BYTES,
};

use crate::schema::REMOTE_DEPLOYMENT_CONSENT_TABLE;

pub const REMOTE_DEPLOYMENT_CONSENT_ENCODING_VERSION: u8 = 1;
pub const REMOTE_DEPLOYMENT_CONSENT_RECORD_BUDGET_BYTES: usize = 8 * 1024;
pub const REMOTE_DEPLOYMENT_CONSENT_LIMIT: u64 = 64;

#[derive(Debug)]
pub struct RemoteDeploymentConsentLoad {
    pub grants: Vec<RemoteDeploymentConsentGrant>,
    pub recoveries: Vec<Error>,
}

pub fn record_remote_deployment_consent(
    database: &Database,
    request: &RemoteDeploymentConsentRequest,
) -> Result<RemoteDeploymentConsentGrant> {
    let grant =
        RemoteDeploymentConsentGrant::approve(request, current_unix_seconds()?).map_err(refusal)?;
    put_remote_deployment_consent(database, &grant)?;
    Ok(grant)
}

pub fn put_remote_deployment_consent(
    database: &Database,
    grant: &RemoteDeploymentConsentGrant,
) -> Result<()> {
    let key = grant.consent_key();
    validate_key(&key)?;
    let value = encode_grant(grant)?;
    let transaction = database.begin_write().map_err(consent_error("begin_write"))?;
    {
        let mut table = transaction
            .open_table(REMOTE_DEPLOYMENT_CONSENT_TABLE)
            .map_err(consent_error("open_table"))?;
        if table.get(key.as_str()).map_err(consent_error("get"))?.is_none()
            && table.len().map_err(consent_error("len"))? >= REMOTE_DEPLOYMENT_CONSENT_LIMIT
        {
            return Err(invalid("remote deployment consent limit reached"));
        }
        table.insert(key.as_str(), value.as_slice()).map_err(consent_error("insert"))?;
    }
    transaction.commit().map_err(consent_error("commit"))
}

pub fn get_remote_deployment_consent(
    database: &Database,
    key: &str,
) -> Result<Option<RemoteDeploymentConsentGrant>> {
    validate_key(key)?;
    let transaction = database.begin_read().map_err(consent_error("begin_read"))?;
    let table = transaction
        .open_table(REMOTE_DEPLOYMENT_CONSENT_TABLE)
        .map_err(consent_error("open_table"))?;
    let grant = table
        .get(key)
        .map_err(consent_error("get"))?
        .map(|value| decode_grant(key, value.value()))
        .transpose();
    grant
}

pub fn list_remote_deployment_consent(database: &Database) -> Result<RemoteDeploymentConsentLoad> {
    let transaction = database.begin_read().map_err(consent_error("begin_read"))?;
    let table = transaction
        .open_table(REMOTE_DEPLOYMENT_CONSENT_TABLE)
        .map_err(consent_error("open_table"))?;
    if table.len().map_err(consent_error("len"))? > REMOTE_DEPLOYMENT_CONSENT_LIMIT {
        return Err(invalid("remote deployment consent table exceeds its row limit"));
    }
    let mut load = RemoteDeploymentConsentLoad { grants: Vec::new(), recoveries: Vec::new() };
    for entry in table.iter().map_err(consent_error("iter"))? {
        let (key, value) = entry.map_err(consent_error("read"))?;
        match decode_grant(key.value(), value.value()) {
            Ok(grant) => load.grants.push(grant),
            Err(recovery) => load.recoveries.push(recovery),
        }
    }
    Ok(load)
}

pub fn remove_remote_deployment_consent(database: &Database, key: &str) -> Result<bool> {
    validate_key(key)?;
    let transaction = database.begin_write().map_err(consent_error("begin_write"))?;
    let mut table = transaction
        .open_table(REMOTE_DEPLOYMENT_CONSENT_TABLE)
        .map_err(consent_error("open_table"))?;
    let removed = table.remove(key).map_err(consent_error("remove"))?.is_some();
    drop(table);
    transaction.commit().map_err(consent_error("commit"))?;
    Ok(removed)
}

fn encode_grant(grant: &RemoteDeploymentConsentGrant) -> Result<Vec<u8>> {
    grant.validate().map_err(refusal)?;
    let body = serde_json::to_vec(grant).map_err(consent_error("encode"))?;
    if body.len() + 1 > REMOTE_DEPLOYMENT_CONSENT_RECORD_BUDGET_BYTES {
        return Err(invalid("remote deployment consent record exceeds its size limit"));
    }
    let mut value = vec![REMOTE_DEPLOYMENT_CONSENT_ENCODING_VERSION];
    value.extend(body);
    Ok(value)
}

fn decode_grant(key: &str, value: &[u8]) -> Result<RemoteDeploymentConsentGrant> {
    validate_key(key)?;
    if value.len() > REMOTE_DEPLOYMENT_CONSENT_RECORD_BUDGET_BYTES
        || value.first() != Some(&REMOTE_DEPLOYMENT_CONSENT_ENCODING_VERSION)
    {
        return Err(invalid("remote deployment consent record has an unsupported encoding"));
    }
    let grant: RemoteDeploymentConsentGrant = serde_json::from_slice(&value[1..])
        .map_err(|_| invalid("remote deployment consent record is corrupt"))?;
    grant.validate().map_err(refusal)?;
    if grant.consent_key() != key {
        return Err(invalid("remote deployment consent key does not match its destination"));
    }
    Ok(grant)
}

fn validate_key(key: &str) -> Result<()> {
    if key.is_empty()
        || key.len() > MAX_REMOTE_CONSENT_KEY_BYTES
        || key.chars().any(char::is_control)
    {
        return Err(invalid("remote deployment consent key is invalid"));
    }
    Ok(())
}

fn current_unix_seconds() -> Result<i64> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(consent_error("current_unix_seconds"))?
        .as_secs();
    i64::try_from(elapsed).map_err(consent_error("current_unix_seconds"))
}

fn refusal(error: shared_errors::RemoteConnectError) -> Error {
    invalid(&error.to_string())
}

fn invalid(detail: &str) -> Error {
    Error::Store {
        operation: "remote_deployment_consent_validation",
        table: REMOTE_DEPLOYMENT_CONSENT_TABLE.name().to_owned(),
        detail: detail.to_owned(),
    }
}

fn consent_error<E: Display>(operation: &'static str) -> impl FnOnce(E) -> Error {
    move |error| Error::Store {
        operation,
        table: REMOTE_DEPLOYMENT_CONSENT_TABLE.name().to_owned(),
        detail: error.to_string(),
    }
}
