use agents::RepositoryLeaseFence;
use shared_errors::{AgentToolingRejection, Error, Result};
use shared_types::agent_runtime::AgentRunId;
use shared_types::agent_tooling::{
    AgentRole, CommitDiffRequest, GitVaneTool, RepositoryStatusRequest, ToolApproval,
    ToolApprovalScope, ToolCallInput, ToolDecision, ToolDecisionSource, ToolPath,
};
use shared_types::repository_configuration::{
    EffectiveConfiguration, McpDecision, McpPolicy, McpPolicyEntry,
    REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
};
use std::sync::{Arc, Mutex};
use workspace_runtime::agent_tooling::{
    HOST_TOOL_SERVER, RunTooling, ToolingContext, ToolingSource,
};

const RUN_SEED: u8 = 42;
const INITIAL_FENCE: u64 = 7;
const NEXT_FENCE: u64 = 8;
const REPOSITORY: &str = "directory:11:22";
const NEXT_REPOSITORY: &str = "directory:33:44";
const STATUS_NAME: &str = "repository_status";
const DIFF_NAME: &str = "commit_diff";
const PROPOSAL_NAME: &str = "commit_proposal";
const DIFF_PATH: &str = "README.md";

struct FakeState {
    run_id: AgentRunId,
    fence: u64,
    role: AgentRole,
    repository: String,
    effective: EffectiveConfiguration,
    scope: ToolApprovalScope,
    approvals: Vec<ToolApproval>,
}

#[derive(Clone)]
struct FakeSource(Arc<Mutex<FakeState>>);

impl ToolingSource for FakeSource {
    async fn context(&self, run_id: AgentRunId) -> Result<ToolingContext> {
        let state = self.0.lock().expect("state");
        if run_id != state.run_id {
            return Err(Error::AgentTooling { reason: AgentToolingRejection::StaleGrant });
        }
        Ok(ToolingContext {
            run_id,
            fence: RepositoryLeaseFence::new(state.fence).expect("fence"),
            role: state.role,
            repository_identity: state.repository.clone(),
            effective: state.effective.clone(),
        })
    }

    async fn approval_scope(&self) -> Result<ToolApprovalScope> {
        Ok(self.0.lock().expect("state").scope)
    }

    async fn put_approval(&self, approval: &ToolApproval) -> Result<()> {
        let mut state = self.0.lock().expect("state");
        if approval.scope() != state.scope {
            return Err(Error::AgentTooling { reason: AgentToolingRejection::Denied });
        }
        state.approvals.push(approval.clone());
        Ok(())
    }

    async fn matching_approvals(
        &self,
        run_id: AgentRunId,
        repository_identity: &str,
        configuration_digest: &str,
    ) -> Result<Vec<GitVaneTool>> {
        let state = self.0.lock().expect("state");
        Ok(state
            .approvals
            .iter()
            .filter(|approval| {
                approval.scope() == state.scope
                    && approval.configuration_digest() == configuration_digest
                    && match state.scope {
                        ToolApprovalScope::Global => true,
                        ToolApprovalScope::PerRepository => {
                            approval.repository_identity() == Some(repository_identity)
                        }
                        ToolApprovalScope::PerRun => {
                            approval.run_id() == Some(run_id)
                                && approval.repository_identity() == Some(repository_identity)
                        }
                    }
            })
            .map(ToolApproval::tool)
            .collect())
    }
}

fn effective(permitted: &[&str]) -> EffectiveConfiguration {
    EffectiveConfiguration {
        schema_version: REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
        applied_scopes: Vec::new(),
        rules: Vec::new(),
        skills: Vec::new(),
        mcp_policy: McpPolicy {
            default_decision: McpDecision::Deny,
            entries: permitted
                .iter()
                .map(|tool| McpPolicyEntry {
                    server: HOST_TOOL_SERVER.to_owned(),
                    tool: (*tool).to_owned(),
                    decision: McpDecision::Allow,
                })
                .collect(),
        },
        mcp_servers: Vec::new(),
    }
}

fn fixture(permitted: &[&str], scope: ToolApprovalScope) -> (FakeSource, RunTooling<FakeSource>) {
    let source = FakeSource(Arc::new(Mutex::new(FakeState {
        run_id: AgentRunId::from_bytes([RUN_SEED; 16]),
        fence: INITIAL_FENCE,
        role: AgentRole::Author,
        repository: REPOSITORY.to_owned(),
        effective: effective(permitted),
        scope,
        approvals: Vec::new(),
    })));
    let tooling = RunTooling::new(source.clone());
    (source, tooling)
}

