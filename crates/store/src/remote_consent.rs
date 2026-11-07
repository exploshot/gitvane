use std::time::{SystemTime, UNIX_EPOCH};

use shared_errors::{Error, Result};
use shared_types::remote_consent::{
    MAX_REMOTE_CONSENT_KEY_BYTES, RemoteDeploymentConsentGrant, RemoteDeploymentConsentRequest,
};

use crate::SqlStore;
use crate::authorized_repository::DurableGrantee;
use crate::error::{store_err, store_failure};
use crate::sql::durable_records;
use crate::sql::error::write_transaction;
use crate::sql::payload_bytes_of;
use crate::sql::tables::DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE;

pub const REMOTE_DEPLOYMENT_CONSENT_ENCODING_VERSION: u8 = 1;
pub const REMOTE_DEPLOYMENT_CONSENT_RECORD_BUDGET_BYTES: usize = 8 * 1024;
pub const REMOTE_DEPLOYMENT_CONSENT_LIMIT: u64 = 64;
const PUT_OPERATION: &str = "put_remote_deployment_consent";

const VALIDATION_OPERATION: &str = "remote_deployment_consent_validation";

#[derive(Debug)]
pub struct RemoteDeploymentConsentLoad {
    pub grants: Vec<RemoteDeploymentConsentGrant>,
    pub recoveries: Vec<Error>,
}

pub fn record_remote_deployment_consent(
    store: &SqlStore,
    grantee: DurableGrantee,
    request: &RemoteDeploymentConsentRequest,
) -> Result<RemoteDeploymentConsentGrant> {
    let grant =
        RemoteDeploymentConsentGrant::approve(request, current_unix_seconds()?).map_err(refusal)?;
    put_remote_deployment_consent(store, grantee, &grant)?;
    Ok(grant)
}

pub fn put_remote_deployment_consent(
    store: &SqlStore,
    grantee: DurableGrantee,
    grant: &RemoteDeploymentConsentGrant,
) -> Result<()> {
    let key = grant.consent_key();
    validate_key(&key)?;
    let value = encode_grant(grant)?;
    store.write_blocking(payload_bytes_of(&(&grantee, &key, &value))?, move |connection| {
        write_transaction(
            connection,
            PUT_OPERATION,
            DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE,
            |connection| {
                let existing = durable_records::security_get(
                    connection,
                    DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE,
                    grantee.as_str(),
                    &key,
                )?;
                let population = durable_records::security_list(
                    connection,
                    DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE,
                    grantee.as_str(),
                    i64::try_from(REMOTE_DEPLOYMENT_CONSENT_LIMIT).map_err(store_err(
                        PUT_OPERATION,
                        DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE,
                    ))?,
                    MAX_REMOTE_CONSENT_KEY_BYTES,
                    REMOTE_DEPLOYMENT_CONSENT_RECORD_BUDGET_BYTES,
                )?
                .len() as u64;
                if existing.is_none() && population >= REMOTE_DEPLOYMENT_CONSENT_LIMIT {
                    return Err(store_failure(
                        VALIDATION_OPERATION,
                        DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE,
                        "remote deployment consent limit reached",
                    ));
                }
                durable_records::security_put(
                    connection,
                    DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE,
                    grantee.as_str(),
                    &key,
                    &value,
                )
            },
        )
    })
}

pub fn get_remote_deployment_consent(
    store: &SqlStore,
    grantee: DurableGrantee,
    key: &str,
) -> Result<Option<RemoteDeploymentConsentGrant>> {
    validate_key(key)?;
    let key = key.to_owned();
    store.read_blocking(move |connection| {
        durable_records::security_get(
            connection,
            DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE,
            grantee.as_str(),
            &key,
        )?
        .map(|value| decode_grant(&key, &value))
        .transpose()
    })
}

