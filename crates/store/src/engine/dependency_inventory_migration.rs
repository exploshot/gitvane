use shared_errors::Error;

use super::{
    registry::DEPENDENCY_INVENTORY,
    table::{EngineTable, clear_prefix},
};

pub(super) fn clear_dependency_inventory(table: &mut EngineTable<'_>) -> Result<(), Error> {
    clear_prefix(table, DEPENDENCY_INVENTORY.prefix().bytes, DEPENDENCY_INVENTORY.name())
}
