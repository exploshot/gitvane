use crate::common;

use agents::{
    AgentRunFuture, AgentRunner, DirectProcessRunner, RepositoryLeaseFence, RunContext, RunHandle,
    RunnerLiveness, RunnerStopProof, RunnerStopReport,
};
use clap::Parser;
use common::assert_failure;
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use gitvane_cli::{
    Cli,
    commands::agent::{
        ModelCommand, OwnershipField, OwnershipFieldResult, OwnershipPage, RunCommand,
        cancel_headless_queued, model_with_store, owner_field_output, owners_output,
        run_with_services,
    },
    mcp::{MCP_OUTPUT_BUDGET_BYTES, tool_response},
    reply::Reply,
    target::Local,
};
use serde_json::json;
use shared_types::Worktree;
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind,
};
use shared_types::agent_history::{AgentArtifactChunk, AgentRunDetail};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunInput, AgentRunPage, AgentRunReplay, AgentRunRequest,
    AgentRunStep, AgentWorktreeAvailability, AgentWorktreeOwnership,
    AgentWorktreeOwnershipSnapshot, BoundedText, CliExitDiagnostic, IsolationClass, RelayEndReason,
    RunAttempt, RunFailure, RunGroupId, RunKind, RunState, RunStepKind, RunStepState,
    WorktreeDisposition, WorktreeId,
};
use shared_types::microvm::{EgressDenyReason, EgressHost};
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
use store::{open_app_sql_store, open_peer_sql_store};
use workspace_runtime::agent_author::{
    AuthorArtifact, AuthorArtifactUnavailableReason, AuthorPublishOutcome,
};
use workspace_runtime::agent_history::AgentHistoryService;
use workspace_runtime::agent_run_launch::{LOCAL_TASK_PROFILE, RunLaunchConfig};
use workspace_runtime::agent_runs::{
    DEFAULT_RUN_CAPACITY, RunServices, record_egress_allowed, record_egress_denial,
};
use workspace_runtime::jobs::GitScheduler;

const RUN_ID: &str = "0123456789abcdef0123456789abcdef";
const ORIGIN_DISPLAY_NAME: &str = "Ada Reviewer";
const ORIGIN_PROVIDER: &str = "OpenAI";
const ORIGIN_TICKET_REF: &str = "NGG-1729";
const ARTIFACT_ID: &str = "artifact-1";
const ACCOUNT_ID: &str = "00000000-0000-0000-0000-000000000095";
const REVISION: &str = "1";
const OWNERS_CURSOR: &str = "v2:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const OWNERS_FIELD_REVISION: &str =
    "v1:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const REQUEST: &str = "{}";
const RUN_MODEL: &str = "gpt-4.1-mini";
const PROFILE: &str = "{}";
const ACCOUNT_IDS: &str = "[]";
const RETENTION_SETTINGS: &str = "{}";
const AGENT_COMMAND_COUNT: usize = 28;
const UPDATED_MAX_TERMINAL_RUNS: u32 = 17;
const RETENTION_SAMPLE_COUNT: u32 = store::AGENT_RETENTION_BATCH_MAX
    * workspace_runtime::agent_history::AGENT_HISTORY_SWEEP_BATCHES_PER_TICK
    + 2;
