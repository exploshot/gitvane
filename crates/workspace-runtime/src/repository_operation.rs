#[cfg(unix)]
use crate::clone_operation::{CloneOperation, CloneResult};
use crate::mutations::{MutationOperation, MutationResult};
use crate::reads::{ReadOperation, ReadResult};
use serde::{Deserialize, Serialize};
use shared_types::remote_protocol::{RpcMethod, RpcOperation};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "request", rename_all = "camelCase", deny_unknown_fields)]
pub enum RepositoryOperation {
    Read(ReadOperation),
    Mutation(MutationOperation),
    #[cfg(unix)]
    HostClone(CloneOperation),
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "result", rename_all = "camelCase", deny_unknown_fields)]
pub enum RepositoryResult {
    Read(ReadResult),
    Mutation(MutationResult),
    #[cfg(unix)]
    HostClone(CloneResult),
}
impl RpcOperation for RepositoryOperation {
    fn method(&self) -> RpcMethod {
        match self {
            Self::Read(operation) => operation.method(),
            Self::Mutation(operation) => operation.method(),
            #[cfg(unix)]
            Self::HostClone(operation) => operation.method(),
        }
    }
}
impl From<ReadOperation> for RepositoryOperation {
    fn from(operation: ReadOperation) -> Self {
        Self::Read(operation)
    }
}
impl From<MutationOperation> for RepositoryOperation {
    fn from(operation: MutationOperation) -> Self {
        Self::Mutation(operation)
    }
}
#[cfg(unix)]
impl From<CloneOperation> for RepositoryOperation {
    fn from(operation: CloneOperation) -> Self {
        Self::HostClone(operation)
    }
}
impl RepositoryResult {
    pub fn matches(&self, operation: &RepositoryOperation) -> bool {
        match (self, operation) {
            (Self::Read(result), RepositoryOperation::Read(operation)) => result.matches(operation),
            (Self::Mutation(result), RepositoryOperation::Mutation(operation)) => {
                result.matches(operation)
            }
            #[cfg(unix)]
            (Self::HostClone(result), RepositoryOperation::HostClone(operation)) => {
                result.matches(operation)
            }
            _ => false,
        }
    }
}
