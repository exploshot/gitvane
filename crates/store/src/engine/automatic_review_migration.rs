use shared_errors::Error;

use super::table::EngineTable;

pub(super) fn introduce_automatic_reviews(_table: &mut EngineTable<'_>) -> Result<(), Error> {
    Ok(())
}