const RETAINED_SAMPLE_COUNT: i64 = 1;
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
const ARTIFACT_PAGE_FILLER_COUNT: usize = store::AGENT_RUN_PAGE_LIMIT as usize;
const LATE_ARTIFACT_ID: &str = "ffffffffffffffffffffffffffffffff";
const LATE_ARTIFACT_INSERT: &str = "INSERT INTO agent_artifacts (id, run_id, kind, relative_path, sha256_hex, size_bytes, created_at_ms) VALUES (?, ?, ?, ?, ?, ?, ?)";
const PAGED_ARTIFACT_KIND: &str = "paged-artifact";
const PAGED_ARTIFACT_BYTES: &[u8] = b"paged artifact";
const TEXT_ARTIFACT_RUN_SEED: u8 = 90;
const TEXT_ARTIFACT_KIND: &str = "text-artifact";
const TEXT_ARTIFACT_LOG: &str = "first line\nsecond line\n";
const TEXT_ARTIFACT_ESCAPED: &str = "first line\\nsecond line\\n";
const ANSI_ARTIFACT_LOG: &str = "\u{1b}[31mred\u{1b}[0m\n";
const ANSI_ARTIFACT_ESCAPED: &str = "\\u{1b}[31mred\\u{1b}[0m\\n";
const SPLIT_ARTIFACT_LOG: &str = "a\u{e9}";
const SPLIT_ARTIFACT_PREFIX_BYTES: u32 = 2;
const MALFORMED_SPLIT_ARTIFACT_BYTES: &[u8] = &[0xc3, b'('];
const INVALID_ARTIFACT_BYTES: &[u8] = &[b'a', 0xff, b'b'];
const INVALID_ARTIFACT_OFFSET: &str = "not valid UTF-8 at byte offset 1";
const MALFORMED_SPLIT_ARTIFACT_OFFSET: &str = "not valid UTF-8 at byte offset 0";
const FOREIGN_RUN_SEED: u8 = 41;
const PAGED_ARTIFACT_RUN_SEED: u8 = 42;
const LIVE_OWNER_RUN_SEED: u8 = 43;
const QUEUED_CANCEL_RUN_SEED: u8 = 44;
const NO_ACCOUNTS_RUN_SEED: u8 = 45;
const UNAVAILABLE_AUTHOR_RUN_SEED: u8 = 46;
const CLAIMED_CANCEL_RUN_SEED: u8 = 47;
const MOVED_REPOSITORY: &str = "moved-repository";
const HEADLESS_IDEMPOTENT_RUN_SEED: u8 = 48;
const OVERSIZED_PAGE_ROWS: usize = store::AGENT_RUN_PAGE_LIMIT as usize;
const CONTROL_CURSOR_ROWS: usize = 40;
const LONG_OWNERSHIP_PATH_BYTES: usize = 16 * 1024;
const LONG_WORKTREE_PATH_BYTES: usize = 1800;
const MCP_OWNERSHIP_ROWS: usize = 20;
const MCP_OWNERSHIP_BRANCH_BYTES: usize = 5 * 1024;
const UNAVAILABLE_LOCK_REASON_BYTES: usize = 24 * 1024;
const MCP_SINGLE_ROW_PATH_BYTES: usize = 16 * 1024;
const MCP_SINGLE_ROW_FIELD_BYTES: usize = 8 * 1024;
const LONG_FIELD_CURSOR_PATH_BYTES: usize = MAX_JSON_RESULT_BYTES;
const OVERSIZED_RUN_TEMPLATE_SEED: u8 = 151;
const RUN_WORKTREE_UPDATE: &str = "UPDATE agent_runs SET worktree_id = ?, worktree_path = ?, worktree_admin_identity = ? WHERE run_id = ?";
const RECORDED_RUN_SEED: u8 = 49;
const CLI_EXIT_RUN_SEED: u8 = 50;
const CLI_COMMAND_SUCCESS_EXIT_CODE: i32 = 0;
const GUEST_CLI_FAILURE_EXIT_CODE: i32 = 1;
const CLI_EXIT_TEST_DIAGNOSTIC: &str = "workspace routing discovery failed";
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
        agents::LeaseService::new(
            DEFAULT_RUN_CAPACITY,
            Arc::new(agents::SystemLeaseClock::default()),
        )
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
async fn run_list_explains_parent_flow_end_and_retained_worktree() {
    let fixture = run_fixture().await;
    let run_id = AgentRunId::try_from(RUN_ID.to_owned()).expect("run ID");
    let run = fixture
        .services
        .admit_queued_for_test(request_for(&fixture, run_id))
        .await
        .expect("queued planner");
    let identity = git_engine::create_agent_worktree(
        fixture.repository.path.to_str().expect("repository path"),
        run_id,
        WorktreeId::generate().expect("worktree ID"),
    )
    .expect("planner worktree");
    let mut record = fixture.store.get_agent_run(run_id).await.expect("queued record");
    let transitions = [
        agents::RunTransition::Prepare {
            lease_id: RUN_ID.to_owned(),
            fence: RepositoryLeaseFence::new(1).expect("fence"),
            owner_instance_id: TASK_REF.to_owned(),
        },
        agents::RunTransition::WorktreeCreated(identity),
        agents::RunTransition::Started(IsolationClass::DirectProcess),
        agents::RunTransition::Idle {
            session_id: shared_types::agent_tooling::CliSessionId::new(
                "550e8400-e29b-41d4-a716-446655440000".to_owned(),
            )
            .expect("session ID"),
        },
        agents::RunTransition::ParentFlowEnded,
    ];
    for transition in transitions {
        let (next, step) = agents::apply_run_transition(&record, &transition, run.updated_at_ms)
            .expect("planner transition");
        fixture
            .store
            .transition_agent_run(run_id, record.run.revision, next.clone(), step)
            .await
            .expect("persist planner transition");
        record = next;
    }
    let output = run_command(&fixture, RunCommand::List { cursor: None, limit: 1 }).await;
    let page: AgentRunPage = serde_json::from_value(output.result.clone()).expect("run page");
    assert!(!page.rows().is_empty());
    assert_eq!(page.rows().len(), 1);
    assert_eq!(page.rows()[0], record.run);
    assert!(output.text.contains("Failed"));
    assert!(output.text.contains("RetainedUnknown"));
    assert!(output.text.contains("ParentFlowEnded"));
    assert_bounded(&output);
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
    let database = store::sql_database_path(&fixture.root);
    let mut connection =
        diesel::sqlite::SqliteConnection::establish(&database.to_string_lossy()).unwrap();
    for index in 0..OVERSIZED_PAGE_ROWS {
        let mut record = template.clone();
        let byte = u8::try_from(index + 1).unwrap();
        record.run.run_id = AgentRunId::from_bytes([byte; 16]);
        fixture.store.insert_agent_run(record.clone()).await.unwrap();
        diesel::sql_query(RUN_WORKTREE_UPDATE)
            .bind::<Text, _>(WorktreeId::from_bytes([byte; 16]).to_hex())
            .bind::<Text, _>(format!("/{}{index}", "x".repeat(LONG_WORKTREE_PATH_BYTES)))
            .bind::<Text, _>(format!("admin-{index}"))
            .bind::<Text, _>(record.run.run_id.to_hex())
            .execute(&mut connection)
            .unwrap();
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

#[test]
fn oversized_ownership_returns_typed_pages_with_a_resumable_cursor() {
    let rows = (0..OVERSIZED_PAGE_ROWS)
        .map(|index| AgentWorktreeOwnership {
            worktree: Worktree {
                path: format!("/{}{index}", "x".repeat(LONG_WORKTREE_PATH_BYTES)),
                branch_name: None,
                head_oid: None,
                locked: false,
                lock_reason: None,
                prunable: false,
                unavailable_reason: None,
            },
            owner: None,
            availability: AgentWorktreeAvailability::Available,
        })
        .collect::<Vec<_>>();
    let snapshot = AgentWorktreeOwnershipSnapshot::Available { rows };
    assert!(serde_json::to_vec(&snapshot).unwrap().len() > MAX_JSON_RESULT_BYTES);
    let mut seen = HashSet::new();
    let mut cursor = None;
    let mut page_count = 0;
    loop {
        let output = owners_output(snapshot.clone(), cursor).unwrap();
        assert!(serde_json::to_vec(&output.result).unwrap().len() <= MAX_JSON_RESULT_BYTES);
        let page: OwnershipPage = serde_json::from_value(output.result).unwrap();
        let OwnershipPage::AvailablePage { rows, next_cursor: next } = page else {
            panic!("available ownership page reported unavailable");
        };
        match next.as_deref() {
            Some(value) => {
                let expected = format!("more: --cursor {value}");
                assert_eq!(output.text.lines().last(), Some(expected.as_str()));
            }
            None => assert!(!output.text.contains("more: --cursor ")),
        }
        assert!(!rows.is_empty());
        if page_count == 0 {
            assert!(rows.len() < OVERSIZED_PAGE_ROWS);
        }
        for row in rows {
            assert!(row.truncated_fields.is_empty());
            assert!(seen.insert(row.ownership.worktree.path));
        }
        page_count += 1;
        assert!(page_count <= OVERSIZED_PAGE_ROWS);
        cursor = next;
        if cursor.is_none() {
            break;
        }
    }
    assert!(page_count > 1);
    assert_eq!(seen.len(), OVERSIZED_PAGE_ROWS);
    assert_eq!(
        owners_output(snapshot, Some("invalid".to_owned())).unwrap_err().code(),
        "validation"
    );
    let unavailable = AgentWorktreeOwnershipSnapshot::RepositoryUnavailable {
        repository_path: "/missing".to_owned(),
    };
    let output = owners_output(unavailable, Some("invalid".to_owned())).unwrap();
    assert!(matches!(
        serde_json::from_value::<OwnershipPage>(output.result).unwrap(),
        OwnershipPage::RepositoryUnavailable { repository_path }
            if repository_path == "/missing"
    ));
}

#[test]
fn mcp_ownership_pages_resume_after_the_last_delivered_row() {
    let snapshot = AgentWorktreeOwnershipSnapshot::Available {
        rows: (0..MCP_OWNERSHIP_ROWS)
            .map(|index| AgentWorktreeOwnership {
                worktree: Worktree {
                    path: format!("/mcp-owner-{index:03}"),
                    branch_name: Some("b".repeat(MCP_OWNERSHIP_BRANCH_BYTES)),
                    head_oid: None,
                    locked: false,
                    lock_reason: None,
                    prunable: false,
                    unavailable_reason: None,
                },
                owner: None,
                availability: AgentWorktreeAvailability::Available,
            })
            .collect(),
    };
    let mut cursor = None;
    let mut seen = Vec::new();
    let mut page_count = 0;
    loop {
        let output = owners_output(snapshot.clone(), cursor).unwrap();
        if page_count == 0 {
            let cli_page: OwnershipPage = serde_json::from_value(output.result.clone()).unwrap();
            let OwnershipPage::AvailablePage { rows, next_cursor: None } = cli_page else {
                panic!("fixture did not fit the CLI page");
            };
            assert_eq!(rows.len(), MCP_OWNERSHIP_ROWS);
        }
        let response =
            tool_response(json!(page_count), Reply::from_output(&output), false).unwrap();
        assert!(serde_json::to_vec(&response).unwrap().len() <= MCP_OUTPUT_BUDGET_BYTES);
        let page: OwnershipPage =
            serde_json::from_value(response["result"]["structuredContent"]["result"].clone())
                .unwrap();
        let OwnershipPage::AvailablePage { rows, next_cursor } = page else {
            panic!("available ownership page reported unavailable");
        };
        assert!(!rows.is_empty());
        for row in &rows {
            seen.push(row.ownership.worktree.path.clone());
        }
        if let Some(ref next) = next_cursor {
            assert_eq!(rows.last().unwrap().path_cursor, *next);
        }
        cursor = next_cursor;
        page_count += 1;
        assert!(page_count <= MCP_OWNERSHIP_ROWS);
        if cursor.is_none() {
            break;
        }
    }
    assert!(page_count > 1);
    assert_eq!(seen.len(), MCP_OWNERSHIP_ROWS);
    let expected =
        (0..MCP_OWNERSHIP_ROWS).map(|index| format!("/mcp-owner-{index:03}")).collect::<Vec<_>>();
    assert_eq!(seen, expected);
}

#[test]
fn mcp_single_ownership_row_keeps_typed_truncation_and_field_cursor() {
    let path = format!("/{}", "\n".repeat(MCP_SINGLE_ROW_PATH_BYTES));
    let snapshot = AgentWorktreeOwnershipSnapshot::Available {
        rows: vec![AgentWorktreeOwnership {
            worktree: Worktree {
                path: path.clone(),
                branch_name: Some("\n".repeat(MCP_SINGLE_ROW_FIELD_BYTES)),
                head_oid: Some("\n".repeat(MCP_SINGLE_ROW_FIELD_BYTES)),
                locked: true,
                lock_reason: Some("\n".repeat(MCP_SINGLE_ROW_FIELD_BYTES)),
                prunable: false,
                unavailable_reason: None,
            },
            owner: None,
            availability: AgentWorktreeAvailability::Available,
        }],
    };
    let output = owners_output(snapshot.clone(), None).unwrap();
    assert!(serde_json::to_vec(&output.result).unwrap().len() <= MAX_JSON_RESULT_BYTES);
    let response = tool_response(json!(1), Reply::from_output(&output), false).unwrap();
    assert!(serde_json::to_vec(&response).unwrap().len() <= MCP_OUTPUT_BUDGET_BYTES);
    let page: OwnershipPage =
        serde_json::from_value(response["result"]["structuredContent"]["result"].clone()).unwrap();
    let OwnershipPage::AvailablePage { rows, next_cursor: None } = page else {
        panic!("available ownership page reported unavailable");
    };
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert!(!row.truncated_fields.is_empty());
    for field in &row.truncated_fields {
        let full = match field {
            OwnershipField::Path => path.clone(),
            OwnershipField::BranchName | OwnershipField::HeadOid | OwnershipField::LockReason => {
                "\n".repeat(MCP_SINGLE_ROW_FIELD_BYTES)
            }
            _ => panic!("unexpected truncated field"),
        };
        let mut offset = 0;
        let mut revision = None;
        let mut recovered = String::new();
        loop {
            let result: OwnershipFieldResult = serde_json::from_value(
                owner_field_output(
                    snapshot.clone(),
                    row.path_cursor.clone(),
                    *field,
                    offset,
                    revision,
                )
                .unwrap()
                .result,
            )
            .unwrap();
            let OwnershipFieldResult::Available { chunk, revision: current, next_offset } = result
            else {
                panic!("truncated field became unavailable")
            };
            assert!(!chunk.is_empty());
            recovered.push_str(&chunk);
            match next_offset {
                Some(next) => {
                    assert!(next > offset);
                    offset = next;
                    revision = Some(current);
                }
                None => break,
            }
        }
        assert_eq!(recovered, full);
    }
    assert!(row.path_cursor.len() < MCP_SINGLE_ROW_FIELD_BYTES);
}

#[test]
fn long_ownership_path_uses_a_bounded_resumable_cursor() {
    let path = format!("/{}", "p".repeat(LONG_FIELD_CURSOR_PATH_BYTES));
    let snapshot = AgentWorktreeOwnershipSnapshot::Available {
        rows: vec![AgentWorktreeOwnership {
            worktree: Worktree {
                path: path.clone(),
                branch_name: None,
                head_oid: None,
                locked: false,
                lock_reason: None,
                prunable: false,
                unavailable_reason: None,
            },
            owner: None,
            availability: AgentWorktreeAvailability::Available,
        }],
    };
    let output = owners_output(snapshot.clone(), None).unwrap();
    let response = tool_response(json!(2), Reply::from_output(&output), false).unwrap();
    assert!(serde_json::to_vec(&response).unwrap().len() <= MCP_OUTPUT_BUDGET_BYTES);
    let page: OwnershipPage =
        serde_json::from_value(response["result"]["structuredContent"]["result"].clone()).unwrap();
    let OwnershipPage::AvailablePage { rows, next_cursor: None } = page else {
        panic!("available ownership page reported unavailable");
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].truncated_fields, vec![OwnershipField::Path]);
    assert!(rows[0].path_cursor.len() < MCP_SINGLE_ROW_FIELD_BYTES);
    let field: OwnershipFieldResult = serde_json::from_value(
        owner_field_output(snapshot, rows[0].path_cursor.clone(), OwnershipField::Path, 0, None)
            .unwrap()
            .result,
    )
    .unwrap();
    assert!(
        matches!(field, OwnershipFieldResult::Available { chunk, next_offset: Some(_), .. } if path.starts_with(chunk.as_str()))
    );
}

#[test]
fn ownership_cursor_round_trips_control_characters_across_pages() {
    let paths = (0..CONTROL_CURSOR_ROWS)
        .map(|index| format!("/worktree-{index:03}\n\t\r"))
        .collect::<Vec<_>>();
    let snapshot = AgentWorktreeOwnershipSnapshot::Available {
        rows: paths
            .iter()
            .map(|path| AgentWorktreeOwnership {
                worktree: Worktree {
                    path: path.clone(),
                    branch_name: Some("x".repeat(MAX_JSON_RESULT_BYTES / CONTROL_CURSOR_ROWS)),
                    head_oid: None,
                    locked: false,
                    lock_reason: None,
                    prunable: false,
                    unavailable_reason: None,
                },
                owner: None,
                availability: AgentWorktreeAvailability::Available,
            })
            .collect(),
    };
    let mut cursor = None;
    let mut seen = Vec::new();
    let mut page_count = 0;
    loop {
        let output = owners_output(snapshot.clone(), cursor).unwrap();
        assert_bounded(&output);
        let page: OwnershipPage = serde_json::from_value(output.result).unwrap();
        let OwnershipPage::AvailablePage { rows, next_cursor } = page else {
            panic!("available ownership page reported unavailable");
        };
        assert!(!rows.is_empty());
        for row in rows {
            assert!(!row.path_cursor.contains('\n'));
            assert!(!row.path_cursor.contains('\t'));
            seen.push(row.ownership.worktree.path);
        }
        cursor = next_cursor;
        page_count += 1;
        assert!(page_count <= CONTROL_CURSOR_ROWS);
        if cursor.is_none() {
            break;
        }
    }
    assert!(page_count > 1);
    assert_eq!(seen, paths);
}

#[test]
fn oversized_ownership_reason_exposes_typed_incompleteness_and_full_field_chunks() {
    let original_reason = "€".repeat(MAX_JSON_RESULT_BYTES);
    let snapshot = AgentWorktreeOwnershipSnapshot::Available {
        rows: vec![AgentWorktreeOwnership {
            worktree: Worktree {
                path: "/oversized-reason".to_owned(),
                branch_name: None,
                head_oid: None,
                locked: true,
                lock_reason: Some(original_reason.clone()),
                prunable: false,
                unavailable_reason: None,
            },
            owner: None,
            availability: AgentWorktreeAvailability::Available,
        }],
    };
    let output = owners_output(snapshot.clone(), None).unwrap();
    assert_bounded(&output);
    assert!(output.result["value"]["nextCursor"].is_null());
    assert!(
        serde_json::from_value::<AgentWorktreeOwnershipSnapshot>(output.result.clone()).is_err()
    );
    let page: OwnershipPage = serde_json::from_value(output.result).unwrap();
    let OwnershipPage::AvailablePage { rows, next_cursor: None } = page else {
        panic!("available ownership page reported unavailable");
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].truncated_fields, vec![OwnershipField::LockReason]);
    assert_eq!(serde_json::to_value(OwnershipField::LockReason).unwrap(), json!("lock-reason"));
    let reason = rows[0].ownership.worktree.lock_reason.as_deref().unwrap();
    assert!(reason.len() < original_reason.len());
    assert!(original_reason.starts_with(reason));
    let mut offset = 0;
    let mut revision = None;
    let mut full = String::new();
    loop {
        let output = owner_field_output(
            snapshot.clone(),
            rows[0].path_cursor.clone(),
            OwnershipField::LockReason,
            offset,
            revision,
        )
        .unwrap();
        assert_bounded(&output);
        let result: OwnershipFieldResult = serde_json::from_value(output.result).unwrap();
        let OwnershipFieldResult::Available { chunk, next_offset, revision: current } = result
        else {
            panic!("existing lock reason reported unavailable");
        };
        revision = Some(current);
        full.push_str(&chunk);
        match next_offset {
            Some(next) => offset = next,
            None => break,
        }
    }
    assert_eq!(full, original_reason);
}

