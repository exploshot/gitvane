use crate::record_seed::SeedStore;

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use jiff::tz::TimeZone;
use jiff::{Span, Timestamp};
use shared_errors::{AgentRunError, Error, FlowRejection, Result};
use shared_types::agent_runtime::AgentRunId;
use shared_types::flow::{
    FlowDefinition, FlowExecution, FlowExecutionState, FlowNode, FlowNodeRunRole,
};
use shared_types::multiplan::{
    Multiplan, MultiplanBuildWindow, MultiplanCiStatus, MultiplanGroup, MultiplanPr,
    MultiplanPrSource, MultiplanPrStatus, MultiplanRepository, MultiplanRepositoryState,
    MultiplanSize, MultiplanSnapshot,
};
use workspace_runtime::build_window::{run_all_due_builds, window_open};
use workspace_runtime::flow_execution::{FlowNodeResult, FlowNodeRunner, FlowProgress};
use workspace_runtime::flow_service::FlowService;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::{flows, multiplan};

const MULTIPLAN: &str = "window-plan";
const FIRST: &str = "first";
const SECOND: &str = "second";
const REPOSITORY: &str = "11111111111111111111111111111111";
const HASH: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const ALL_DAYS: [i32; 7] = [0, 1, 2, 3, 4, 5, 6];
const FRIDAY: i32 = 4;
const FAILING_ATTEMPTS: usize = 6;
const RUN_OUTCOMES: [&str; 3] = ["completed", "completed", "accepted"];

fn at(text: &str) -> Timestamp {
    text.parse().expect("timestamp")
}

fn window(zone: &str, start: &str, end: Option<&str>, days: &[i32]) -> MultiplanBuildWindow {
    MultiplanBuildWindow {
        multiplan_id: MULTIPLAN.to_owned(),
        zone: zone.to_owned(),
        local_start: start.to_owned(),
        local_end: end.map(str::to_owned),
        days: days.to_vec(),
        enabled: true,
    }
}

fn open(window: &MultiplanBuildWindow, instant: &str) -> bool {
    window_open(window, at(instant)).expect("evaluation")
}

#[test]
fn window_crossing_midnight_belongs_to_the_day_it_starts() {
    let overnight = window("UTC", "22:00", Some("06:00"), &ALL_DAYS);
    assert!(!open(&overnight, "2026-06-10T21:59:00Z"));
    assert!(open(&overnight, "2026-06-10T22:00:00Z"));
    assert!(open(&overnight, "2026-06-11T03:00:00Z"));
    assert!(!open(&overnight, "2026-06-11T06:00:00Z"));
    let friday = window("UTC", "22:00", Some("06:00"), &[FRIDAY]);
    assert!(open(&friday, "2026-06-12T22:30:00Z"));
    assert!(open(&friday, "2026-06-13T03:00:00Z"));
    assert!(!open(&friday, "2026-06-12T03:00:00Z"));
    assert!(!open(&friday, "2026-06-13T22:30:00Z"));
    let open_ended = window("UTC", "22:00", None, &ALL_DAYS);
    assert!(open(&open_ended, "2026-06-10T23:59:00Z"));
    assert!(!open(&open_ended, "2026-06-11T00:00:00Z"));
}

#[test]
fn window_follows_the_zone_across_daylight_saving_changes() {
    let berlin = window("Europe/Berlin", "01:00", Some("04:00"), &ALL_DAYS);
    assert!(!open(&berlin, "2026-03-28T23:59:00Z"));
    assert!(open(&berlin, "2026-03-29T00:00:00Z"));
    assert!(open(&berlin, "2026-03-29T01:30:00Z"));
    assert!(!open(&berlin, "2026-03-29T02:00:00Z"));
    assert!(open(&berlin, "2026-03-30T00:30:00Z"));
    let autumn = window("Europe/Berlin", "01:30", Some("02:30"), &ALL_DAYS);
    assert!(open(&autumn, "2026-10-24T23:30:00Z"));
    assert!(open(&autumn, "2026-10-25T00:29:00Z"));
    assert!(!open(&autumn, "2026-10-25T00:30:00Z"));
    assert!(!open(&autumn, "2026-10-25T01:30:00Z"));
}

