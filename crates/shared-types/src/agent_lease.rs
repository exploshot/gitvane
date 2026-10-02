use serde::{Deserialize, Serialize, Serializer};
use shared_errors::AgentLeaseAdvisoryError as Error;

pub const AGENT_LEASE_ADVISORY_SCHEMA_VERSION: u16 = 1;
pub const MAX_AGENT_LEASE_ADVISORY_BYTES: usize = 8192;
pub const MAX_AGENT_LEASE_PATH_BYTES: usize = 4096;
pub const MAX_AGENT_LEASE_LABEL_BYTES: usize = 256;
const LEASE_ID_HEX_BYTES: usize = 32;
type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentLeaseAdvisoryStatus {
    Active,
    Expired,
    Broken,
    OwnerClosed,
    Draining,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WireAdvisory {
    schema_version: u16,
    worktree_path: String,
    owner: String,
    task_id: String,
    lease_id: String,
    expires_at: String,
    status: AgentLeaseAdvisoryStatus,
}

/// Diagnostic data only; never grants, renews, or releases authoritative leases.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentLeaseAdvisory {
    schema_version: u16,
    worktree_path: String,
    owner: String,
    task_id: String,
    lease_id: String,
    #[serde(serialize_with = "serialize_expiry")]
    expires_at: u64,
    status: AgentLeaseAdvisoryStatus,
}
impl AgentLeaseAdvisory {
    pub fn new(
        worktree_path: String,
        owner: String,
        task_id: String,
        lease_id: String,
        expires_at_unix_ms: u64,
        status: AgentLeaseAdvisoryStatus,
    ) -> Result<Self> {
        validate(WireAdvisory {
            schema_version: AGENT_LEASE_ADVISORY_SCHEMA_VERSION,
            worktree_path,
            owner,
            task_id,
            lease_id,
            expires_at: expires_at_unix_ms.to_string(),
            status,
        })
    }
    pub fn schema_version(&self) -> u16 {
        self.schema_version
    }
    pub fn worktree_path(&self) -> &str {
        &self.worktree_path
    }
    pub fn owner(&self) -> &str {
        &self.owner
    }
    pub fn task_id(&self) -> &str {
        &self.task_id
    }
    pub fn lease_id(&self) -> &str {
        &self.lease_id
    }
    /// Unix epoch milliseconds, diagnostic wall time; not a monotonic TTL.
    pub fn expires_at_unix_ms(&self) -> u64 {
        self.expires_at
    }
    pub fn status(&self) -> AgentLeaseAdvisoryStatus {
        self.status
    }
}

pub fn decode_agent_lease_advisory(bytes: &[u8]) -> Result<AgentLeaseAdvisory> {
    if bytes.len() > MAX_AGENT_LEASE_ADVISORY_BYTES {
        return Err(Error::InputTooLarge);
    }
    let wire = serde_json::from_slice(bytes).map_err(|source| Error::Decode {
        source: std::io::Error::new(std::io::ErrorKind::InvalidData, source),
    })?;
    validate(wire)
}
pub fn encode_agent_lease_advisory(advisory: &AgentLeaseAdvisory) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(advisory).map_err(|source| Error::Encode {
        source: std::io::Error::new(std::io::ErrorKind::InvalidData, source),
    })?;
    if bytes.len() > MAX_AGENT_LEASE_ADVISORY_BYTES {
        return Err(Error::InputTooLarge);
    }
    Ok(bytes)
}
fn validate(wire: WireAdvisory) -> Result<AgentLeaseAdvisory> {
    if wire.schema_version != AGENT_LEASE_ADVISORY_SCHEMA_VERSION {
        return Err(Error::UnsupportedSchema);
    }
    if !valid_path(&wire.worktree_path) {
        return Err(invalid("worktree_path"));
    }
    for (name, value) in [("owner", &wire.owner), ("task_id", &wire.task_id)] {
        if value.trim().is_empty()
            || value.len() > MAX_AGENT_LEASE_LABEL_BYTES
            || value.chars().any(char::is_control)
        {
            return Err(invalid(name));
        }
    }
    if wire.lease_id.len() != LEASE_ID_HEX_BYTES
        || !wire.lease_id.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(invalid("lease_id"));
    }
    let expires_at = wire.expires_at.parse::<u64>().map_err(|_| invalid("expires_at"))?;
    if expires_at.to_string() != wire.expires_at {
        return Err(invalid("expires_at"));
    }
    let advisory = AgentLeaseAdvisory {
        schema_version: wire.schema_version,
        worktree_path: wire.worktree_path,
        owner: wire.owner,
        task_id: wire.task_id,
        lease_id: wire.lease_id,
        expires_at,
        status: wire.status,
    };
    encode_agent_lease_advisory(&advisory)?;
    Ok(advisory)
}
fn valid_path(path: &str) -> bool {
    path.starts_with('/')
        && path.len() <= MAX_AGENT_LEASE_PATH_BYTES
        && !path.chars().any(char::is_control)
        && (path == "/"
            || (!path.ends_with('/')
                && !path[1..].split('/').any(|part| matches!(part, "" | "." | ".."))))
}
fn serialize_expiry<S: Serializer>(
    value: &u64,
    serializer: S,
) -> std::result::Result<S::Ok, S::Error> {
    serializer.serialize_str(&value.to_string())
}
fn invalid(field: &'static str) -> Error {
    Error::InvalidField { field }
}
