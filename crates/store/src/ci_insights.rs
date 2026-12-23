use std::collections::{BTreeMap, BTreeSet};

use redb::{ReadableDatabase, ReadableTable, TableHandle};
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};
use shared_types::CiCheckAttempt;
use shared_types::repository_insights::CI_INSIGHT_MAX_ATTEMPTS;

use crate::StoreHandle;
use crate::cache_retention::CI_INSIGHTS_CACHE_KIND;
use crate::error::store_err;
use crate::schema::CI_INSIGHTS_CACHE_TABLE;

const CACHE_ENCODING_VERSION: u8 = 1;
const CACHE_RECORD_MAX_BYTES: usize = 512 * 1024;
const CACHE_KEY_SEPARATOR: u8 = 0;
const RECEIVING_REPOSITORY_SCOPE: &[u8] = b"receiving-repository";
const INVALID_CACHE_SCOPE: &str = "CI cache repository or branch is invalid";
const INVALID_CACHE_RECORD: &str = "CI cache record is invalid";

fn key(repository_id: &str, branch: &str, number: u64) -> Result<Vec<u8>> {
    if repository_id.is_empty()
        || branch.is_empty()
        || repository_id.as_bytes().contains(&CACHE_KEY_SEPARATOR)
        || branch.as_bytes().contains(&CACHE_KEY_SEPARATOR)
    {
        return Err(Error::Validation { reason: INVALID_CACHE_SCOPE.to_owned() });
    }
    let mut digest = Sha256::new();
    digest.update(RECEIVING_REPOSITORY_SCOPE);
    digest.update([CACHE_KEY_SEPARATOR]);
    digest.update(repository_id.as_bytes());
    digest.update([CACHE_KEY_SEPARATOR]);
    digest.update(branch.as_bytes());
    digest.update([CACHE_KEY_SEPARATOR]);
    digest.update(number.to_be_bytes());
    Ok(digest.finalize().to_vec())
}

pub fn get_ci_check_attempts(
    database: &StoreHandle,
    repository_id: &str,
    branch: &str,
    number: u64,
) -> Result<Vec<CiCheckAttempt>> {
    let key = key(repository_id, branch, number)?;
    let read =
        database.begin_read().map_err(store_err("begin_read", CI_INSIGHTS_CACHE_TABLE.name()))?;
    let table = read
        .open_table(CI_INSIGHTS_CACHE_TABLE)
        .map_err(store_err("open_table", CI_INSIGHTS_CACHE_TABLE.name()))?;
    match table.get(key.as_slice()).map_err(store_err("get", CI_INSIGHTS_CACHE_TABLE.name()))? {
        Some(value) => decode(value.value()),
        None => Ok(Vec::new()),
    }
}

pub fn merge_ci_check_attempts(
    database: &StoreHandle,
    repository_id: &str,
    branch: &str,
    number: u64,
    current_heads: &[String],
    incoming: &[CiCheckAttempt],
) -> Result<Vec<CiCheckAttempt>> {
    if incoming.len() > CI_INSIGHT_MAX_ATTEMPTS {
        return Err(Error::Validation { reason: INVALID_CACHE_RECORD.to_owned() });
    }
    let key = key(repository_id, branch, number)?;
    let write =
        database.begin_write().map_err(store_err("begin_write", CI_INSIGHTS_CACHE_TABLE.name()))?;
    let mut attempts = BTreeMap::new();
    {
        let table = write
            .open_table(CI_INSIGHTS_CACHE_TABLE)
            .map_err(store_err("open_table", CI_INSIGHTS_CACHE_TABLE.name()))?;
        if let Some(value) =
            table.get(key.as_slice()).map_err(store_err("get", CI_INSIGHTS_CACHE_TABLE.name()))?
        {
            for attempt in decode(value.value())?.into_iter().filter(CiCheckAttempt::is_valid) {
                attempts.insert(attempt.id.clone(), attempt);
            }
        }
    }
    for attempt in incoming {
        attempts.insert(attempt.id.clone(), attempt.clone());
    }
    let current_heads: BTreeSet<&str> = current_heads.iter().map(String::as_str).collect();
    attempts.retain(|_, attempt| current_heads.contains(attempt.head_oid.as_str()));
    let mut ordered: Vec<_> = attempts.into_values().collect();
    ordered.sort_by(|left, right| {
        (left.completed_at_seconds, left.started_at_seconds, &left.id).cmp(&(
            right.completed_at_seconds,
            right.started_at_seconds,
            &right.id,
        ))
    });
    if ordered.len() > CI_INSIGHT_MAX_ATTEMPTS {
        ordered.drain(..ordered.len() - CI_INSIGHT_MAX_ATTEMPTS);
    }
    let encoded = encode(&ordered)?;
    crate::cache_retention::put(
        &write,
        CI_INSIGHTS_CACHE_KIND,
        repository_id.as_bytes(),
        &key,
        &encoded,
    )?;
    write.commit().map_err(store_err("commit", CI_INSIGHTS_CACHE_TABLE.name()))?;
    Ok(ordered)
}

fn encode(attempts: &[CiCheckAttempt]) -> Result<Vec<u8>> {
    let body = serde_json::to_vec(attempts)
        .map_err(store_err("encode", CI_INSIGHTS_CACHE_TABLE.name()))?;
    if body.len() + 1 > CACHE_RECORD_MAX_BYTES {
        return Err(Error::Validation { reason: INVALID_CACHE_RECORD.to_owned() });
    }
    let mut encoded = Vec::with_capacity(body.len() + 1);
    encoded.push(CACHE_ENCODING_VERSION);
    encoded.extend_from_slice(&body);
    Ok(encoded)
}

fn decode(bytes: &[u8]) -> Result<Vec<CiCheckAttempt>> {
    if bytes.len() > CACHE_RECORD_MAX_BYTES {
        return Err(Error::Validation { reason: INVALID_CACHE_RECORD.to_owned() });
    }
    let (version, body) = bytes
        .split_first()
        .ok_or_else(|| Error::Validation { reason: INVALID_CACHE_RECORD.to_owned() })?;
    if *version != CACHE_ENCODING_VERSION {
        return Err(Error::Validation { reason: INVALID_CACHE_RECORD.to_owned() });
    }
    let decoded: Vec<CiCheckAttempt> = serde_json::from_slice(body)
        .map_err(store_err("decode", CI_INSIGHTS_CACHE_TABLE.name()))?;
    if decoded.len() > CI_INSIGHT_MAX_ATTEMPTS {
        return Err(Error::Validation { reason: INVALID_CACHE_RECORD.to_owned() });
    }
    Ok(decoded)
}