struct Fixture {
    _directory: tempfile::TempDir,
    store: Arc<store::SqlStore>,
    scope: RepositoryScope,
}

impl Fixture {
    async fn new(window: Option<MultiplanBuildWindow>) -> Self {
        let directory = tempfile::tempdir().expect("directory");
        let path = directory.path().join("repository");
        let git = git2::Repository::init(&path).expect("repository");
        let store = Arc::new(store::open_app_sql_store(directory.path()).expect("store"));
        let repository = store::RecordId::parse(REPOSITORY).expect("repository ID");
        store
            .seed_repository(store::RepositoryRecord {
                id: repository.clone(),
                canonical_git_dir: store::LocalDirectoryPath::parse(
                    git.path().canonicalize().expect("Git directory").to_str().expect("path"),
                )
                .expect("directory path"),
                display_name: "Fixture".to_owned(),
                last_opened_at: 1,
                pinned_rank: None,
            })
            .await
            .expect("repository record");
        let canonical = path.canonicalize().expect("canonical path");
        store
            .upsert_worktree(store::WorktreeRecord {
                id: store::RecordId::generate().expect("worktree ID"),
                repository_id: repository,
                last_known_path: store::LocalDirectoryPath::parse(
                    canonical.to_str().expect("path"),
                )
                .expect("worktree path"),
                last_seen_at: 1,
                presence: store::WorktreePresence::Present,
            })
            .await
            .expect("worktree");
        let scope = RepositoryScope::default();
        scope
            .grant_repository_identity(
                repository_identity_from_directory(&canonical).expect("identity"),
                &canonical,
                GrantSource::HostConfiguration,
            )
            .expect("grant");
        let mut snapshot = MultiplanSnapshot {
            multiplan: Multiplan {
                id: MULTIPLAN.to_owned(),
                title: "Window".to_owned(),
                revision: 1,
                content_hash: HASH.to_owned(),
                repository_ids: vec![REPOSITORY.to_owned()],
                agent_questions_enabled: false,
                goal: None,
                created_at_ms: 1,
                updated_at_ms: 1,
            },
            groups: vec![MultiplanGroup {
                id: "group".to_owned(),
                multiplan_id: MULTIPLAN.to_owned(),
                label: "Group".to_owned(),
                order: 0,
            }],
            prs: [FIRST, SECOND]
                .into_iter()
                .map(|id| MultiplanPr {
                    id: id.to_owned(),
                    multiplan_id: MULTIPLAN.to_owned(),
                    key: id.to_owned(),
                    source: MultiplanPrSource::Local { branch_ref: format!("refs/heads/{id}") },
                    repository_id: REPOSITORY.to_owned(),
                    repository: MultiplanRepository::unresolved(REPOSITORY),
                    repository_state: MultiplanRepositoryState::Available,
                    group_id: "group".to_owned(),
                    title: id.to_owned(),
                    stack_id: None,
                    stack_position: None,
                    status: MultiplanPrStatus::NotStarted,
                    ci: MultiplanCiStatus::Unknown,
                    live_state: None,
                    content_hash: HASH.to_owned(),
                    steps: Vec::new(),
                    verify_checks: Vec::new(),
                    size: MultiplanSize::S,
                    estimated_minutes: None,
                    updated_at_ms: 1,
                })
                .collect(),
            dependencies: Vec::new(),
            questions: Vec::new(),
            decisions: Vec::new(),
            approvals: Vec::new(),
            read_marks: Vec::new(),
            build_window: window,
        };
        store::refresh_multiplan_content_hashes(&mut snapshot).expect("hashes");
        let hashes = [FIRST, SECOND]
            .map(|id| snapshot.prs.iter().find(|pr| pr.id == id).expect("PR").content_hash.clone());
        store::save_multiplan_at_revision(&store, snapshot, None).expect("multiplan");
        let mut revision = 1;
        for (id, hash) in [FIRST, SECOND].into_iter().zip(hashes) {
            revision = multiplan::approve(&store, MULTIPLAN, id, revision, &hash)
                .expect("approval")
                .multiplan_revision;
        }
        flows::ensure_builtin(&store).await.expect("flow");
        Self { _directory: directory, store, scope }
    }

