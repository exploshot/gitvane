use shared_errors::Error;

use super::table::EngineTable;

pub(super) fn introduce_automatic_fetch_choices(_table: &mut EngineTable<'_>) -> Result<(), Error> {
    Ok(())
}
