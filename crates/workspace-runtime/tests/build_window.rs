use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use jiff::Timestamp;
use shared_errors::{Error, FlowRejection, Result};
use shared_types::flow::{FlowExecution, FlowNode};
use shared_types::multiplan::{
    Multiplan, MultiplanBuildWindow, MultiplanCiStatus, MultiplanGroup, MultiplanPr,
    MultiplanPrSource, MultiplanPrStatus, MultiplanRepository, MultiplanRepositoryState,
    MultiplanSize, MultiplanSnapshot,
};
use workspace_runtime::build_window::{run_all_due_builds, window_open};
use workspace_runtime::flow_execution::{FlowNodeResult, FlowNodeRunner, FlowProgress};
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
fn window_opens_at_start_and_closes_at_end() {
    let window = window("UTC", "09:00", Some("17:00"), &ALL_DAYS);
    assert!(!open(&window, "2026-06-10T08:59:00Z"));
    assert!(open(&window, "2026-06-10T09:00:00Z"));
    assert!(open(&window, "2026-06-10T16:59:00Z"));
    assert!(!open(&window, "2026-06-10T17:00:00Z"));
    let disabled = MultiplanBuildWindow { enabled: false, ..window };
    assert!(!open(&disabled, "2026-06-10T10:00:00Z"));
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
            .upsert_repository(store::RepositoryRecord {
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
        let report = run_all_due_builds(
            Arc::clone(&self.store),
            &|_: &str| Ok(Arc::clone(&runner)),
            &self.scope,
            at(instant),
        )
        .await
        .expect("tick");
        assert!(report.failures.is_empty());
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
    fn execute<'a>(
        &'a self,
        _node: &'a FlowNode,
        _execution: &'a mut FlowExecution,
        _progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<FlowNodeResult>> + Send + 'a>> {
        Box::pin(async move {
            let outcome = self.results.lock().expect("results").pop_front().expect("result")?;
            Ok(FlowNodeResult::new(outcome))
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
async fn repeated_ticks_never_start_a_build_twice() {
    let fixture = Fixture::new(Some(window("UTC", "00:00", None, &ALL_DAYS))).await;
    let runner = Runner::new(
        [Err(Error::Flow { reason: FlowRejection::Package })]
            .into_iter()
            .chain(RUN_OUTCOMES.into_iter().map(Ok))
            .collect(),
    );
    let started = [
        fixture.tick(&runner, "2026-06-10T01:00:00Z").await,
        fixture.tick(&runner, "2026-06-10T01:01:00Z").await,
        fixture.tick(&runner, "2026-06-10T01:02:00Z").await,
    ];
    assert_eq!(started, [1, 1, 0]);
    assert_eq!(fixture.attempts(FIRST).await, 2);
    assert_eq!(fixture.attempts(SECOND).await, 0);
}

#[tokio::test]
async fn a_programme_without_a_window_never_starts_builds() {
    let fixture = Fixture::new(None).await;
    assert_eq!(fixture.tick(&Runner::succeeding(), "2026-06-10T01:00:00Z").await, 0);
    assert_eq!(fixture.attempts(FIRST).await, 0);
}

#[tokio::test]
async fn build_window_reports_skipped_approved_content_without_restarting_it() {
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
    let mut snapshot = store::load_multiplan(&fixture.store, MULTIPLAN).unwrap().unwrap();
    let revision = snapshot.multiplan.revision;
    snapshot.multiplan.revision += 1;
    snapshot.prs.iter_mut().find(|pr| pr.id == FIRST).unwrap().status =
        MultiplanPrStatus::NotStarted;
    store::save_multiplan_at_revision(&fixture.store, snapshot, Some(revision)).unwrap();
    let runner: Arc<dyn FlowNodeRunner> = Runner::succeeding();
    let report = run_all_due_builds(
        Arc::clone(&fixture.store),
        &|_| Ok(Arc::clone(&runner)),
        &fixture.scope,
        at("2026-06-10T01:01:00Z"),
    )
    .await
    .unwrap();
    assert_eq!(report.skipped, vec![(MULTIPLAN.to_owned(), FIRST.to_owned())]);
    assert_eq!(fixture.attempts(FIRST).await, 1);
    assert_eq!(report.started.len(), 1);
}