    async fn tick(&self, runner: &Arc<Runner>, instant: &str) -> usize {
        let runner: Arc<dyn FlowNodeRunner> = Arc::clone(runner) as Arc<dyn FlowNodeRunner>;
        let instant = at(instant);
        let report = run_all_due_builds(
            Arc::clone(&self.store),
            &|_: &str| Ok(Arc::clone(&runner)),
            &self.scope,
            &move || instant,
        )
        .await
        .expect("tick");
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        report.started.len()
    }

    async fn attempts(&self, pr: &str) -> usize {
        self.store
            .list_multiplan_flow_executions(MULTIPLAN.to_owned(), pr.to_owned())
            .await
            .expect("attempts")
            .len()
    }
}

struct Runner {
    results: Mutex<VecDeque<Result<&'static str>>>,
}

impl Runner {
    fn new(results: Vec<Result<&'static str>>) -> Arc<Self> {
        Arc::new(Self { results: Mutex::new(results.into()) })
    }

    fn succeeding() -> Arc<Self> {
        Self::new(RUN_OUTCOMES.into_iter().map(Ok).collect())
    }
}

impl FlowNodeRunner for Runner {
    fn admit_agents(&self, _definition: &FlowDefinition) -> Result<()> {
        if self.results.lock().expect("results").is_empty() {
            return Err(Error::AgentRun { reason: AgentRunError::PoolNoAccounts });
        }
        Ok(())
    }

    fn execute<'a>(
        &'a self,
        _node: &'a FlowNode,
        execution: &'a mut FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<FlowNodeResult>> + Send + 'a>> {
        Box::pin(async move {
            let outcome = self.results.lock().expect("results").pop_front().expect("result");
            if outcome.is_err() {
                let refused = AgentRunId::generate().expect("run ID").to_hex();
                progress
                    .record_run(execution, refused, FlowNodeRunRole::Planner)
                    .await
                    .expect("recorded run");
            }
            Ok(FlowNodeResult::new(outcome?))
        })
    }

