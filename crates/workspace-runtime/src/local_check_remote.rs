use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use shared_types::remote_protocol::{RpcMethod, RpcOperation};
use shared_types::{LocalCheckDefinition, MAX_LOCAL_CHECK_DEFINITIONS};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "request", rename_all = "camelCase", deny_unknown_fields)]
pub enum LocalCheckOperation {
    Set { definition: LocalCheckDefinition },
    List,
    Remove { name: String },
}

impl RpcOperation for LocalCheckOperation {
    fn method(&self) -> RpcMethod {
        match self {
            Self::List => RpcMethod::RepositoryRead,
            Self::Set { .. } | Self::Remove { .. } => RpcMethod::RepositoryMutation,
        }
    }

    fn interrupted_outcome_unknown(&self) -> bool {
        !matches!(self, Self::List)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "result", rename_all = "camelCase", deny_unknown_fields)]
pub enum LocalCheckResult {
    Set,
    List(Vec<LocalCheckDefinition>),
    Remove(bool),
}

impl LocalCheckResult {
    pub fn matches(&self, operation: &LocalCheckOperation) -> bool {
        match (self, operation) {
            (Self::Set, LocalCheckOperation::Set { .. })
            | (Self::Remove(_), LocalCheckOperation::Remove { .. }) => true,
            (Self::List(definitions), LocalCheckOperation::List) => {
                let mut names = BTreeSet::new();
                definitions.len() <= MAX_LOCAL_CHECK_DEFINITIONS
                    && definitions.iter().all(|definition| {
                        store::validate_local_check_definition(definition).is_ok()
                            && names.insert(&definition.name)
                    })
            }
            _ => false,
        }
    }
}
