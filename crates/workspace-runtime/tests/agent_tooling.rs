use agents::guest_mcp::{
    GuestMcpLaunch, GuestMcpRun, GuestMcpVm, effective_configuration_digest, prepare_guest_servers,
};
use agents::{
    LeaseService, RepositoryLeaseFence, RepositoryLeasePermit, RunTransition, SystemLeaseClock,
    apply_run_transition,
};
use git_fixtures::commit_blob_tree;
use shared_errors::{AgentToolingRejection, Error, Result};
use shared_types::RepositoryAgentChoice;
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState,
    WorktreeDisposition, WorktreeId,
};
use shared_types::agent_tooling::{
    AgentRole, GitVaneTool, McpServerActivation, RunToolGrant, ToolApproval, ToolApprovalScope,
    ToolDecision, ToolDecisionSource,
};
use shared_types::repository_configuration::{
    ConfigurationScope, EffectiveConfiguration, McpDecision, McpPolicy, McpPolicyEntry,
    McpServerDefinition, McpServerTransport, REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
    RepositoryConfiguration,
};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use workspace_runtime::agent_runs::set_repository_choice;
use workspace_runtime::agent_tooling::{
    AgentToolingService, HOST_TOOL_SERVER, RunTooling, StoreToolConfiguration, TakeBack,
    ToolConfigurationSource, ToolingContext, ToolingSource, WorkspaceToolingSource,
};
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::repository_leases::RepositoryLocalLeasePermit;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryAdmission, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::tool_permissions::{
    ToolGroup, ToolPermission, host_grant, set_tool_permission, show_tool_permissions,
};

const RUN_SEED: u8 = 42;
const INITIAL_FENCE: u64 = 7;
const NEXT_FENCE: u64 = 8;
const REPOSITORY: &str = "directory:11:22";
const NEXT_REPOSITORY: &str = "directory:33:44";
const STATUS_NAME: &str = "repository_status";
const DIFF_NAME: &str = "commit_diff";
const PROPOSAL_NAME: &str = "commit_proposal";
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

struct BothTools;

impl ToolConfigurationSource for BothTools {
    fn resolve<'a>(
        &'a self,
        _admission: &'a RepositoryAdmission,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<EffectiveConfiguration>> + Send + 'a>,
    > {
        Box::pin(async { Ok(effective(&[STATUS_NAME, DIFF_NAME])) })
    }
}

struct WorkspaceFixture {
    run_lease: Option<RepositoryLocalLeasePermit>,
    scope: Arc<RepositoryScope>,
    store: Arc<store::SqlStore>,
    main: PathBuf,
    linked: PathBuf,
    _scratch: tempfile::TempDir,
}

