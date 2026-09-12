use crate::remote_protocol::{RpcMethod, RpcOperation};
use crate::AgentWorktreeLease;
use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use std::collections::BTreeSet;

pub const MAX_REMOTE_LEASES: usize = 256;
pub(crate) const LEASE_ID_LENGTH: usize = 32;
const MAX_PATH_BYTES: usize = 4096;
pub(crate) const MAX_LABEL_BYTES: usize = 256;
const MAX_REMAINING_MS: u64 = 3_600_000;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RemoteLeaseId(String);
impl RemoteLeaseId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl TryFrom<String> for RemoteLeaseId {
    type Error = Error;
    fn try_from(value: String) -> Result<Self> {
        if value.len() != LEASE_ID_LENGTH
            || !value.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(invalid());
        }
        Ok(Self(value))
    }
}
impl From<RemoteLeaseId> for String {
    fn from(value: RemoteLeaseId) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum LeaseControlOperation {
    List {},
    Break {
        #[serde(rename = "leaseId")]
        lease_id: RemoteLeaseId,
    },
}
impl RpcOperation for LeaseControlOperation {
    fn method(&self) -> RpcMethod {
        RpcMethod::RepositoryLeaseControl
    }
    fn lease_control(&self) -> Option<&LeaseControlOperation> {
        Some(self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Vec<LeaseWire>", into = "Vec<AgentWorktreeLease>")]
pub struct RemoteLeaseList(Vec<AgentWorktreeLease>);
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LeaseWire {
    lease_id: String,
    worktree_path: String,
    owner: String,
    task_id: String,
    remaining_ms: u64,
    status: crate::AgentLeaseStatus,
}
impl TryFrom<Vec<LeaseWire>> for RemoteLeaseList {
    type Error = Error;
    fn try_from(value: Vec<LeaseWire>) -> Result<Self> {
        Self::try_from(
            value
                .into_iter()
                .map(|lease| AgentWorktreeLease {
                    lease_id: lease.lease_id,
                    worktree_path: lease.worktree_path,
                    owner: lease.owner,
                    task_id: lease.task_id,
                    remaining_ms: lease.remaining_ms,
                    status: lease.status,
                })
                .collect::<Vec<_>>(),
        )
    }
}
impl RemoteLeaseList {
    pub fn leases(&self) -> &[AgentWorktreeLease] {
        &self.0
    }
}
impl TryFrom<Vec<AgentWorktreeLease>> for RemoteLeaseList {
    type Error = Error;
    fn try_from(leases: Vec<AgentWorktreeLease>) -> Result<Self> {
        if leases.len() > MAX_REMOTE_LEASES {
            return Err(invalid());
        }
        let mut ids = BTreeSet::new();
        for lease in &leases {
            let id = RemoteLeaseId::try_from(lease.lease_id.clone())?;
            if !ids.insert(id) || lease.remaining_ms > MAX_REMAINING_MS {
                return Err(invalid());
            }
            validate_text(&lease.worktree_path, MAX_PATH_BYTES)?;
            validate_text(&lease.owner, MAX_LABEL_BYTES)?;
            validate_text(&lease.task_id, MAX_LABEL_BYTES)?;
        }
        Ok(Self(leases))
    }
}
impl From<RemoteLeaseList> for Vec<AgentWorktreeLease> {
    fn from(value: RemoteLeaseList) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum LeaseControlResult {
    Listed {
        leases: RemoteLeaseList,
    },
    BreakRequested {
        #[serde(rename = "leaseId")]
        lease_id: RemoteLeaseId,
    },
}
impl LeaseControlResult {
    pub fn matches(&self, operation: &LeaseControlOperation) -> bool {
        match (self, operation) {
            (Self::Listed { .. }, LeaseControlOperation::List {}) => true,
            (
                Self::BreakRequested { lease_id },
                LeaseControlOperation::Break { lease_id: requested },
            ) => lease_id == requested,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "OccupiedWire")]
pub struct RemoteOccupiedRefusal {
    pub worktree: String,
    pub owner: String,
    pub task_id: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OccupiedWire {
    worktree: String,
    owner: String,
    task_id: String,
}
impl TryFrom<OccupiedWire> for RemoteOccupiedRefusal {
    type Error = Error;
    fn try_from(value: OccupiedWire) -> Result<Self> {
        validate_text(&value.worktree, MAX_PATH_BYTES)?;
        validate_text(&value.owner, MAX_LABEL_BYTES)?;
        validate_text(&value.task_id, MAX_LABEL_BYTES)?;
        Ok(Self { worktree: value.worktree, owner: value.owner, task_id: value.task_id })
    }
}
impl Serialize for RemoteOccupiedRefusal {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        let wire = OccupiedWire::from(self.clone());
        Self::try_from(wire.clone()).map_err(serde::ser::Error::custom)?;
        wire.serialize(serializer)
    }
}
impl RemoteOccupiedRefusal {
    pub fn is_bounded(&self) -> bool {
        is_valid_text(&self.worktree, MAX_PATH_BYTES)
            && is_valid_text(&self.owner, MAX_LABEL_BYTES)
            && is_valid_text(&self.task_id, MAX_LABEL_BYTES)
    }
}
impl From<RemoteOccupiedRefusal> for OccupiedWire {
    fn from(value: RemoteOccupiedRefusal) -> Self {
        Self { worktree: value.worktree, owner: value.owner, task_id: value.task_id }
    }
}
pub(crate) fn is_valid_text(value: &str, limit: usize) -> bool {
    !value.trim().is_empty()
        && value.len() <= limit
        && !value.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}
fn validate_text(value: &str, limit: usize) -> Result<()> {
    if !is_valid_text(value, limit) {
        return Err(invalid());
    }
    Ok(())
}
fn invalid() -> Error {
    Error::Validation { reason: "invalid remote lease control data".to_owned() }
}
