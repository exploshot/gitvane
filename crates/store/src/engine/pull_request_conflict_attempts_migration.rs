use shared_errors::Error;

use super::{
    registry::PULL_REQUESTS,
    table::{EngineTable, append_to_values},
};

const ZERO_ATTEMPTS_VARINT: u8 = 0;

pub(super) fn append_zero_conflict_attempts(table: &mut EngineTable<'_>) -> Result<(), Error> {
    append_to_values(table, &PULL_REQUESTS, &[ZERO_ATTEMPTS_VARINT])
}