fn run_id() -> AgentRunId {
    AgentRunId::from_bytes([RUN_SEED; 16])
}

fn status_call() -> ToolCallInput {
    ToolCallInput::RepositoryStatus(RepositoryStatusRequest {})
}

fn diff_call() -> ToolCallInput {
    ToolCallInput::CommitDiff(CommitDiffRequest {
        path: ToolPath::new(DIFF_PATH.to_owned()).expect("path"),
    })
}

fn current_effective(source: &FakeSource) -> EffectiveConfiguration {
    source.0.lock().expect("state").effective.clone()
}

#[tokio::test]
async fn role_policy_and_user_choice_intersect_with_populated_fixture() {
    let (source, tooling) =
        fixture(&[STATUS_NAME, DIFF_NAME, PROPOSAL_NAME], ToolApprovalScope::PerRun);
    let preview = tooling.preview_run_tool_grant(run_id()).await.expect("preview");
    assert!(preview.role_template().tools().len() >= 3);
    assert_eq!(preview.policy_decisions().len(), preview.role_template().tools().len());
    let grant = tooling
        .approve_run_tool_grant(
            run_id(),
            &[GitVaneTool::RepositoryStatus, GitVaneTool::ConflictProposal],
        )
        .await
        .expect("grant");
    assert_eq!(grant.approved_tools(), &[GitVaneTool::RepositoryStatus]);
    assert_eq!(source.0.lock().expect("state").approvals.len(), 1);
    let decision = tooling
        .authorize_tool_call(
            &grant,
            RepositoryLeaseFence::new(INITIAL_FENCE).expect("fence"),
            &current_effective(&source),
            &status_call(),
            grant.expires_at_ms() - 1,
        )
        .await
        .expect("decision");
    assert_eq!(decision, ToolDecision::Allowed);
}

#[tokio::test]
async fn empty_intersection_remains_empty() {
    let (source, tooling) = fixture(&[DIFF_NAME], ToolApprovalScope::Global);
    let preview = tooling.preview_run_tool_grant(run_id()).await.expect("preview");
    assert!(preview.role_template().tools().len() >= 3);
    assert!(preview.policy_decisions().iter().any(|entry| entry.decision == ToolDecision::Allowed));
    let grant = tooling
        .approve_run_tool_grant(run_id(), &[GitVaneTool::RepositoryStatus])
        .await
        .expect("grant");
    assert!(grant.approved_tools().is_empty());
    let decision = tooling
        .authorize_tool_call(
            &grant,
            RepositoryLeaseFence::new(INITIAL_FENCE).expect("fence"),
            &current_effective(&source),
            &status_call(),
            grant.expires_at_ms() - 1,
        )
        .await
        .expect("decision");
    assert_eq!(decision, ToolDecision::Denied { source: ToolDecisionSource::RepositoryPolicy });
}

#[tokio::test]
async fn stale_fence_and_expired_grant_are_denied() {
    let (source, tooling) = fixture(&[STATUS_NAME], ToolApprovalScope::PerRun);
    let grant = tooling
        .approve_run_tool_grant(run_id(), &[GitVaneTool::RepositoryStatus])
        .await
        .expect("grant");
    source.0.lock().expect("state").fence = NEXT_FENCE;
    let decision = tooling
        .authorize_tool_call(
            &grant,
            RepositoryLeaseFence::new(INITIAL_FENCE).expect("fence"),
            &current_effective(&source),
            &status_call(),
            grant.expires_at_ms() - 1,
        )
        .await
        .expect("decision");
    assert_eq!(decision, ToolDecision::Denied { source: ToolDecisionSource::RunFence });
    source.0.lock().expect("state").fence = INITIAL_FENCE;
    let decision = tooling
        .authorize_tool_call(
            &grant,
            RepositoryLeaseFence::new(INITIAL_FENCE).expect("fence"),
            &current_effective(&source),
            &status_call(),
            grant.expires_at_ms(),
        )
        .await
        .expect("decision");
    assert_eq!(decision, ToolDecision::Denied { source: ToolDecisionSource::RunFence });
}

