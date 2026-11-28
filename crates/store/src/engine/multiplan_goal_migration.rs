use shared_errors::Error;

use super::{
    keyspace::split_record,
    keyspace::stored_record,
    registry::MULTIPLANS,
    table::{EngineTable, rewrite_keyspace},
};

const ABSENT_OPTION_TAG: u8 = 0;

pub(super) fn append_absent_multiplan_goal(table: &mut EngineTable<'_>) -> Result<(), Error> {
    rewrite_keyspace(table, &MULTIPLANS, upgraded_record)
}

fn upgraded_record(stored: &[u8]) -> Result<Vec<u8>, Error> {
    let (version, value) = split_record(stored, MULTIPLANS.name())?;
    let upgraded = [value, &[ABSENT_OPTION_TAG]].concat();
    Ok(stored_record(version, &upgraded))
}
