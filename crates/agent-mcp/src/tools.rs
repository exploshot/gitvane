use crate::broker::{
    ReadCheckpoint, ToolBroker, ToolReadSource, dispatch_permitted_call, dispatch_tool_call,
};
use crate::inbox::{BusDoorbell, BusInbox};
use crate::server::ToolExecutor;
use serde_json::Value;
use sha2::{Digest, Sha256};
use shared_errors::{AgentToolingRejection, Error, Result};
use shared_types::agent_bus::BusMcpTool;
use shared_types::agent_tooling::{
    AgentProposalDraftRef, MAX_TOOL_PATCH_BYTES, RunToolGrant, ToolCallInput, ToolCallOutput,
    ToolPatch, ToolResult,
};
use shared_types::{DiffFile, DiffFileStatus, DiffLineOrigin, DiffTarget, RepositoryStatus};
use std::sync::Arc;
use store::StoredBusRunPrincipal;
use workspace_runtime::agent_bus::BusService;
use workspace_runtime::reads::ReadOperation;
use workspace_runtime::waiting_tool_calls::ToolCallPermit;

const NO_HEAD: &str = "repository has no HEAD commit";
const STALE_BASE: &str = "proposal base differs from HEAD";

fn rejected(reason: AgentToolingRejection) -> Error {
    Error::AgentTooling { reason }
}

fn add_patch_text(patch: &mut String, text: &str) -> Result<()> {
    let total = patch
        .len()
        .checked_add(text.len())
        .ok_or_else(|| rejected(AgentToolingRejection::RejectedResult))?;
    if total > MAX_TOOL_PATCH_BYTES {
        return Err(rejected(AgentToolingRejection::RejectedResult));
    }
    patch.push_str(text);
    Ok(())
}

fn patch_for_file(path: &str, file: DiffFile) -> Result<ToolPatch> {
    if file.binary
        || file.hunks.is_empty()
        || matches!(file.status, DiffFileStatus::Renamed | DiffFileStatus::Copied)
    {
        return Err(rejected(AgentToolingRejection::RejectedResult));
    }
    let mut patch = String::new();
    add_patch_text(&mut patch, &format!("diff --git a/{path} b/{path}\n"))?;
    let old_header = if file.status == DiffFileStatus::Added {
        "--- /dev/null\n".to_owned()
    } else {
        format!("--- a/{path}\n")
    };
    let new_header = if file.status == DiffFileStatus::Deleted {
        "+++ /dev/null\n".to_owned()
    } else {
        format!("+++ b/{path}\n")
    };
    add_patch_text(&mut patch, &old_header)?;
    add_patch_text(&mut patch, &new_header)?;
    for hunk in file.hunks {
        add_patch_text(&mut patch, &hunk.header)?;
        for line in hunk.lines {
            let raw = std::str::from_utf8(&line.raw_content)
                .map_err(|_| rejected(AgentToolingRejection::RejectedResult))?;
            if !raw.ends_with('\n') {
                return Err(rejected(AgentToolingRejection::RejectedResult));
            }
            let prefix = match line.origin {
                DiffLineOrigin::Context => " ",
                DiffLineOrigin::Addition => "+",
                DiffLineOrigin::Deletion => "-",
            };
            add_patch_text(&mut patch, prefix)?;
            add_patch_text(&mut patch, raw)?;
        }
    }
    ToolPatch::new(patch)
}

fn head_oid(status: &RepositoryStatus) -> Result<&str> {
    status.head_sha.as_deref().ok_or_else(|| Error::Validation { reason: NO_HEAD.to_owned() })
}

fn check_base(status: &RepositoryStatus, expected_base_oid: &str) -> Result<()> {
    if head_oid(status)? != expected_base_oid {
        return Err(Error::Validation { reason: STALE_BASE.to_owned() });
    }
    Ok(())
}

fn preview_ref(grant: &RunToolGrant, input: &ToolCallInput) -> Result<AgentProposalDraftRef> {
    let bytes = serde_json::to_vec(&(grant.run_id(), grant.fence(), input))
        .map_err(|_| rejected(AgentToolingRejection::RejectedResult))?;
    AgentProposalDraftRef::new(format!("{:x}", Sha256::digest(bytes)))
}

async fn status<S: ToolReadSource>(
    source: &S,
    grant: &RunToolGrant,
    checkpoint: ReadCheckpoint,
) -> Result<RepositoryStatus> {
    source.read(grant, ReadOperation::Status {}, checkpoint).await?.into_status()
}

