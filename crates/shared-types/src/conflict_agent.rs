use serde::{Deserialize, Serialize};
use shared_errors::{ConflictAgentRefusal, Error, Result};
use specta::Type;

use crate::agent_runtime::AgentRunId;
use crate::{ConflictBlob, StackId, StackOperationId};

pub const MAX_CONFLICT_AGENT_PATHS: usize = 256;
pub const MAX_CONFLICT_AGENT_PATH_BYTES: usize = 4096;
pub const MAX_CONFLICT_AGENT_BRANCH_BYTES: usize = 4096;
pub const MAX_CONFLICT_AGENT_BLOB_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_CONFLICT_AGENT_METADATA_BYTES: usize = 16 * 1024 * 1024;
pub const CONFLICT_AGENT_STAGES_PER_PATH: usize = 3;
pub const MAX_CONFLICT_AGENT_CONTENT_BYTES: usize =
    MAX_CONFLICT_AGENT_PATHS * CONFLICT_AGENT_STAGES_PER_PATH * MAX_CONFLICT_AGENT_BLOB_BYTES;

fn refused(reason: ConflictAgentRefusal) -> Error {
    Error::ConflictAgentRefused { reason }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConflictAgentNodeIdentity {
    pub stack_id: StackId,
    pub operation_id: StackOperationId,
    pub branch_name: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConflictAgentStages {
    pub ancestor: Option<ConflictBlob>,
    pub ours: Option<ConflictBlob>,
    pub theirs: Option<ConflictBlob>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConflictAgentPath {
    pub path: String,
    pub stages: ConflictAgentStages,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize, Type)]
#[serde(rename_all = "camelCase", try_from = "WireConflictAgentBundle")]
pub struct ConflictAgentBundle {
    node: ConflictAgentNodeIdentity,
    paths: Vec<ConflictAgentPath>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireConflictAgentBundle {
    node: ConflictAgentNodeIdentity,
    paths: Vec<ConflictAgentPath>,
}

impl ConflictAgentBundle {
    pub fn seal(node: ConflictAgentNodeIdentity, paths: Vec<ConflictAgentPath>) -> Result<Self> {
        if node.branch_name.trim().is_empty()
            || node.branch_name.len() > MAX_CONFLICT_AGENT_BRANCH_BYTES
            || node.branch_name.chars().any(char::is_control)
            || paths.is_empty()
            || paths.len() > MAX_CONFLICT_AGENT_PATHS
        {
            return Err(refused(ConflictAgentRefusal::InvalidBundle));
        }
        let mut seen = std::collections::BTreeSet::new();
        for entry in &paths {
            let path = std::path::Path::new(&entry.path);
            if entry.path.is_empty()
                || entry.path.len() > MAX_CONFLICT_AGENT_PATH_BYTES
                || path.is_absolute()
                || entry.path.chars().any(char::is_control)
                || entry.path.split('/').any(|component| matches!(component, "" | "." | ".."))
                || path.components().any(|part| {
                    matches!(part, std::path::Component::ParentDir | std::path::Component::RootDir)
                })
                || !seen.insert(entry.path.as_str())
                || (entry.stages.ancestor.is_none()
                    && entry.stages.ours.is_none()
                    && entry.stages.theirs.is_none())
            {
                return Err(refused(ConflictAgentRefusal::InvalidBundle));
            }
            for blob in [&entry.stages.ancestor, &entry.stages.ours, &entry.stages.theirs]
                .into_iter()
                .flatten()
            {
                if blob.content.len() > MAX_CONFLICT_AGENT_BLOB_BYTES {
                    return Err(refused(ConflictAgentRefusal::BlobTooLarge {
                        input_bytes: blob.content.len(),
                        limit_bytes: MAX_CONFLICT_AGENT_BLOB_BYTES,
                    }));
                }
            }
        }
        let metadata_bytes =
            [node.stack_id.as_str(), node.operation_id.as_str(), node.branch_name.as_str()]
                .into_iter()
                .chain(paths.iter().map(|entry| entry.path.as_str()))
                .chain(paths.iter().flat_map(|entry| {
                    [&entry.stages.ancestor, &entry.stages.ours, &entry.stages.theirs]
                        .into_iter()
                        .flatten()
                        .map(|blob| blob.oid.as_str())
                }))
                .try_fold(0_usize, |bytes, value| {
                    bytes
                        .checked_add(value.len())
                        .ok_or_else(|| refused(ConflictAgentRefusal::InvalidBundle))
                })?;
        if metadata_bytes > MAX_CONFLICT_AGENT_METADATA_BYTES {
            return Err(refused(ConflictAgentRefusal::MetadataTooLarge {
                input_bytes: metadata_bytes,
                limit_bytes: MAX_CONFLICT_AGENT_METADATA_BYTES,
            }));
        }
        Ok(Self { node, paths })
    }

    pub fn node(&self) -> &ConflictAgentNodeIdentity {
        &self.node
    }

    pub fn paths(&self) -> &[ConflictAgentPath] {
        &self.paths
    }
}

impl TryFrom<WireConflictAgentBundle> for ConflictAgentBundle {
    type Error = Error;

    fn try_from(wire: WireConflictAgentBundle) -> Result<Self> {
        Self::seal(wire.node, wire.paths)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConflictAgentProposal {
    pub node: ConflictAgentNodeIdentity,
    pub resolutions: Vec<crate::ConflictResolution>,
}

#[derive(Clone, Debug, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConflictAgentDraft {
    pub run_id: AgentRunId,
    pub proposal: Option<ConflictAgentProposal>,
}

#[derive(Clone, Debug, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConflictAgentLane {
    pub account_id: String,
    pub model_id: String,
}
