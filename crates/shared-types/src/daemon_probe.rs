pub const DAEMON_PROBE_SCHEMA_VERSION: u16 = 1;
pub const DAEMON_PROBE_PRODUCT: &str = "gitvane-daemon";
pub const MAX_DAEMON_PROBE_BYTES: usize = 4096;
const MAX_IDENTITY_FIELD_BYTES: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DaemonProbeIdentity {
    pub schema_version: u16,
    pub product: String,
    pub binary_version: String,
    pub protocol_version: u16,
    pub os: String,
    pub arch: String,
}

impl DaemonProbeIdentity {
    pub fn is_valid(&self) -> bool {
        self.schema_version == DAEMON_PROBE_SCHEMA_VERSION
            && self.product == DAEMON_PROBE_PRODUCT
            && self.protocol_version != 0
            && valid_field(&self.binary_version, b"._-+")
            && valid_field(&self.os, b"._-")
            && valid_field(&self.arch, b"._-")
    }
}

fn valid_field(value: &str, punctuation: &[u8]) -> bool {
    !value.is_empty()
        && value.len() <= MAX_IDENTITY_FIELD_BYTES
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || punctuation.contains(&byte))
}
