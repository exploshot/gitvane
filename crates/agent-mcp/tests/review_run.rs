use agent_mcp::WorkspaceToolReadSource;
use agent_mcp::broker::{MAX_TOOL_DEADLINE, ToolBroker, dispatch_tool_call};
use agents::{LeaseService, RunTransition, SystemLeaseClock, apply_run_transition};
use git2::{Oid, Repository, Signature};
use serde_json::json;
use shared_errors::Result;
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState,
    WorktreeDisposition, WorktreeId,
};
use shared_types::agent_tooling::{GitVaneTool, ToolCallInput, ToolResult};
use shared_types::repository_configuration::{
    EffectiveConfiguration, McpDecision, McpPolicy, McpPolicyEntry,
    REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use store::SqlStore;
use workspace_runtime::agent_author::{REVIEW_TARGET_PREFIX, prepare_reviewer_worktree};
use workspace_runtime::agent_tooling::{
    HOST_TOOL_SERVER, RunTooling, ToolConfigurationSource, WorkspaceToolingSource,
};
use workspace_runtime::code_index::CodeIndexService;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::repository_leases::RepositoryLocalLeasePermit;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryAdmission, RepositoryScope, repository_identity_from_directory,
};

const RUN_SEED: u8 = 31;
const WORKTREE_SEED: u8 = 32;
const CREATED_AT_MS: i64 = 1;
const OWNER: &str = "review-run-owner";
const CHANGED_FILE: &str = "file.txt";
const BASE_TEXT: &str = "first\nbefore\n";
const HEAD_TEXT: &str = "first\nafter\n";
const FILE_MODE: i32 = 0o100644;

struct FixedPolicy(EffectiveConfiguration);

impl ToolConfigurationSource for FixedPolicy {
    fn resolve<'a>(
        &'a self,
        _admission: &'a RepositoryAdmission,
    ) -> Pin<Box<dyn Future<Output = Result<EffectiveConfiguration>> + Send + 'a>> {
        Box::pin(async { Ok(self.0.clone()) })
    }
}

fn policy(entries: &[(GitVaneTool, McpDecision)]) -> EffectiveConfiguration {
    EffectiveConfiguration {
        schema_version: REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
        applied_scopes: Vec::new(),
        rules: Vec::new(),
        skills: Vec::new(),
        mcp_policy: McpPolicy {
            default_decision: McpDecision::Deny,
            entries: entries
                .iter()
                .map(|(tool, decision)| McpPolicyEntry {
                    server: HOST_TOOL_SERVER.to_owned(),
                    tool: tool.wire_name().to_owned(),
                    decision: *decision,
                })
                .collect(),
        },
        mcp_servers: Vec::new(),
    }
}

fn run_id() -> AgentRunId {
    AgentRunId::from_bytes([RUN_SEED; 16])
}

fn commit(
    repository: &Repository,
    reference: Option<&str>,
    parent: Option<Oid>,
    text: &str,
) -> Oid {
    let signature = Signature::now("Fixture", "fixture@example.invalid").expect("signature");
    let mut builder = repository.treebuilder(None).expect("tree builder");
    let blob = repository.blob(text.as_bytes()).expect("blob");
    builder.insert(CHANGED_FILE, blob, FILE_MODE).expect("tree entry");
    let tree = repository.find_tree(builder.write().expect("tree")).expect("written tree");
    let parent = parent.map(|oid| repository.find_commit(oid).expect("parent"));
    let parents: Vec<_> = parent.iter().collect();
    repository
        .commit(reference, &signature, &signature, "fixture", &tree, &parents)
        .expect("commit")
}

struct ReviewRun {
    tooling: Arc<RunTooling<WorkspaceToolingSource>>,
    scope: Arc<RepositoryScope>,
    profile: PathBuf,
    _lease: RepositoryLocalLeasePermit,
    _store: Arc<SqlStore>,
    _scratch: tempfile::TempDir,
}

