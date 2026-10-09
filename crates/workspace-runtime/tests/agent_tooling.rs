use agents::guest_mcp::effective_configuration_digest;
use agents::{
    LeaseService, RepositoryLeaseFence, RepositoryLeasePermit, RunTransition, SystemLeaseClock,
    apply_run_transition,
};
use shared_errors::{AgentToolingRejection, Error, Result};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState,
    WorktreeDisposition, WorktreeId,
};
use shared_types::agent_tooling::{
    AgentRole, CommitDiffRequest, GitVaneTool, McpServerActivation, RepositoryStatusRequest,
    ToolApproval, ToolApprovalScope, ToolCallInput, ToolDecision, ToolDecisionSource, ToolPath,
};
use shared_types::repository_configuration::{
    EffectiveConfiguration, McpDecision, McpPolicy, McpPolicyEntry, McpServerDefinition,
    McpServerTransport, REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use workspace_runtime::agent_tooling::{
    AgentToolingService, HOST_TOOL_SERVER, RunTooling, ToolConfigurationSource, ToolingContext,
    ToolingSource, WorkspaceToolingSource,
};
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::repository_lease_admin::{
    break_run_repository_lease, inspect_live_repository_lease,
};
use workspace_runtime::repository_leases::RepositoryLocalLeasePermit;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryAdmission, RepositoryScope, repository_identity_from_directory,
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
const MAIN_DIRECTORY: &str = "a_main";
const LINKED_DIRECTORY: &str = "z_linked";
const WORKTREE_NAME: &str = "linked";
const GROUP_ID: &str = "tooling-test";
const TASK_REF: &str = "tooling-task";
const SERVER_EXECUTABLE: &str = "gitvane";
const WRONG_DEFINITION_DIGEST: &str =
    "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OWNER: &str = "tooling-owner";
const WORKTREE_SEED: u8 = 43;
const RUN_CREATED_AT_MS: i64 = 1;
const INITIAL_ATTEMPT: u64 = 0;
const INITIAL_REVISION: u64 = 0;
const LEASE_CAPACITY: usize = 1;

struct PathConfiguration {
    main: PathBuf,
    linked: PathBuf,
}

impl ToolConfigurationSource for PathConfiguration {
    fn resolve<'a>(
        &'a self,
        admission: &'a RepositoryAdmission,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<EffectiveConfiguration>> + Send + 'a>,
    > {
        Box::pin(async move {
            if admission.canonical() == self.main {
                Ok(effective(&[STATUS_NAME]))
            } else if admission.canonical() == self.linked {
                Ok(effective(&[DIFF_NAME]))
            } else {
                Err(Error::AgentTooling { reason: AgentToolingRejection::StaleGrant })
            }
        })
    }
}

struct WorkspaceFixture {
    run_lease: Option<RepositoryLocalLeasePermit>,
    scope: Arc<RepositoryScope>,
    store: Arc<store::SqlStore>,
    main: PathBuf,
    linked: PathBuf,
    run_checkout: Option<PathBuf>,
    _scratch: tempfile::TempDir,
}

async fn workspace_fixture_with_state(started: bool) -> WorkspaceFixture {
    let scratch = tempfile::tempdir().expect("temporary root");
    let root = scratch.path().canonicalize().expect("canonical temporary root");
    let main = root.join(MAIN_DIRECTORY);
    let linked = root.join(LINKED_DIRECTORY);
    let repository = git2::Repository::init(&main).expect("main repository");
    let signature = git2::Signature::now("Fixture", "fixture@example.invalid").expect("signature");
    let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("tree ID");
    let tree = repository.find_tree(tree_id).expect("tree");
    repository.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).expect("commit");
    repository.worktree(WORKTREE_NAME, &linked, None).expect("linked worktree");
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&main).expect("main identity"),
            &main,
            GrantSource::UserDialog,
        )
        .expect("main grant");
    let admission = Arc::new(scope.admit(&linked).expect("linked admission"));
    let common = admission.common().to_str().expect("common path").to_owned();
    let run_lease_path =
        git_engine::agent_worktree_path(main.to_str().expect("main path"), run_id())
            .expect("run worktree path");
    let run_identity = if started {
        Some(
            git_engine::create_agent_worktree(
                main.to_str().expect("main path"),
                run_id(),
                WorktreeId::from_bytes([WORKTREE_SEED; 16]),
            )
            .expect("run worktree"),
        )
    } else {
        None
    };
    let run_lease = if started {
        let leases = Arc::new(
            LeaseService::new(LEASE_CAPACITY, Arc::new(SystemLeaseClock::default()))
                .expect("lease service"),
        );
        Some(
            LeaseMutationAdmission::new(Arc::clone(&scope), leases)
                .acquire_run_lease(admission, OWNER, TASK_REF, &run_lease_path)
                .expect("run lease"),
        )
    } else {
        None
    };
    let store = Arc::new(store::open_app_sql_store(scratch.path()).expect("SQL store"));
    let queued = store::AgentRunRecord {
        run: AgentRun {
            run_id: run_id(),
            run_group_id: RunGroupId::new(GROUP_ID.to_owned()).expect("group ID"),
            repository_id: common.clone(),
            display_name: None,
            provider: None,
            ticket_ref: None,
            worktree_id: None,
            worktree_path: None,
            kind: RunKind::Author,
            state: RunState::Queued,
            required_isolation: IsolationClass::DirectProcess,
            actual_isolation: None,
            attempt: RunAttempt::new(INITIAL_ATTEMPT),
            revision: INITIAL_REVISION,
            disposition: WorktreeDisposition::None,
            failure: None,
            waiting_reset_at_ms: None,
            created_at_ms: RUN_CREATED_AT_MS,
            updated_at_ms: RUN_CREATED_AT_MS,
        },
        resume_session_id: None,
        source_worktree_path: Some(if started {
            main.to_str().expect("main path").to_owned()
        } else {
            linked.to_str().expect("linked path").to_owned()
        }),
        task_ref: TASK_REF.to_owned(),
        input: None,
        worktree_admin_identity: None,
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        ended_at_ms: None,
    };
    store.insert_agent_run(queued.clone()).await.expect("queued record");
    let run_checkout = run_identity.as_ref().map(|identity| identity.canonical_path.clone());
    let mut current = queued;
    if started {
        let lease = run_lease.as_ref().expect("run lease").grant().record();
        let transitions = [
            RunTransition::Prepare {
                lease_id: lease.holder().lease_id().to_hex(),
                fence: lease.fence(),
                owner_instance_id: lease.holder().owner().to_owned(),
            },
            RunTransition::WorktreeCreated(run_identity.expect("run worktree identity")),
            RunTransition::Started(IsolationClass::DirectProcess),
        ];
        for transition in transitions {
            let (next, step) =
                apply_run_transition(&current, &transition, RUN_CREATED_AT_MS).expect("transition");
            store
                .transition_agent_run(run_id(), current.run.revision, next.clone(), step)
                .await
                .expect("persist transition");
            current = next;
        }
        assert_eq!(current.run.state, RunState::Running);
        let digest = effective_configuration_digest(&effective(&[DIFF_NAME])).expect("tool digest");
        store::set_tool_approval_policy_digest(
            store.as_ref(),
            repository_identity_from_directory(scope.admit(&linked).expect("admission").common())
                .expect("repository identity")
                .as_str(),
            &digest,
        )
        .await
        .expect("activate tool policy");
    } else {
        assert_eq!(current.run.state, RunState::Queued);
    }
    WorkspaceFixture { run_lease, scope, store, main, linked, run_checkout, _scratch: scratch }
}