#[test]
fn unavailable_worktree_lock_reason_remains_readable_after_truncation() {
    let original_reason = "r".repeat(UNAVAILABLE_LOCK_REASON_BYTES);
    let snapshot = AgentWorktreeOwnershipSnapshot::Available {
        rows: vec![AgentWorktreeOwnership {
            worktree: Worktree {
                path: "/missing-locked-worktree".to_owned(),
                branch_name: None,
                head_oid: None,
                locked: true,
                lock_reason: Some(original_reason.clone()),
                prunable: true,
                unavailable_reason: None,
            },
            owner: None,
            availability: AgentWorktreeAvailability::Unavailable,
        }],
    };
    let output = owners_output(snapshot.clone(), None).unwrap();
    assert_eq!(output.result["value"]["rows"][0]["truncatedFields"], json!(["lock-reason"]));
    let page: OwnershipPage = serde_json::from_value(output.result).unwrap();
    let OwnershipPage::AvailablePage { rows, .. } = page else {
        panic!("available ownership page reported unavailable");
    };
    assert_eq!(rows.len(), 1);
    let cursor = rows[0].path_cursor.clone();
    let mut full = String::new();
    let mut offset = 0;
    let mut revision = None;
    loop {
        let output = owner_field_output(
            snapshot.clone(),
            cursor.clone(),
            OwnershipField::LockReason,
            offset,
            revision,
        )
        .unwrap();
        let result: OwnershipFieldResult = serde_json::from_value(output.result).unwrap();
        let OwnershipFieldResult::Available { chunk, next_offset, revision: current } = result
        else {
            panic!("present lock reason reported unavailable");
        };
        revision = Some(current);
        full.push_str(&chunk);
        match next_offset {
            Some(next) => offset = next,
            None => break,
        }
    }
    assert_eq!(full, original_reason);
    let absent = owner_field_output(snapshot, cursor, OwnershipField::HeadOid, 0, None).unwrap();
    assert!(matches!(
        serde_json::from_value::<OwnershipFieldResult>(absent.result).unwrap(),
        OwnershipFieldResult::FieldUnavailable { field: OwnershipField::HeadOid }
    ));
}