impl ReviewRun {
    async fn start(
        policy: EffectiveConfiguration,
        task_ref: impl FnOnce(Oid, Oid) -> String,
    ) -> Self {
        let scratch = tempfile::tempdir().expect("scratch");
        let root = scratch.path().canonicalize().expect("canonical scratch");
        let checkout = root.join("checkout");
        let path = checkout.to_str().expect("checkout path").to_owned();
        let repository = Repository::init(&checkout).expect("repository");
        let base = commit(&repository, Some("HEAD"), None, BASE_TEXT);
        let head = commit(&repository, None, Some(base), HEAD_TEXT);
        let task_ref = task_ref(base, head);
        let scope = Arc::new(RepositoryScope::default());
        scope
            .grant_repository_identity(
                repository_identity_from_directory(&checkout).expect("identity"),
                &checkout,
                GrantSource::UserDialog,
            )
            .expect("repository grant");
        let admission = Arc::new(scope.admit(&checkout).expect("admission"));
        let worktree = git_engine::create_agent_worktree(
            &path,
            run_id(),
            WorktreeId::from_bytes([WORKTREE_SEED; 16]),
        )
        .expect("run worktree");
        prepare_reviewer_worktree(&path, &worktree, &task_ref).expect("reviewer worktree");
        let lease = LeaseMutationAdmission::new(
            Arc::clone(&scope),
            Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock)).expect("lease service")),
        )
        .acquire_run_lease(
            Arc::clone(&admission),
            OWNER,
            &task_ref,
            &git_engine::agent_worktree_path(&path, run_id()).expect("run path"),
        )
        .expect("run lease");
        let store = Arc::new(store::open_app_sql_store(&root).expect("store"));
        let mut record = store::AgentRunRecord {
            run: AgentRun {
                run_id: run_id(),
                run_group_id: RunGroupId::new(run_id().to_hex()).expect("group"),
                repository_id: admission.common().to_str().expect("common").to_owned(),
                display_name: None,
                provider: None,
                ticket_ref: None,
                worktree_id: None,
                worktree_path: None,
                kind: RunKind::Reviewer,
                state: RunState::Queued,
                required_isolation: IsolationClass::MicroVm,
                actual_isolation: None,
                attempt: RunAttempt::new(0),
                revision: 0,
                disposition: WorktreeDisposition::None,
                failure: None,
                waiting_reset_at_ms: None,
                created_at_ms: CREATED_AT_MS,
                updated_at_ms: CREATED_AT_MS,
            },
            resume_session_id: None,
            source_worktree_path: Some(path),
            task_ref,
            input: None,
            worktree_admin_identity: None,
            lease_id: None,
            lease_fence: None,
            owner_instance_id: None,
            ended_at_ms: None,
        };
        store.insert_agent_run(record.clone()).await.expect("queued run");
        let holder = lease.grant().record();
        for transition in [
            RunTransition::Prepare {
                lease_id: holder.holder().lease_id().to_hex(),
                fence: holder.fence(),
                owner_instance_id: holder.holder().owner().to_owned(),
            },
            RunTransition::WorktreeCreated(worktree),
            RunTransition::Started(IsolationClass::MicroVm),
        ] {
            let (next, step) =
                apply_run_transition(&record, &transition, CREATED_AT_MS).expect("transition");
            store
                .transition_agent_run(run_id(), record.run.revision, next.clone(), step)
                .await
                .expect("stored transition");
            record = next;
        }
        assert_eq!(record.run.state, RunState::Running);
        let tooling = Arc::new(RunTooling::new(WorkspaceToolingSource::new(
            Arc::clone(&scope),
            Arc::clone(&store),
            Arc::new(FixedPolicy(policy)),
        )));
        Self { tooling, scope, profile: root, _lease: lease, _store: store, _scratch: scratch }
    }

    fn broker(&self) -> ToolBroker<WorkspaceToolReadSource<WorkspaceToolingSource>> {
        let source = WorkspaceToolReadSource::new(
            Arc::clone(&self.tooling),
            Arc::clone(&self.scope),
            Arc::new(GitScheduler::new(Default::default()).expect("scheduler")),
            Arc::new(CodeIndexService::new(self.profile.clone())),
        );
        ToolBroker::new(source, MAX_TOOL_DEADLINE).expect("broker")
    }
}

fn call(name: &str, arguments: serde_json::Value) -> ToolCallInput {
    serde_json::from_value(json!({"name": name, "arguments": arguments})).expect("tool call")
}

#[tokio::test]
async fn commit_diff_of_a_review_run_shows_the_reviewed_change() {
    let run =
        ReviewRun::start(policy(&[(GitVaneTool::CommitDiff, McpDecision::Allow)]), |base, head| {
            format!("{REVIEW_TARGET_PREFIX}{base}:{head}")
        })
        .await;
    let grant = run
        .tooling
        .approve_run_tool_grant(run_id(), &[GitVaneTool::CommitDiff])
        .await
        .expect("grant");
    let output = dispatch_tool_call(
        &run.broker(),
        &grant,
        call("commit_diff", json!({"path": CHANGED_FILE})),
    )
    .await
    .expect("commit diff");
    let ToolResult::CommitDiff { patch } = output.content() else {
        panic!("not a commit_diff result");
    };
    assert!(patch.as_str().contains("-before\n+after\n"), "{}", patch.as_str());
}