async fn workspace_fixture_with_state(started: bool) -> WorkspaceFixture {
    let scratch = tempfile::tempdir().expect("temporary root");
    let root = scratch.path().canonicalize().expect("canonical temporary root");
    let main = root.join(MAIN_DIRECTORY);
    let linked = root.join(LINKED_DIRECTORY);
    let repository = git2::Repository::init(&main).expect("main repository");
    let signature = git_fixtures::signature("Fixture", "fixture@example.invalid");
    commit_blob_tree(&repository, Some("HEAD"), &[], &[], "fixture", &signature);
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
            LeaseService::new(LEASE_CAPACITY, Arc::new(SystemLeaseClock)).expect("lease service"),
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
            required_isolation: IsolationClass::MicroVm,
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
            RunTransition::Started(IsolationClass::MicroVm),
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
    WorkspaceFixture { run_lease, scope, store, main, linked, _scratch: scratch }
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

type WorkspaceService = AgentToolingService<WorkspaceToolingSource>;

fn both_tools_service(
    fixture: &WorkspaceFixture,
    scope: Arc<RepositoryScope>,
    store: Arc<store::SqlStore>,
) -> WorkspaceService {
    let source = WorkspaceToolingSource::new(
        Arc::clone(&fixture.scope),
        Arc::clone(&store),
        Arc::new(BothTools),
    );
    AgentToolingService::new(scope, store, source)
}

fn app_service(fixture: &WorkspaceFixture) -> WorkspaceService {
    both_tools_service(fixture, Arc::clone(&fixture.scope), Arc::clone(&fixture.store))
}

async fn activate_server(fixture: &WorkspaceFixture, active: bool, updated_at_ms: i64) {
    let admission = fixture.scope.admit(&fixture.main).expect("repository admission");
    let identity = repository_identity_from_directory(admission.common()).expect("identity");
    let digest = effective(&[STATUS_NAME, DIFF_NAME]).mcp_servers[0]
        .definition_digest(&fixture.main)
        .expect("definition digest");
    let activation = McpServerActivation::new(
        identity.as_str().to_owned(),
        HOST_TOOL_SERVER.to_owned(),
        digest,
        active,
        updated_at_ms,
    )
    .expect("activation");
    store::set_server_activation(fixture.store.as_ref(), &activation)
        .await
        .expect("persist activation");
}

async fn next_call(
    service: &WorkspaceService,
    grant: &RunToolGrant,
    tool: GitVaneTool,
) -> ToolDecision {
    service
        .tooling()
        .authorize_tool_name(
            grant,
            RepositoryLeaseFence::new(grant.fence()).expect("fence"),
            &effective(&[STATUS_NAME, DIFF_NAME]),
            tool,
            grant.expires_at_ms() - 1,
        )
        .await
        .expect("decision")
}

const BOTH_TOOLS: [GitVaneTool; 2] = [GitVaneTool::RepositoryStatus, GitVaneTool::CommitDiff];
const TAKEN_BACK: ToolDecision = ToolDecision::Denied { source: ToolDecisionSource::UserApproval };

#[tokio::test]
async fn taking_back_one_tool_from_another_process_refuses_the_next_call_and_leaves_the_other() {
    let fixture = workspace_fixture().await;
    let service = app_service(&fixture);
    let grant =
        service.tooling().approve_run_tool_grant(run_id(), &BOTH_TOOLS).await.expect("grant");
    for tool in BOTH_TOOLS {
        assert_eq!(next_call(&service, &grant, tool).await, ToolDecision::Allowed);
    }
    let peer = Arc::new(store::open_peer_sql_store(fixture._scratch.path()).expect("peer store"));
    let other = both_tools_service(&fixture, Arc::new(RepositoryScope::default()), peer);
    let saved = other.list_saved_tool_approvals().await.expect("saved approvals");
    assert_eq!(saved.len(), BOTH_TOOLS.len());
    let status = saved
        .iter()
        .find(|row| row.approval.tool() == GitVaneTool::RepositoryStatus)
        .expect("saved status approval");
    let taken = other
        .take_back_tool_approvals(TakeBack::One(status.id.clone()))
        .await
        .expect("status taken back");
    assert_eq!(taken, 1);
    assert_eq!(next_call(&service, &grant, GitVaneTool::RepositoryStatus).await, TAKEN_BACK);
    assert_eq!(next_call(&service, &grant, GitVaneTool::CommitDiff).await, ToolDecision::Allowed);
    assert!(matches!(
        other.take_back_tool_approvals(TakeBack::One(status.id.clone())).await,
        Err(Error::AgentTooling { reason: AgentToolingRejection::StaleGrant })
    ));
}

#[tokio::test]
async fn a_second_run_gets_no_grant_after_the_repository_permission_is_taken_back() {
    let fixture = workspace_fixture().await;
    let service = app_service(&fixture);
    service.set_tool_approval_scope(ToolApprovalScope::PerRepository).await.expect("scope");
    let grant =
        service.tooling().approve_run_tool_grant(run_id(), &BOTH_TOOLS).await.expect("grant");
    let saved = service.list_saved_tool_approvals().await.expect("saved approvals");
    assert_eq!(saved.len(), BOTH_TOOLS.len());
    assert!(saved.iter().all(|row| row.repository_path.is_some()));
    let identity = saved[0].approval.repository_identity().expect("identity").to_owned();
    let second_run = || {
        store::matching_tool_approvals(
            fixture.store.as_ref(),
            AgentRunId::from_bytes([WORKTREE_SEED; 16]),
            &identity,
            grant.configuration_digest(),
        )
    };
    assert_eq!(second_run().await.expect("second run before").len(), BOTH_TOOLS.len());
    let path = fixture.main.to_str().expect("main path").to_owned();
    let taken =
        service.take_back_tool_approvals(TakeBack::Repository(path)).await.expect("taken back");
    assert_eq!(taken, BOTH_TOOLS.len());
    assert!(second_run().await.expect("second run after").is_empty());
    assert_eq!(next_call(&service, &grant, GitVaneTool::CommitDiff).await, TAKEN_BACK);
}

#[tokio::test]
async fn taking_back_a_repository_leaves_another_repository_and_all_takes_both() {
    let fixture = workspace_fixture().await;
    let service = app_service(&fixture);
    service.set_tool_approval_scope(ToolApprovalScope::PerRepository).await.expect("scope");
    service.tooling().approve_run_tool_grant(run_id(), &BOTH_TOOLS).await.expect("grant");
    let other = ToolApproval::new(
        ToolApprovalScope::PerRepository,
        None,
        Some(REPOSITORY.to_owned()),
        WRONG_DEFINITION_DIGEST.to_owned(),
        GitVaneTool::CommitDiff,
    )
    .expect("other approval");
    let store = fixture.store.as_ref();
    store::set_tool_approval_policy_digest(store, REPOSITORY, WRONG_DEFINITION_DIGEST)
        .await
        .expect("other policy");
    store::put_tool_approval(store, REPOSITORY, &other).await.expect("other approval stored");
    let path = fixture.main.to_str().expect("main path").to_owned();
    service.take_back_tool_approvals(TakeBack::Repository(path)).await.expect("taken back");
    let left = service.list_saved_tool_approvals().await.expect("left approvals");
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].approval, other);
    assert_eq!(left[0].repository_path, None);
    service.tooling().approve_run_tool_grant(run_id(), &BOTH_TOOLS).await.expect("grant");
    let taken = service.take_back_tool_approvals(TakeBack::All).await.expect("all taken back");
    assert_eq!(taken, BOTH_TOOLS.len() + 1);
    assert!(service.list_saved_tool_approvals().await.expect("no approvals").is_empty());
}

