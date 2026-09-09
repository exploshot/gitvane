use crate::{LeaseSnapshot, LeaseStatus};
use shared_errors::AgentLeaseAdvisoryError;
use shared_types::agent_lease::{AgentLeaseAdvisory, AgentLeaseAdvisoryStatus};

const MILLIS_PER_SECOND: u64 = 1000;
const NANOS_PER_MILLISECOND: u32 = 1_000_000;

impl LeaseSnapshot {
    /// Diagnostic expiry uses caller wall time plus remaining TTL, rounded up to ms.
    pub fn to_advisory(
        &self,
        observed_at_unix_ms: u64,
    ) -> Result<AgentLeaseAdvisory, AgentLeaseAdvisoryError> {
        let invalid_expiry = || AgentLeaseAdvisoryError::InvalidField { field: "expires_at" };
        let mut remaining_ms = self
            .remaining
            .as_secs()
            .checked_mul(MILLIS_PER_SECOND)
            .and_then(|seconds| seconds.checked_add(u64::from(self.remaining.subsec_millis())))
            .ok_or_else(invalid_expiry)?;
        if !self.remaining.subsec_nanos().is_multiple_of(NANOS_PER_MILLISECOND) {
            remaining_ms = remaining_ms.checked_add(1).ok_or_else(invalid_expiry)?;
        }
        let expires_at =
            observed_at_unix_ms.checked_add(remaining_ms).ok_or_else(invalid_expiry)?;
        let path = self
            .worktree_path
            .to_str()
            .ok_or(AgentLeaseAdvisoryError::InvalidField { field: "worktree_path" })?;
        let status = match self.status {
            LeaseStatus::Active => AgentLeaseAdvisoryStatus::Active,
            LeaseStatus::Expired => AgentLeaseAdvisoryStatus::Expired,
            LeaseStatus::Broken => AgentLeaseAdvisoryStatus::Broken,
            LeaseStatus::OwnerClosed => AgentLeaseAdvisoryStatus::OwnerClosed,
            LeaseStatus::Draining => AgentLeaseAdvisoryStatus::Draining,
        };
        AgentLeaseAdvisory::new(
            path.to_owned(),
            self.owner.clone(),
            self.task_id.clone(),
            self.lease_id.to_hex(),
            expires_at,
            status,
        )
    }
}
