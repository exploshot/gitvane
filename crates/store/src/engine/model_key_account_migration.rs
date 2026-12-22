use shared_errors::Error;

use super::table::EngineTable;

pub(super) fn admit_model_key_accounts(_: &mut EngineTable<'_>) -> Result<(), Error> {
    Ok(())
}
