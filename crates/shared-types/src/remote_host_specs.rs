use serde::{Deserialize, Serialize};
use shared_errors::SshHostSpecsError as Error;
use specta::Type;

use crate::remote_connect::{ssh_label, HOST_BYTES, USER_BYTES};

pub const REMOTE_HOST_SPECS_SCHEMA_VERSION: u16 = 1;
pub const BYTES_PER_KIBIBYTE: u64 = 1024;
pub const BYTES_PER_TEBIBYTE: u64 = BYTES_PER_KIBIBYTE * 1024 * 1024 * 1024;
pub const MIN_CPU_COUNT: u32 = 1;
pub const MAX_CPU_COUNT: u32 = 4096;
pub const MAX_TOTAL_MEMORY_BYTES: u64 = 128 * BYTES_PER_TEBIBYTE;
pub const MAX_OS_KERNEL_BYTES: usize = 256;

type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", try_from = "WireHostSpecsRequest")]
pub struct RemoteHostSpecsRequest {
    schema_version: u16,
    host: String,
    user: Option<String>,
    port: u16,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireHostSpecsRequest {
    schema_version: u16,
    host: String,
    user: Option<String>,
    port: u16,
}
impl TryFrom<WireHostSpecsRequest> for RemoteHostSpecsRequest {
    type Error = Error;
    fn try_from(wire: WireHostSpecsRequest) -> Result<Self> {
        if wire.schema_version != REMOTE_HOST_SPECS_SCHEMA_VERSION {
            return Err(invalid_request("schemaVersion"));
        }
        if !ssh_label(&wire.host, HOST_BYTES) {
            return Err(invalid_request("host"));
        }
        if wire.user.as_ref().is_some_and(|user| !ssh_label(user, USER_BYTES)) {
            return Err(invalid_request("user"));
        }
        if wire.port == 0 {
            return Err(invalid_request("port"));
        }
        Ok(Self {
            schema_version: wire.schema_version,
            host: wire.host,
            user: wire.user,
            port: wire.port,
        })
    }
}
impl RemoteHostSpecsRequest {
    pub fn new(host: String, user: Option<String>, port: u16) -> Result<Self> {
        Self::try_from(WireHostSpecsRequest {
            schema_version: REMOTE_HOST_SPECS_SCHEMA_VERSION,
            host,
            user,
            port,
        })
    }
    pub fn host(&self) -> &str {
        &self.host
    }
    pub fn user(&self) -> Option<&str> {
        self.user.as_deref()
    }
    pub fn port(&self) -> u16 {
        self.port
    }
}

fn invalid_request(field: &'static str) -> Error {
    Error::InvalidRequest { field }
}

fn is_valid_os_kernel(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_OS_KERNEL_BYTES
        && value.bytes().all(|byte| !byte.is_ascii_control())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoteHostSpecs {
    pub schema_version: u16,
    pub cpu_count: u32,
    pub total_memory_bytes: u64,
    pub os_kernel: String,
}
impl RemoteHostSpecs {
    pub fn new(cpu_count: u32, total_memory_bytes: u64, os_kernel: String) -> Result<Self> {
        if !(MIN_CPU_COUNT..=MAX_CPU_COUNT).contains(&cpu_count) {
            return Err(Error::MalformedOutput);
        }
        if total_memory_bytes == 0 || total_memory_bytes > MAX_TOTAL_MEMORY_BYTES {
            return Err(Error::MalformedOutput);
        }
        if !is_valid_os_kernel(&os_kernel) {
            return Err(Error::MalformedOutput);
        }
        Ok(Self {
            schema_version: REMOTE_HOST_SPECS_SCHEMA_VERSION,
            cpu_count,
            total_memory_bytes,
            os_kernel,
        })
    }
}
