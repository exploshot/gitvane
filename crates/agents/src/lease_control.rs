use crate::LeaseId;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::{LeaseError, LeaseResult};
use std::path::{Component, Path, PathBuf};

pub const CONTROL_RECORD_VERSION: u16 = 1;
pub const MAX_CONTROL_RECORD_BYTES: usize = 4096;
const CHECKSUM_HEX_BYTES: usize = 64;
const MAX_LABEL_BYTES: usize = 256;
const MAX_WORKTREE_PATH_BYTES: usize = 3072;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "u64", into = "u64")]
pub struct RepositoryLeaseFence(u64);

impl RepositoryLeaseFence {
    pub fn new(value: u64) -> LeaseResult<Self> {
        if value == 0 {
            return Err(LeaseError::InvalidInput);
        }
        Ok(Self(value))
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

impl TryFrom<u64> for RepositoryLeaseFence {
    type Error = LeaseError;

    fn try_from(value: u64) -> LeaseResult<Self> {
        Self::new(value)
    }
}

impl From<RepositoryLeaseFence> for u64 {
    fn from(value: RepositoryLeaseFence) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RepositoryLeaseChecksum(String);

impl RepositoryLeaseChecksum {
    pub fn from_hex(value: String) -> LeaseResult<Self> {
        if value.len() != CHECKSUM_HEX_BYTES || !value.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(LeaseError::InvalidInput);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for RepositoryLeaseChecksum {
    type Error = LeaseError;

    fn try_from(value: String) -> LeaseResult<Self> {
        Self::from_hex(value)
    }
}

impl From<RepositoryLeaseChecksum> for String {
    fn from(value: RepositoryLeaseChecksum) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepositoryLeaseHolder {
    lease_id: LeaseId,
    owner: String,
    task_id: String,
}

impl RepositoryLeaseHolder {
    pub fn new(lease_id: LeaseId, owner: String, task_id: String) -> LeaseResult<Self> {
        validate_label(&owner)?;
        validate_label(&task_id)?;
        Ok(Self { lease_id, owner, task_id })
    }

    pub fn lease_id(&self) -> LeaseId {
        self.lease_id
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }

    pub fn task_id(&self) -> &str {
        &self.task_id
    }

    fn validate(&self) -> LeaseResult<()> {
        validate_label(&self.owner)?;
        validate_label(&self.task_id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepositoryLeaseStatus {
    Active,
    Broken,
    Released,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepositoryLeaseControlRecord {
    format_version: u16,
    holder: RepositoryLeaseHolder,
    worktree_path: PathBuf,
    fence: RepositoryLeaseFence,
    status: RepositoryLeaseStatus,
    checksum: RepositoryLeaseChecksum,
}

#[derive(Serialize)]
struct ControlRecordPayload<'a> {
    format_version: u16,
    holder: &'a RepositoryLeaseHolder,
    worktree_path: &'a Path,
    fence: RepositoryLeaseFence,
    status: RepositoryLeaseStatus,
}

impl RepositoryLeaseControlRecord {
    pub fn new(
        holder: RepositoryLeaseHolder,
        worktree_path: PathBuf,
        fence: RepositoryLeaseFence,
        status: RepositoryLeaseStatus,
    ) -> LeaseResult<Self> {
        let unsigned = Self {
            format_version: CONTROL_RECORD_VERSION,
            holder,
            worktree_path,
            fence,
            status,
            checksum: RepositoryLeaseChecksum::from_hex("0".repeat(CHECKSUM_HEX_BYTES))?,
        };
        let checksum = unsigned.control_checksum()?;
        let record = Self { checksum, ..unsigned };
        record.validate()?;
        Ok(record)
    }

    pub fn encode(&self) -> LeaseResult<Vec<u8>> {
        self.validate()?;
        let encoded = serde_json::to_vec(self).map_err(|_| malformed("serialization failed"))?;
        if encoded.len() > MAX_CONTROL_RECORD_BYTES {
            return Err(malformed("record exceeds bound"));
        }
        Ok(encoded)
    }

    pub fn decode(encoded: &[u8]) -> LeaseResult<Self> {
        if encoded.len() > MAX_CONTROL_RECORD_BYTES {
            return Err(malformed("record exceeds bound"));
        }
        let record =
            serde_json::from_slice::<Self>(encoded).map_err(|_| malformed("invalid json"))?;
        record.validate()?;
        Ok(record)
    }

    pub fn holder(&self) -> &RepositoryLeaseHolder {
        &self.holder
    }

    pub fn format_version(&self) -> u16 {
        self.format_version
    }

    pub fn worktree_path(&self) -> &Path {
        &self.worktree_path
    }

    pub fn fence(&self) -> RepositoryLeaseFence {
        self.fence
    }

    pub fn status(&self) -> RepositoryLeaseStatus {
        self.status
    }

    pub fn checksum(&self) -> &RepositoryLeaseChecksum {
        &self.checksum
    }

    fn validate(&self) -> LeaseResult<()> {
        if self.format_version != CONTROL_RECORD_VERSION {
            return Err(malformed("unsupported format version"));
        }
        self.holder.validate().map_err(|_| malformed("invalid holder"))?;
        validate_path(&self.worktree_path).map_err(|_| malformed("invalid worktree path"))?;
        RepositoryLeaseFence::new(self.fence.get()).map_err(|_| malformed("invalid fence"))?;
        RepositoryLeaseChecksum::from_hex(self.checksum.0.clone())
            .map_err(|_| malformed("invalid checksum"))?;
        if self.checksum != self.control_checksum()? {
            return Err(malformed("checksum mismatch"));
        }
        Ok(())
    }

    fn control_checksum(&self) -> LeaseResult<RepositoryLeaseChecksum> {
        let payload = ControlRecordPayload {
            format_version: self.format_version,
            holder: &self.holder,
            worktree_path: &self.worktree_path,
            fence: self.fence,
            status: self.status,
        };
        let encoded =
            serde_json::to_vec(&payload).map_err(|_| malformed("serialization failed"))?;
        Ok(RepositoryLeaseChecksum(format!("{:x}", Sha256::digest(encoded))))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryLeaseAcquire {
    common_repository_path: PathBuf,
    worktree_path: PathBuf,
    holder: RepositoryLeaseHolder,
}

impl RepositoryLeaseAcquire {
    pub fn new(
        common_repository_path: PathBuf,
        worktree_path: PathBuf,
        holder: RepositoryLeaseHolder,
    ) -> LeaseResult<Self> {
        validate_path(&common_repository_path)?;
        validate_path(&worktree_path)?;
        Ok(Self { common_repository_path, worktree_path, holder })
    }

    pub fn common_repository_path(&self) -> &Path {
        &self.common_repository_path
    }

    pub fn worktree_path(&self) -> &Path {
        &self.worktree_path
    }

    pub fn holder(&self) -> &RepositoryLeaseHolder {
        &self.holder
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryLeaseGrant {
    common_repository_path: PathBuf,
    record: RepositoryLeaseControlRecord,
}

impl RepositoryLeaseGrant {
    pub fn new(
        common_repository_path: PathBuf,
        record: RepositoryLeaseControlRecord,
    ) -> LeaseResult<Self> {
        validate_path(&common_repository_path)?;
        if record.status() != RepositoryLeaseStatus::Active {
            return Err(LeaseError::RepositoryLeaseClosed {
                lease_id: record.holder().lease_id().to_hex(),
                fence: record.fence().get(),
            });
        }
        Ok(Self { common_repository_path, record })
    }

    pub fn common_repository_path(&self) -> &Path {
        &self.common_repository_path
    }

    pub fn record(&self) -> &RepositoryLeaseControlRecord {
        &self.record
    }
}

pub trait RepositoryLeaseBackend: Send + Sync {
    type Permit: RepositoryLeasePermit;

    fn try_acquire(&self, request: RepositoryLeaseAcquire) -> LeaseResult<Self::Permit>;
    fn inspect(&self, common_repository_path: &Path) -> LeaseResult<RepositoryLeaseControlRecord>;
    fn break_lease(&self, grant: &RepositoryLeaseGrant) -> LeaseResult<()>;
}

pub trait RepositoryLeasePermit: Send {
    type Publication<'permit>: PublicationPermit + 'permit
    where
        Self: 'permit;

    fn grant(&self) -> &RepositoryLeaseGrant;
    fn enter_publication(&self) -> LeaseResult<Self::Publication<'_>>;

    /// After revocation, cleanup only closes resources this permit already owns.
    /// It must not open paths or mutate records. See NGG-474.
    fn release(self) -> LeaseResult<()>;
}

pub trait PublicationPermit: Send {
    fn checkpoint(&self) -> LeaseResult<()>;
}

fn malformed(reason: &'static str) -> LeaseError {
    LeaseError::RepositoryLeaseMalformedControlRecord { reason }
}

fn validate_label(value: &str) -> LeaseResult<()> {
    if value.trim().is_empty()
        || value.len() > MAX_LABEL_BYTES
        || value.chars().any(char::is_control)
    {
        return Err(LeaseError::InvalidInput);
    }
    Ok(())
}

fn validate_path(path: &Path) -> LeaseResult<()> {
    if !path.is_absolute()
        || path.as_os_str().len() > MAX_WORKTREE_PATH_BYTES
        || path
            .components()
            .any(|component| matches!(component, Component::CurDir | Component::ParentDir))
    {
        return Err(LeaseError::InvalidInput);
    }
    Ok(())
}
