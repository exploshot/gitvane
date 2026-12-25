use shared_errors::Error;

use super::{
    registry::MCP_TOOL_APPROVALS,
    table::{EngineTable, append_to_values},
};

const ABSENT_OPTION_TAG: u8 = 0;

pub(super) fn append_absent_mcp_approval_time(table: &mut EngineTable<'_>) -> Result<(), Error> {
    append_to_values(table, &MCP_TOOL_APPROVALS, &[ABSENT_OPTION_TAG])
}
