use crate::common;

use agents::{
    AgentRunFuture, AgentRunner, DirectProcessRunner, RepositoryLeaseFence, RunContext, RunHandle,
    RunnerLiveness, RunnerStopProof, RunnerStopReport,
};
use common::assert_failure;
use gitvane_cli::{
    commands::agent::{
        ModelCommand, OwnershipField, OwnershipFieldResult, OwnershipPage, RunCommand,
        model_with_store, run_with_services,
    },
    target::Local,
};
use serde_json::json;
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind,
};
use shared_types::agent_history::{AgentArtifactChunk, AgentRunDetail};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunInput, AgentRunPage, AgentRunReplay, AgentRunRequest,
    AgentRunStep, BoundedText, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState,
    RunStepKind, RunStepState, WorktreeDisposition, WorktreeId,
};
use shared_types::model_pool_history::ModelPoolObservability;
use shared_types::repository_insights::AgentRunUsage;
use shared_types::repository_insights::RepositoryAgentRunStatsOutcome;
use std::collections::HashSet;
use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use store::{BusFixture, StoredAgentRun, open_app_sql_store, open_peer_sql_store};
use workspace_runtime::agent_author::AuthorPublishOutcome;
use workspace_runtime::agent_history::AgentHistoryService;
use workspace_runtime::agent_run_launch::{LOCAL_TASK_PROFILE, RunLaunchConfig};
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunServices};
use workspace_runtime::jobs::GitScheduler;

const ORIGIN_DISPLAY_NAME: &str = "Ada Reviewer";
const ORIGIN_PROVIDER: &str = "OpenAI";
const ORIGIN_TICKET_REF: &str = "NGG-1729";
const RUN_MODEL: &str = "gpt-4.1-mini";
const UPDATED_MAX_TERMINAL_RUNS: u32 = 17;
const TASK_REF: &str = "cli-agent-run";
const TEST_PROGRAM: &str = "/bin/sh";
const TEST_PROGRAM_ARGUMENT: &str =
    "read -r task || :; trap 'exit 0' TERM; while :; do sleep 1; done";
const TEST_DEADLINE: Duration = Duration::from_secs(30);
const MAX_HUMAN_OUTPUT_BYTES: usize = 1024;
const ARTIFACT_BYTES: usize = 16 * 1024;
const ARTIFACT_CHUNK_BYTES: u32 = 8 * 1024;
const MAX_JSON_RESULT_BYTES: usize = 120 * 1024;
const OVERSIZED_JSON_INPUT_BYTES: usize = 1024 * 1024 + 1;
const FIRST_ACCOUNT_ID: &str = "00000000-0000-0000-0000-000000000095";
const SECOND_ACCOUNT_ID: &str = "00000000-0000-0000-0000-000000000096";
const TEST_ACCOUNT_TIMESTAMP: i64 = 1;
const INCREASED_CONCURRENCY: usize = 3;
const LATE_ARTIFACT_ID: &str = "ffffffffffffffffffffffffffffffff";
const PAGED_ARTIFACT_KIND: &str = "paged-artifact";
const PAGED_ARTIFACT_BYTES: &[u8] = b"paged artifact";
const TEXT_ARTIFACT_RUN_SEED: u8 = 90;
const TEXT_ARTIFACT_KIND: &str = "text-artifact";
const ANSI_ARTIFACT_LOG: &str = "\u{1b}[31mred\u{1b}[0m\n";
const ANSI_ARTIFACT_ESCAPED: &str = "\\u{1b}[31mred\\u{1b}[0m\\n";
const FOREIGN_RUN_SEED: u8 = 41;
const LIVE_OWNER_RUN_SEED: u8 = 43;
const QUEUED_CANCEL_RUN_SEED: u8 = 44;
const OVERSIZED_PAGE_ROWS: usize = store::AGENT_RUN_PAGE_LIMIT as usize;
const LONG_WORKTREE_PATH_BYTES: usize = 1800;
const OVERSIZED_RUN_TEMPLATE_SEED: u8 = 151;
const RECORDED_RUN_SEED: u8 = 49;
const AUTHOR_PUBLISH_RUN_SEED: u8 = 50;
const AUTHOR_PUBLISH_WORKTREE_SEED: u8 = 51;
const AUTHOR_PUBLISH_STEPS: [(RunState, RunStepKind); 4] = [
    (RunState::Preparing, RunStepKind::Admission),
    (RunState::Preparing, RunStepKind::WorktreeCreate),
    (RunState::Running, RunStepKind::RunnerStart),
    (RunState::Completed, RunStepKind::GuestExit),
];
const PRIVATE_RUNTIME_MODE: u32 = 0o700;

struct RunFixture {
    repository: common::Fixture,
    local: Local,
    store: Arc<store::SqlStore>,
    services: RunServices,
    root: PathBuf,
    runner: Arc<FakeRunner>,
}

struct FakeRunner {
    direct: DirectProcessRunner,
    starts: AtomicUsize,
    stops: AtomicUsize,
}

impl AgentRunner for FakeRunner {
    fn isolation(&self) -> IsolationClass {
        self.direct.isolation()
    }

    fn start(&self, context: RunContext) -> AgentRunFuture<RunHandle> {
        self.starts.fetch_add(1, Ordering::SeqCst);
        self.direct.start(context)
    }

    fn inspect(&self, handle: &RunHandle) -> AgentRunFuture<RunnerLiveness> {
        self.direct.inspect(handle)
    }

    fn stop(&self, handle: &RunHandle) -> AgentRunFuture<RunnerStopReport> {
        self.stops.fetch_add(1, Ordering::SeqCst);
        self.direct.stop(handle)
    }

    fn recover_lost(
        &self,
        run_id: AgentRunId,
        attempt: RunAttempt,
        fence: RepositoryLeaseFence,
    ) -> AgentRunFuture<Option<RunnerStopProof>> {
        self.direct.recover_lost(run_id, attempt, fence)
    }
}

