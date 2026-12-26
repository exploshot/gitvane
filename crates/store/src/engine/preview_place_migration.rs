use shared_errors::Error;

use super::table::EngineTable;

pub(super) fn introduce_preview_places(_table: &mut EngineTable<'_>) -> Result<(), Error> {
    Ok(())
}