#[tokio::test]
async fn taking_back_one_global_permission_ends_it_in_every_repository_that_saved_it() {
    let fixture = workspace_fixture().await;
    let service = app_service(&fixture);
    service.set_tool_approval_scope(ToolApprovalScope::Global).await.expect("scope");
    let grant =
        service.tooling().approve_run_tool_grant(run_id(), &BOTH_TOOLS).await.expect("grant");
    let store = fixture.store.as_ref();
    let digest = grant.configuration_digest();
    store::set_tool_approval_policy_digest(store, REPOSITORY, digest).await.expect("other policy");
    let same = ToolApproval::new(
        ToolApprovalScope::Global,
        None,
        None,
        digest.to_owned(),
        GitVaneTool::CommitDiff,
    )
    .expect("same permission");
    store::put_tool_approval(store, REPOSITORY, &same).await.expect("saved from the other one");
    let stored = store::list_tool_approvals(store).await.expect("stored rows");
    assert_eq!(stored.iter().filter(|(_, approval, _)| *approval == same).count(), 2);
    let elsewhere = || store::matching_tool_approvals(store, run_id(), REPOSITORY, digest);
    assert!(elsewhere().await.expect("before").contains(&GitVaneTool::CommitDiff));
    let mut saved = service.list_saved_tool_approvals().await.expect("saved approvals");
    saved.retain(|row| row.approval == same);
    assert_eq!(saved.len(), stored.iter().filter(|(_, approval, _)| *approval == same).count());
    assert!(saved.len() > 1);
    let known = saved.iter().find(|row| row.repository_path.is_some()).expect("known origin");
    assert_eq!(known.repository_path.as_deref(), fixture.main.to_str());
    let identity =
        repository_identity_from_directory(&fixture.main.join(".git")).expect("main identity");
    assert_eq!(known.origin_repository_identity, identity.as_str());
    let unknown = saved.iter().find(|row| row.repository_path.is_none()).expect("unknown origin");
    assert_eq!(unknown.origin_repository_identity, REPOSITORY);
    assert_ne!(known.id, unknown.id);
    let taken = service
        .take_back_tool_approvals(TakeBack::One(saved[0].id.clone()))
        .await
        .expect("taken back");
    assert_eq!(taken, 2);
    assert_eq!(next_call(&service, &grant, GitVaneTool::CommitDiff).await, TAKEN_BACK);
    assert_eq!(elsewhere().await.expect("after"), vec![GitVaneTool::RepositoryStatus]);
}