async fn run_fixture() -> RunFixture {
    let repository = common::repository();
    let path = repository.path.clone();
    let local = Local::open(path.clone(), path.clone(), path, false, false, None).unwrap();
    let root = repository.temp.path().join("app-data");
    let store = Arc::new(open_app_sql_store(&root).unwrap());
    let leases = Arc::new(
        agents::LeaseService::new(DEFAULT_RUN_CAPACITY, Arc::new(agents::SystemLeaseClock))
            .unwrap(),
    );
    let runner = Arc::new(FakeRunner {
        direct: DirectProcessRunner::new(Arc::clone(&leases), Arc::clone(&store)),
        starts: AtomicUsize::new(0),
        stops: AtomicUsize::new(0),
    });
    let mut launch = RunLaunchConfig::default();
    launch.register_local_task_ref(TASK_REF.to_owned()).unwrap();
    launch
        .insert(
            LOCAL_TASK_PROFILE.to_owned(),
            PathBuf::from(TEST_PROGRAM),
            vec![OsString::from("-c"), OsString::from(TEST_PROGRAM_ARGUMENT)],
            vec![(OsString::from("PATH"), std::env::var_os("PATH").unwrap())],
        )
        .unwrap();
    let services = RunServices::new(
        local.scope(),
        Arc::clone(&store),
        GitScheduler::new(Default::default()).unwrap(),
        leases,
        DEFAULT_RUN_CAPACITY,
        launch,
    )
    .unwrap()
    .with_runner_for_test(runner.clone())
    .with_history_root(root.clone());
    services.reconcile().await.unwrap();
    RunFixture { repository, local, store, services, root, runner }
}

async fn run_command(fixture: &RunFixture, command: RunCommand) -> gitvane_cli::Output {
    run_with_services(command, &fixture.local, Arc::clone(&fixture.store), &fixture.services)
        .await
        .unwrap()
}

#[tokio::test]
async fn publish_command_creates_a_review_from_a_completed_author_run() {
    let fixture = run_fixture().await;
    let run_id = AgentRunId::from_bytes([AUTHOR_PUBLISH_RUN_SEED; 16]);
    let worktree_id = WorktreeId::from_bytes([AUTHOR_PUBLISH_WORKTREE_SEED; 16]);
    let repository_path = fixture.repository.path.to_str().expect("repository path");
    let identity =
        git_engine::create_agent_worktree(repository_path, run_id, worktree_id).expect("worktree");
    let worktree = git2::Repository::open(&identity.canonical_path).expect("worktree repository");
    std::fs::write(identity.canonical_path.join(common::TRACKED), "published\n")
        .expect("author change");
    let mut index = worktree.index().expect("index");
    index.add_path(std::path::Path::new(common::TRACKED)).expect("stage author change");
    index.write().expect("write author index");
    let tree = worktree.find_tree(index.write_tree().expect("tree id")).expect("tree");
    let parent = worktree.find_commit(fixture.repository.head).expect("parent");
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).expect("signature");
    let head = worktree
        .commit(Some("HEAD"), &signature, &signature, "author change", &tree, &[&parent])
        .expect("author commit");
    let mut record = store::AgentRunRecord {
        run: AgentRun {
            run_id,
            run_group_id: RunGroupId::new("publish-author".to_owned()).expect("group"),
            repository_id: identity.repository_id,
            display_name: None,
            provider: None,
            ticket_ref: None,
            worktree_id: None,
            worktree_path: None,
            kind: RunKind::Author,
            state: RunState::Queued,
            required_isolation: IsolationClass::MicroVm,
            actual_isolation: None,
            attempt: RunAttempt::new(0),
            revision: 0,
            disposition: WorktreeDisposition::None,
            failure: None,
            waiting_reset_at_ms: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        },
        source_worktree_path: None,
        task_ref: format!("author:{}:Review", fixture.repository.head),
        input: None,
        worktree_admin_identity: None,
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        resume_session_id: None,
        ended_at_ms: None,
    };
    fixture.store.insert_agent_run(record.clone()).await.expect("queued author record");
    for (state, kind) in AUTHOR_PUBLISH_STEPS {
        let mut next = record.clone();
        next.run.state = state;
        next.run.revision += 1;
        next.run.updated_at_ms += 1;
        match kind {
            RunStepKind::Admission => next.run.attempt = RunAttempt::new(1),
            RunStepKind::WorktreeCreate => {
                next.run.worktree_id = Some(worktree_id);
                next.run.worktree_path =
                    Some(identity.canonical_path.to_str().expect("worktree path").to_owned());
                next.worktree_admin_identity = Some(identity.admin_identity.clone());
                next.run.disposition = WorktreeDisposition::Active;
            }
            RunStepKind::RunnerStart => next.run.actual_isolation = Some(IsolationClass::MicroVm),
            RunStepKind::GuestExit => {
                next.run.disposition = WorktreeDisposition::CleanRemovable;
                next.ended_at_ms = Some(next.run.updated_at_ms);
            }
            _ => panic!("unexpected author publish step"),
        }
        let step = AgentRunStep {
            run_id,
            sequence: next.run.revision + 1,
            event_sequence: 0,
            attempt: next.run.attempt,
            revision: next.run.revision,
            run_state: state,
            kind,
            state: RunStepState::Succeeded,
            started_at_ms: next.run.updated_at_ms,
            finished_at_ms: Some(next.run.updated_at_ms),
            failure: None,
        };
        fixture
            .store
            .transition_agent_run(run_id, record.run.revision, next.clone(), step)
            .await
            .expect("author run transition");
        record = next;
    }
    assert_eq!(record.run.state, RunState::Completed);
    let output = run_command(&fixture, RunCommand::Publish { run_id: run_id.to_hex() }).await;
    assert_bounded(&output);
    let outcome: AuthorPublishOutcome = serde_json::from_value(output.result).expect("outcome");
    let AuthorPublishOutcome::Published { record } = outcome else {
        panic!("expected published review, got {outcome:?}");
    };
    assert_eq!(record.head_oid.as_str(), head.to_string());
    assert_eq!(record.id.as_str(), format!("local-{run_id}"));
    let projection = fixture
        .store
        .get_local_pull_request_projection(record.repository_identity.clone(), record.id.clone())
        .await
        .expect("projection")
        .expect("published projection");
    assert_eq!(projection.record, record);
    let stats = run_command(&fixture, RunCommand::Stats).await;
    assert!(stats.text.contains("1 runs\t1 finished\t1 completed"), "{}", stats.text);
    assert!(stats.text.contains("1 in a pull request\t0 merged"), "{}", stats.text);
}

