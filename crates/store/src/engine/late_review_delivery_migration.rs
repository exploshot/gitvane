use shared_errors::Error;

use super::table::EngineTable;

pub(super) fn introduce_late_review_deliveries(_table: &mut EngineTable<'_>) -> Result<(), Error> {
    Ok(())
}
