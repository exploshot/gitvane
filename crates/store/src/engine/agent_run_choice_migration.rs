use shared_errors::Error;

use super::table::EngineTable;

pub(super) fn introduce_agent_run_choices(_table: &mut EngineTable<'_>) -> Result<(), Error> {
    Ok(())
}
