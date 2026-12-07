use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};

use crate::remote_clone::CloneProgressFrame;
use crate::remote_workers::WorkerOutputFrame;

use crate::remote_protocol::{
    JsonRpcVersion, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId, RemoteSessionId,
    RequestId, RpcResponse,
};

pub const MAX_CHANGED_REFS: usize = 128;
pub const MAX_REF_BYTES: usize = 256;
pub const MAX_REF_PAYLOAD_BYTES: usize = 16 * 1024;
pub const MAX_INVALIDATION_BYTES: usize = 32 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum InvalidationMethod {
    #[serde(rename = "repository.invalidated")]
    RepositoryInvalidated,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InvalidationKind {
    Changed,
    ResyncRequired,
    WatchStopped,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RepositoryInvalidation {
    pub jsonrpc: JsonRpcVersion,
    pub protocol_version: u16,
    pub method: InvalidationMethod,
    pub session_id: RemoteSessionId,
    pub incarnation: RemoteIncarnationId,
    pub grant_id: RemoteGrantId,
    pub epoch: RequestId,
    pub sequence: RequestId,
    pub generation: RequestId,
    pub kind: InvalidationKind,
    pub head_oid: Option<String>,
    pub updated_refs: Vec<String>,
    pub dirty_worktrees: Vec<RemoteGrantId>,
    pub timestamp: RequestId,
}

impl RepositoryInvalidation {
    pub fn validate(&self) -> Result<()> {
        let invalid_head = self.head_oid.as_ref().is_some_and(|oid| {
            ![40, 64].contains(&oid.len()) || !oid.bytes().all(|byte| byte.is_ascii_hexdigit())
        });
        let invalid_refs = self.updated_refs.len() > MAX_CHANGED_REFS
            || self.updated_refs.iter().map(String::len).sum::<usize>() > MAX_REF_PAYLOAD_BYTES
            || self.updated_refs.iter().any(|name| {
                name.is_empty()
                    || name.len() > MAX_REF_BYTES
                    || !name.starts_with("refs/")
                    || name.chars().any(char::is_control)
            });
        if self.protocol_version != REMOTE_PROTOCOL_VERSION
            || invalid_head
            || invalid_refs
            || self.dirty_worktrees.len() > 1
            || self.dirty_worktrees.iter().any(|grant| grant != &self.grant_id)
        {
            return Err(Error::Validation {
                reason: "invalid remote repository invalidation".to_owned(),
            });
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum ServerMessage<R> {
    Progress(CloneProgressFrame),
    WorkerOutput(WorkerOutputFrame),
    Response(RpcResponse<R>),
    Invalidation(RepositoryInvalidation),
}

const MAX_TRACKED_GRANTS: usize = 64;
#[derive(Default)]
pub struct InvalidationOrder(std::collections::BTreeMap<RemoteGrantId, (RequestId, RequestId)>);
impl InvalidationOrder {
    pub fn forget(&mut self, grant_id: &RemoteGrantId) {
        self.0.remove(grant_id);
    }

    pub fn accept(
        &mut self,
        event: &RepositoryInvalidation,
        session: &RemoteSessionId,
        incarnation: &RemoteIncarnationId,
    ) -> Result<()> {
        event.validate()?;
        if &event.session_id != session || &event.incarnation != incarnation {
            return Err(Error::Validation {
                reason: "invalidation belongs to another remote session".to_owned(),
            });
        }
        let discontinuity =
            matches!(event.kind, InvalidationKind::ResyncRequired | InvalidationKind::WatchStopped);
        match self.0.get(&event.grant_id) {
            Some((epoch, sequence)) => {
                let valid = if event.epoch == *epoch {
                    event.sequence.value() > sequence.value()
                        && (discontinuity
                            || sequence.value().checked_add(1) == Some(event.sequence.value()))
                } else {
                    event.epoch > *epoch && (event.sequence.value() == 1 || discontinuity)
                };
                if !valid {
                    return Err(Error::Validation {
                        reason: "invalidation sequence or epoch is stale or discontinuous"
                            .to_owned(),
                    });
                }
            }
            None if self.0.len() >= MAX_TRACKED_GRANTS => {
                return Err(Error::Validation {
                    reason: "invalidation grant capacity exhausted".to_owned(),
                });
            }
            None if event.sequence.value() != 1 && !discontinuity => {
                return Err(Error::Validation {
                    reason: "invalidation stream starts after a missing event".to_owned(),
                });
            }
            None => {}
        }
        self.0.insert(event.grant_id.clone(), (event.epoch, event.sequence));
        Ok(())
    }
}
