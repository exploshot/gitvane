use shared_errors::{Error, Result};

use crate::durable_blob::{self, plain_key};
use crate::durable_engine::DurableEngine;
use crate::engine::{APP_SETTINGS, RecordVersion, Snapshot, WriteSet};
use crate::error::store_failure;
use crate::sql::types::RecordId;

const POLL_KEY_PREFIX: &str = "pr_inbox_poll:";
const CLAIM_OPERATION: &str = "claim_pull_request_inbox_poll";
const EXTEND_OPERATION: &str = "extend_pull_request_inbox_poll";
const INVALID_SCHEDULE: &str = "stored inbox poll schedule is invalid";
const NEGATIVE_TIMESTAMP: &str = "inbox poll timestamp must not be negative";
const POLL_SCHEDULE_OVERFLOW: &str = "inbox poll schedule overflows";
const MISSING_CLAIM: &str = "inbox poll schedule has no claim";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PullRequestInboxPollClaim {
    pub claimed: bool,
    pub next_poll_at: i64,
}

fn key(account: &RecordId) -> String {
    format!("{POLL_KEY_PREFIX}{}", account.as_str())
}

fn read(snapshot: &Snapshot, key: &str) -> Result<Option<(i64, RecordVersion)>> {
    let Some(record) = snapshot.get(&APP_SETTINGS, &plain_key(key))? else {
        return Ok(None);
    };
    let encoded: [u8; size_of::<i64>()] = record
        .value
        .payload
        .try_into()
        .map_err(|_| store_failure(CLAIM_OPERATION, APP_SETTINGS.name(), INVALID_SCHEDULE))?;
    let next_poll = i64::from_be_bytes(encoded);
    if next_poll < 0 {
        return Err(store_failure(CLAIM_OPERATION, APP_SETTINGS.name(), INVALID_SCHEDULE));
    }
    Ok(Some((next_poll, record.version)))
}

fn write(key: &str, next_poll_at: i64, expected: RecordVersion) -> Result<WriteSet> {
    let mut writes = WriteSet::new();
    durable_blob::put_versioned(
        &mut writes,
        &APP_SETTINGS,
        &plain_key(key),
        key,
        &next_poll_at.to_be_bytes(),
        size_of::<i64>(),
        expected,
    )?;
    Ok(writes)
}

pub fn unclaimable_pull_request_inbox_poll(
    snapshot: &Snapshot,
    account: &RecordId,
    now: i64,
) -> Result<Option<PullRequestInboxPollClaim>> {
    if now < 0 {
        return Err(Error::Validation { reason: NEGATIVE_TIMESTAMP.to_owned() });
    }
    Ok(read(snapshot, &key(account))?
        .filter(|(next_poll_at, _)| now < *next_poll_at)
        .map(|(next_poll_at, _)| PullRequestInboxPollClaim { claimed: false, next_poll_at }))
}

pub fn claim_pull_request_inbox_poll(
    durable: &DurableEngine,
    account: &RecordId,
    now: i64,
    minimum_delay_seconds: u32,
) -> Result<PullRequestInboxPollClaim> {
    if now < 0 {
        return Err(Error::Validation { reason: NEGATIVE_TIMESTAMP.to_owned() });
    }
    let key = key(account);
    durable.commit_optimistic(|snapshot| {
        let current = read(snapshot, &key)?;
        if let Some((next_poll_at, _)) = current
            && now < next_poll_at
        {
            return Ok((
                WriteSet::new(),
                PullRequestInboxPollClaim { claimed: false, next_poll_at },
            ));
        }
        let next_poll_at = now
            .checked_add(i64::from(minimum_delay_seconds))
            .ok_or_else(|| Error::Validation { reason: POLL_SCHEDULE_OVERFLOW.to_owned() })?;
        let expected = current.map_or(RecordVersion::ABSENT, |(_, version)| version);
        Ok((
            write(&key, next_poll_at, expected)?,
            PullRequestInboxPollClaim { claimed: true, next_poll_at },
        ))
    })
}

pub fn extend_pull_request_inbox_poll(
    durable: &DurableEngine,
    account: &RecordId,
    next_poll_at: i64,
) -> Result<i64> {
    if next_poll_at < 0 {
        return Err(Error::Validation { reason: NEGATIVE_TIMESTAMP.to_owned() });
    }
    let key = key(account);
    durable.commit_optimistic(|snapshot| {
        let (current, version) = read(snapshot, &key)?
            .ok_or_else(|| store_failure(EXTEND_OPERATION, APP_SETTINGS.name(), MISSING_CLAIM))?;
        let scheduled = current.max(next_poll_at);
        Ok((write(&key, scheduled, version)?, scheduled))
    })
}