#[tokio::test]
async fn switching_the_server_off_refuses_the_next_call_of_a_running_agent() {
    let fixture = workspace_fixture().await;
    activate_server(&fixture, true, RUN_CREATED_AT_MS).await;
    let service = app_service(&fixture);
    let grant =
        service.tooling().approve_run_tool_grant(run_id(), &BOTH_TOOLS).await.expect("grant");
    assert_eq!(next_call(&service, &grant, GitVaneTool::CommitDiff).await, ToolDecision::Allowed);
    activate_server(&fixture, false, RUN_CREATED_AT_MS + 1).await;
    for tool in BOTH_TOOLS {
        assert_eq!(next_call(&service, &grant, tool).await, TAKEN_BACK);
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
            review_range: None,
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
        .authorize_tool_name(
            &grant,
            fence,
            &current_effective(&source),
            GitVaneTool::RepositoryStatus,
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
        .authorize_tool_name(
            &grant,
            fence,
            &current_effective(&source),
            GitVaneTool::RepositoryStatus,
            grant.expires_at_ms() - 1,
        )
        .await
        .expect("registered decision");
    assert_eq!(after, ToolDecision::Allowed);
    source.0.lock().expect("state").effective = effective(&[STATUS_NAME, DIFF_NAME]);
    let widened = server_tooling
        .authorize_tool_name(
            &grant,
            fence,
            &effective(&[STATUS_NAME]),
            GitVaneTool::CommitDiff,
            grant.expires_at_ms() - 1,
        )
        .await
        .expect("changed policy decision");
    assert_eq!(widened, ToolDecision::Denied { source: ToolDecisionSource::RunFence });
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
async fn stale_fence_and_expired_grant_are_denied() {
    let (source, tooling) = fixture(&[STATUS_NAME], ToolApprovalScope::PerRun);
    let grant = tooling
        .approve_run_tool_grant(run_id(), &[GitVaneTool::RepositoryStatus])
        .await
        .expect("grant");
    source.0.lock().expect("state").fence = NEXT_FENCE;
    let decision = tooling
        .authorize_tool_name(
            &grant,
            RepositoryLeaseFence::new(INITIAL_FENCE).expect("fence"),
            &current_effective(&source),
            GitVaneTool::RepositoryStatus,
            grant.expires_at_ms() - 1,
        )
        .await
        .expect("decision");
    assert_eq!(decision, ToolDecision::Denied { source: ToolDecisionSource::RunFence });
    source.0.lock().expect("state").fence = INITIAL_FENCE;
    let decision = tooling
        .authorize_tool_name(
            &grant,
            RepositoryLeaseFence::new(INITIAL_FENCE).expect("fence"),
            &current_effective(&source),
            GitVaneTool::RepositoryStatus,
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
        .authorize_tool_name(
            &grant,
            RepositoryLeaseFence::new(INITIAL_FENCE).expect("fence"),
            &current_effective(&source),
            GitVaneTool::RepositoryStatus,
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
        .authorize_tool_name(
            &grant,
            RepositoryLeaseFence::new(INITIAL_FENCE).expect("fence"),
            &current_effective(&source),
            GitVaneTool::RepositoryStatus,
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
        .authorize_tool_name(
            &second,
            RepositoryLeaseFence::new(INITIAL_FENCE).expect("fence"),
            &current_effective(&source),
            GitVaneTool::RepositoryStatus,
            second.expires_at_ms() - 1,
        )
        .await
        .expect("decision");
    assert_eq!(decision, ToolDecision::Allowed);
    let decision = tooling
        .authorize_tool_name(
            &second,
            RepositoryLeaseFence::new(INITIAL_FENCE).expect("fence"),
            &current_effective(&source),
            GitVaneTool::CommitDiff,
            second.expires_at_ms() - 1,
        )
        .await
        .expect("decision");
    assert_eq!(decision, ToolDecision::Denied { source: ToolDecisionSource::UserApproval });
    let decision = tooling
        .authorize_tool_name(
            &first,
            RepositoryLeaseFence::new(INITIAL_FENCE).expect("fence"),
            &current_effective(&source),
            GitVaneTool::RepositoryStatus,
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
        .authorize_tool_name(
            &grant,
            RepositoryLeaseFence::new(INITIAL_FENCE).expect("fence"),
            &current_effective(&source),
            GitVaneTool::RepositoryStatus,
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
        .authorize_tool_name(
            &grant,
            RepositoryLeaseFence::new(INITIAL_FENCE).expect("fence"),
            &current_effective(&source),
            GitVaneTool::RepositoryStatus,
            grant.expires_at_ms() - 1,
        )
        .await
        .expect("decision");
    assert_eq!(decision, ToolDecision::Denied { source: ToolDecisionSource::RunFence });
}

#[tokio::test]
async fn ended_live_lease_refuses_running_record_grants_and_calls() {
    let mut fixture = workspace_fixture().await;
    let tooling = RunTooling::new(workspace_source(&fixture));
    let grant = tooling
        .approve_run_tool_grant(run_id(), &[GitVaneTool::RepositoryStatus])
        .await
        .expect("grant before release");
    fixture.run_lease.take().expect("run lease").release().expect("release lease");
    assert_eq!(
        fixture.store.get_agent_run(run_id()).await.expect("record").run.state,
        RunState::Running
    );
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
            .authorize_tool_name(
                &grant,
                fence,
                &effective(&[STATUS_NAME]),
                GitVaneTool::RepositoryStatus,
                grant.expires_at_ms() - 1,
            )
            .await,
        Err(Error::AgentTooling { reason: AgentToolingRejection::StaleGrant })
    ));
}

const REPOSITORY_POLICY_DENIAL: ToolDecision =
    ToolDecision::Denied { source: ToolDecisionSource::RepositoryPolicy };
const ASKS_THE_USER: ToolDecision =
    ToolDecision::Denied { source: ToolDecisionSource::UserApproval };

fn common_directory(fixture: &WorkspaceFixture) -> PathBuf {
    fixture.scope.admit(&fixture.main).expect("repository admission").common().to_path_buf()
}

fn choose(fixture: &WorkspaceFixture, choice: RepositoryAgentChoice) {
    set_repository_choice(&fixture.store, &common_directory(fixture), choice)
        .expect("repository choice");
}

fn permit(fixture: &WorkspaceFixture, group: ToolGroup, permission: ToolPermission) {
    set_tool_permission(&fixture.store, &common_directory(fixture), group, permission)
        .expect("tool permission");
}

async fn stored_decision(fixture: &WorkspaceFixture, tool: GitVaneTool) -> ToolDecision {
    let tooling = RunTooling::new(WorkspaceToolingSource::new(
        Arc::clone(&fixture.scope),
        Arc::clone(&fixture.store),
        Arc::new(StoreToolConfiguration::new(Arc::clone(&fixture.store))),
    ));
    let grant = tooling.approve_run_tool_grant(run_id(), &[]).await.expect("run grant");
    let context = tooling.context(run_id()).await.expect("run context");
    tooling
        .authorize_tool_name(
            &grant,
            context.fence,
            &context.effective,
            tool,
            grant.expires_at_ms() - 1,
        )
        .await
        .expect("tool decision")
}

#[tokio::test]
async fn allowed_agents_read_without_a_stored_entry_and_ask_for_the_rest() {
    let fixture = workspace_fixture().await;
    choose(&fixture, RepositoryAgentChoice::InMicroVm);
    for tool in [GitVaneTool::RepositoryStatus, GitVaneTool::CommitDiff] {
        assert_eq!(stored_decision(&fixture, tool).await, ToolDecision::Allowed);
    }
    for tool in [GitVaneTool::CommitProposal, GitVaneTool::TeamDocumentEdge] {
        assert_eq!(stored_decision(&fixture, tool).await, ASKS_THE_USER);
    }
}

#[tokio::test]
async fn a_refused_group_is_refused_and_an_allowed_group_needs_no_answer() {
    let fixture = workspace_fixture().await;
    choose(&fixture, RepositoryAgentChoice::OnThisComputer);
    permit(&fixture, ToolGroup::Read, ToolPermission::NotAllowed);
    permit(&fixture, ToolGroup::Delivery, ToolPermission::Allowed);
    assert_eq!(
        stored_decision(&fixture, GitVaneTool::RepositoryStatus).await,
        REPOSITORY_POLICY_DENIAL
    );
    assert_eq!(stored_decision(&fixture, GitVaneTool::CommitProposal).await, ToolDecision::Allowed);
    assert_eq!(
        show_tool_permissions(&fixture.store, &common_directory(&fixture))
            .await
            .expect("permissions"),
        vec![
            (ToolGroup::Read, Some(ToolPermission::NotAllowed)),
            (ToolGroup::Worktree, Some(ToolPermission::AskMe)),
            (ToolGroup::Reviews, Some(ToolPermission::AskMe)),
            (ToolGroup::Tickets, Some(ToolPermission::AskMe)),
            (ToolGroup::Delivery, Some(ToolPermission::Allowed)),
        ]
    );
}

#[tokio::test]
async fn agents_without_permission_for_the_repository_get_no_tool() {
    let fixture = workspace_fixture().await;
    permit(&fixture, ToolGroup::Tickets, ToolPermission::AskMe);
    assert_eq!(
        stored_decision(&fixture, GitVaneTool::RepositoryStatus).await,
        REPOSITORY_POLICY_DENIAL
    );
    permit(&fixture, ToolGroup::Read, ToolPermission::Allowed);
    choose(&fixture, RepositoryAgentChoice::NotAllowed);
    for tool in [
        GitVaneTool::RepositoryStatus,
        GitVaneTool::CommitDiff,
        GitVaneTool::CommitProposal,
        GitVaneTool::TeamDocumentEdge,
    ] {
        assert_eq!(stored_decision(&fixture, tool).await, REPOSITORY_POLICY_DENIAL);
    }
}

#[tokio::test]
async fn an_explicit_entry_keeps_asking_and_survives_a_change_of_another_group() {
    let fixture = workspace_fixture().await;
    choose(&fixture, RepositoryAgentChoice::InMicroVm);
    let common = common_directory(&fixture);
    let identity = repository_identity_from_directory(&common).expect("repository identity");
    let entry = |server: &str| McpPolicyEntry {
        server: server.to_owned(),
        tool: STATUS_NAME.to_owned(),
        decision: McpDecision::Allow,
    };
    let entries = vec![entry(HOST_TOOL_SERVER), entry(SERVER_EXECUTABLE)];
    store::update_repository_configuration(&fixture.store, identity.as_str(), |_| {
        RepositoryConfiguration::new(
            ConfigurationScope::Repository,
            Vec::new(),
            Vec::new(),
            McpPolicy { default_decision: McpDecision::Deny, entries: entries.clone() },
        )
        .map_err(|reason| Error::RepositoryConfiguration { reason })
    })
    .expect("explicit entries");
    permit(&fixture, ToolGroup::Delivery, ToolPermission::NotAllowed);
    assert_eq!(stored_decision(&fixture, GitVaneTool::RepositoryStatus).await, ASKS_THE_USER);
    let layers = fixture
        .store
        .list_repository_configurations(identity.as_str())
        .await
        .expect("configuration layers");
    assert_eq!(layers.len(), 1);
    for kept in &entries {
        assert!(layers[0].mcp_policy().entries.contains(kept));
    }
}

const THIRD_PARTY_SERVER: &str = "third-party";
const GUEST_EXECUTABLE: &str = "gitvane-mcp-server";

struct AcceptingVm;

impl GuestMcpVm for AcceptingVm {
    fn launch(
        &self,
        _run_id: AgentRunId,
        _fence: RepositoryLeaseFence,
        _repository_root: &Path,
        _launch: &GuestMcpLaunch,
    ) -> Result<()> {
        Ok(())
    }

    fn revoke(
        &self,
        _run_id: AgentRunId,
        _fence: RepositoryLeaseFence,
        _repository_root: &Path,
        _server_id: &str,
    ) -> Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn an_allowed_tool_reaches_a_guest_server_only_with_a_stored_approval() {
    let fixture = workspace_fixture().await;
    choose(&fixture, RepositoryAgentChoice::InMicroVm);
    let identity = repository_identity_from_directory(&common_directory(&fixture))
        .expect("repository identity");
    let definition = McpServerDefinition {
        id: THIRD_PARTY_SERVER.to_owned(),
        transport: McpServerTransport::GuestStdio,
        executable: GUEST_EXECUTABLE.to_owned(),
        args: Vec::new(),
        env_refs: Vec::new(),
        workdir: None,
    };
    store::update_repository_configuration(&fixture.store, identity.as_str(), |_| {
        let entries = [STATUS_NAME, DIFF_NAME].map(|tool| McpPolicyEntry {
            server: THIRD_PARTY_SERVER.to_owned(),
            tool: tool.to_owned(),
            decision: McpDecision::Allow,
        });
        RepositoryConfiguration::new_with_servers(
            ConfigurationScope::Repository,
            Vec::new(),
            Vec::new(),
            McpPolicy { default_decision: McpDecision::Deny, entries: entries.to_vec() },
            vec![definition.clone()],
        )
        .map_err(|reason| Error::RepositoryConfiguration { reason })
    })
    .expect("third-party server");
    let source = WorkspaceToolingSource::new(
        Arc::clone(&fixture.scope),
        Arc::clone(&fixture.store),
        Arc::new(StoreToolConfiguration::new(Arc::clone(&fixture.store))),
    );
    let context = source.context(run_id()).await.expect("run context");
    let digest = effective_configuration_digest(&context.effective).expect("digest");
    store::set_tool_approval_policy_digest(&fixture.store, identity.as_str(), &digest)
        .await
        .expect("policy digest");
    store::set_tool_approval_scope(&fixture.store, ToolApprovalScope::PerRun)
        .await
        .expect("approval scope");
    let approval = ToolApproval::new(
        ToolApprovalScope::PerRun,
        Some(run_id()),
        Some(identity.as_str().to_owned()),
        digest.clone(),
        GitVaneTool::CommitDiff,
    )
    .expect("approval");
    store::put_tool_approval(&fixture.store, identity.as_str(), &approval)
        .await
        .expect("stored approval");
    let stored =
        store::matching_tool_approvals(&fixture.store, run_id(), identity.as_str(), &digest)
            .await
            .expect("matching approvals");
    let guest = RunToolGrant::new(run_id(), context.fence.get(), digest.clone(), stored, i64::MAX)
        .expect("guest grant");
    let host = host_grant(&guest, context.role, &context.effective).expect("host grant");
    assert_eq!(guest.approved_tools(), &[GitVaneTool::CommitDiff]);
    assert_eq!(host.approved_tools().len(), 2);
    for tool in [GitVaneTool::RepositoryStatus, GitVaneTool::CommitDiff] {
        assert!(host.approved_tools().contains(&tool));
    }
    let run = GuestMcpRun::new(
        run_id(),
        context.fence,
        identity.as_str().to_owned(),
        digest,
        fixture.main.clone(),
        Arc::new(AcceptingVm),
    )
    .expect("guest run");
    let activation = McpServerActivation::new(
        identity.as_str().to_owned(),
        THIRD_PARTY_SERVER.to_owned(),
        definition.definition_digest(&fixture.main).expect("definition digest"),
        true,
        RUN_CREATED_AT_MS,
    )
    .expect("activation");
    let prepared = prepare_guest_servers(&run, &context.effective, &[activation], &guest)
        .expect("guest servers");
    assert_eq!(prepared.servers().len(), 1);
    assert_eq!(prepared.servers()[0].approved_tools(), [GitVaneTool::CommitDiff]);
}
