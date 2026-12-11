use shared_errors::{AgentRunError, Error, Result};
use shared_types::agent_runtime::validate_repository_id;

use crate::engine::{AGENT_EGRESS_HOST_APPROVALS, RecordKey};
use crate::sql::worker::SqlStore;

const SHA256_HEX_BYTES: usize = 64;

fn validate_digest(digest: &str) -> Result<()> {
    if digest.len() != SHA256_HEX_BYTES
        || !digest.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(Error::AgentRun { reason: AgentRunError::EnvironmentConfigurationInvalid });
    }
    Ok(())
}

fn approval_key(repository_identity: &str, host_set_digest: &str) -> Result<RecordKey> {
    validate_repository_id(repository_identity)?;
    validate_digest(host_set_digest)?;
    Ok(RecordKey::new().text(repository_identity).text(host_set_digest))
}

pub fn approve_agent_egress_hosts(
    store: &SqlStore,
    repository_identity: &str,
    host_set_digest: &str,
) -> Result<()> {
    let key = approval_key(repository_identity, host_set_digest)?;
    store.durable().put(&AGENT_EGRESS_HOST_APPROVALS, &key, &())
}

pub fn agent_egress_hosts_approved(
    store: &SqlStore,
    repository_identity: &str,
    host_set_digest: &str,
) -> Result<bool> {
    let key = approval_key(repository_identity, host_set_digest)?;
    Ok(store.durable().get(&AGENT_EGRESS_HOST_APPROVALS, &key)?.is_some())
}
