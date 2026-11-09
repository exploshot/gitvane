use shared_errors::Error;

use super::{Engine, keyspace::RecordKey, registry::AGENT_LOG, write_set::WriteSet};

pub const AGENT_LOG_MAX_RECORDS: usize = 10_000;
pub const AGENT_LOG_MAX_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentLogTrim {
    pub removed: usize,
    pub retained: usize,
}

pub(super) fn trim_agent_log(engine: &Engine) -> Result<AgentLogTrim, Error> {
    let entries = engine.snapshot()?.scan_prefix(&AGENT_LOG, &RecordKey::new())?;
    let mut retained = entries.len();
    let mut retained_bytes: usize = entries.iter().map(|(_, record)| record.value.len()).sum();
    let mut removals = WriteSet::new();
    let mut removed = 0;
    for (key, record) in &entries {
        if retained <= AGENT_LOG_MAX_RECORDS && retained_bytes <= AGENT_LOG_MAX_BYTES {
            break;
        }
        removals.delete_if(&AGENT_LOG, key, record.version)?;
        retained -= 1;
        retained_bytes = retained_bytes.saturating_sub(record.value.len());
        removed += 1;
    }
    if removed > 0 {
        engine.submit(removals)?.wait()?;
    }
    Ok(AgentLogTrim { removed, retained })
}
