use shared_errors::Error;

use super::{
    registry::{AI_HELP_CONSENT, AI_HELP_SETTINGS},
    table::{EngineTable, clear_prefix},
};

pub(super) fn retire_unbound_ai_help_settings(table: &mut EngineTable<'_>) -> Result<(), Error> {
    clear_prefix(table, AI_HELP_SETTINGS.prefix().bytes, AI_HELP_SETTINGS.name())?;
    clear_prefix(table, AI_HELP_CONSENT.prefix().bytes, AI_HELP_CONSENT.name())
}