pub(crate) async fn execute_tool<S: ToolReadSource>(
    source: &S,
    grant: &RunToolGrant,
    input: ToolCallInput,
    checkpoint: ReadCheckpoint,
) -> Result<ToolCallOutput> {
    checkpoint.check()?;
    let content = match &input {
        ToolCallInput::RepositoryStatus(_) => {
            let current = status(source, grant, checkpoint.clone()).await?;
            ToolResult::RepositoryStatus { clean: current.entries.is_empty() }
        }
        ToolCallInput::CommitDiff(request) => {
            let target = match source.review_range(grant).await? {
                Some(range) => {
                    DiffTarget::TreeToTree { old_sha: range.base_oid, new_sha: range.head_oid }
                }
                None => {
                    let current = status(source, grant, checkpoint.clone()).await?;
                    DiffTarget::TreeToWorkdir { sha: head_oid(&current)?.to_owned() }
                }
            };
            let path = request.path.as_str();
            let file = source
                .read(
                    grant,
                    ReadOperation::DiffFile { target, path: path.to_owned() },
                    checkpoint.clone(),
                )
                .await?
                .into_diff_file()?;
            ToolResult::CommitDiff { patch: patch_for_file(path, file)? }
        }
        ToolCallInput::ReviewSuggestionDraft(request) => {
            let current = status(source, grant, checkpoint.clone()).await?;
            check_base(&current, request.expected_base_oid.as_str())?;
            let target =
                DiffTarget::TreeToWorkdir { sha: request.expected_base_oid.as_str().to_owned() };
            source
                .read(
                    grant,
                    ReadOperation::DiffFile { target, path: request.path.as_str().to_owned() },
                    checkpoint.clone(),
                )
                .await?
                .into_diff_file()?;
            ToolResult::ReviewSuggestionDraft {
                draft_id: preview_ref(grant, &input)?,
                preview: request.clone(),
            }
        }
        ToolCallInput::CommitProposal(request) => {
            let current = status(source, grant, checkpoint.clone()).await?;
            check_base(&current, request.expected_base_oid.as_str())?;
            ToolResult::CommitProposal {
                proposal_id: preview_ref(grant, &input)?,
                preview: request.clone(),
            }
        }
        ToolCallInput::ConflictProposal(request) => {
            let current = status(source, grant, checkpoint.clone()).await?;
            check_base(&current, request.expected_base_oid.as_str())?;
            let conflicts = source
                .read(grant, ReadOperation::MergeConflicts {}, checkpoint.clone())
                .await?
                .into_get_merge_conflicts()?;
            if !conflicts.iter().any(|conflict| conflict.path == request.path.as_str()) {
                return Err(rejected(AgentToolingRejection::PathRejected));
            }
            ToolResult::ConflictProposal {
                proposal_id: preview_ref(grant, &input)?,
                preview: request.clone(),
            }
        }
        ToolCallInput::CodeGrep(request) => {
            crate::retrieval::code_grep(source, grant, request, checkpoint.clone()).await?
        }
        ToolCallInput::CodeTree(request) => {
            crate::retrieval::code_tree(source, grant, request, checkpoint.clone()).await?
        }
        ToolCallInput::BlobRead(request) => {
            crate::retrieval::blob_read(source, grant, request, checkpoint.clone()).await?
        }
        ToolCallInput::CodeSearch(request) => {
            crate::retrieval::code_search(source, grant, request, checkpoint.clone()).await?
        }
        ToolCallInput::TeamDocumentEdge(request) => ToolResult::TeamDocumentEdge {
            proposal_id: preview_ref(grant, &input)?,
            preview: request.clone(),
        },
    };
    checkpoint.check()?;
    ToolCallOutput::new(content, false)
}

pub struct GrantedToolExecutor<S> {
    broker: Arc<ToolBroker<S>>,
    bus: Option<BusInbox<S>>,
}

impl<S: ToolReadSource> GrantedToolExecutor<S> {
    pub fn new(broker: Arc<ToolBroker<S>>) -> Self {
        Self { broker, bus: None }
    }

    pub fn with_bus(
        broker: Arc<ToolBroker<S>>,
        bus: BusService,
        binding: StoredBusRunPrincipal,
    ) -> Self {
        let inbox = BusInbox::new(Arc::clone(&broker), bus, binding);
        Self { broker, bus: Some(inbox) }
    }
}

impl<S: ToolReadSource> ToolExecutor for GrantedToolExecutor<S> {
    async fn execute(&self, grant: &RunToolGrant, input: ToolCallInput) -> Result<ToolCallOutput> {
        dispatch_tool_call(&self.broker, grant, input).await
    }

    async fn execute_once(
        &self,
        grant: &RunToolGrant,
        input: ToolCallInput,
        permit: ToolCallPermit,
    ) -> Result<ToolCallOutput> {
        dispatch_permitted_call(&self.broker, grant, input, permit).await
    }

    async fn authorize_bus(&self, grant: &RunToolGrant, _tool: BusMcpTool) -> Result<bool> {
        match &self.bus {
            Some(bus) => bus.authorize(grant).await,
            None => Ok(false),
        }
    }

    async fn execute_bus(
        &self,
        grant: &RunToolGrant,
        tool: BusMcpTool,
        arguments: Value,
    ) -> Result<Value> {
        match &self.bus {
            Some(bus) => bus.execute(grant, tool, arguments).await,
            None => Err(rejected(AgentToolingRejection::Denied)),
        }
    }

    async fn bus_doorbell(&self, grant: &RunToolGrant) -> Result<Option<BusDoorbell>> {
        match &self.bus {
            Some(bus) => bus.doorbell(grant).await.map(Some),
            None => Ok(None),
        }
    }
}