pub fn list_remote_deployment_consent(
    store: &SqlStore,
    grantee: DurableGrantee,
) -> Result<RemoteDeploymentConsentLoad> {
    store.read_blocking(move |connection| {
        let rows = durable_records::security_list(
            connection,
            DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE,
            grantee.as_str(),
            i64::try_from(REMOTE_DEPLOYMENT_CONSENT_LIMIT).map_err(store_err(
                VALIDATION_OPERATION,
                DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE,
            ))?,
            MAX_REMOTE_CONSENT_KEY_BYTES,
            REMOTE_DEPLOYMENT_CONSENT_RECORD_BUDGET_BYTES,
        )?;
        let mut load = RemoteDeploymentConsentLoad { grants: Vec::new(), recoveries: Vec::new() };
        for row in rows {
            match decode_grant(&row.record_key, &row.payload) {
                Ok(grant) => load.grants.push(grant),
                Err(recovery) => load.recoveries.push(recovery),
            }
        }
        Ok(load)
    })
}

pub fn remove_remote_deployment_consent(
    store: &SqlStore,
    grantee: DurableGrantee,
    key: &str,
) -> Result<bool> {
    validate_key(key)?;
    let key = key.to_owned();
    store.write_blocking(payload_bytes_of(&(&grantee, &key))?, move |connection| {
        durable_records::security_remove(
            connection,
            DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE,
            grantee.as_str(),
            &key,
        )
    })
}

fn encode_grant(grant: &RemoteDeploymentConsentGrant) -> Result<Vec<u8>> {
    grant.validate().map_err(refusal)?;
    let body = serde_json::to_vec(grant)
        .map_err(store_err("encode", DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE))?;
    if body.len() + 1 > REMOTE_DEPLOYMENT_CONSENT_RECORD_BUDGET_BYTES {
        return Err(store_failure(
            VALIDATION_OPERATION,
            DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE,
            "remote deployment consent record exceeds its size limit",
        ));
    }
    let mut value = vec![REMOTE_DEPLOYMENT_CONSENT_ENCODING_VERSION];
    value.extend(body);
    Ok(value)
}

pub(crate) fn decode_grant(key: &str, value: &[u8]) -> Result<RemoteDeploymentConsentGrant> {
    validate_key(key)?;
    if value.len() > REMOTE_DEPLOYMENT_CONSENT_RECORD_BUDGET_BYTES
        || value.first() != Some(&REMOTE_DEPLOYMENT_CONSENT_ENCODING_VERSION)
    {
        return Err(store_failure(
            VALIDATION_OPERATION,
            DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE,
            "remote deployment consent record has an unsupported encoding",
        ));
    }
    let grant: RemoteDeploymentConsentGrant =
        serde_json::from_slice(&value[1..]).map_err(|_| {
            store_failure(
                VALIDATION_OPERATION,
                DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE,
                "remote deployment consent record is corrupt",
            )
        })?;
    grant.validate().map_err(refusal)?;
    if grant.consent_key() != key {
        return Err(store_failure(
            VALIDATION_OPERATION,
            DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE,
            "remote deployment consent key does not match its destination",
        ));
    }
    Ok(grant)
}

fn validate_key(key: &str) -> Result<()> {
    if key.is_empty()
        || key.len() > MAX_REMOTE_CONSENT_KEY_BYTES
        || key.chars().any(char::is_control)
    {
        return Err(store_failure(
            VALIDATION_OPERATION,
            DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE,
            "remote deployment consent key is invalid",
        ));
    }
    Ok(())
}

fn current_unix_seconds() -> Result<i64> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(store_err("current_unix_seconds", DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE))?
        .as_secs();
    i64::try_from(elapsed)
        .map_err(store_err("current_unix_seconds", DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE))
}

fn refusal(error: shared_errors::RemoteConnectError) -> Error {
    store_failure(VALIDATION_OPERATION, DURABLE_REMOTE_DEPLOYMENT_CONSENT_TABLE, &error.to_string())
}