fn assert_bounded(output: &gitvane_cli::Output) {
    assert!(output.text.len() <= MAX_HUMAN_OUTPUT_BYTES);
    assert!(serde_json::to_vec(&output.result).unwrap().len() <= MAX_JSON_RESULT_BYTES);
}

fn request_for(fixture: &RunFixture, run_id: AgentRunId) -> AgentRunRequest {
    AgentRunRequest::new(
        run_id,
        fixture.repository.path.to_str().unwrap().to_owned(),
        RunKind::LocalTask,
        TASK_REF.to_owned(),
        IsolationClass::DirectProcess,
        AgentRunInput::new(BoundedText::new("Run task".to_owned()).unwrap(), Vec::new()).unwrap(),
    )
    .unwrap()
}

#[tokio::test]
async fn oversized_run_list_returns_typed_pages_with_a_resumable_cursor() {
    let fixture = run_fixture().await;
    let seed = AgentRunId::from_bytes([OVERSIZED_RUN_TEMPLATE_SEED; 16]);
    fixture.services.admit_queued_for_test(request_for(&fixture, seed)).await.unwrap();
    let template = fixture.store.get_agent_run(seed).await.unwrap();
    for index in 0..OVERSIZED_PAGE_ROWS {
        let mut record = template.clone();
        let byte = u8::try_from(index + 1).unwrap();
        record.run.run_id = AgentRunId::from_bytes([byte; 16]);
        fixture.store.insert_agent_run(record).await.unwrap();
    }
    let runs = BusFixture::open(&fixture.root).unwrap();
    let mut stored: std::collections::HashMap<String, StoredAgentRun> =
        runs.runs().unwrap().into_iter().map(|run| (run.run_id.clone(), run)).collect();
    for index in 0..OVERSIZED_PAGE_ROWS {
        let byte = u8::try_from(index + 1).unwrap();
        let mut run = stored.remove(&AgentRunId::from_bytes([byte; 16]).to_hex()).unwrap();
        run.worktree_id = Some(WorktreeId::from_bytes([byte; 16]).to_hex());
        run.worktree_path = Some(format!("/{}{index}", "x".repeat(LONG_WORKTREE_PATH_BYTES)));
        run.worktree_admin_identity = Some(format!("admin-{index}"));
        runs.put_run(&run).unwrap();
    }
    let raw = fixture
        .services
        .list(
            fixture.repository.path.to_str().unwrap().to_owned(),
            None,
            store::AGENT_RUN_PAGE_LIMIT,
        )
        .await
        .unwrap();
    assert_eq!(raw.rows().len(), OVERSIZED_PAGE_ROWS);
    assert!(serde_json::to_vec(&raw).unwrap().len() > MAX_JSON_RESULT_BYTES);
    let expected = OVERSIZED_PAGE_ROWS + 1;
    let mut seen = HashSet::new();
    let mut cursor = None;
    let mut page_count = 0;
    loop {
        let output =
            run_command(&fixture, RunCommand::List { cursor, limit: store::AGENT_RUN_PAGE_LIMIT })
                .await;
        assert!(serde_json::to_vec(&output.result).unwrap().len() <= MAX_JSON_RESULT_BYTES);
        let text = output.text;
        let page: AgentRunPage = serde_json::from_value(output.result).unwrap();
        assert!(!page.rows().is_empty());
        if page_count == 0 {
            assert!(page.rows().len() < OVERSIZED_PAGE_ROWS);
        }
        for row in page.rows() {
            assert!(seen.insert(row.run_id));
        }
        page_count += 1;
        assert!(page_count <= expected);
        cursor = page.next_cursor().map(str::to_owned);
        match cursor.as_deref() {
            Some(next) => {
                let expected = format!("more: --cursor {next}");
                assert_eq!(text.lines().last(), Some(expected.as_str()));
            }
            None => assert!(!text.contains("more: --cursor ")),
        }
        if cursor.is_none() {
            break;
        }
    }
    assert!(page_count > 1);
    assert_eq!(seen.len(), expected);
}

#[tokio::test]
async fn headless_detail_reads_local_history_without_a_daemon() {
    let fixture = run_fixture().await;
    let run_id = AgentRunId::from_bytes([RECORDED_RUN_SEED; 16]);
    let run = fixture.services.admit_queued_for_test(request_for(&fixture, run_id)).await.unwrap();
    let history = AgentHistoryService::new(Arc::clone(&fixture.store), fixture.root.clone());
    let artifact = history
        .record_artifact(
            run_id,
            None,
            PAGED_ARTIFACT_KIND.to_owned(),
            PAGED_ARTIFACT_BYTES.to_vec(),
            run.created_at_ms,
        )
        .await
        .unwrap();
    let runtime_base = fixture.repository.temp.path().join("empty-runtime-base");
    std::fs::create_dir(&runtime_base).unwrap();
    std::fs::set_permissions(&runtime_base, std::fs::Permissions::from_mode(PRIVATE_RUNTIME_MODE))
        .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.repository.path)
        .arg("--json")
        .args(["agent", "run", "detail", &run_id.to_hex()])
        .env("GITVANE_DATA_DIR", &fixture.root)
        .env("GITVANE_DAEMON_RUNTIME_BASE", &runtime_base)
        .env_remove("GITVANE_DAEMON_RUNTIME_DIR")
        .output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["status"], "success");
    let detail: AgentRunDetail = serde_json::from_value(reply["result"].clone()).unwrap();
    assert_eq!(detail.run.run_id, run_id);
    assert_eq!(detail.artifacts.len(), 1);
    assert_eq!(detail.artifacts[0].id, artifact.id);
}

