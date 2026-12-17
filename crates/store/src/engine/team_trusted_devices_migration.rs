use shared_errors::Error;

use super::{
    registry::TEAM_TRUSTED_DEVICES,
    table::{EngineTable, clear_prefix},
};

pub(super) fn clear_team_trusted_devices(table: &mut EngineTable<'_>) -> Result<(), Error> {
    clear_prefix(table, TEAM_TRUSTED_DEVICES.prefix().bytes, TEAM_TRUSTED_DEVICES.name())
}