#[tokio::test]
async fn policy_change_and_revoked_approval_deny() {
    let (source, tooling) = fixture(&[STATUS_NAME], ToolApprovalScope::PerRun);
    let grant = tooling
        .approve_run_tool_grant(run_id(), &[GitVaneTool::RepositoryStatus])
        .await
        .expect("grant");
    source.0.lock().expect("state").effective = effective(&[DIFF_NAME]);
    let decision = tooling
        .authorize_tool_call(
            &grant,
            RepositoryLeaseFence::new(INITIAL_FENCE).expect("fence"),
            &current_effective(&source),
            &status_call(),
            grant.expires_at_ms() - 1,
        )
        .await
        .expect("decision");
    assert_eq!(decision, ToolDecision::Denied { source: ToolDecisionSource::RunFence });
    let mut state = source.0.lock().expect("state");
    state.effective = effective(&[STATUS_NAME]);
    assert_eq!(state.approvals.len(), 1);
    state.approvals.clear();
    drop(state);
    let decision = tooling
        .authorize_tool_call(
            &grant,
            RepositoryLeaseFence::new(INITIAL_FENCE).expect("fence"),
            &current_effective(&source),
            &status_call(),
            grant.expires_at_ms() - 1,
        )
        .await
        .expect("decision");
    assert_eq!(decision, ToolDecision::Denied { source: ToolDecisionSource::UserApproval });
}

#[tokio::test]
async fn global_approval_does_not_expand_the_run_catalog() {
    let (source, tooling) = fixture(&[STATUS_NAME, DIFF_NAME], ToolApprovalScope::Global);
    let first = tooling
        .approve_run_tool_grant(run_id(), &[GitVaneTool::CommitDiff])
        .await
        .expect("first grant");
    assert_eq!(first.approved_tools(), &[GitVaneTool::CommitDiff]);
    let second = tooling
        .approve_run_tool_grant(run_id(), &[GitVaneTool::RepositoryStatus])
        .await
        .expect("second grant");
    assert_eq!(second.approved_tools(), &[GitVaneTool::RepositoryStatus]);
    assert_eq!(source.0.lock().expect("state").approvals.len(), 2);
    let decision = tooling
        .authorize_tool_call(
            &second,
            RepositoryLeaseFence::new(INITIAL_FENCE).expect("fence"),
            &current_effective(&source),
            &status_call(),
            second.expires_at_ms() - 1,
        )
        .await
        .expect("decision");
    assert_eq!(decision, ToolDecision::Allowed);
    let decision = tooling
        .authorize_tool_call(
            &second,
            RepositoryLeaseFence::new(INITIAL_FENCE).expect("fence"),
            &current_effective(&source),
            &diff_call(),
            second.expires_at_ms() - 1,
        )
        .await
        .expect("decision");
    assert_eq!(decision, ToolDecision::Denied { source: ToolDecisionSource::UserApproval });
    let decision = tooling
        .authorize_tool_call(
            &first,
            RepositoryLeaseFence::new(INITIAL_FENCE).expect("fence"),
            &current_effective(&source),
            &status_call(),
            first.expires_at_ms() - 1,
        )
        .await
        .expect("decision");
    assert_eq!(decision, ToolDecision::Denied { source: ToolDecisionSource::RunFence });
}

#[tokio::test]
async fn repository_approval_is_bound_to_the_admitted_identity() {
    let (source, tooling) = fixture(&[STATUS_NAME], ToolApprovalScope::PerRepository);
    let grant = tooling
        .approve_run_tool_grant(run_id(), &[GitVaneTool::RepositoryStatus])
        .await
        .expect("grant");
    source.0.lock().expect("state").repository = NEXT_REPOSITORY.to_owned();
    let decision = tooling
        .authorize_tool_call(
            &grant,
            RepositoryLeaseFence::new(INITIAL_FENCE).expect("fence"),
            &current_effective(&source),
            &status_call(),
            grant.expires_at_ms() - 1,
        )
        .await
        .expect("decision");
    assert_eq!(decision, ToolDecision::Denied { source: ToolDecisionSource::RunFence });
}

#[tokio::test]
async fn role_change_invalidates_grant_for_a_shared_tool() {
    let (source, tooling) = fixture(&[STATUS_NAME], ToolApprovalScope::Global);
    let grant = tooling
        .approve_run_tool_grant(run_id(), &[GitVaneTool::RepositoryStatus])
        .await
        .expect("grant");
    source.0.lock().expect("state").role = AgentRole::Reviewer;
    let decision = tooling
        .authorize_tool_call(
            &grant,
            RepositoryLeaseFence::new(INITIAL_FENCE).expect("fence"),
            &current_effective(&source),
            &status_call(),
            grant.expires_at_ms() - 1,
        )
        .await
        .expect("decision");
    assert_eq!(decision, ToolDecision::Denied { source: ToolDecisionSource::RunFence });
}