#[tokio::test]
async fn injected_runner_round_trips_origin_history_artifact_and_controls() {
    let fixture = run_fixture().await;
    let request = request_for(&fixture, AgentRunId::from_bytes([1; 16]))
        .with_origin(
            Some(ORIGIN_DISPLAY_NAME.to_owned()),
            Some(ORIGIN_PROVIDER.to_owned()),
            Some(ORIGIN_TICKET_REF.to_owned()),
        )
        .unwrap();
    let started = run_command(
        &fixture,
        RunCommand::Start {
            request: serde_json::to_string(&request).unwrap(),
            model: Some(RUN_MODEL.to_owned()),
            inject_credential: false,
        },
    )
    .await;
    assert_eq!(started.command, "agent.run.start");
    assert_bounded(&started);
    let run: AgentRun = serde_json::from_value(started.result).unwrap();
    assert_eq!(run.run_id, request.run_id);
    assert_eq!(run.display_name.as_deref(), Some(ORIGIN_DISPLAY_NAME));
    assert_eq!(run.provider.as_deref(), Some(ORIGIN_PROVIDER));
    assert_eq!(run.ticket_ref.as_deref(), Some(ORIGIN_TICKET_REF));
    let input = fixture.store.get_agent_run(run.run_id).await.unwrap().input.unwrap();
    assert_eq!(input.provider_model().unwrap().as_str(), RUN_MODEL);
    assert_eq!(run.state, RunState::Running);
    assert_eq!(fixture.runner.starts.load(Ordering::SeqCst), 1);

    let shown = run_command(&fixture, RunCommand::Show { run_id: run.run_id.to_hex() }).await;
    assert_eq!(serde_json::from_value::<AgentRun>(shown.result).unwrap(), run);
    let listed = run_command(&fixture, RunCommand::List { cursor: None, limit: 10 }).await;
    assert_bounded(&listed);
    let page: AgentRunPage = serde_json::from_value(listed.result).unwrap();
    assert_eq!(page.rows().len(), 1);
    assert_eq!(page.rows()[0].run_id, run.run_id);
    assert_eq!(page.rows()[0].display_name.as_deref(), Some(ORIGIN_DISPLAY_NAME));
    assert_eq!(page.rows()[0].provider.as_deref(), Some(ORIGIN_PROVIDER));
    assert_eq!(page.rows()[0].ticket_ref.as_deref(), Some(ORIGIN_TICKET_REF));
    let stats_output = run_command(&fixture, RunCommand::Stats).await;
    assert_eq!(stats_output.command, "agent.stats");
    let stats: RepositoryAgentRunStatsOutcome =
        serde_json::from_value(stats_output.result).unwrap();
    let RepositoryAgentRunStatsOutcome::Ready(stats) = stats else {
        panic!("expected repository agent run statistics");
    };
    let group_population = stats.by_agent_type.len();
    assert!(group_population >= 1);
    assert_eq!(stats.by_agent_type[0].kind, RunKind::LocalTask);
    assert_eq!(stats.by_agent_type[0].run_count, 1);
    assert_eq!(stats.by_agent_type[0].active_count, 1);
    assert_eq!(stats.by_agent_type[0].cost_micros_usd, None);
    assert_eq!(stats.by_agent_type[0].input_tokens, None);
    assert_eq!(stats.by_agent_type[0].measured_usage_count, 0);
    assert!(stats_output.text.contains("not reported input tokens"));
    fixture
        .store
        .record_agent_run_usage(
            run.run_id,
            AgentRunUsage {
                input_tokens: Some(12),
                output_tokens: Some(4),
                cached_input_tokens: Some(3),
                cache_creation_input_tokens: Some(2),
                cost_micros_usd: Some(125_000),
            },
        )
        .await
        .unwrap();
    let reported = run_command(&fixture, RunCommand::Stats).await;
    assert!(reported.text.contains("12 input tokens"));
    assert!(reported.text.contains("$0.125000 USD"));
    let reported: RepositoryAgentRunStatsOutcome = serde_json::from_value(reported.result).unwrap();
    let RepositoryAgentRunStatsOutcome::Ready(reported) = reported else {
        panic!("expected reported statistics");
    };
    let reported_population = reported.by_agent_type.len();
    assert!(reported_population >= 1);
    assert_eq!(reported.by_agent_type[0].cost_micros_usd, Some(125_000));
    assert_eq!(reported.by_agent_type[0].input_tokens, Some(12));
    assert_eq!(reported.by_agent_type[0].measured_usage_count, 1);
    assert_injected_run_access(&fixture, &run).await;
    assert_injected_run_artifact(&fixture, &run).await;
    assert_injected_run_controls(&fixture, &run).await;
}

