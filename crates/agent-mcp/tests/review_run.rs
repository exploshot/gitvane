use agent_mcp::WorkspaceToolReadSource;
use agent_mcp::broker::{MAX_TOOL_DEADLINE, ToolBroker, dispatch_tool_call};
use agents::guest_mcp::effective_configuration_digest;
use agents::{
    LeaseService, RepositoryLeasePermit, RunTransition, SystemLeaseClock, apply_run_transition,
};
use git2::{Oid, Repository, Signature};
use serde_json::json;
use shared_errors::Result;
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState,
    WorktreeDisposition, WorktreeId,
};
use shared_types::agent_tooling::{
    GitVaneTool, RunToolGrant, ToolCallInput, ToolDecision, ToolDecisionSource, ToolResult,
};
use shared_types::automatic_review::{
    AUTOMATIC_REVIEW_TOOLS, AutomaticReviewSettings, AutomaticReviewState, AutomaticReviewTask,
    ReviewPass, ReviewTrigger, StoredAutomaticReview,
};
use shared_types::multiplan::ProviderPrIdentity;
use shared_types::repository_configuration::{
    EffectiveConfiguration, McpDecision, McpPolicy, McpPolicyEntry,
    REPOSITORY_CONFIGURATION_SCHEMA_VERSION,
};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use store::{ReviewBudget, ReviewRepository, SqlStore};
use workspace_runtime::agent_author::{REVIEW_TARGET_PREFIX, prepare_reviewer_worktree};
use workspace_runtime::agent_tooling::{
    HOST_TOOL_SERVER, RunTooling, ToolConfigurationSource, WorkspaceToolingSource,
};
use workspace_runtime::automatic_review::set_repository_review_settings;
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
    lease: RepositoryLocalLeasePermit,
    store: Arc<SqlStore>,
    common: PathBuf,
    base: Oid,
    head: Oid,
    _scratch: tempfile::TempDir,
}

impl ReviewRun {
    async fn start(
        policy: EffectiveConfiguration,
        task_ref: impl FnOnce(Oid, Oid) -> String,
    ) -> Self {
        Self::changing(HEAD_TEXT, policy, task_ref).await
    }