#[test]
fn oversized_worktree_path_retains_a_field_cursor_and_round_trips_in_chunks() {
    let path = format!("/{}", "p".repeat(LONG_OWNERSHIP_PATH_BYTES));
    let snapshot = AgentWorktreeOwnershipSnapshot::Available {
        rows: vec![AgentWorktreeOwnership {
            worktree: Worktree {
                path: path.clone(),
                branch_name: None,
                head_oid: None,
                locked: false,
                lock_reason: None,
                prunable: false,
                unavailable_reason: None,
            },
            owner: None,
            availability: AgentWorktreeAvailability::Available,
        }],
    };
    let output = owners_output(snapshot.clone(), None).unwrap();
    let page: OwnershipPage = serde_json::from_value(output.result).unwrap();
    let OwnershipPage::AvailablePage { rows, next_cursor: None } = page else {
        panic!("available ownership page reported unavailable");
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].truncated_fields, vec![OwnershipField::Path]);
    assert!(rows[0].ownership.worktree.path.len() < path.len());
    let mut offset = 0;
    let mut revision = None;
    let mut full = String::new();
    loop {
        let output = owner_field_output(
            snapshot.clone(),
            rows[0].path_cursor.clone(),
            OwnershipField::Path,
            offset,
            revision,
        )
        .unwrap();
        let result: OwnershipFieldResult = serde_json::from_value(output.result).unwrap();
        let OwnershipFieldResult::Available { chunk, next_offset, revision: current } = result
        else {
            panic!("existing worktree path reported unavailable");
        };
        revision = Some(current);
        full.push_str(&chunk);
        match next_offset {
            Some(next) => offset = next,
            None => break,
        }
    }
    assert_eq!(full, path);
}

#[test]
fn owner_field_reports_unavailable_states_and_rejects_invalid_offsets() {
    let snapshot = AgentWorktreeOwnershipSnapshot::Available {
        rows: vec![AgentWorktreeOwnership {
            worktree: Worktree {
                path: "/worktree\n".to_owned(),
                branch_name: Some("é".to_owned()),
                head_oid: None,
                locked: false,
                lock_reason: None,
                prunable: false,
                unavailable_reason: None,
            },
            owner: None,
            availability: AgentWorktreeAvailability::Available,
        }],
    };
    let output = owners_output(snapshot.clone(), None).unwrap();
    let page: OwnershipPage = serde_json::from_value(output.result).unwrap();
    let OwnershipPage::AvailablePage { rows, .. } = page else {
        panic!("available ownership page reported unavailable");
    };
    let cursor = rows[0].path_cursor.clone();
    assert!(matches!(
        serde_json::from_value::<OwnershipFieldResult>(
            owner_field_output(snapshot.clone(), cursor.clone(), OwnershipField::HeadOid, 0, None)
                .unwrap()
                .result
        )
        .unwrap(),
        OwnershipFieldResult::FieldUnavailable { field: OwnershipField::HeadOid }
    ));
    let first: OwnershipFieldResult = serde_json::from_value(
        owner_field_output(snapshot.clone(), cursor.clone(), OwnershipField::BranchName, 0, None)
            .unwrap()
            .result,
    )
    .unwrap();
    let OwnershipFieldResult::Available { revision, .. } = first else {
        panic!("present branch reported unavailable");
    };
    assert_eq!(
        owner_field_output(
            snapshot.clone(),
            cursor.clone(),
            OwnershipField::BranchName,
            1,
            Some(revision),
        )
        .unwrap_err()
        .code(),
        "validation"
    );
    assert_eq!(
        owner_field_output(snapshot.clone(), "v2:!!!".to_owned(), OwnershipField::Path, 0, None)
            .unwrap_err()
            .code(),
        "validation"
    );
    let missing = AgentWorktreeOwnershipSnapshot::Available { rows: Vec::new() };
    assert!(matches!(
        serde_json::from_value::<OwnershipPage>(
            owners_output(missing.clone(), Some(cursor.clone())).unwrap().result
        )
        .unwrap(),
        OwnershipPage::CursorChanged
    ));
    assert!(matches!(
        serde_json::from_value::<OwnershipFieldResult>(
            owner_field_output(missing, cursor.clone(), OwnershipField::Path, 0, None)
                .unwrap()
                .result
        )
        .unwrap(),
        OwnershipFieldResult::WorktreeUnavailable
    ));
    let mut unavailable_row = snapshot;
    let AgentWorktreeOwnershipSnapshot::Available { rows } = &mut unavailable_row else {
        panic!("available ownership snapshot reported unavailable");
    };
    rows[0].availability = AgentWorktreeAvailability::Unavailable;
    assert!(matches!(
        serde_json::from_value::<OwnershipFieldResult>(
            owner_field_output(unavailable_row, cursor.clone(), OwnershipField::Path, 0, None)
                .unwrap()
                .result
        )
        .unwrap(),
        OwnershipFieldResult::Available { chunk, next_offset: None, .. }
            if chunk == "/worktree\n"
    ));
    let unavailable = AgentWorktreeOwnershipSnapshot::RepositoryUnavailable {
        repository_path: "/missing".to_owned(),
    };
    assert!(matches!(
        serde_json::from_value::<OwnershipFieldResult>(
            owner_field_output(unavailable, cursor, OwnershipField::Path, 0, None)
                .unwrap().result
        ).unwrap(),
        OwnershipFieldResult::RepositoryUnavailable { repository_path }
            if repository_path == "/missing"
    ));
}

#[test]
fn owner_field_continuation_reports_changed_values_before_using_an_old_offset() {
    let original = "a".repeat(LONG_OWNERSHIP_PATH_BYTES);
    let mut snapshot = AgentWorktreeOwnershipSnapshot::Available {
        rows: vec![AgentWorktreeOwnership {
            worktree: Worktree {
                path: "/mutable-worktree".to_owned(),
                branch_name: Some(original.clone()),
                head_oid: None,
                locked: true,
                lock_reason: Some(original),
                prunable: false,
                unavailable_reason: None,
            },
            owner: None,
            availability: AgentWorktreeAvailability::Available,
        }],
    };
    let output = owners_output(snapshot.clone(), None).unwrap();
    let page: OwnershipPage = serde_json::from_value(output.result).unwrap();
    let OwnershipPage::AvailablePage { rows, .. } = page else {
        panic!("available ownership page reported unavailable");
    };
    let cursor = rows[0].path_cursor.clone();
    for field in [OwnershipField::BranchName, OwnershipField::LockReason] {
        let first: OwnershipFieldResult = serde_json::from_value(
            owner_field_output(snapshot.clone(), cursor.clone(), field, 0, None).unwrap().result,
        )
        .unwrap();
        let OwnershipFieldResult::Available { next_offset: Some(offset), revision, .. } = first
        else {
            panic!("first field chunk was not resumable");
        };
        let without_revision: OwnershipFieldResult = serde_json::from_value(
            owner_field_output(snapshot.clone(), cursor.clone(), field, offset, None)
                .unwrap()
                .result,
        )
        .unwrap();
        assert!(
            matches!(without_revision, OwnershipFieldResult::Changed { field: changed } if changed == field)
        );
        let AgentWorktreeOwnershipSnapshot::Available { rows } = &mut snapshot else {
            panic!("available ownership snapshot reported unavailable");
        };
        match field {
            OwnershipField::BranchName => rows[0].worktree.branch_name = Some("short".to_owned()),
            OwnershipField::LockReason => {
                rows[0].worktree.lock_reason = Some("b".repeat(LONG_OWNERSHIP_PATH_BYTES))
            }
            _ => panic!("unexpected field"),
        }
        let changed: OwnershipFieldResult = serde_json::from_value(
            owner_field_output(
                snapshot.clone(),
                cursor.clone(),
                field,
                offset,
                Some(revision.clone()),
            )
            .unwrap()
            .result,
        )
        .unwrap();
        assert!(
            matches!(changed, OwnershipFieldResult::Changed { field: changed } if changed == field)
        );
        if field == OwnershipField::BranchName {
            let AgentWorktreeOwnershipSnapshot::Available { rows } = &mut snapshot else {
                panic!("available ownership snapshot reported unavailable");
            };
            rows[0].worktree.branch_name = None;
            let absent: OwnershipFieldResult = serde_json::from_value(
                owner_field_output(snapshot.clone(), cursor.clone(), field, offset, Some(revision))
                    .unwrap()
                    .result,
            )
            .unwrap();
            assert!(
                matches!(absent, OwnershipFieldResult::Changed { field: changed } if changed == field)
            );
        }
    }
}