async fn assert_injected_run_access(fixture: &RunFixture, run: &AgentRun) {
    let author = run_with_services(
        RunCommand::Author {
            run_id: Some(run.run_id.to_hex()),
            title: None,
            task: None,
            account: None,
        },
        &fixture.local,
        Arc::clone(&fixture.store),
        &fixture.services,
    )
    .await
    .unwrap_err();
    assert_eq!(author.code(), "agent_run_invalid_request");
    let session = run_with_services(
        RunCommand::Session { run_id: run.run_id.to_hex() },
        &fixture.local,
        Arc::clone(&fixture.store),
        &fixture.services,
    )
    .await
    .unwrap_err();
    assert_eq!(session.code(), "agent_run_isolation_unavailable");
    let owners = run_command(fixture, RunCommand::Owners { cursor: None }).await;
    assert_bounded(&owners);
    let owners: OwnershipPage = serde_json::from_value(owners.result).unwrap();
    let OwnershipPage::AvailablePage { rows, .. } = owners else {
        panic!("available repository reported unavailable worktree ownership");
    };
    assert!(!rows.is_empty());
    let owned = rows
        .iter()
        .find(|row| row.ownership.owner.as_ref().is_some_and(|owner| owner.run_id == run.run_id))
        .unwrap();
    let field = run_command(
        fixture,
        RunCommand::OwnerField {
            cursor: owned.path_cursor.clone(),
            field: OwnershipField::Path,
            offset: 0,
            revision: None,
        },
    )
    .await;
    let field: OwnershipFieldResult = serde_json::from_value(field.result).unwrap();
    assert!(matches!(field, OwnershipFieldResult::Available { chunk, next_offset: None, .. }
        if chunk == owned.ownership.worktree.path));
    let pool = model_with_store(
        ModelCommand::Pool { run_id: run.run_id.to_hex() },
        Arc::clone(&fixture.store),
        &fixture.root,
        Some(&fixture.local),
    )
    .await
    .unwrap();
    assert_bounded(&pool);
    let pool: ModelPoolObservability = serde_json::from_value(pool.result).unwrap();
    assert!(matches!(pool, ModelPoolObservability::Unavailable));
}

async fn assert_injected_run_artifact(fixture: &RunFixture, run: &AgentRun) {
    let history = AgentHistoryService::new(Arc::clone(&fixture.store), fixture.root.clone());
    let artifact = history
        .record_artifact(
            run.run_id,
            None,
            "cli-test".to_owned(),
            vec![b'x'; ARTIFACT_BYTES],
            run.created_at_ms,
        )
        .await
        .unwrap();
    let detail = run_command(
        fixture,
        RunCommand::Detail {
            run_id: run.run_id.to_hex(),
            after_step_sequence: None,
            after_artifact_id: None,
            limit: 10,
        },
    )
    .await;
    assert_bounded(&detail);
    let detail: AgentRunDetail = serde_json::from_value(detail.result).unwrap();
    assert_eq!(detail.run.run_id, run.run_id);
    assert!(detail.artifacts.iter().any(|row| row.id == artifact.id));

    let chunk = run_command(
        fixture,
        RunCommand::Artifact {
            run_id: run.run_id.to_hex(),
            artifact_id: artifact.id,
            offset: 0,
            max_bytes: ARTIFACT_CHUNK_BYTES,
        },
    )
    .await;
    assert!(serde_json::to_vec(&chunk.result).unwrap().len() <= MAX_JSON_RESULT_BYTES);
    assert!(chunk.text.len() <= ARTIFACT_CHUNK_BYTES as usize + MAX_HUMAN_OUTPUT_BYTES);
    let chunk: AgentArtifactChunk = serde_json::from_value(chunk.result).unwrap();
    assert_eq!(chunk.bytes.len(), ARTIFACT_CHUNK_BYTES as usize);
    assert!(!chunk.eof);

    let other = fixture
        .services
        .admit_queued_for_test(request_for(fixture, AgentRunId::from_bytes([2; 16])))
        .await
        .unwrap();
    let scoped = run_with_services(
        RunCommand::Artifact {
            run_id: other.run_id.to_hex(),
            artifact_id: chunk.artifact_id.clone(),
            offset: 0,
            max_bytes: ARTIFACT_CHUNK_BYTES,
        },
        &fixture.local,
        Arc::clone(&fixture.store),
        &fixture.services,
    )
    .await
    .unwrap_err();
    assert_eq!(scoped.code(), "agent_history_artifact_missing");
    let too_large = run_with_services(
        RunCommand::Artifact {
            run_id: run.run_id.to_hex(),
            artifact_id: chunk.artifact_id,
            offset: 0,
            max_bytes: ARTIFACT_CHUNK_BYTES + 1,
        },
        &fixture.local,
        Arc::clone(&fixture.store),
        &fixture.services,
    )
    .await
    .unwrap_err();
    assert_eq!(too_large.code(), "agent_history_invalid_request");
    fixture.services.cancel(other.run_id, other.revision).await.unwrap();
}

async fn assert_injected_run_controls(fixture: &RunFixture, run: &AgentRun) {
    let replay = run_command(fixture, RunCommand::Replay { since_sequence: 0 }).await;
    assert_bounded(&replay);
    let replay: AgentRunReplay = serde_json::from_value(replay.result).unwrap();
    assert!(!replay.events.is_empty());
    assert!(replay.events.iter().any(|event| event.run_id == run.run_id));

    let stale_revision = run_with_services(
        RunCommand::Cancel { run_id: run.run_id.to_hex(), revision: run.revision + 1 },
        &fixture.local,
        Arc::clone(&fixture.store),
        &fixture.services,
    )
    .await
    .unwrap_err();
    assert_eq!(stale_revision.code(), "agent_run_already_admitted");

    let paused = tokio::time::timeout(
        TEST_DEADLINE,
        run_command(
            fixture,
            RunCommand::Pause { run_id: run.run_id.to_hex(), revision: run.revision },
        ),
    )
    .await
    .unwrap();
    let paused: AgentRun = serde_json::from_value(paused.result).unwrap();
    assert_eq!(paused.state, RunState::Paused);
    fixture.services.read_validated_output(run.run_id).await.unwrap();
    let resumed = run_command(
        fixture,
        RunCommand::Resume { run_id: run.run_id.to_hex(), revision: paused.revision },
    )
    .await;
    let resumed: AgentRun = serde_json::from_value(resumed.result).unwrap();
    assert_eq!(resumed.state, RunState::Running);
    let cancelled = tokio::time::timeout(
        TEST_DEADLINE,
        run_command(
            fixture,
            RunCommand::Cancel { run_id: run.run_id.to_hex(), revision: resumed.revision },
        ),
    )
    .await
    .unwrap();
    let cancelled: AgentRun = serde_json::from_value(cancelled.result).unwrap();
    assert_eq!(cancelled.state, RunState::Cancelled);
    assert!(fixture.runner.starts.load(Ordering::SeqCst) >= 2);
    assert!(fixture.runner.stops.load(Ordering::SeqCst) >= 2);
}

