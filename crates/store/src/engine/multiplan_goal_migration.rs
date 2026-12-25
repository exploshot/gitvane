use shared_errors::Error;

use super::{
    registry::MULTIPLANS,
    table::{EngineTable, append_to_values},
};

const ABSENT_OPTION_TAG: u8 = 0;

pub(super) fn append_absent_multiplan_goal(table: &mut EngineTable<'_>) -> Result<(), Error> {
    append_to_values(table, &MULTIPLANS, &[ABSENT_OPTION_TAG])
}