#[test]
fn agent_run_and_model_command_tree_parses_all_ipc_paths() {
    let paths: [&[&str]; AGENT_COMMAND_COUNT] = [
        &["agent", "env", "status"],
        &["agent", "env", "rebuild"],
        &["agent", "env", "prune"],
        &["agent", "run", "start", "--request", REQUEST, "--model", RUN_MODEL],
        &["agent", "run", "show", RUN_ID],
        &["agent", "run", "detail", RUN_ID],
        &["agent", "run", "list"],
        &["agent", "run", "stats"],
        &["agents", "stats"],
        &["agent", "run", "replay"],
        &["agent", "run", "artifact", RUN_ID, ARTIFACT_ID],
        &["agent", "run", "author", RUN_ID],
        &["agent", "run", "publish", RUN_ID],
        &["agent", "run", "session", RUN_ID],
        &["agent", "run", "owners", "--cursor", OWNERS_CURSOR],
        &[
            "agent",
            "run",
            "owner-field",
            "--cursor",
            OWNERS_CURSOR,
            "--field",
            "lock-reason",
            "--offset",
            REVISION,
            "--revision",
            OWNERS_FIELD_REVISION,
        ],
        &["agent", "run", "cancel", RUN_ID, "--revision", REVISION],
        &["agent", "run", "pause", RUN_ID, "--revision", REVISION],
        &["agent", "run", "resume", RUN_ID, "--revision", REVISION],
        &["agent", "model", "snapshot"],
        &["agent", "model", "pool", RUN_ID],
        &["agent", "model", "retention", "show"],
        &["agent", "model", "retention", "set", "--settings", RETENTION_SETTINGS],
        &["agent", "model", "add", "--profile", PROFILE, "--revision", REVISION],
        &["agent", "model", "remove", ACCOUNT_ID, "--revision", REVISION],
        &["agent", "model", "reorder", "--account-ids", ACCOUNT_IDS, "--revision", REVISION],
        &["agent", "model", "enable", ACCOUNT_ID, "--enabled", "true", "--revision", REVISION],
        &["agent", "model", "concurrency", ACCOUNT_ID, "--cap", "2", "--revision", REVISION],
    ];
    let path_population = paths.len();
    assert!(path_population > 0);
    assert_eq!(path_population, AGENT_COMMAND_COUNT);
    for path in paths {
        let mut arguments = vec!["gv"];
        arguments.extend(path);
        assert!(Cli::try_parse_from(arguments).is_ok(), "{path:?}");
    }
}

#[test]
fn agent_run_control_requires_a_revision_and_rejects_invalid_values() {
    for action in ["cancel", "pause", "resume"] {
        assert!(Cli::try_parse_from(["gv", "agent", "run", action, RUN_ID]).is_err());
        assert!(
            Cli::try_parse_from(["gv", "agent", "run", action, RUN_ID, "--revision", "invalid"])
                .is_err()
        );
    }
}

#[test]
fn headless_show_reports_host_unavailable() {
    let fixture = common::repository();
    let runtime_base = fixture.temp.path().join("empty-runtime-base");
    std::fs::create_dir(&runtime_base).unwrap();
    std::fs::set_permissions(&runtime_base, std::fs::Permissions::from_mode(PRIVATE_RUNTIME_MODE))
        .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.path)
        .arg("--json")
        .args(["agent", "run", "show", RUN_ID])
        .env("GITVANE_DATA_DIR", fixture.temp.path().join("app-data"))
        .env("GITVANE_DAEMON_RUNTIME_BASE", &runtime_base)
        .env_remove("GITVANE_DAEMON_RUNTIME_DIR")
        .output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_failure(&reply, "agent_run_isolation_unavailable", "refused");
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
async fn headless_detail_reports_guest_exit_diagnostic_and_relay_reason() {
    let fixture = run_fixture().await;
    let run_id = AgentRunId::from_bytes([CLI_EXIT_RUN_SEED; 16]);
    fixture.services.admit_queued_for_test(request_for(&fixture, run_id)).await.unwrap();
    let current = fixture.store.get_agent_run(run_id).await.unwrap();
    let failure = RunFailure::AgentCliExited {
        code: GUEST_CLI_FAILURE_EXIT_CODE,
        diagnostic: Some(CliExitDiagnostic::try_from(CLI_EXIT_TEST_DIAGNOSTIC.to_owned()).unwrap()),
        stderr_tail: Some(
            shared_types::agent_runtime::CliStderrTail::try_from(
                "connection failed\nrequest terminated".to_owned(),
            )
            .expect("stderr tail"),
        ),
        relay_reason: Some(RelayEndReason::Eof),
    };
    let mut failed = current.clone();
    failed.run.state = RunState::Failed;
    failed.run.failure = Some(failure.clone());
    failed.run.revision += 1;
    failed.run.updated_at_ms += 1;
    failed.ended_at_ms = Some(failed.run.updated_at_ms);
    let step = AgentRunStep {
        run_id,
        sequence: failed.run.revision + 1,
        event_sequence: 0,
        attempt: failed.run.attempt,
        revision: failed.run.revision,
        run_state: RunState::Failed,
        kind: RunStepKind::Reconcile,
        state: RunStepState::Failed,
        started_at_ms: failed.run.updated_at_ms,
        finished_at_ms: Some(failed.run.updated_at_ms),
        failure: Some(failure),
    };
    fixture.store.transition_agent_run(run_id, current.run.revision, failed, step).await.unwrap();
    let runtime_base = fixture.repository.temp.path().join("empty-runtime-base");
    std::fs::create_dir(&runtime_base).unwrap();
    std::fs::set_permissions(&runtime_base, std::fs::Permissions::from_mode(PRIVATE_RUNTIME_MODE))
        .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.repository.path)
        .args(["agent", "run", "detail", &run_id.to_hex()])
        .env("GITVANE_DATA_DIR", &fixture.root)
        .env("GITVANE_DAEMON_RUNTIME_BASE", &runtime_base)
        .env_remove("GITVANE_DAEMON_RUNTIME_DIR")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(CLI_COMMAND_SUCCESS_EXIT_CODE));
    let text = std::str::from_utf8(&output.stdout).unwrap();
    assert!(text.contains(&format!("agent-cli-exited\t{GUEST_CLI_FAILURE_EXIT_CODE}")));
    assert!(text.contains(&format!("diagnostic\t{CLI_EXIT_TEST_DIAGNOSTIC}")));
    assert!(text.contains("stderr-tail\tconnection failed\\nrequest terminated"));
    assert!(text.contains("relay-end\tEof"));
}

#[tokio::test]
async fn headless_show_list_and_replay_refuse_recorded_runs() {
    let fixture = run_fixture().await;
    let run_id = AgentRunId::from_bytes([RECORDED_RUN_SEED; 16]);
    let started = run_command(
        &fixture,
        RunCommand::Start {
            request: serde_json::to_string(&request_for(&fixture, run_id)).unwrap(),
            model: None,
        },
    )
    .await;
    let run: AgentRun = serde_json::from_value(started.result).unwrap();
    assert_eq!(fixture.store.get_agent_run(run_id).await.unwrap().run, run);
    let runtime_base = fixture.repository.temp.path().join("empty-runtime-base");
    std::fs::create_dir(&runtime_base).unwrap();
    std::fs::set_permissions(&runtime_base, std::fs::Permissions::from_mode(PRIVATE_RUNTIME_MODE))
        .unwrap();
    let run_id_text = run_id.to_hex();
    for arguments in [vec!["show", &run_id_text], vec!["list"], vec!["replay"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--repo")
            .arg(&fixture.repository.path)
            .arg("--json")
            .args(["agent", "run"])
            .args(arguments)
            .env("GITVANE_DATA_DIR", &fixture.root)
            .env("GITVANE_DAEMON_RUNTIME_BASE", &runtime_base)
            .env_remove("GITVANE_DAEMON_RUNTIME_DIR")
            .output()
            .unwrap();
        let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_failure(&reply, "agent_run_isolation_unavailable", "refused");
    }
    fixture.services.cancel(run_id, run.revision).await.unwrap();
}

#[test]
fn stopped_daemon_reports_typed_remote_session_unavailable() {
    let runtime = tempfile::tempdir().unwrap();
    std::fs::set_permissions(runtime.path(), std::fs::Permissions::from_mode(PRIVATE_RUNTIME_MODE))
        .unwrap();
    std::fs::write(runtime.path().join("token"), [71; 32]).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--remote")
        .arg(runtime.path())
        .args(["--grant", "Fixture repository", "--json", "agent", "run", "list"])
        .output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_failure(&reply, "remote_session_unavailable", "unavailable");
    let fixture = common::repository();
    let request = AgentRunRequest::new(
        AgentRunId::from_bytes([NO_ACCOUNTS_RUN_SEED; 16]),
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
        .env("GITVANE_DAEMON_RUNTIME_DIR", runtime.path())
        .output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_failure(&reply, "agent_run_isolation_unavailable", "refused");
}

#[test]
fn agent_stats_without_host_returns_typed_repository_unavailable() {
    let repository = common::repository();
    let runtime = tempfile::tempdir().unwrap();
    std::fs::set_permissions(runtime.path(), std::fs::Permissions::from_mode(PRIVATE_RUNTIME_MODE))
        .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&repository.path)
        .arg("--json")
        .args(["agents", "stats"])
        .env("GITVANE_DAEMON_RUNTIME_DIR", runtime.path())
        .output()
        .unwrap();
    assert!(output.status.success());
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["result"]["state"], "repositoryUnavailable");
}