async fn workspace_fixture() -> WorkspaceFixture {
    workspace_fixture_with_state(true).await
}

fn workspace_source(fixture: &WorkspaceFixture) -> WorkspaceToolingSource {
    let configuration =
        PathConfiguration { main: fixture.main.clone(), linked: fixture.linked.clone() };
    WorkspaceToolingSource::new(
        Arc::clone(&fixture.scope),
        Arc::clone(&fixture.store),
        Arc::new(configuration),
    )
}

#[tokio::test]
async fn queued_run_accepts_digest_bound_approval_before_start() {
    let fixture = workspace_fixture_with_state(false).await;
    store::set_tool_approval_scope(fixture.store.as_ref(), ToolApprovalScope::PerRun)
        .await
        .expect("per run approval scope");
    let admission = fixture.scope.admit(&fixture.main).expect("repository admission");
    let repository_identity =
        repository_identity_from_directory(admission.common()).expect("repository identity");
    let definition_digest = effective(&[DIFF_NAME]).mcp_servers[0]
        .definition_digest(&fixture.linked)
        .expect("definition digest");
    store::set_server_activation(
        fixture.store.as_ref(),
        &McpServerActivation::new(
            repository_identity.as_str().to_owned(),
            HOST_TOOL_SERVER.to_owned(),
            definition_digest,
            true,
            RUN_CREATED_AT_MS,
        )
        .expect("activation"),
    )
    .await
    .expect("persist activation");
    let service = AgentToolingService::new(
        Arc::clone(&fixture.scope),
        Arc::clone(&fixture.store),
        workspace_source(&fixture),
    );
    let path = fixture.linked.to_str().expect("linked path");
    let preview = service.preview_run_tool_grant(path, run_id()).await.expect("queued preview");
    let grant = service
        .approve_run_tool_grant(path, run_id(), &[GitVaneTool::CommitDiff])
        .await
        .expect("queued approval");
    assert_eq!(grant.configuration_digest(), preview.configuration_digest());
    assert_eq!(grant.approved_tools(), &[GitVaneTool::CommitDiff]);
    let matching = store::matching_tool_approvals(
        fixture.store.as_ref(),
        run_id(),
        repository_identity.as_str(),
        preview.configuration_digest(),
    )
    .await
    .expect("queued approval lookup");
    assert_eq!(matching, vec![GitVaneTool::CommitDiff]);
    let other_run = store::matching_tool_approvals(
        fixture.store.as_ref(),
        AgentRunId::from_bytes([WORKTREE_SEED; 16]),
        repository_identity.as_str(),
        preview.configuration_digest(),
    )
    .await
    .expect("other run approval lookup");
    assert!(other_run.is_empty());
}