#[tokio::test]
async fn run_scoped_commands_refuse_another_repository_before_read_or_control() {
    let fixture = run_fixture().await;
    let other = run_fixture().await;
    let run_id = AgentRunId::from_bytes([FOREIGN_RUN_SEED; 16]);
    let queued = other.services.admit_queued_for_test(request_for(&other, run_id)).await.unwrap();
    let record = other.store.get_agent_run(run_id).await.unwrap();
    fixture.store.insert_agent_run(record).await.unwrap();
    let commands = [
        RunCommand::Show { run_id: run_id.to_hex() },
        RunCommand::Detail {
            run_id: run_id.to_hex(),
            after_step_sequence: None,
            after_artifact_id: None,
            limit: 10,
        },
        RunCommand::Artifact {
            run_id: run_id.to_hex(),
            artifact_id: LATE_ARTIFACT_ID.to_owned(),
            offset: 0,
            max_bytes: ARTIFACT_CHUNK_BYTES,
        },
        RunCommand::Artifact {
            run_id: run_id.to_hex(),
            artifact_id: LATE_ARTIFACT_ID.to_owned(),
            offset: 0,
            max_bytes: ARTIFACT_CHUNK_BYTES + 1,
        },
        RunCommand::Author {
            run_id: Some(run_id.to_hex()),
            title: None,
            task: None,
            account: None,
        },
        RunCommand::Publish { run_id: run_id.to_hex() },
        RunCommand::Session { run_id: run_id.to_hex() },
        RunCommand::Cancel { run_id: run_id.to_hex(), revision: queued.revision },
        RunCommand::Pause { run_id: run_id.to_hex(), revision: queued.revision },
        RunCommand::Resume { run_id: run_id.to_hex(), revision: queued.revision },
    ];
    for command in commands {
        let error = run_with_services(
            command,
            &fixture.local,
            Arc::clone(&fixture.store),
            &fixture.services,
        )
        .await
        .unwrap_err();
        assert_eq!(error.code(), "repository_not_in_session");
    }
    let error = model_with_store(
        ModelCommand::Pool { run_id: run_id.to_hex() },
        Arc::clone(&fixture.store),
        &fixture.root,
        Some(&fixture.local),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code(), "repository_not_in_session");
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.repository.path)
        .arg("--json")
        .args(["agent", "model", "pool", &run_id.to_hex()])
        .env("GITVANE_DATA_DIR", &fixture.root)
        .output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_failure(&reply, "repository_not_in_session", "refused");
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.repository.path)
        .arg("--json")
        .args(["agent", "run", "cancel", &run_id.to_hex(), "--revision"])
        .arg(queued.revision.to_string())
        .env("GITVANE_DATA_DIR", &fixture.root)
        .output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_failure(&reply, "repository_not_in_session", "refused");
    assert_eq!(fixture.store.get_agent_run(run_id).await.unwrap().run, queued);
}

#[test]
fn model_retention_set_and_show_use_the_cli_envelope_without_a_repository() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("app-data");
    let settings = shared_types::agent_history::PoolHistoryRetentionSettings {
        max_terminal_runs: UPDATED_MAX_TERMINAL_RUNS,
        ..store::DEFAULT_POOL_HISTORY_RETENTION
    };
    let input = serde_json::to_string(&settings).unwrap();
    let set = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["--json", "agent", "model", "retention", "set", "--settings", &input])
        .current_dir(directory.path())
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &root)
        .output()
        .unwrap();
    assert!(set.status.success(), "{}", String::from_utf8_lossy(&set.stderr));
    let reply: serde_json::Value = serde_json::from_slice(&set.stdout).unwrap();
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["schemaVersion"], 1);
    assert_eq!(reply["command"], "agent.model.retention.set");
    assert_eq!(reply["result"]["settings"], json!(settings));
    assert_eq!(reply["result"]["sweep"]["status"], "completed");

    let show = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["--json", "agent", "model", "retention", "show"])
        .current_dir(directory.path())
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &root)
        .output()
        .unwrap();
    assert!(show.status.success(), "{}", String::from_utf8_lossy(&show.stderr));
    let reply: serde_json::Value = serde_json::from_slice(&show.stdout).unwrap();
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["command"], "agent.model.retention.show");
    assert_eq!(reply["result"]["settings"], json!(settings));

    let human = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["agent", "model", "retention", "show"])
        .current_dir(directory.path())
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &root)
        .output()
        .unwrap();
    assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
    let text = String::from_utf8(human.stdout).unwrap();
    let expected_max_terminal_runs = UPDATED_MAX_TERMINAL_RUNS.to_string();
    assert!(text.lines().any(|line| {
        let mut fields = line.split_whitespace();
        fields.next() == Some("maxTerminalRuns")
            && fields.next() == Some(expected_max_terminal_runs.as_str())
    }));
    assert!(text.contains("sweep\tcompleted"));

    let human_set = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["agent", "model", "retention", "set", "--settings", &input])
        .current_dir(directory.path())
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &root)
        .output()
        .unwrap();
    assert!(human_set.status.success(), "{}", String::from_utf8_lossy(&human_set.stderr));
    let text = String::from_utf8(human_set.stdout).unwrap();
    assert!(text.lines().any(|line| {
        let mut fields = line.split_whitespace();
        fields.next() == Some("maxTerminalRuns")
            && fields.next() == Some(expected_max_terminal_runs.as_str())
    }));
    assert!(text.contains("sweep\tcompleted"));
}

