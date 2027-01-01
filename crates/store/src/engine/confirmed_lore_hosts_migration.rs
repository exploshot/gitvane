use shared_errors::Error;

use super::table::EngineTable;

pub(super) fn introduce_confirmed_lore_hosts(_table: &mut EngineTable<'_>) -> Result<(), Error> {
    Ok(())
}
