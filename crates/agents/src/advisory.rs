use crate::{LeaseId, LeaseService, LeaseSnapshot, LeaseStatus};
use rustix::fs::{open, openat, renameat, unlinkat, AtFlags, Mode, OFlags};
use shared_errors::AgentLeaseAdvisoryError;
use shared_errors::{Error, WorkerError, WorkerResult};
use shared_types::agent_lease::{
    decode_agent_lease_advisory, encode_agent_lease_advisory, AgentLeaseAdvisory,
    AgentLeaseAdvisoryStatus, MAX_AGENT_LEASE_ADVISORY_BYTES,
};
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const MILLIS_PER_SECOND: u64 = 1000;
const NANOS_PER_MILLISECOND: u32 = 1_000_000;
const ADVISORY_FILE: &str = "gitvane-lease.json";
const ADVISORY_OPERATION: &str = "agent_lease_advisory";
const ADVISORY_MISMATCH: &str = "advisory lease identity changed";

pub(crate) struct AdvisoryPublication {
    directory: File,
    lease_id: LeaseId,
    active: bool,
}

impl AdvisoryPublication {
    pub(crate) fn new(
        path: &Path,
        service: &LeaseService,
        lease_id: LeaseId,
    ) -> WorkerResult<Self> {
        let descriptor = open(
            path,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(fault)?;
        let mut publication = Self { directory: File::from(descriptor), lease_id, active: false };
        publication.refresh(service)?;
        Ok(publication)
    }

    pub(crate) fn refresh(&mut self, service: &LeaseService) -> WorkerResult<()> {
        let snapshot = service
            .snapshot()?
            .into_iter()
            .find(|entry| entry.lease_id == self.lease_id)
            .ok_or(WorkerError::Lease(crate::LeaseError::NotFound))?;
        let observed_at = SystemTime::now().duration_since(UNIX_EPOCH).map_err(fault)?;
        let observed_ms = u64::try_from(observed_at.as_millis()).map_err(fault)?;
        let advisory = snapshot.to_advisory(observed_ms).map_err(fault)?;
        let bytes = encode_agent_lease_advisory(&advisory).map_err(fault)?;
        self.write(&bytes)
    }

    fn write(&mut self, bytes: &[u8]) -> WorkerResult<()> {
        let temporary = format!(".gitvane-lease-{}.tmp", self.lease_id.to_hex());
        let descriptor = openat(
            &self.directory,
            temporary.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(fault)?;
        let mut file = File::from(descriptor);
        let mut renamed = false;
        let outcome = (|| -> WorkerResult<()> {
            file.write_all(bytes).map_err(fault)?;
            file.sync_all().map_err(fault)?;
            renameat(&self.directory, temporary.as_str(), &self.directory, ADVISORY_FILE)
                .map_err(fault)?;
            renamed = true;
            self.active = true;
            self.directory.sync_all().map_err(fault)
        })();
        if !renamed {
            unlinkat(&self.directory, temporary.as_str(), AtFlags::empty()).map_err(fault)?;
        }
        outcome
    }

    pub(crate) fn release(&mut self) -> WorkerResult<()> {
        if !self.active {
            return Ok(());
        }
        let descriptor = openat(
            &self.directory,
            ADVISORY_FILE,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(fault)?;
        let file = File::from(descriptor);
        let mut bytes = Vec::new();
        file.take((MAX_AGENT_LEASE_ADVISORY_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(fault)?;
        let lease_id = self.lease_id.to_hex();
        let decode_error = match decode_agent_lease_advisory(&bytes) {
            Ok(advisory) => {
                if advisory.lease_id() != lease_id.as_str() {
                    return Err(fault(ADVISORY_MISMATCH));
                }
                None
            }
            Err(error) => Some(error),
        };
        unlinkat(&self.directory, ADVISORY_FILE, AtFlags::empty()).map_err(fault)?;
        self.active = false;
        self.directory.sync_all().map_err(fault)?;
        match decode_error {
            Some(error) => Err(fault(error)),
            None => Ok(()),
        }
    }
}

impl Drop for AdvisoryPublication {
    fn drop(&mut self) {
        if self.active {
            if let Err(error) = self.release() {
                eprintln!("{ADVISORY_OPERATION}: {error}");
            }
        }
    }
}

fn fault(error: impl std::fmt::Display) -> WorkerError {
    WorkerError::Operation(Error::Repo {
        operation: ADVISORY_OPERATION,
        path: None,
        detail: error.to_string(),
    })
}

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