#[test]
fn model_retention_set_rejects_invalid_settings_without_changing_the_policy() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("app-data");
    let invalid = shared_types::agent_history::PoolHistoryRetentionSettings {
        max_terminal_runs: 0,
        ..store::DEFAULT_POOL_HISTORY_RETENTION
    };
    let input = serde_json::to_string(&invalid).unwrap();
    let set = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["--json", "agent", "model", "retention", "set", "--settings", &input])
        .current_dir(directory.path())
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &root)
        .output()
        .unwrap();
    assert!(!set.status.success());
    let reply: serde_json::Value = serde_json::from_slice(&set.stdout).unwrap();
    assert_failure(&reply, "agent_history_invalid_retention_settings", "invalid_input");

    let show = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["--json", "agent", "model", "retention", "show"])
        .current_dir(directory.path())
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &root)
        .output()
        .unwrap();
    assert!(show.status.success(), "{}", String::from_utf8_lossy(&show.stderr));
    let reply: serde_json::Value = serde_json::from_slice(&show.stdout).unwrap();
    assert_eq!(reply["result"]["settings"], json!(store::DEFAULT_POOL_HISTORY_RETENTION));
}

#[test]
fn model_mutation_refuses_remote_target_before_registry_write() {
    let directory = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "--remote",
            directory.path().to_str().unwrap(),
            "--grant",
            "fixture",
            "--json",
            "agent",
            "model",
            "add",
            "--profile",
            "{}",
            "--revision",
            "1",
        ])
        .env("GITVANE_DATA_DIR", directory.path().join("app-data"))
        .output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_failure(&reply, "agent_run_isolation_unavailable", "refused");
    assert!(!directory.path().join("app-data").exists());
}

#[tokio::test]
async fn headless_start_reports_unavailable_without_persisting_a_run() {
    let fixture = common::repository();
    let root = fixture.temp.path().join("app-data");
    let store = Arc::new(open_app_sql_store(&root).unwrap());
    let initial =
        model_with_store(ModelCommand::Snapshot, Arc::clone(&store), &root, None).await.unwrap();
    let added = model_with_store(
        ModelCommand::Add {
            profile: serde_json::to_string(&profile(FIRST_ACCOUNT_ID, "first")).unwrap(),
            revision: initial.result["revision"].as_str().unwrap().to_owned(),
        },
        Arc::clone(&store),
        &root,
        None,
    )
    .await
    .unwrap();
    assert_eq!(added.result["accounts"].as_array().unwrap().len(), 1);
    crate::common::close_gui_owner_async(&store, &root).await;
    drop(store);
    let request = AgentRunRequest::new(
        AgentRunId::from_bytes([3; 16]),
        fixture.path.to_str().unwrap().to_owned(),
        RunKind::Reviewer,
        TASK_REF.to_owned(),
        IsolationClass::MicroVm,
        AgentRunInput::new(BoundedText::new("Review changes".to_owned()).unwrap(), Vec::new())
            .unwrap(),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .arg("--json")
        .args(["agent", "run", "start", "--request"])
        .arg(serde_json::to_string(&request).unwrap())
        .env("GITVANE_DATA_DIR", &root)
        .env("GITVANE_RESOURCE_DIR", &root)
        .output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_failure(&reply, "agent_run_isolation_unavailable", "refused");
    let reopened = open_peer_sql_store(&root).unwrap();
    let run = reopened.get_agent_run(request.run_id).await;
    assert!(matches!(
        run,
        Err(shared_errors::Error::AgentRun {
            reason: shared_errors::AgentRunError::NotFound { .. }
        })
    ));
}

#[tokio::test]
async fn headless_controls_refuse_live_owner_and_resume_without_mutating() {
    let fixture = run_fixture().await;
    let run_id = AgentRunId::from_bytes([LIVE_OWNER_RUN_SEED; 16]);
    let started = run_command(
        &fixture,
        RunCommand::Start {
            request: serde_json::to_string(&request_for(&fixture, run_id)).unwrap(),
            model: None,
            inject_credential: false,
        },
    )
    .await;
    let running: AgentRun = serde_json::from_value(started.result).unwrap();
    for action in ["pause", "cancel"] {
        let output = Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--repo")
            .arg(&fixture.repository.path)
            .arg("--json")
            .args(["agent", "run", action, &run_id.to_hex(), "--revision"])
            .arg(running.revision.to_string())
            .env("GITVANE_DATA_DIR", &fixture.root)
            .env("GITVANE_RESOURCE_DIR", &fixture.root)
            .output()
            .unwrap();
        let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_failure(&reply, "agent_run_isolation_unavailable", "refused");
        assert_eq!(fixture.store.get_agent_run(run_id).await.unwrap().run, running);
    }
    let paused =
        tokio::time::timeout(TEST_DEADLINE, fixture.services.pause(run_id, running.revision))
            .await
            .unwrap()
            .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.repository.path)
        .arg("--json")
        .args(["agent", "run", "resume", &run_id.to_hex(), "--revision"])
        .arg(paused.revision.to_string())
        .env("GITVANE_DATA_DIR", &fixture.root)
        .env("GITVANE_RESOURCE_DIR", &fixture.root)
        .output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_failure(&reply, "agent_run_isolation_unavailable", "refused");
    assert_eq!(fixture.store.get_agent_run(run_id).await.unwrap().run, paused);
    fixture.services.cancel(run_id, paused.revision).await.unwrap();
}

