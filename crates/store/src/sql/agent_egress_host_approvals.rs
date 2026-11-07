use diesel::prelude::*;
use shared_errors::{AgentRunError, Error, Result};
use shared_types::agent_runtime::validate_repository_id;

use crate::sql::error::map_backend_error;
use crate::sql::schema::agent_egress_host_approvals;
use crate::sql::tables::AGENT_EGRESS_HOST_APPROVALS_TABLE;
use crate::sql::worker::{SqlStore, payload_bytes_of};

const APPROVE_OPERATION: &str = "agent_egress_hosts_approve";
const CHECK_OPERATION: &str = "agent_egress_hosts_check";
const SHA256_HEX_BYTES: usize = 64;

fn validate_digest(digest: &str) -> Result<()> {
    if digest.len() != SHA256_HEX_BYTES
        || !digest.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(Error::AgentRun { reason: AgentRunError::EnvironmentConfigurationInvalid });
    }
    Ok(())
}

pub fn approve_agent_egress_hosts(
    store: &SqlStore,
    repository_identity: &str,
    host_set_digest: &str,
) -> Result<()> {
    validate_repository_id(repository_identity)?;
    validate_digest(host_set_digest)?;
    let repository_identity = repository_identity.to_owned();
    let host_set_digest = host_set_digest.to_owned();
    store.write_blocking(
        payload_bytes_of(&(&host_set_digest, &repository_identity))?,
        move |connection| {
            diesel::insert_into(agent_egress_host_approvals::table)
                .values((
                    agent_egress_host_approvals::repository_identity.eq(&repository_identity),
                    agent_egress_host_approvals::host_set_digest.eq(&host_set_digest),
                ))
                .on_conflict_do_nothing()
                .execute(connection)
                .map_err(|error| {
                    map_backend_error(APPROVE_OPERATION, AGENT_EGRESS_HOST_APPROVALS_TABLE, error)
                })?;
            Ok(())
        },
    )
}

pub fn agent_egress_hosts_approved(
    store: &SqlStore,
    repository_identity: &str,
    host_set_digest: &str,
) -> Result<bool> {
    validate_repository_id(repository_identity)?;
    validate_digest(host_set_digest)?;
    let repository_identity = repository_identity.to_owned();
    let host_set_digest = host_set_digest.to_owned();
    store.read_blocking(move |connection| {
        let found: Option<(String, String)> = agent_egress_host_approvals::table
            .find((&repository_identity, &host_set_digest))
            .select((
                agent_egress_host_approvals::repository_identity,
                agent_egress_host_approvals::host_set_digest,
            ))
            .first(connection)
            .optional()
            .map_err(|error| {
                map_backend_error(CHECK_OPERATION, AGENT_EGRESS_HOST_APPROVALS_TABLE, error)
            })?;
        Ok(found.is_some())
    })
}