    fn integrate<'a>(
        &'a self,
        _execution: &'a FlowExecution,
        _progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
async fn nothing_starts_outside_the_window_and_one_build_starts_inside_it() {
    let fixture = Fixture::new(Some(window("UTC", "22:00", Some("06:00"), &ALL_DAYS))).await;
    let runner = Runner::succeeding();
    assert_eq!(fixture.tick(&runner, "2026-06-10T21:00:00Z").await, 0);
    assert_eq!(fixture.tick(&runner, "2026-06-11T06:00:00Z").await, 0);
    assert_eq!(fixture.attempts(FIRST).await + fixture.attempts(SECOND).await, 0);
    assert_eq!(fixture.tick(&runner, "2026-06-11T02:00:00Z").await, 1);
    assert_eq!(fixture.attempts(FIRST).await, 1);
    assert_eq!(fixture.attempts(SECOND).await, 0);
}

#[tokio::test]
async fn failing_builds_pause_stop_and_do_not_block_each_other() {
    let runner = Runner::new(
        (0..FAILING_ATTEMPTS)
            .map(|_| Err(Error::Flow { reason: FlowRejection::Package }))
            .collect(),
    );
    let observed = observe_window(&runner).await;
    assert_eq!(observed, [(2, 0, 0), (0, 0, 0), (2, 0, 0), (0, 0, 0), (2, 0, 0), (0, 0, 2)]);
}

#[tokio::test]
async fn builds_whose_agent_is_unavailable_stop_after_the_same_attempts() {
    let observed = observe_window(&Runner::new(Vec::new())).await;
    assert_eq!(observed, [(0, 2, 0), (0, 0, 0), (0, 2, 0), (0, 0, 0), (0, 2, 0), (0, 0, 2)]);
}

async fn observe_window(runner: &Arc<Runner>) -> Vec<(usize, usize, usize)> {
    let now = Timestamp::now();
    let start = now
        .checked_sub(Span::new().hours(1))
        .expect("instant")
        .to_zoned(TimeZone::UTC)
        .strftime("%H:%M")
        .to_string();
    let fixture = Fixture::new(Some(window("UTC", &start, Some(&start), &ALL_DAYS))).await;
    let mut observed = Vec::new();
    for minutes in [0, 1, 6, 10, 27, 60] {
        let instant = now.checked_add(Span::new().minutes(minutes)).expect("instant");
        let shared: Arc<dyn FlowNodeRunner> = Arc::clone(runner) as Arc<dyn FlowNodeRunner>;
        let report = run_all_due_builds(
            Arc::clone(&fixture.store),
            &|_: &str| Ok(Arc::clone(&shared)),
            &fixture.scope,
            &move || instant,
        )
        .await
        .expect("tick");
        observed.push((report.started.len(), report.failures.len(), report.stopped.len()));
    }
    assert_eq!(fixture.attempts(FIRST).await, 3);
    assert_eq!(fixture.attempts(SECOND).await, 3);
    observed
}

#[tokio::test]
async fn build_window_does_not_restart_approved_content() {
    let fixture = Fixture::new(Some(window("UTC", "00:00", None, &ALL_DAYS))).await;
    let runner = Runner::succeeding();
    assert_eq!(fixture.tick(&runner, "2026-06-10T01:00:00Z").await, 1);
    let executions = fixture
        .store
        .list_multiplan_flow_executions(MULTIPLAN.to_owned(), FIRST.to_owned())
        .await
        .unwrap();
    assert_eq!(executions.len(), 1);
    let gate = executions[0].package.multiplan_approval.as_ref().unwrap();
    assert!(
        fixture
            .store
            .has_multiplan_build(
                MULTIPLAN.to_owned(),
                FIRST.to_owned(),
                gate.approved_content_hash.clone()
            )
            .await
            .unwrap()
    );
    assert!(
        !fixture
            .store
            .has_multiplan_build(MULTIPLAN.to_owned(), FIRST.to_owned(), HASH.to_owned())
            .await
            .unwrap()
    );
    let runner: Arc<dyn FlowNodeRunner> = Runner::succeeding();
    let stopped = FlowService::new(Arc::clone(&fixture.store), Arc::clone(&runner))
        .stop(executions[0].id.clone(), executions[0].revision)
        .await
        .unwrap();
    assert_eq!(stopped.state, FlowExecutionState::Stopped);
    let report = run_all_due_builds(
        Arc::clone(&fixture.store),
        &|_| Ok(Arc::clone(&runner)),
        &fixture.scope,
        &|| at("2026-06-10T01:01:00Z"),
    )
    .await
    .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert_eq!(fixture.attempts(FIRST).await, 1);
    assert_eq!(fixture.attempts(SECOND).await, 1);
    assert_eq!(report.started.len(), 1);
}

#[tokio::test]
async fn two_callers_at_once_start_a_due_build_once() {
    let fixture = Fixture::new(Some(window("UTC", "00:00", None, &ALL_DAYS))).await;
    let runner = Runner::succeeding();
    let (app, daemon) = tokio::join!(
        fixture.tick(&runner, "2026-06-10T01:00:00Z"),
        fixture.tick(&runner, "2026-06-10T01:00:00Z"),
    );
    assert_eq!(app + daemon, 1);
    assert_eq!(fixture.attempts(FIRST).await, 1);
    assert_eq!(fixture.attempts(SECOND).await, 0);
}