#[tokio::test]
async fn headless_cancel_accepts_only_admitted_unowned_queued_run() {
    let fixture = run_fixture().await;
    let run_id = AgentRunId::from_bytes([QUEUED_CANCEL_RUN_SEED; 16]);
    let queued =
        fixture.services.admit_queued_for_test(request_for(&fixture, run_id)).await.unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.repository.path)
        .arg("--json")
        .args(["agent", "run", "cancel", &run_id.to_hex(), "--revision"])
        .arg(queued.revision.to_string())
        .env("GITVANE_DATA_DIR", &fixture.root)
        .output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["status"], "success", "{reply}");
    assert_eq!(fixture.store.get_agent_run(run_id).await.unwrap().run.state, RunState::Cancelled);
}

fn profile(id: &str, label: &str) -> AccountProfile {
    AccountProfile {
        id: AccountId::try_from(id.to_owned()).unwrap(),
        tool: AccountToolKind::Codex,
        label: label.to_owned(),
        credential: AccountCredentialReference::SubscriptionProfile,
        enabled: true,
        concurrency_cap: 1,
        automatic_use: false,
        run_limit: None,
        created_at_unix_seconds: TEST_ACCOUNT_TIMESTAMP,
        updated_at_unix_seconds: TEST_ACCOUNT_TIMESTAMP,
    }
}

#[tokio::test]
async fn model_account_order_and_concurrency_persist_through_cli_commands() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let store = Arc::new(open_app_sql_store(root).unwrap());
    let initial =
        model_with_store(ModelCommand::Snapshot, Arc::clone(&store), root, None).await.unwrap();
    assert!(initial.result["accounts"].as_array().unwrap().is_empty());
    let initial_revision = initial.result["revision"].as_str().unwrap().to_owned();
    let first = model_with_store(
        ModelCommand::Add {
            profile: serde_json::to_string(&profile(FIRST_ACCOUNT_ID, "first")).unwrap(),
            revision: initial_revision,
        },
        Arc::clone(&store),
        root,
        None,
    )
    .await
    .unwrap();
    let first_revision = first.result["revision"].as_str().unwrap().to_owned();
    let second = model_with_store(
        ModelCommand::Add {
            profile: serde_json::to_string(&profile(SECOND_ACCOUNT_ID, "second")).unwrap(),
            revision: first_revision,
        },
        Arc::clone(&store),
        root,
        None,
    )
    .await
    .unwrap();
    let second_revision = second.result["revision"].as_str().unwrap().to_owned();
    let reordered = model_with_store(
        ModelCommand::Reorder {
            account_ids: serde_json::to_string(&[SECOND_ACCOUNT_ID, FIRST_ACCOUNT_ID]).unwrap(),
            revision: second_revision,
        },
        Arc::clone(&store),
        root,
        None,
    )
    .await
    .unwrap();
    assert_eq!(reordered.result["accounts"].as_array().unwrap().len(), 2);
    assert_eq!(reordered.result["accounts"][0]["id"], SECOND_ACCOUNT_ID);
    assert_eq!(reordered.result["accounts"][1]["id"], FIRST_ACCOUNT_ID);
    let reordered_revision = reordered.result["revision"].as_str().unwrap().to_owned();
    let resized = model_with_store(
        ModelCommand::Concurrency {
            account_id: SECOND_ACCOUNT_ID.to_owned(),
            cap: INCREASED_CONCURRENCY,
            revision: reordered_revision,
        },
        Arc::clone(&store),
        root,
        None,
    )
    .await
    .unwrap();
    assert_eq!(resized.result["accounts"][0]["concurrencyCap"], INCREASED_CONCURRENCY);
    assert_bounded(&resized);

    let oversized = model_with_store(
        ModelCommand::Reorder {
            account_ids: "x".repeat(OVERSIZED_JSON_INPUT_BYTES),
            revision: resized.result["revision"].as_str().unwrap().to_owned(),
        },
        Arc::clone(&store),
        root,
        None,
    )
    .await
    .unwrap_err();
    assert_eq!(oversized.code(), "validation");

    let reopened = open_peer_sql_store(root).unwrap();
    let registry = reopened.load_configured_account_registry().unwrap();
    assert_eq!(registry.accounts().len(), 2);
    assert_eq!(registry.accounts()[0].id.as_str(), SECOND_ACCOUNT_ID);
    assert_eq!(registry.accounts()[0].concurrency_cap, INCREASED_CONCURRENCY);
    assert_eq!(registry.accounts()[1].id.as_str(), FIRST_ACCOUNT_ID);
}

async fn record_text_artifact(fixture: &RunFixture, bytes: &[u8]) -> (AgentRunId, String) {
    let run_id = AgentRunId::from_bytes([TEXT_ARTIFACT_RUN_SEED; 16]);
    let run = fixture.services.admit_queued_for_test(request_for(fixture, run_id)).await.unwrap();
    let history = AgentHistoryService::new(Arc::clone(&fixture.store), fixture.root.clone());
    let artifact = history
        .record_artifact(
            run_id,
            None,
            TEXT_ARTIFACT_KIND.to_owned(),
            bytes.to_vec(),
            run.created_at_ms,
        )
        .await
        .unwrap();
    (run_id, artifact.id)
}

fn artifact_command(run_id: AgentRunId, artifact_id: &str, max_bytes: u32) -> RunCommand {
    RunCommand::Artifact {
        run_id: run_id.to_hex(),
        artifact_id: artifact_id.to_owned(),
        offset: 0,
        max_bytes,
    }
}

#[tokio::test]
async fn artifact_text_mode_escapes_terminal_control_sequences() {
    let fixture = run_fixture().await;
    let (run_id, artifact_id) = record_text_artifact(&fixture, ANSI_ARTIFACT_LOG.as_bytes()).await;
    let output =
        run_command(&fixture, artifact_command(run_id, &artifact_id, ARTIFACT_CHUNK_BYTES)).await;
    assert!(output.text.ends_with(ANSI_ARTIFACT_ESCAPED));
    assert!(!output.text.contains('\u{1b}'));
}
