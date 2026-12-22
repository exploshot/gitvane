use shared_errors::Error;

use super::table::EngineTable;

pub(super) fn upgrade_agent_records(_: &mut EngineTable<'_>) -> Result<(), Error> {
    Ok(())
}
