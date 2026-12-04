use shared_errors::Error;

use super::{
    keyspace::{split_record, stored_record},
    registry::PULL_REQUESTS,
    table::{EngineTable, rewrite_keyspace},
};
use crate::error::store_failure;

const ZERO_ATTEMPTS_VARINT: u8 = 0;
const LEGACY_VALUE_FORMAT: u8 = 1;

pub(super) fn append_zero_conflict_attempts(table: &mut EngineTable<'_>) -> Result<(), Error> {
    rewrite_keyspace(table, &PULL_REQUESTS, upgraded_record)
}

fn upgraded_record(stored: &[u8]) -> Result<Vec<u8>, Error> {
    let (version, value) = split_record(stored, PULL_REQUESTS.name())?;
    let (format, payload) = value.split_first().ok_or_else(|| {
        store_failure("migrate", PULL_REQUESTS.name(), "value format byte missing")
    })?;
    if *format != LEGACY_VALUE_FORMAT {
        return Err(Error::Migration {
            version_found: u32::from(*format),
            version_expected: u32::from(LEGACY_VALUE_FORMAT),
        });
    }
    let upgraded = stored_record(version, &[&[*format], payload, &[ZERO_ATTEMPTS_VARINT]].concat());
    PULL_REQUESTS.decode_record(&upgraded)?;
    Ok(upgraded)
}
