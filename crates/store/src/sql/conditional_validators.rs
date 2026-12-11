// see NGG-336
use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use shared_types::{
    ConditionalValidatorRecord, MAX_CONDITIONAL_ACCOUNT_SCOPE_BYTES,
    MAX_CONDITIONAL_REQUEST_KEY_BYTES, MAX_CONDITIONAL_VALIDATORS,
};

use crate::engine::{CONDITIONAL_REQUEST_VALIDATORS, Engine, RecordKey, Snapshot, WriteSet};

const NEGATIVE_STORED_AT: &str = "conditional validator stored_at must not be negative";
const OVER_CAPACITY: &str = "stored conditional validators exceed their per-scope capacity";
const INVALID_ACCOUNT_SCOPE: &str = "conditional validator account scope is empty or too long";
const INVALID_REQUEST_KEY: &str = "conditional validator request key is empty or too long";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredConditionalValidator {
    account_scope: String,
    request_key: String,
    etag: Option<String>,
    last_modified: Option<String>,
    stored_at: i64,
}

fn scope_prefix(account_scope: &str) -> RecordKey {
    RecordKey::new().text(account_scope)
}

fn validator_key(account_scope: &str, request_key: &str) -> RecordKey {
    scope_prefix(account_scope).text(request_key)
}

fn require_bounded(value: &str, max_bytes: usize, reason: &str) -> Result<()> {
    if value.is_empty() || value.len() > max_bytes {
        return Err(Error::Validation { reason: reason.to_string() });
    }
    Ok(())
}

fn require_account_scope(account_scope: &str) -> Result<()> {
    require_bounded(account_scope, MAX_CONDITIONAL_ACCOUNT_SCOPE_BYTES, INVALID_ACCOUNT_SCOPE)
}

fn scope_rows(snapshot: &Snapshot, account_scope: &str) -> Result<Vec<StoredConditionalValidator>> {
    Ok(snapshot
        .scan_prefix(&CONDITIONAL_REQUEST_VALIDATORS, &scope_prefix(account_scope))?
        .into_iter()
        .map(|(_, record)| record.value)
        .collect())
}

pub fn upsert_conditional_validator(
    engine: &Engine,
    record: &ConditionalValidatorRecord,
) -> Result<usize> {
    if record.stored_at() < 0 {
        return Err(Error::Validation {
            reason: format!("{NEGATIVE_STORED_AT}: {}", record.stored_at()),
        });
    }
    let encoded = StoredConditionalValidator {
        account_scope: record.account_scope().to_string(),
        request_key: record.request_key().to_string(),
        etag: record.etag().map(str::to_string),
        last_modified: record.last_modified().map(str::to_string),
        stored_at: record.stored_at(),
    };
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        writes.put(
            &CONDITIONAL_REQUEST_VALIDATORS,
            &validator_key(&encoded.account_scope, &encoded.request_key),
            &encoded,
        )?;
        let mut rows = scope_rows(snapshot, &encoded.account_scope)?;
        rows.retain(|row| row.request_key != encoded.request_key);
        rows.push(encoded.clone());
        rows.sort_by(|left, right| {
            left.stored_at
                .cmp(&right.stored_at)
                .then_with(|| left.request_key.cmp(&right.request_key))
        });
        let excess = rows.len().saturating_sub(MAX_CONDITIONAL_VALIDATORS);
        for evicted in rows.iter().take(excess) {
            writes.delete(
                &CONDITIONAL_REQUEST_VALIDATORS,
                &validator_key(&evicted.account_scope, &evicted.request_key),
            )?;
        }
        Ok((writes, excess))
    })
}

pub fn load_conditional_validators(
    engine: &Engine,
    account_scope: &str,
) -> Result<Vec<ConditionalValidatorRecord>> {
    require_account_scope(account_scope)?;
    let mut rows = scope_rows(&engine.snapshot()?, account_scope)?;
    if rows.len() > MAX_CONDITIONAL_VALIDATORS {
        return Err(Error::Validation {
            reason: format!("{OVER_CAPACITY}: more than {MAX_CONDITIONAL_VALIDATORS}"),
        });
    }
    rows.sort_by(|left, right| {
        right.stored_at.cmp(&left.stored_at).then_with(|| left.request_key.cmp(&right.request_key))
    });
    let mut records = Vec::with_capacity(rows.len());
    for row in rows {
        if row.stored_at < 0 {
            return Err(Error::Validation {
                reason: format!("{NEGATIVE_STORED_AT}: {}", row.stored_at),
            });
        }
        records.push(ConditionalValidatorRecord::new(
            row.account_scope,
            row.request_key,
            row.etag,
            row.last_modified,
            row.stored_at,
        )?);
    }
    Ok(records)
}

pub fn delete_conditional_validator(
    engine: &Engine,
    account_scope: &str,
    request_key: &str,
) -> Result<usize> {
    require_account_scope(account_scope)?;
    require_bounded(request_key, MAX_CONDITIONAL_REQUEST_KEY_BYTES, INVALID_REQUEST_KEY)?;
    engine.commit_optimistic(|snapshot| {
        let key = validator_key(account_scope, request_key);
        let mut writes = WriteSet::new();
        let present = snapshot.get(&CONDITIONAL_REQUEST_VALIDATORS, &key)?.is_some();
        if present {
            writes.delete(&CONDITIONAL_REQUEST_VALIDATORS, &key)?;
        }
        Ok((writes, usize::from(present)))
    })
}

pub fn delete_conditional_validators_for_scope(
    engine: &Engine,
    account_scope: &str,
) -> Result<usize> {
    require_account_scope(account_scope)?;
    engine.commit_optimistic(|snapshot| {
        let removed = scope_rows(snapshot, account_scope)?.len();
        let mut writes = WriteSet::new();
        writes.delete_prefix(&CONDITIONAL_REQUEST_VALIDATORS, &scope_prefix(account_scope))?;
        Ok((writes, removed))
    })
}
