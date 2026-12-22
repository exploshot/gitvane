use shared_errors::Error;

use super::table::EngineTable;

pub(super) fn admit_answered_tool_calls(_: &mut EngineTable<'_>) -> Result<(), Error> {
    Ok(())
}