#[tokio::test]
async fn queued_approval_refuses_another_worktree_in_the_same_repository() {
    let fixture = workspace_fixture_with_state(false).await;
    let service = AgentToolingService::new(
        Arc::clone(&fixture.scope),
        Arc::clone(&fixture.store),
        workspace_source(&fixture),
    );
    let wrong_path = fixture.main.to_str().expect("main path");
    assert!(matches!(
        service.preview_run_tool_grant(wrong_path, run_id()).await,
        Err(Error::AgentTooling { reason: AgentToolingRejection::Denied })
    ));
}

#[tokio::test]
async fn running_preview_accepts_recorded_source_and_refuses_run_worktree_path() {
    let fixture = workspace_fixture().await;
    let service = AgentToolingService::new(
        Arc::clone(&fixture.scope),
        Arc::clone(&fixture.store),
        workspace_source(&fixture),
    );
    let source = fixture.main.to_str().expect("main path");
    let run_worktree =
        fixture.run_checkout.as_ref().expect("run checkout").to_str().expect("run checkout path");
    let preview = service.preview_run_tool_grant(source, run_id()).await.expect("source preview");
    assert!(preview.policy_decisions().len() >= 2);
    let status = service
        .get_tooling_configuration_status(source, Some(run_id()))
        .await
        .expect("source configuration");
    assert!(!status.servers.is_empty());
    assert!(matches!(
        service.preview_run_tool_grant(run_worktree, run_id()).await,
        Err(Error::AgentTooling { reason: AgentToolingRejection::Denied })
    ));
}

#[tokio::test]
async fn queued_approval_refuses_activation_with_another_definition_digest() {
    let fixture = workspace_fixture_with_state(false).await;
    let admission = fixture.scope.admit(&fixture.main).expect("repository admission");
    let identity =
        repository_identity_from_directory(admission.common()).expect("repository identity");
    let activation = McpServerActivation::new(
        identity.as_str().to_owned(),
        HOST_TOOL_SERVER.to_owned(),
        WRONG_DEFINITION_DIGEST.to_owned(),
        true,
        RUN_CREATED_AT_MS,
    )
    .expect("activation");
    store::set_server_activation(fixture.store.as_ref(), &activation)
        .await
        .expect("activation stored");
    let service = AgentToolingService::new(
        Arc::clone(&fixture.scope),
        Arc::clone(&fixture.store),
        workspace_source(&fixture),
    );
    let path = fixture.linked.to_str().expect("linked path");
    assert!(matches!(
        service.approve_run_tool_grant(path, run_id(), &[GitVaneTool::CommitDiff]).await,
        Err(Error::AgentTooling { reason: AgentToolingRejection::ServerActivationRejected })
    ));
}

struct LeaseBreakingSource {
    inner: WorkspaceToolingSource,
    scope: Arc<RepositoryScope>,
    admission: Arc<RepositoryAdmission>,
    lease_id: String,
}

