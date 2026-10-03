use crate::remote_path::is_valid_ssh_absolute_path;
use crate::remote_protocol::{
    JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId,
    RemoteSessionId,
};
use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use std::collections::BTreeSet;

pub const MAX_GRANTED_REPOSITORIES: usize = 64;
pub const MAX_WATCH_SUBSCRIPTIONS: usize = 16;
pub const MAX_GRANT_CATALOG_BYTES: usize = 32 * 1024;
const INVALID_CATALOG: &str = "remote repository catalog is invalid";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GrantedRepository {
    pub grant_id: RemoteGrantId,
    pub label: ProtocolText,
    pub repository_path: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CatalogMethod {
    #[serde(rename = "repository.grants")]
    RepositoryGrants,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RepositoryGrants {
    pub jsonrpc: JsonRpcVersion,
    pub protocol_version: u16,
    pub method: CatalogMethod,
    pub session_id: RemoteSessionId,
    pub incarnation: RemoteIncarnationId,
    pub host_grant_id: RemoteGrantId,
    pub repositories: Vec<GrantedRepository>,
}
impl RepositoryGrants {
    pub fn validate(&self) -> Result<()> {
        let mut ids = BTreeSet::new();
        if self.protocol_version != REMOTE_PROTOCOL_VERSION
            || self.repositories.len() > MAX_GRANTED_REPOSITORIES
            || self.repositories.iter().any(|entry| {
                entry.grant_id == self.host_grant_id
                    || !ids.insert(&entry.grant_id)
                    || !is_valid_ssh_absolute_path(&entry.repository_path)
            })
            || serde_json::to_vec(self).map_err(|_| invalid())?.len() > MAX_GRANT_CATALOG_BYTES
        {
            return Err(invalid());
        }
        Ok(())
    }
}
fn invalid() -> Error {
    Error::Validation { reason: INVALID_CATALOG.to_owned() }
}
