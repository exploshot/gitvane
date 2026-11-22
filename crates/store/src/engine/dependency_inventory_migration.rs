use redb::ReadableTable;
use shared_errors::Error;

use super::{registry::DEPENDENCY_INVENTORY, table::EngineTable};
use crate::error::store_err;

pub(super) fn clear_dependency_inventory(table: &mut EngineTable<'_>) -> Result<(), Error> {
    let prefix = DEPENDENCY_INVENTORY.prefix().bytes;
    let mut stale = Vec::new();
    for entry in table.range(prefix..).map_err(store_err("range", DEPENDENCY_INVENTORY.name()))? {
        let (key, _) = entry.map_err(store_err("iter", DEPENDENCY_INVENTORY.name()))?;
        if !key.value().starts_with(prefix) {
            break;
        }
        stale.push(key.value().to_vec());
    }
    for key in stale {
        table.remove(key.as_slice()).map_err(store_err("remove", DEPENDENCY_INVENTORY.name()))?;
    }
    Ok(())
}