    async fn changing(
        head_text: &str,
        policy: EffectiveConfiguration,
        task_ref: impl FnOnce(Oid, Oid) -> String,
    ) -> Self {
        let scratch = tempfile::tempdir().expect("scratch");
        let root = scratch.path().canonicalize().expect("canonical scratch");
        let checkout = root.join("checkout");
        let path = checkout.to_str().expect("checkout path").to_owned();
        let repository = Repository::init(&checkout).expect("repository");
        let base = commit(&repository, Some("HEAD"), None, BASE_TEXT);
        let head = commit(&repository, None, Some(base), head_text);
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
        Self {
            tooling,
            scope,
            profile: root,
            lease,
            store,
            common: admission.common().to_path_buf(),
            base,
            head,
            _scratch: scratch,
        }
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

fn automatic_task(base: Oid, head: Oid) -> String {
    AutomaticReviewTask {
        pass: ReviewPass::Find,
        base_oid: base.to_string(),
        head_oid: head.to_string(),
    }
    .task_ref()
}

impl ReviewRun {
    async fn automatic(entries: &[(GitVaneTool, McpDecision)], named: AgentRunId) -> Self {
        let run = Self::start(policy(entries), automatic_task).await;
        run.prepare_requested(true);
        run.claim_for(named);
        run
    }

    fn prepare_requested(&self, prepare_requested: bool) {
        let settings =
            AutomaticReviewSettings { prepare_requested, ..AutomaticReviewSettings::off() };
        set_repository_review_settings(&self.store, &self.common, Some(settings))
            .expect("review settings");
    }

    fn claim_for(&self, run_id: AgentRunId) {
        let identity = repository_identity_from_directory(&self.common).expect("identity");
        let repository = ReviewRepository {
            directory: self.common.to_str().expect("common"),
            identity: &identity,
        };
        let review = StoredAutomaticReview {
            directory_identity: identity.as_str().to_owned(),
            pull_request: ProviderPrIdentity {
                provider_account_id: "account".to_owned(),
                repository_remote_id: "repository".to_owned(),
                remote_pull_request_id: "1".to_owned(),
            },
            number: 1,
            trigger: ReviewTrigger::ReviewRequested,
            base_oid: self.base.to_string(),
            head_oid: self.head.to_string(),
            reviewed_head: None,
            state: AutomaticReviewState::Running {
                pass: ReviewPass::Find,
                run_id,
                candidates: Vec::new(),
            },
            findings: Vec::new(),
            without_diff: Vec::new(),
            updated_at_ms: CREATED_AT_MS,
        };
        let budget = ReviewBudget { day: "2026-12-25", daily_limit: 1 };
        let started =
            store::start_automatic_review(&self.store, repository, budget, &review).expect("claim");
        assert!(started.record.is_some());
    }

    async fn register(&self, tools: &[GitVaneTool]) -> Result<RunToolGrant> {
        let context = self.tooling.context(run_id()).await?;
        let grant = RunToolGrant::new(
            run_id(),
            self.lease.grant().record().fence().get(),
            effective_configuration_digest(&context.effective)?,
            tools.to_vec(),
            i64::MAX,
        )?;
        self.tooling
            .register_launch_grant(
                grant.clone(),
                context.role,
                context.repository_identity,
                context.effective,
            )
            .await?;
        Ok(grant)
    }

    async fn decisions(&self, grant: &RunToolGrant) -> Vec<(GitVaneTool, ToolDecision)> {
        let mut decisions = Vec::new();
        for tool in GitVaneTool::ALL {
            let context = self.tooling.context(run_id()).await.expect("context");
            let decision = self
                .tooling
                .authorize_tool_name(grant, context.fence, &context.effective, tool, CREATED_AT_MS)
                .await
                .expect("decision");
            decisions.push((tool, decision));
        }
        decisions
    }

    async fn allowed(&self, grant: &RunToolGrant) -> Vec<GitVaneTool> {
        self.decisions(grant)
            .await
            .into_iter()
            .filter(|(_, decision)| *decision == ToolDecision::Allowed)
            .map(|(tool, _)| tool)
            .collect()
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

#[tokio::test]
async fn commit_diff_of_a_review_run_shows_every_line_it_may_pass_on() {
    let allowed = policy(&[(GitVaneTool::CommitDiff, McpDecision::Allow)]);
    let run =
        ReviewRun::changing("first\npassword=hunter2\nafter\r\nlast", allowed, |base, head| {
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
    let patch = patch.as_str();
    assert!(patch.contains("+after\\r\n+last\n\\ No newline at end of file\n"), "{patch}");
    assert!(patch.contains("-before\n"), "{patch}");
    assert!(!patch.contains("hunter2"), "{patch}");
}

#[tokio::test]
async fn an_automatic_review_may_use_its_five_tools_and_asks_nobody() {
    let run = ReviewRun::automatic(&[], run_id()).await;
    let grant = run.register(&AUTOMATIC_REVIEW_TOOLS).await.expect("grant");
    let decisions = run.decisions(&grant).await;
    let (allowed, refused): (Vec<_>, Vec<_>) =
        decisions.into_iter().partition(|(_, decision)| *decision == ToolDecision::Allowed);
    assert_eq!(allowed.len(), AUTOMATIC_REVIEW_TOOLS.len());
    assert!(allowed.iter().all(|(tool, _)| AUTOMATIC_REVIEW_TOOLS.contains(tool)));
    assert_eq!(refused.len(), GitVaneTool::ALL.len() - AUTOMATIC_REVIEW_TOOLS.len());
    assert!(!refused.is_empty());
    let asks = ToolDecision::Denied { source: ToolDecisionSource::UserApproval };
    assert!(refused.iter().all(|(_, decision)| *decision != asks), "{refused:?}");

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

#[tokio::test]
async fn a_run_that_the_stored_review_does_not_name_gets_no_tool() {
    let run = ReviewRun::automatic(&[], AgentRunId::from_bytes([RUN_SEED + 1; 16])).await;
    assert!(run.register(&AUTOMATIC_REVIEW_TOOLS).await.is_err());
    let grant = run.register(&[]).await.expect("empty grant");
    assert!(run.allowed(&grant).await.is_empty());
}

#[tokio::test]
async fn an_ordinary_review_run_gains_nothing_from_the_setting() {
    let run =
        ReviewRun::start(policy(&[]), |base, head| format!("{REVIEW_TARGET_PREFIX}{base}:{head}"))
            .await;
    run.prepare_requested(true);
    run.claim_for(run_id());
    assert!(run.register(&AUTOMATIC_REVIEW_TOOLS).await.is_err());
    let grant = run.register(&[]).await.expect("empty grant");
    assert!(run.allowed(&grant).await.is_empty());
}

#[tokio::test]
async fn switching_the_setting_off_ends_the_tools_of_a_running_review() {
    let run = ReviewRun::automatic(&[], run_id()).await;
    let grant = run.register(&AUTOMATIC_REVIEW_TOOLS).await.expect("grant");
    assert_eq!(run.allowed(&grant).await.len(), AUTOMATIC_REVIEW_TOOLS.len());
    run.prepare_requested(false);
    assert!(run.allowed(&grant).await.is_empty());
}

#[tokio::test]
async fn a_repository_that_denies_a_tool_denies_it_to_automatic_reviews() {
    let run = ReviewRun::automatic(&[(GitVaneTool::CodeGrep, McpDecision::Deny)], run_id()).await;
    assert!(run.register(&AUTOMATIC_REVIEW_TOOLS).await.is_err());
    let others: Vec<_> =
        AUTOMATIC_REVIEW_TOOLS.into_iter().filter(|tool| *tool != GitVaneTool::CodeGrep).collect();
    let grant = run.register(&others).await.expect("grant");
    let allowed = run.allowed(&grant).await;
    assert_eq!(allowed.len(), others.len());
    assert!(!allowed.contains(&GitVaneTool::CodeGrep));
}