impl ToolingSource for LeaseBreakingSource {
    async fn approval_context(
        &self,
        run_id: AgentRunId,
        repository_path: &std::path::Path,
    ) -> Result<ToolingContext> {
        self.inner.approval_context(run_id, repository_path).await
    }

    async fn context(&self, run_id: AgentRunId) -> Result<ToolingContext> {
        self.inner.context(run_id).await
    }

    async fn approval_scope(&self) -> Result<ToolApprovalScope> {
        self.inner.approval_scope().await
    }

    async fn put_approval(&self, repository_identity: &str, approval: &ToolApproval) -> Result<()> {
        self.inner.put_approval(repository_identity, approval).await
    }

    async fn matching_approvals(
        &self,
        run_id: AgentRunId,
        repository_identity: &str,
        configuration_digest: &str,
    ) -> Result<Vec<GitVaneTool>> {
        break_run_repository_lease(
            Arc::clone(&self.scope),
            Arc::clone(&self.admission),
            run_id,
            &self.lease_id,
        )?;
        self.inner.matching_approvals(run_id, repository_identity, configuration_digest).await
    }
}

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
    async fn approval_context(
        &self,
        run_id: AgentRunId,
        _repository_path: &std::path::Path,
    ) -> Result<ToolingContext> {
        self.context(run_id).await
    }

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
            worktree_path: std::path::PathBuf::from(state.repository.clone()),
            effective: state.effective.clone(),
        })
    }

    async fn approval_scope(&self) -> Result<ToolApprovalScope> {
        Ok(self.0.lock().expect("state").scope)
    }

    async fn put_approval(
        &self,
        _repository_identity: &str,
        approval: &ToolApproval,
    ) -> Result<()> {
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
        mcp_servers: vec![McpServerDefinition {
            id: HOST_TOOL_SERVER.to_owned(),
            transport: McpServerTransport::GuestStdio,
            executable: SERVER_EXECUTABLE.to_owned(),
            args: Vec::new(),
            env_refs: Vec::new(),
            workdir: None,
        }],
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
async fn launch_grant_registered_with_server_authority_allows_approved_call() {
    let (source, approval_tooling) = fixture(&[STATUS_NAME], ToolApprovalScope::PerRun);
    let grant = approval_tooling
        .approve_run_tool_grant(run_id(), &[GitVaneTool::RepositoryStatus])
        .await
        .expect("approval grant");
    let server_tooling = RunTooling::new(source.clone());
    let fence = RepositoryLeaseFence::new(grant.fence()).expect("fence");
    let before = server_tooling
        .authorize_tool_call(
            &grant,
            fence,
            &current_effective(&source),
            &status_call(),
            grant.expires_at_ms() - 1,
        )
        .await
        .expect("unregistered decision");
    assert_eq!(before, ToolDecision::Denied { source: ToolDecisionSource::RunFence });
    server_tooling
        .register_launch_grant(
            grant.clone(),
            AgentRole::Author,
            REPOSITORY.to_owned(),
            current_effective(&source),
        )
        .await
        .expect("register launch grant");
    let after = server_tooling
        .authorize_tool_call(
            &grant,
            fence,
            &current_effective(&source),
            &status_call(),
            grant.expires_at_ms() - 1,
        )
        .await
        .expect("registered decision");
    assert_eq!(after, ToolDecision::Allowed);
    source.0.lock().expect("state").effective = effective(&[STATUS_NAME, DIFF_NAME]);
    let widened = server_tooling
        .authorize_tool_call(
            &grant,
            fence,
            &effective(&[STATUS_NAME]),
            &diff_call(),
            grant.expires_at_ms() - 1,
        )
        .await
        .expect("changed policy decision");
    assert_eq!(widened, ToolDecision::Denied { source: ToolDecisionSource::RunFence });
}

#[tokio::test]
async fn empty_tool_grant_registers_for_bus_without_authorizing_git_tools() {
    let (_, tooling) = fixture(&[STATUS_NAME], ToolApprovalScope::PerRun);
    let effective = effective(&[STATUS_NAME]);
    let digest = effective_configuration_digest(&effective).expect("configuration digest");
    let grant = shared_types::agent_tooling::RunToolGrant::new(
        run_id(),
        INITIAL_FENCE,
        digest,
        Vec::new(),
        i64::MAX,
    )
    .expect("empty grant");
    tooling
        .register_launch_grant(
            grant.clone(),
            AgentRole::Author,
            REPOSITORY.to_owned(),
            effective.clone(),
        )
        .await
        .expect("register inbox grant");
    let fence = RepositoryLeaseFence::new(INITIAL_FENCE).expect("fence");
    let decision = tooling
        .authorize_tool_call(&grant, fence, &effective, &status_call(), grant.expires_at_ms() - 1)
        .await
        .expect("tool decision");
    assert_eq!(decision, ToolDecision::Denied { source: ToolDecisionSource::UserApproval });
}

#[tokio::test]
async fn launch_grant_uses_source_policy_when_run_worktree_policy_differs() {
    let fixture = workspace_fixture().await;
    let admission = Arc::new(fixture.scope.admit(&fixture.main).expect("repository admission"));
    assert!(
        inspect_live_repository_lease(Arc::clone(&fixture.scope), admission)
            .expect("root lease inspection")
            .is_none()
    );
    let source = workspace_source(&fixture);
    let approval_tooling = RunTooling::new(source);
    let preview = approval_tooling.preview_run_tool_grant(run_id()).await.expect("run preview");
    assert!(preview.policy_decisions().iter().any(|decision| {
        decision.tool == GitVaneTool::RepositoryStatus && decision.decision == ToolDecision::Allowed
    }));
    let grant = approval_tooling
        .approve_run_tool_grant(run_id(), &[GitVaneTool::RepositoryStatus])
        .await
        .expect("source approval");
    let source_effective = effective(&[STATUS_NAME]);
    let run_effective = effective(&[DIFF_NAME]);
    assert_ne!(
        effective_configuration_digest(&source_effective).expect("source digest"),
        effective_configuration_digest(&run_effective).expect("run digest")
    );
    let server_tooling = RunTooling::new(workspace_source(&fixture));
    let admission = fixture.scope.admit(&fixture.main).expect("repository admission");
    let repository_identity =
        repository_identity_from_directory(admission.common()).expect("repository identity");
    server_tooling
        .register_launch_grant(
            grant.clone(),
            AgentRole::Author,
            repository_identity.as_str().to_owned(),
            source_effective.clone(),
        )
        .await
        .expect("launch grant");
    let fence = RepositoryLeaseFence::new(grant.fence()).expect("fence");
    let allowed = server_tooling
        .authorize_tool_call(
            &grant,
            fence,
            &source_effective,
            &status_call(),
            grant.expires_at_ms() - 1,
        )
        .await
        .expect("granted decision");
    assert_eq!(allowed, ToolDecision::Allowed);
    let denied = server_tooling
        .authorize_tool_call(
            &grant,
            fence,
            &source_effective,
            &diff_call(),
            grant.expires_at_ms() - 1,
        )
        .await
        .expect("ungranted decision");
    assert_eq!(denied, ToolDecision::Denied { source: ToolDecisionSource::RepositoryPolicy });
}

#[tokio::test]
async fn broken_live_lease_refuses_running_record_grants_and_calls() {
    let fixture = workspace_fixture().await;
    let source = workspace_source(&fixture);
    let tooling = RunTooling::new(source);
    let grant = tooling
        .approve_run_tool_grant(run_id(), &[GitVaneTool::RepositoryStatus])
        .await
        .expect("grant before break");
    assert_eq!(
        fixture.store.get_agent_run(run_id()).await.expect("record").run.state,
        RunState::Running
    );
    let admission = Arc::new(fixture.scope.admit(&fixture.main).expect("admission"));
    let lease_id = fixture
        .run_lease
        .as_ref()
        .expect("run lease")
        .grant()
        .record()
        .holder()
        .lease_id()
        .to_hex();
    break_run_repository_lease(Arc::clone(&fixture.scope), admission, run_id(), &lease_id)
        .expect("break lease");
    assert!(matches!(
        tooling.preview_run_tool_grant(run_id()).await,
        Err(Error::AgentTooling { reason: AgentToolingRejection::StaleGrant })
    ));
    assert!(matches!(
        tooling.approve_run_tool_grant(run_id(), &[GitVaneTool::RepositoryStatus]).await,
        Err(Error::AgentTooling { reason: AgentToolingRejection::StaleGrant })
    ));
    let fence = RepositoryLeaseFence::new(grant.fence()).expect("fence");
    assert!(matches!(
        tooling
            .authorize_tool_call(
                &grant,
                fence,
                &effective(&[STATUS_NAME]),
                &status_call(),
                grant.expires_at_ms() - 1,
            )
            .await,
        Err(Error::AgentTooling { reason: AgentToolingRejection::StaleGrant })
    ));
}

#[tokio::test]
async fn lease_broken_during_approval_lookup_refuses_tool_call() {
    let fixture = workspace_fixture().await;
    let source = LeaseBreakingSource {
        inner: workspace_source(&fixture),
        scope: Arc::clone(&fixture.scope),
        admission: Arc::new(fixture.scope.admit(&fixture.main).expect("admission")),
        lease_id: fixture
            .run_lease
            .as_ref()
            .expect("run lease")
            .grant()
            .record()
            .holder()
            .lease_id()
            .to_hex(),
    };
    let tooling = RunTooling::new(source);
    let grant = tooling
        .approve_run_tool_grant(run_id(), &[GitVaneTool::RepositoryStatus])
        .await
        .expect("grant before break");
    assert_eq!(grant.approved_tools(), &[GitVaneTool::RepositoryStatus]);
    let fence = RepositoryLeaseFence::new(grant.fence()).expect("fence");
    assert!(matches!(
        tooling
            .authorize_tool_call(
                &grant,
                fence,
                &effective(&[STATUS_NAME]),
                &status_call(),
                grant.expires_at_ms() - 1,
            )
            .await,
        Err(Error::AgentTooling { reason: AgentToolingRejection::StaleGrant })
    ));
}

#[tokio::test]
async fn run_grant_uses_source_worktree_policy() {
    let fixture = workspace_fixture().await;
    let tooling = RunTooling::new(workspace_source(&fixture));
    let admitted = fixture
        .scope
        .admitted_worktree_for_common_directory(
            fixture.scope.admit(&fixture.linked).expect("admission").common(),
        )
        .expect("first admitted worktree");
    assert_eq!(admitted, fixture.main);
    let preview = tooling.preview_run_tool_grant(run_id()).await.expect("preview");
    assert!(preview.policy_decisions().len() >= 2);
    assert!(preview.policy_decisions().iter().any(|decision| {
        decision.tool == GitVaneTool::RepositoryStatus && decision.decision == ToolDecision::Allowed
    }));
    assert!(preview.policy_decisions().iter().any(|decision| {
        decision.tool == GitVaneTool::CommitDiff
            && decision.decision
                == ToolDecision::Denied { source: ToolDecisionSource::RepositoryPolicy }
    }));
    let rejected = tooling
        .approve_run_tool_grant(run_id(), &[GitVaneTool::CommitDiff, GitVaneTool::RepositoryStatus])
        .await;
    assert!(matches!(rejected, Err(Error::AgentTooling { reason: AgentToolingRejection::Denied })));
}

#[tokio::test]
async fn role_policy_and_user_choice_intersect_with_populated_fixture() {
    let (source, tooling) =
        fixture(&[STATUS_NAME, DIFF_NAME, PROPOSAL_NAME], ToolApprovalScope::PerRun);
    let preview = tooling.preview_run_tool_grant(run_id()).await.expect("preview");
    assert!(preview.role_template().tools().len() >= 3);
    assert_eq!(preview.policy_decisions().len(), preview.role_template().tools().len());
    let rejected = tooling
        .approve_run_tool_grant(
            run_id(),
            &[GitVaneTool::RepositoryStatus, GitVaneTool::ConflictProposal],
        )
        .await;
    assert!(matches!(rejected, Err(Error::AgentTooling { reason: AgentToolingRejection::Denied })));
    assert!(source.0.lock().expect("state").approvals.is_empty());
}

#[tokio::test]
async fn empty_intersection_remains_empty() {
    let (source, tooling) = fixture(&[DIFF_NAME], ToolApprovalScope::Global);
    let preview = tooling.preview_run_tool_grant(run_id()).await.expect("preview");
    assert!(preview.role_template().tools().len() >= 3);
    assert!(preview.policy_decisions().iter().any(|entry| entry.decision == ToolDecision::Allowed));
    let rejected = tooling.approve_run_tool_grant(run_id(), &[GitVaneTool::RepositoryStatus]).await;
    assert!(matches!(rejected, Err(Error::AgentTooling { reason: AgentToolingRejection::Denied })));
    assert!(source.0.lock().expect("state").approvals.is_empty());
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
    {
        let mut state = source.0.lock().expect("state");
        state.effective = effective(&[STATUS_NAME]);
        assert_eq!(state.approvals.len(), 1);
        state.approvals.clear();
    }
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
