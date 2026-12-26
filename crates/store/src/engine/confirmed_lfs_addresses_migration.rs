use shared_errors::Error;

use super::table::EngineTable;

pub(super) fn introduce_confirmed_lfs_addresses(_table: &mut EngineTable<'_>) -> Result<(), Error> {
    Ok(())
}
