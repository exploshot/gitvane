use crate::lease_gate::ledger_storage_failure;
use crate::repository_scope::RepositoryAdmission;
use agents::{LeaseError, LeaseId, LeaseService, LeaseSnapshot, LeaseStatus};
use shared_errors::Error;
use shared_types::{AgentLeaseStatus, AgentWorktreeLease};
use std::time::Duration;

const AGENT_LEASE_STATE_UNAVAILABLE: &str = "agent lease state is unavailable";
const AGENT_LEASE_CLOCK_INVALID: &str = "agent lease clock moved backwards or overflowed";
const AGENT_LEASE_REMAINING_OVERFLOW: &str = "agent lease remaining duration overflows a u64 ms";

/// Reads the in-process `LeaseService`; the advisory file is diagnostic
/// only, never authority, so this never parses it.
pub fn list_repository_leases(
    repo_path: &str,
    leases: &LeaseService,
) -> Result<Vec<AgentWorktreeLease>, Error> {
    let common = git_engine::repository_identity(repo_path)?;
    list_leases_where(leases, |entry| entry.common == common)
}

/// Fences the `WorkerLease` on its next heartbeat/checkpoint; it does not
/// evict the entry, so `reserve_repository` still refuses new mutations
/// until the agent's own `WorkerLease` drops.
pub fn break_agent_lease(
    repository_identity: &std::path::Path,
    lease_id: &str,
    leases: &LeaseService,
) -> Result<(), Error> {
    break_scoped_lease(lease_id, leases, |entry| entry.common == repository_identity)
}

// Remote scope is the admitted worktree itself, in every status, so a
// retained blocker stays visible until its effects drain.
pub fn list_admitted_leases(
    admission: &RepositoryAdmission,
    leases: &LeaseService,
) -> Result<Vec<AgentWorktreeLease>, Error> {
    list_leases_where(leases, |entry| admitted(entry, admission))
}

pub fn list_common_leases(
    admission: &RepositoryAdmission,
    leases: &LeaseService,
) -> Result<Vec<AgentWorktreeLease>, Error> {
    list_leases_where(leases, |entry| entry.common.as_path() == admission.common())
}

pub fn break_admitted_lease(
    admission: &RepositoryAdmission,
    lease_id: &str,
    leases: &LeaseService,
) -> Result<(), Error> {
    break_scoped_lease(lease_id, leases, |entry| admitted(entry, admission))
}

fn list_leases_where(
    leases: &LeaseService,
    scoped: impl Fn(&LeaseSnapshot) -> bool,
) -> Result<Vec<AgentWorktreeLease>, Error> {
    leases.snapshot().map_err(map_lease_error)?.into_iter().filter(scoped).map(to_dto).collect()
}

fn break_scoped_lease(
    lease_id: &str,
    leases: &LeaseService,
    scoped: impl Fn(&LeaseSnapshot) -> bool,
) -> Result<(), Error> {
    let requested = parse_agent_lease_id(lease_id)?;
    let snapshot = leases.snapshot().map_err(map_lease_error)?;
    if !snapshot.iter().any(|entry| entry.lease_id == requested && scoped(entry)) {
        return Err(not_found(lease_id));
    }
    leases.break_lease(requested).map_err(|error| match error {
        LeaseError::NotFound => not_found(lease_id),
        other => map_lease_error(other),
    })
}

pub fn parse_agent_lease_id(lease_id: &str) -> Result<LeaseId, Error> {
    LeaseId::from_hex(lease_id).map_err(|_| not_found(lease_id))
}

fn admitted(entry: &LeaseSnapshot, admission: &RepositoryAdmission) -> bool {
    entry.worktree_path.as_path() == admission.canonical()
        && entry.common.as_path() == admission.common()
}

fn to_dto(entry: LeaseSnapshot) -> Result<AgentWorktreeLease, Error> {
    Ok(AgentWorktreeLease {
        lease_id: entry.lease_id.to_hex(),
        worktree_path: entry.worktree_path.display().to_string(),
        owner: entry.owner,
        task_id: entry.task_id,
        remaining_ms: remaining_ms(entry.remaining)?,
        status: to_status(entry.status),
    })
}

fn remaining_ms(remaining: Duration) -> Result<u64, Error> {
    u64::try_from(remaining.as_millis())
        .map_err(|_| Error::Validation { reason: AGENT_LEASE_REMAINING_OVERFLOW.to_string() })
}

fn to_status(status: LeaseStatus) -> AgentLeaseStatus {
    match status {
        LeaseStatus::Active => AgentLeaseStatus::Active,
        LeaseStatus::Expired => AgentLeaseStatus::Expired,
        LeaseStatus::Broken => AgentLeaseStatus::Broken,
        LeaseStatus::OwnerClosed => AgentLeaseStatus::OwnerClosed,
        LeaseStatus::Draining | LeaseStatus::Quarantined => AgentLeaseStatus::Draining,
    }
}

fn not_found(lease_id: &str) -> Error {
    Error::AgentLeaseNotFound { lease_id: lease_id.to_owned() }
}

fn map_lease_error(error: LeaseError) -> Error {
    match error {
        LeaseError::StateUnavailable => {
            Error::Ipc { detail: AGENT_LEASE_STATE_UNAVAILABLE.to_string() }
        }
        LeaseError::LedgerBusy => Error::RepositoryScopeBusy,
        LeaseError::Storage { detail } => ledger_storage_failure(detail),
        LeaseError::HeldByOtherVersion { holders } => Error::StoreHeldByOtherVersion { holders },
        LeaseError::InvalidClock => {
            Error::Validation { reason: AGENT_LEASE_CLOCK_INVALID.to_string() }
        }
        other => Error::Validation { reason: other.to_string() },
    }
}
