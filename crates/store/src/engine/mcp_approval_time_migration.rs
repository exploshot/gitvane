use shared_errors::Error;

use super::{
    keyspace::{split_record, stored_record},
    registry::MCP_TOOL_APPROVALS,
    table::{EngineTable, rewrite_keyspace},
};
use crate::error::store_failure;

const ABSENT_OPTION_TAG: u8 = 0;
const LEGACY_VALUE_FORMAT: u8 = 1;

pub(super) fn append_absent_mcp_approval_time(table: &mut EngineTable<'_>) -> Result<(), Error> {
    rewrite_keyspace(table, &MCP_TOOL_APPROVALS, upgraded_record)
}

fn upgraded_record(stored: &[u8]) -> Result<Vec<u8>, Error> {
    let (version, value) = split_record(stored, MCP_TOOL_APPROVALS.name())?;
    let (format, payload) = value.split_first().ok_or_else(|| {
        store_failure("migrate", MCP_TOOL_APPROVALS.name(), "value format byte missing")
    })?;
    if *format != LEGACY_VALUE_FORMAT {
        return Err(Error::Migration {
            version_found: u32::from(*format),
            version_expected: u32::from(LEGACY_VALUE_FORMAT),
        });
    }
    let upgraded = stored_record(version, &[&[*format], payload, &[ABSENT_OPTION_TAG]].concat());
    MCP_TOOL_APPROVALS.decode_record(&upgraded)?;
    Ok(upgraded)
}
