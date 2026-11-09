use std::time::{SystemTime, UNIX_EPOCH};

use shared_errors::{Error, Result};
use shared_types::remote_consent::{
    MAX_REMOTE_CONSENT_KEY_BYTES, RemoteDeploymentConsentGrant, RemoteDeploymentConsentRequest,
};

use crate::SqlStore;
use crate::authorized_repository::DurableGrantee;
use crate::durable_blob::{self, grantee_key, grantee_prefix};
use crate::engine::{REMOTE_DEPLOYMENT_CONSENT, RecordVersion, WriteSet};
use crate::error::{store_err, store_failure};
use crate::sql::payload_bytes_of;

const SUBJECT: &str = REMOTE_DEPLOYMENT_CONSENT.name();

pub const REMOTE_DEPLOYMENT_CONSENT_ENCODING_VERSION: u8 = 1;
pub const REMOTE_DEPLOYMENT_CONSENT_RECORD_BUDGET_BYTES: usize = 8 * 1024;
pub const REMOTE_DEPLOYMENT_CONSENT_LIMIT: u64 = 64;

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
    let durable = store.durable_handle();
    store.write_blocking(payload_bytes_of(&(&grantee, &key, &value))?, move |_| {
        let record_key = grantee_key(grantee.as_str(), &key);
        durable.commit_optimistic(|snapshot| {
            let existing = snapshot.version(&REMOTE_DEPLOYMENT_CONSENT, &record_key)?;
            let population = durable_blob::count(
                snapshot,
                &REMOTE_DEPLOYMENT_CONSENT,
                &grantee_prefix(grantee.as_str()),
            )?;
            if existing == RecordVersion::ABSENT && population >= REMOTE_DEPLOYMENT_CONSENT_LIMIT {
                return Err(store_failure(
                    VALIDATION_OPERATION,
                    SUBJECT,
                    "remote deployment consent limit reached",
                ));
            }
            let mut writes = WriteSet::new();
            durable_blob::put_versioned(
                &mut writes,
                &REMOTE_DEPLOYMENT_CONSENT,
                &record_key,
                &key,
                &value,
                REMOTE_DEPLOYMENT_CONSENT_RECORD_BUDGET_BYTES,
                existing,
            )?;
            Ok((writes, ()))
        })
    })
}

pub fn get_remote_deployment_consent(
    store: &SqlStore,
    grantee: DurableGrantee,
    key: &str,
) -> Result<Option<RemoteDeploymentConsentGrant>> {
    validate_key(key)?;
    let snapshot = store.durable_handle().snapshot()?;
    durable_blob::get(
        &snapshot,
        &REMOTE_DEPLOYMENT_CONSENT,
        &grantee_key(grantee.as_str(), key),
        REMOTE_DEPLOYMENT_CONSENT_RECORD_BUDGET_BYTES,
    )?
    .map(|value| decode_grant(key, &value))
    .transpose()
}

pub fn list_remote_deployment_consent(
    store: &SqlStore,
    grantee: DurableGrantee,
) -> Result<RemoteDeploymentConsentLoad> {
    let snapshot = store.durable_handle().snapshot()?;
    let rows = durable_blob::list(
        &snapshot,
        &REMOTE_DEPLOYMENT_CONSENT,
        &grantee_prefix(grantee.as_str()),
        REMOTE_DEPLOYMENT_CONSENT_LIMIT.cast_signed(),
        MAX_REMOTE_CONSENT_KEY_BYTES,
        REMOTE_DEPLOYMENT_CONSENT_RECORD_BUDGET_BYTES,
    )?;
    let mut load = RemoteDeploymentConsentLoad { grants: Vec::new(), recoveries: Vec::new() };
    for row in rows {
        match decode_grant(&row.key, &row.payload) {
            Ok(grant) => load.grants.push(grant),
            Err(recovery) => load.recoveries.push(recovery),
        }
    }
    Ok(load)
}

pub fn remove_remote_deployment_consent(
    store: &SqlStore,
    grantee: DurableGrantee,
    key: &str,
) -> Result<bool> {
    validate_key(key)?;
    let key = key.to_owned();
    let durable = store.durable_handle();
    store.write_blocking(payload_bytes_of(&(&grantee, &key))?, move |_| {
        durable.delete_if_present(&REMOTE_DEPLOYMENT_CONSENT, &grantee_key(grantee.as_str(), &key))
    })
}

fn encode_grant(grant: &RemoteDeploymentConsentGrant) -> Result<Vec<u8>> {
    grant.validate().map_err(refusal)?;
    let body = serde_json::to_vec(grant).map_err(store_err("encode", SUBJECT))?;
    if body.len() + 1 > REMOTE_DEPLOYMENT_CONSENT_RECORD_BUDGET_BYTES {
        return Err(store_failure(
            VALIDATION_OPERATION,
            SUBJECT,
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
            SUBJECT,
            "remote deployment consent record has an unsupported encoding",
        ));
    }
    let grant: RemoteDeploymentConsentGrant =
        serde_json::from_slice(&value[1..]).map_err(|_| {
            store_failure(
                VALIDATION_OPERATION,
                SUBJECT,
                "remote deployment consent record is corrupt",
            )
        })?;
    grant.validate().map_err(refusal)?;
    if grant.consent_key() != key {
        return Err(store_failure(
            VALIDATION_OPERATION,
            SUBJECT,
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
            SUBJECT,
            "remote deployment consent key is invalid",
        ));
    }
    Ok(())
}

fn current_unix_seconds() -> Result<i64> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(store_err("current_unix_seconds", SUBJECT))?
        .as_secs();
    i64::try_from(elapsed).map_err(store_err("current_unix_seconds", SUBJECT))
}

fn refusal(error: shared_errors::RemoteConnectError) -> Error {
    store_failure(VALIDATION_OPERATION, SUBJECT, &error.to_string())
}
