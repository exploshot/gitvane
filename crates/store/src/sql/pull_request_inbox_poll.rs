use diesel::SqliteConnection;
use shared_errors::{Error, Result};

use crate::sql::durable_records;
use crate::sql::error::{sql_failure, write_transaction};
use crate::sql::tables::DURABLE_APP_SETTINGS_TABLE;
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

fn read(connection: &mut SqliteConnection, key: &str) -> Result<Option<i64>> {
    durable_records::get(connection, DURABLE_APP_SETTINGS_TABLE, key)?
        .map(|bytes| {
            let encoded: [u8; size_of::<i64>()] = bytes.try_into().map_err(|_| {
                sql_failure(
                    CLAIM_OPERATION,
                    DURABLE_APP_SETTINGS_TABLE,
                    INVALID_SCHEDULE.to_owned(),
                )
            })?;
            let next_poll = i64::from_be_bytes(encoded);
            if next_poll < 0 {
                return Err(sql_failure(
                    CLAIM_OPERATION,
                    DURABLE_APP_SETTINGS_TABLE,
                    INVALID_SCHEDULE.to_owned(),
                ));
            }
            Ok(next_poll)
        })
        .transpose()
}

fn write(connection: &mut SqliteConnection, key: &str, next_poll_at: i64) -> Result<()> {
    durable_records::put(connection, DURABLE_APP_SETTINGS_TABLE, key, &next_poll_at.to_be_bytes())
}

pub fn claim_pull_request_inbox_poll(
    connection: &mut SqliteConnection,
    account: &RecordId,
    now: i64,
    minimum_delay_seconds: u32,
) -> Result<PullRequestInboxPollClaim> {
    if now < 0 {
        return Err(Error::Validation { reason: NEGATIVE_TIMESTAMP.to_owned() });
    }
    let key = key(account);
    write_transaction(connection, CLAIM_OPERATION, DURABLE_APP_SETTINGS_TABLE, |connection| {
        if let Some(next_poll_at) = read(connection, &key)? {
            if now < next_poll_at {
                return Ok(PullRequestInboxPollClaim { claimed: false, next_poll_at });
            }
        }
        let next_poll_at = now
            .checked_add(i64::from(minimum_delay_seconds))
            .ok_or_else(|| Error::Validation { reason: POLL_SCHEDULE_OVERFLOW.to_owned() })?;
        write(connection, &key, next_poll_at)?;
        Ok(PullRequestInboxPollClaim { claimed: true, next_poll_at })
    })
}

pub fn extend_pull_request_inbox_poll(
    connection: &mut SqliteConnection,
    account: &RecordId,
    next_poll_at: i64,
) -> Result<i64> {
    if next_poll_at < 0 {
        return Err(Error::Validation { reason: NEGATIVE_TIMESTAMP.to_owned() });
    }
    let key = key(account);
    write_transaction(connection, EXTEND_OPERATION, DURABLE_APP_SETTINGS_TABLE, |connection| {
        let current = read(connection, &key)?.ok_or_else(|| {
            sql_failure(EXTEND_OPERATION, DURABLE_APP_SETTINGS_TABLE, MISSING_CLAIM.to_owned())
        })?;
        let scheduled = current.max(next_poll_at);
        write(connection, &key, scheduled)?;
        Ok(scheduled)
    })
}