#[test]
fn agent_stats_with_missing_repository_returns_typed_repository_unavailable() {
    let directory = tempfile::tempdir().unwrap();
    let missing = directory.path().join("missing-repository");
    let commands: [&[&str]; 2] = [&["agents", "stats"], &["agents", "run", "stats"]];
    let command_population = commands.len();
    assert!(command_population > 0);
    for command in commands {
        let output = Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--repo")
            .arg(&missing)
            .arg("--json")
            .args(command)
            .output()
            .unwrap();
        assert!(output.status.success());
        let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(reply["result"]["state"], "repositoryUnavailable");
    }
}

#[tokio::test]
async fn agent_stats_text_keeps_omitted_token_fields_unreported() {
    let fixture = run_fixture().await;
    let request = request_for(&fixture, AgentRunId::from_bytes([RECORDED_RUN_SEED; 16]));
    let started = run_command(
        &fixture,
        RunCommand::Start { request: serde_json::to_string(&request).unwrap(), model: None },
    )
    .await;
    let run: AgentRun = serde_json::from_value(started.result).unwrap();
    fixture
        .store
        .record_agent_run_usage(
            run.run_id,
            AgentRunUsage {
                input_tokens: Some(0),
                output_tokens: None,
                cached_input_tokens: None,
                cache_creation_input_tokens: None,
                cost_micros_usd: None,
            },
        )
        .await
        .unwrap();
    let output = run_command(&fixture, RunCommand::Stats).await;
    assert!(output.text.contains("0 input tokens"));
    assert!(output.text.contains("not reported output tokens"));
    assert!(output.text.contains("not reported cached input tokens"));
    assert!(output.text.contains("not reported cache creation tokens"));
    let outcome: RepositoryAgentRunStatsOutcome = serde_json::from_value(output.result).unwrap();
    let RepositoryAgentRunStatsOutcome::Ready(stats) = outcome else {
        panic!("expected repository statistics");
    };
    let population = stats.by_agent_type.len();
    assert!(population >= 1);
    assert_eq!(stats.by_agent_type[0].input_tokens, Some(0));
    assert_eq!(stats.by_agent_type[0].output_tokens, None);
    assert_eq!(stats.by_agent_type[0].cached_input_tokens, None);
    assert_eq!(stats.by_agent_type[0].cache_creation_input_tokens, None);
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

#[tokio::test]
async fn run_show_exposes_persisted_validation_reason() {
    const REASON: &str = "worker profile contains an invalid environment name";
    let fixture = run_fixture().await;
    let request = request_for(&fixture, AgentRunId::from_bytes([12; 16]));
    let started = run_command(
        &fixture,
        RunCommand::Start {
            request: serde_json::to_string(&request).expect("request"),
            model: None,
        },
    )
    .await;
    let run: AgentRun = serde_json::from_value(started.result).expect("started run");
    let current = fixture.store.get_agent_run(run.run_id).await.expect("stored run");
    let mut failed = current.clone();
    failed.run.state = RunState::Failed;
    failed.run.revision += 1;
    failed.run.updated_at_ms += 1;
    failed.run.failure = Some(RunFailure::Validation { reason: REASON.to_owned() });
    failed.ended_at_ms = Some(failed.run.updated_at_ms);
    let step = AgentRunStep {
        run_id: run.run_id,
        sequence: failed.run.revision + 1,
        event_sequence: 0,
        attempt: failed.run.attempt,
        revision: failed.run.revision,
        run_state: RunState::Failed,
        kind: RunStepKind::Reconcile,
        state: RunStepState::Failed,
        started_at_ms: failed.run.updated_at_ms,
        finished_at_ms: Some(failed.run.updated_at_ms),
        failure: failed.run.failure.clone(),
    };
    fixture
        .store
        .transition_agent_run(run.run_id, current.run.revision, failed, step)
        .await
        .expect("failed run transition");
    let shown = run_command(&fixture, RunCommand::Show { run_id: run.run_id.to_hex() }).await;
    assert!(shown.text.contains(REASON));
    let stored: AgentRun = serde_json::from_value(shown.result).expect("shown run");
    assert_eq!(stored.failure, Some(RunFailure::Validation { reason: REASON.to_owned() }));
}

async fn assert_injected_run_access(fixture: &RunFixture, run: &AgentRun) {
    let author = run_with_services(
        RunCommand::Author { run_id: run.run_id.to_hex() },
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
async fn run_detail_text_includes_egress_decisions_and_overflow() {
    let fixture = run_fixture().await;
    let request = request_for(&fixture, AgentRunId::from_bytes([3; 16]));
    let started = run_command(
        &fixture,
        RunCommand::Start { request: serde_json::to_string(&request).unwrap(), model: None },
    )
    .await;
    let run: AgentRun = serde_json::from_value(started.result).unwrap();
    let capacity = usize::try_from(store::AGENT_EGRESS_DENIAL_KEYS_PER_RUN_MAX).unwrap();
    assert!(capacity > 1);
    let first = EgressHost::try_from("first.example.test".to_owned()).unwrap();
    for _ in 0..2 {
        record_egress_denial(
            Arc::clone(&fixture.store),
            run.run_id,
            &first,
            EgressDenyReason::HostNotAllowed,
        )
        .await
        .unwrap();
    }
    for index in 1..=capacity {
        let host = EgressHost::try_from(format!("blocked-{index}.example.test")).unwrap();
        record_egress_denial(
            Arc::clone(&fixture.store),
            run.run_id,
            &host,
            EgressDenyReason::HostNotAllowed,
        )
        .await
        .unwrap();
    }
    let allowed = EgressHost::try_from("allowed.example.test".to_owned()).unwrap();
    let allowed_capacity = usize::try_from(store::AGENT_EGRESS_ALLOWED_PER_RUN_MAX).unwrap();
    assert!(allowed_capacity > 0);
    for _ in 0..=allowed_capacity {
        record_egress_allowed(Arc::clone(&fixture.store), run.run_id, &allowed, 201, 37)
            .await
            .unwrap();
    }
    let output = run_command(
        &fixture,
        RunCommand::Detail {
            run_id: run.run_id.to_hex(),
            after_step_sequence: None,
            after_artifact_id: None,
            limit: store::AGENT_RUN_PAGE_LIMIT,
        },
    )
    .await;
    assert_bounded(&output);
    assert!(output.text.contains("first.example.test"));
    assert!(output.text.contains("egress-denied-overflow\t1"));
    assert!(output.text.contains("egress-allowed-overflow\t1"));
    assert!(output.text.contains("egress-allowed\tallowed.example.test\t201\t37\t"));
    let detail: AgentRunDetail = serde_json::from_value(output.result).unwrap();
    assert!(!detail.egress_denials.is_empty());
    let coalesced = detail
        .egress_denials
        .iter()
        .find(|denial| denial.host == first.as_str())
        .expect("coalesced denial");
    assert_eq!(coalesced.count, 2);
    assert_eq!(detail.egress_denial_overflow, 1);
    assert_eq!(detail.egress_allowed.len(), allowed_capacity);
    assert_eq!(detail.egress_allowed_overflow, 1);
    fixture.services.cancel(run.run_id, detail.run.revision).await.unwrap();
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
        RunCommand::Author { run_id: run_id.to_hex() },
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

#[tokio::test]
async fn author_returns_repository_unavailable_after_selected_repository_disappears() {
    let fixture = run_fixture().await;
    let run_id = AgentRunId::from_bytes([UNAVAILABLE_AUTHOR_RUN_SEED; 16]);
    fixture.services.admit_queued_for_test(request_for(&fixture, run_id)).await.unwrap();
    std::fs::rename(
        &fixture.repository.path,
        fixture.repository.temp.path().join(MOVED_REPOSITORY),
    )
    .unwrap();
    let output = run_command(&fixture, RunCommand::Author { run_id: run_id.to_hex() }).await;
    let artifact: AuthorArtifact = serde_json::from_value(output.result).unwrap();
    assert_eq!(
        artifact,
        AuthorArtifact::Unavailable {
            reason: AuthorArtifactUnavailableReason::RepositoryUnavailable,
        }
    );
}

#[tokio::test]
async fn headless_cancel_maps_foreign_claim_conflicts_to_host_unavailable() {
    let fixture = run_fixture().await;
    let run_id = AgentRunId::from_bytes([CLAIMED_CANCEL_RUN_SEED; 16]);
    let queued =
        fixture.services.admit_queued_for_test(request_for(&fixture, run_id)).await.unwrap();
    let admitted = fixture.store.get_agent_run(run_id).await.unwrap();
    assert_eq!(admitted.run.state, RunState::Queued);
    assert!(admitted.owner_instance_id.is_none());
    let running = fixture.services.submit(request_for(&fixture, run_id)).await.unwrap();
    assert_eq!(running.state, RunState::Running);
    assert!(fixture.store.get_agent_run(run_id).await.unwrap().owner_instance_id.is_some());
    let headless = RunServices::new_isolated_no_accounts(
        fixture.local.scope(),
        Arc::clone(&fixture.store),
        GitScheduler::new(Default::default()).unwrap(),
        Arc::new(
            agents::LeaseService::new(
                DEFAULT_RUN_CAPACITY,
                Arc::new(agents::SystemLeaseClock::default()),
            )
            .unwrap(),
        ),
        DEFAULT_RUN_CAPACITY,
        RunLaunchConfig::from_host_environment(),
    )
    .unwrap();
    for revision in [queued.revision, running.revision] {
        let error =
            cancel_headless_queued(admitted.clone(), fixture.store.as_ref(), &headless, revision)
                .await
                .unwrap_err();
        assert_eq!(error.code(), "agent_run_isolation_unavailable");
        assert_eq!(fixture.store.get_agent_run(run_id).await.unwrap().run, running);
    }
    fixture.services.cancel(run_id, running.revision).await.unwrap();
}

#[tokio::test]
async fn artifact_after_first_detail_page_is_read_by_its_run_id() {
    let fixture = run_fixture().await;
    let run_id = AgentRunId::from_bytes([PAGED_ARTIFACT_RUN_SEED; 16]);
    let run = fixture.services.admit_queued_for_test(request_for(&fixture, run_id)).await.unwrap();
    let history = AgentHistoryService::new(Arc::clone(&fixture.store), fixture.root.clone());
    let source = history
        .record_artifact(
            run_id,
            None,
            PAGED_ARTIFACT_KIND.to_owned(),
            PAGED_ARTIFACT_BYTES.to_vec(),
            run.created_at_ms,
        )
        .await
        .unwrap();
    let artifact_root = fixture.root.join("agent-artifacts");
    let database = store::sql_database_path(&fixture.root);
    let mut connection =
        diesel::sqlite::SqliteConnection::establish(&database.to_string_lossy()).unwrap();
    let mut inserted = 0;
    let mut candidate = 0;
    while inserted < ARTIFACT_PAGE_FILLER_COUNT {
        let id = format!("{candidate:032x}");
        candidate += 1;
        if id == source.id {
            continue;
        }
        std::fs::copy(artifact_root.join(&source.id), artifact_root.join(&id)).unwrap();
        diesel::sql_query(LATE_ARTIFACT_INSERT)
            .bind::<Text, _>(&id)
            .bind::<Text, _>(run_id.to_hex())
            .bind::<Text, _>(PAGED_ARTIFACT_KIND)
            .bind::<Text, _>(&id)
            .bind::<Text, _>(&source.sha256_hex)
            .bind::<BigInt, _>(i64::try_from(source.size_bytes).unwrap())
            .bind::<BigInt, _>(run.created_at_ms)
            .execute(&mut connection)
            .unwrap();
        inserted += 1;
    }
    std::fs::copy(artifact_root.join(&source.id), artifact_root.join(LATE_ARTIFACT_ID)).unwrap();
    diesel::sql_query(LATE_ARTIFACT_INSERT)
        .bind::<Text, _>(LATE_ARTIFACT_ID)
        .bind::<Text, _>(run_id.to_hex())
        .bind::<Text, _>(PAGED_ARTIFACT_KIND)
        .bind::<Text, _>(LATE_ARTIFACT_ID)
        .bind::<Text, _>(&source.sha256_hex)
        .bind::<BigInt, _>(i64::try_from(source.size_bytes).unwrap())
        .bind::<BigInt, _>(run.created_at_ms)
        .execute(&mut connection)
        .unwrap();
    let first = history.detail(run_id, None, None, store::AGENT_RUN_PAGE_LIMIT).await.unwrap();
    assert_eq!(first.artifacts.len(), ARTIFACT_PAGE_FILLER_COUNT);
    assert!(first.next_artifact_id.is_some());
    assert!(!first.artifacts.iter().any(|artifact| artifact.id == LATE_ARTIFACT_ID));
    let output = run_command(
        &fixture,
        RunCommand::Artifact {
            run_id: run_id.to_hex(),
            artifact_id: LATE_ARTIFACT_ID.to_owned(),
            offset: 0,
            max_bytes: ARTIFACT_CHUNK_BYTES,
        },
    )
    .await;
    let chunk: AgentArtifactChunk = serde_json::from_value(output.result).unwrap();
    assert_eq!(chunk.bytes, PAGED_ARTIFACT_BYTES);
}

#[test]
fn model_snapshot_works_without_a_repository() {
    let directory = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--json")
        .args(["agent", "model", "snapshot"])
        .current_dir(directory.path())
        .env("GITVANE_DATA_DIR", directory.path().join("app-data"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["command"], "agent.model.snapshot");
    assert!(reply["result"]["accounts"].as_array().unwrap().is_empty());
    let human = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["agent", "model", "snapshot"])
        .current_dir(directory.path())
        .env("GITVANE_DATA_DIR", directory.path().join("app-data"))
        .output()
        .unwrap();
    assert!(human.status.success(), "{}", String::from_utf8_lossy(&human.stderr));
    assert!(human.stdout.ends_with(b"\n"));
    assert!(human.stdout.contains(&b'\t'));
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

#[derive(QueryableByName)]
struct RetentionSampleCount {
    #[diesel(sql_type = BigInt)]
    count: i64,
}

#[test]
fn model_retention_set_waits_until_more_than_one_tick_of_history_is_deleted() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("app-data");
    let store = open_app_sql_store(&root).unwrap();
    crate::common::close_gui_owner(&store, &root);
    drop(store);
    let database = store::sql_database_path(&root);
    let mut connection =
        diesel::sqlite::SqliteConnection::establish(&database.to_string_lossy()).unwrap();
    diesel::sql_query(
        "WITH RECURSIVE samples(id) AS (SELECT 1 UNION ALL SELECT id + 1 FROM samples WHERE id < ?) INSERT INTO model_pool_capacity_samples (observed_at_ms, eligible_slots, cooling_slots) SELECT id, 1, 0 FROM samples",
    )
    .bind::<BigInt, _>(i64::from(RETENTION_SAMPLE_COUNT))
    .execute(&mut connection)
    .unwrap();
    let seeded: RetentionSampleCount =
        diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_capacity_samples")
            .get_result(&mut connection)
            .unwrap();
    assert_eq!(seeded.count, i64::from(RETENTION_SAMPLE_COUNT));
    drop(connection);

    let settings = shared_types::agent_history::PoolHistoryRetentionSettings {
        capacity_sample_limit: RETAINED_SAMPLE_COUNT as u32,
        ..store::DEFAULT_POOL_HISTORY_RETENTION
    };
    let input = serde_json::to_string(&settings).unwrap();
    let set = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["--json", "agent", "model", "retention", "set", "--settings", &input])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &root)
        .output()
        .unwrap();
    assert!(set.status.success(), "{}", String::from_utf8_lossy(&set.stderr));
    let reply: serde_json::Value = serde_json::from_slice(&set.stdout).unwrap();
    assert_eq!(reply["result"]["sweep"]["status"], "completed");

    let mut connection =
        diesel::sqlite::SqliteConnection::establish(&database.to_string_lossy()).unwrap();
    let retained: RetentionSampleCount =
        diesel::sql_query("SELECT COUNT(*) AS count FROM model_pool_capacity_samples")
            .get_result(&mut connection)
            .unwrap();
    assert_eq!(retained.count, RETAINED_SAMPLE_COUNT);
}

#[test]
fn model_retention_show_reads_failed_sweep_from_a_fresh_store() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("app-data");
    let store = open_app_sql_store(&root).unwrap();
    let settings = store.load_pool_history_retention().unwrap();
    let (_, generation) = store.begin_pool_history_retention_sweep(settings).unwrap();
    store
        .finish_pool_history_retention_sweep(
            generation,
            shared_types::agent_history::PoolHistoryRetentionSweepStatus::Failed {
                reason: "agent_history_storage_unavailable".to_owned(),
            },
        )
        .unwrap();
    crate::common::close_gui_owner(&store, &root);
    drop(store);

    let show = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["--json", "agent", "model", "retention", "show"])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &root)
        .output()
        .unwrap();
    assert!(show.status.success(), "{}", String::from_utf8_lossy(&show.stderr));
    let reply: serde_json::Value = serde_json::from_slice(&show.stdout).unwrap();
    assert_eq!(reply["result"]["sweep"]["status"], "failed");
    assert_eq!(reply["result"]["sweep"]["reason"], "agent_history_storage_unavailable");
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
fn model_retention_set_refuses_a_remote_target_before_opening_local_storage() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("app-data");
    let settings = serde_json::to_string(&store::DEFAULT_POOL_HISTORY_RETENTION).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--remote")
        .arg(directory.path())
        .args([
            "--grant",
            "fixture",
            "--json",
            "agent",
            "model",
            "retention",
            "set",
            "--settings",
            &settings,
        ])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &root)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_failure(&reply, "agent_run_isolation_unavailable", "refused");
    assert!(!root.exists());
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
async fn headless_start_without_accounts_reports_host_unavailable() {
    let fixture = common::repository();
    let root = fixture.temp.path().join("app-data");
    let run_id = AgentRunId::from_bytes([NO_ACCOUNTS_RUN_SEED; 16]);
    let request = AgentRunRequest::new(
        run_id,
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
        .output()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_failure(&reply, "agent_run_isolation_unavailable", "refused");
    assert!(!root.exists());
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

fn headless_control(
    fixture: &RunFixture,
    action: &str,
    run_id: AgentRunId,
    revision: u64,
) -> serde_json::Value {
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(&fixture.repository.path)
        .arg("--json")
        .args(["agent", "run", action, &run_id.to_hex(), "--revision"])
        .arg(revision.to_string())
        .env("GITVANE_DATA_DIR", &fixture.root)
        .output()
        .unwrap();
    serde_json::from_slice(&output.stdout).unwrap()
}

#[tokio::test]
async fn headless_controls_return_idempotent_states_and_transition_errors() {
    let fixture = run_fixture().await;
    let run_id = AgentRunId::from_bytes([HEADLESS_IDEMPOTENT_RUN_SEED; 16]);
    let started = run_command(
        &fixture,
        RunCommand::Start {
            request: serde_json::to_string(&request_for(&fixture, run_id)).unwrap(),
            model: None,
        },
    )
    .await;
    let running: AgentRun = serde_json::from_value(started.result).unwrap();
    let stale = headless_control(&fixture, "cancel", run_id, running.revision + 1);
    assert_failure(&stale, "agent_run_already_admitted", "conflict");

    let paused =
        tokio::time::timeout(TEST_DEADLINE, fixture.services.pause(run_id, running.revision))
            .await
            .unwrap()
            .unwrap();
    let repeated_pause = headless_control(&fixture, "pause", run_id, paused.revision);
    assert_eq!(repeated_pause["status"], "success", "{repeated_pause}");
    assert_eq!(repeated_pause["result"]["state"], "paused");
    assert_eq!(repeated_pause["result"]["revision"], paused.revision);

    let cancelled = headless_control(&fixture, "cancel", run_id, paused.revision);
    assert_eq!(cancelled["status"], "success", "{cancelled}");
    assert_eq!(cancelled["result"]["state"], "cancelled");
    let cancelled_revision = cancelled["result"]["revision"].as_u64().unwrap();
    let repeated_cancel = headless_control(&fixture, "cancel", run_id, cancelled_revision);
    assert_eq!(repeated_cancel["status"], "success", "{repeated_cancel}");
    assert_eq!(repeated_cancel["result"]["state"], "cancelled");
    assert_eq!(repeated_cancel["result"]["revision"], cancelled_revision);

    let invalid_pause = headless_control(&fixture, "pause", run_id, cancelled_revision);
    assert_failure(&invalid_pause, "agent_run_invalid_transition", "refused");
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
async fn artifact_text_mode_prints_the_recorded_content() {
    let fixture = run_fixture().await;
    let (run_id, artifact_id) = record_text_artifact(&fixture, TEXT_ARTIFACT_LOG.as_bytes()).await;
    let output =
        run_command(&fixture, artifact_command(run_id, &artifact_id, ARTIFACT_CHUNK_BYTES)).await;
    assert_eq!(
        output.text,
        format!(
            "{artifact_id}\t0\t{} bytes\teof=true\n{TEXT_ARTIFACT_ESCAPED}",
            TEXT_ARTIFACT_LOG.len()
        )
    );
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

#[tokio::test]
async fn artifact_text_mode_refuses_content_that_is_not_utf8() {
    let fixture = run_fixture().await;
    let (run_id, artifact_id) = record_text_artifact(&fixture, INVALID_ARTIFACT_BYTES).await;
    let refusal = run_with_services(
        artifact_command(run_id, &artifact_id, ARTIFACT_CHUNK_BYTES),
        &fixture.local,
        Arc::clone(&fixture.store),
        &fixture.services,
    )
    .await
    .unwrap_err();
    assert_eq!(refusal.code(), "validation");
    assert!(refusal.message().contains(INVALID_ARTIFACT_OFFSET));
}

#[tokio::test]
async fn artifact_text_mode_stops_before_a_character_split_by_the_chunk_limit() {
    let fixture = run_fixture().await;
    let (run_id, artifact_id) = record_text_artifact(&fixture, SPLIT_ARTIFACT_LOG.as_bytes()).await;
    let output =
        run_command(&fixture, artifact_command(run_id, &artifact_id, SPLIT_ARTIFACT_PREFIX_BYTES))
            .await;
    assert_eq!(output.text, format!("{artifact_id}\t0\t1 bytes\teof=false\na"));
    let chunk: AgentArtifactChunk = serde_json::from_value(output.result).unwrap();
    assert_eq!(chunk.bytes.len(), SPLIT_ARTIFACT_PREFIX_BYTES as usize);

    let partial = run_command(
        &fixture,
        RunCommand::Artifact {
            run_id: run_id.to_hex(),
            artifact_id: artifact_id.clone(),
            offset: 1,
            max_bytes: 1,
        },
    )
    .await;
    assert_eq!(partial.text, format!("{artifact_id}\t1\t0 bytes\teof=false"));
    let partial: AgentArtifactChunk = serde_json::from_value(partial.result).unwrap();
    assert_eq!(partial.bytes.len(), 1);

    let completed = run_command(
        &fixture,
        RunCommand::Artifact {
            run_id: run_id.to_hex(),
            artifact_id: artifact_id.clone(),
            offset: 1,
            max_bytes: 2,
        },
    )
    .await;
    assert_eq!(completed.text, format!("{artifact_id}\t1\t2 bytes\teof=true\n\u{e9}"));
}

#[tokio::test]
async fn artifact_text_mode_refuses_malformed_sequence_after_a_chunk_boundary() {
    let fixture = run_fixture().await;
    let (run_id, artifact_id) =
        record_text_artifact(&fixture, MALFORMED_SPLIT_ARTIFACT_BYTES).await;
    let refusal = run_with_services(
        artifact_command(run_id, &artifact_id, 1),
        &fixture.local,
        Arc::clone(&fixture.store),
        &fixture.services,
    )
    .await
    .unwrap_err();
    assert_eq!(refusal.code(), "validation");
    assert!(refusal.message().contains(MALFORMED_SPLIT_ARTIFACT_OFFSET));
}

#[tokio::test]
async fn artifact_text_mode_bounds_escaped_content_and_resumes_at_displayed_offset() {
    let fixture = run_fixture().await;
    let (run_id, artifact_id) =
        record_text_artifact(&fixture, &vec![0; ARTIFACT_CHUNK_BYTES as usize]).await;
    let output =
        run_command(&fixture, artifact_command(run_id, &artifact_id, ARTIFACT_CHUNK_BYTES)).await;
    assert!(output.text.len() <= ARTIFACT_CHUNK_BYTES as usize + MAX_HUMAN_OUTPUT_BYTES);
    let (header, rendered) = output.text.split_once('\n').unwrap();
    let displayed_bytes: usize =
        header.split('\t').nth(2).unwrap().strip_suffix(" bytes").unwrap().parse().unwrap();
    assert!(displayed_bytes > 0);
    assert!(displayed_bytes < ARTIFACT_CHUNK_BYTES as usize);
    assert!(header.ends_with("eof=false"));
    assert_eq!(rendered, "\\u{0}".repeat(displayed_bytes));
    let chunk: AgentArtifactChunk = serde_json::from_value(output.result).unwrap();
    assert_eq!(chunk.bytes.len(), ARTIFACT_CHUNK_BYTES as usize);
    assert!(chunk.eof);

    let resumed = run_command(
        &fixture,
        RunCommand::Artifact {
            run_id: run_id.to_hex(),
            artifact_id,
            offset: displayed_bytes as u64,
            max_bytes: 1,
        },
    )
    .await;
    assert!(resumed.text.ends_with("\\u{0}"));
}
