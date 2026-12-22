#[cfg(unix)]
use std::future::Future;
#[cfg(unix)]
use std::io::{BufRead, BufReader, Read, Write};
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
#[cfg(unix)]
use std::pin::Pin;
#[cfg(unix)]
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
#[cfg(unix)]
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use shared_errors::{Error, FlowRejection};
use shared_types::flow::{
    FlowDefinition, FlowEdge, FlowExecution, FlowExecutionEvent, FlowExecutionState, FlowLimits,
    FlowNode, FlowNodeExecution, FlowNodeSettings, FlowNodeState, FlowNodeType, FlowPackage,
    FlowPosition, FlowSimulation, FlowSimulationEvent,
};
use shared_types::remote_protocol::MAX_RESPONSE_BYTES;
use store::{FLOW_EXECUTION_PAGE_SIZE, MAX_EXECUTION_JSON_BYTES, SqlStore, durable_engine_path};

use crate::sql_support::scratch;

const _: [(); 1] =
    [(); (FLOW_EXECUTION_PAGE_SIZE * MAX_EXECUTION_JSON_BYTES <= MAX_RESPONSE_BYTES / 2) as usize];

#[cfg(unix)]
type FlowLockWait<'a> = Pin<Box<dyn Future<Output = Result<(), Error>> + 'a>>;

fn open_store(directory: &std::path::Path) -> SqlStore {
    store::open_app_sql_store(directory).expect("store")
}

async fn seeded_flow(store: &SqlStore) -> FlowDefinition {
    let flow = definition();
    store.create_flow(flow.clone()).await.expect("create flow");
    store.save_flow_version(flow.id.clone(), |_| Ok(())).await.expect("save flow version");
    flow
}

fn evidence_event() -> FlowExecutionEvent {
    FlowExecutionEvent {
        sequence: 1,
        node_id: "worker".to_owned(),
        state: FlowNodeState::Completed,
        outcome: Some("completed".to_owned()),
        refusal: None,
        attempt: 1,
        at_ms: 11,
    }
}

pub(crate) fn definition() -> FlowDefinition {
    FlowDefinition {
        version: 1,
        id: "flow-example".to_owned(),
        name: "Example".to_owned(),
        limits: FlowLimits { max_parallel_agents: 2, max_steps: 20 },
        nodes: vec![
            FlowNode {
                id: "start".to_owned(),
                kind: FlowNodeType::PackageReceived,
                label: "Start".to_owned(),
                position: FlowPosition { x: 0, y: 0 },
                settings: FlowNodeSettings::default(),
            },
            FlowNode {
                id: "worker".to_owned(),
                kind: FlowNodeType::AgentsRun,
                label: "Worker".to_owned(),
                position: FlowPosition { x: 200, y: 0 },
                settings: FlowNodeSettings {
                    role: Some("Implement".to_owned()),
                    provider: Some("auto".to_owned()),
                    concurrency: Some(1),
                    workspace: Some("isolated".to_owned()),
                    max_attempts: None,
                },
            },
            FlowNode {
                id: "done".to_owned(),
                kind: FlowNodeType::DeliveryCleanup,
                label: "Done".to_owned(),
                position: FlowPosition { x: 400, y: 0 },
                settings: FlowNodeSettings::default(),
            },
        ],
        edges: vec![
            FlowEdge {
                from: "start".to_owned(),
                outcome: "received".to_owned(),
                to: "worker".to_owned(),
            },
            FlowEdge {
                from: "worker".to_owned(),
                outcome: "completed".to_owned(),
                to: "done".to_owned(),
            },
            FlowEdge {
                from: "worker".to_owned(),
                outcome: "failed".to_owned(),
                to: "done".to_owned(),
            },
        ],
    }
}

pub(crate) fn execution(
    flow: &FlowDefinition,
    id: String,
    created_at_ms: i64,
    state: FlowExecutionState,
) -> FlowExecution {
    FlowExecution {
        id,
        flow_id: flow.id.clone(),
        version: 1,
        definition: flow.clone(),
        package: FlowPackage {
            repository_path: "/workspace/flow".to_owned(),
            title: "Example".to_owned(),
            brief: "Example".to_owned(),
            target_branch: "main".to_owned(),
            plan: None,
            multiplan_approval: None,
        },
        multiplan_build_local_pr_id: None,
        plan: Vec::new(),
        state,
        current_node_id: "done".to_owned(),
        revision: 0,
        nodes: Vec::new(),
        events: Vec::new(),
        created_at_ms,
        updated_at_ms: created_at_ms,
    }
}

#[tokio::test]
async fn execution_history_paginates_beyond_one_page() {
    let directory = scratch();
    let store = open_store(directory.path());
    let flow = seeded_flow(&store).await;
    let page_size = i64::try_from(FLOW_EXECUTION_PAGE_SIZE).expect("page size fits integer");
    for index in 0..=page_size {
        let saved =
            execution(&flow, format!("execution-{index:03}"), index, FlowExecutionState::Completed);
        store.create_flow_execution(saved).await.expect("save flow execution");
    }
    let first = store.list_flow_executions_page(flow.id.clone(), 0).await.expect("first page");
    let second = store
        .list_flow_executions_page(
            flow.id.clone(),
            u64::try_from(FLOW_EXECUTION_PAGE_SIZE).expect("page size fits offset"),
        )
        .await
        .expect("second page");
    let all = store.list_flow_executions(flow.id.clone()).await.expect("complete history");
    assert_eq!(first.len(), FLOW_EXECUTION_PAGE_SIZE);
    assert_eq!(second.len(), 1);
    assert_eq!(all.len(), FLOW_EXECUTION_PAGE_SIZE + 1);
    assert_eq!(first[0].id, format!("execution-{page_size:03}"));
    assert_eq!(second[0].id, "execution-000");
    assert_eq!(all[FLOW_EXECUTION_PAGE_SIZE].id, second[0].id);
}

#[tokio::test]
async fn execution_history_of_unknown_flow_is_empty() {
    let directory = scratch();
    let store = open_store(directory.path());
    let missing = definition().id;
    assert!(store.list_flow_executions(missing.clone()).await.expect("history").is_empty());
    assert!(store.list_flow_executions_page(missing, 0).await.expect("page").is_empty());
}

#[tokio::test]
async fn running_execution_recovery_lists_only_running_across_archived_flows() {
    let directory = scratch();
    let store = open_store(directory.path());
    let archived_flow = seeded_flow(&store).await;
    let mut active_flow = definition();
    active_flow.id = "flow-active".to_owned();
    store.create_flow(active_flow.clone()).await.expect("create active flow");
    store.save_flow_version(active_flow.id.clone(), |_| Ok(())).await.expect("active version");
    let page_size = i64::try_from(FLOW_EXECUTION_PAGE_SIZE).expect("page size fits integer");
    for index in 0..=page_size {
        let saved = execution(
            &archived_flow,
            format!("archived-run-{index:03}"),
            index,
            FlowExecutionState::Running,
        );
        store.create_flow_execution(saved).await.expect("save archived execution");
    }
    let active = execution(
        &active_flow,
        "active-run".to_owned(),
        page_size + 1,
        FlowExecutionState::Running,
    );
    store.create_flow_execution(active).await.expect("save active execution");
    let completed = execution(
        &active_flow,
        "completed-run".to_owned(),
        page_size + 2,
        FlowExecutionState::Completed,
    );
    store.create_flow_execution(completed).await.expect("save completed execution");
    store.set_flow_archived(archived_flow.id.clone(), true).await.expect("archive flow");

    let running = store.list_running_flow_executions().await.expect("list running executions");
    assert_eq!(running.len(), FLOW_EXECUTION_PAGE_SIZE + 2);
    assert!(running.iter().all(|item| item.state == FlowExecutionState::Running));
    assert!(running.iter().any(|item| item.id == "archived-run-000"));
    assert!(running.iter().any(|item| item.id == "active-run"));
}

#[tokio::test]
async fn finished_execution_leaves_the_running_index() {
    let directory = scratch();
    let store = open_store(directory.path());
    let flow = seeded_flow(&store).await;
    let original = execution(&flow, "finishing-run".to_owned(), 10, FlowExecutionState::Running);
    store.create_flow_execution(original.clone()).await.expect("create execution");
    assert_eq!(store.list_running_flow_executions().await.expect("running").len(), 1);
    let mut finished = original;
    finished.revision = 1;
    finished.state = FlowExecutionState::Completed;
    finished.events.push(evidence_event());
    store.update_flow_execution(finished, 0).await.expect("finish execution");
    assert!(store.list_running_flow_executions().await.expect("running").is_empty());
}

#[tokio::test]
async fn execution_rejects_rewritten_plan_and_node_evidence() {
    let directory = scratch();
    let store = open_store(directory.path());
    let flow = seeded_flow(&store).await;
    let mut original = execution(&flow, "evidence-run".to_owned(), 10, FlowExecutionState::Running);
    original.plan = vec!["original task".to_owned()];
    original.nodes = vec![FlowNodeExecution {
        node_id: "worker".to_owned(),
        state: FlowNodeState::Waiting,
        attempts: 1,
        started_at_ms: Some(10),
        finished_at_ms: None,
        runs: Vec::new(),
        review_verdicts: vec!["accepted".to_owned()],
        gate_results: vec!["green".to_owned()],
    }];
    store.create_flow_execution(original.clone()).await.expect("create execution");
    let mut changed = original.clone();
    changed.revision = 1;
    changed.events.push(evidence_event());
    let mut rewrites = Vec::new();
    let mut plan = changed.clone();
    plan.plan[0] = "rewritten task".to_owned();
    rewrites.push(plan);
    let mut review = changed.clone();
    review.nodes[0].review_verdicts[0] = "changes_needed".to_owned();
    rewrites.push(review);
    let mut gate = changed;
    gate.nodes[0].gate_results[0] = "red".to_owned();
    rewrites.push(gate);
    assert_eq!(rewrites.len(), 3);
    for rewrite in rewrites {
        assert!(matches!(
            store.update_flow_execution(rewrite, 0).await,
            Err(Error::Flow { reason: FlowRejection::ExecutionChanged })
        ));
    }
    assert_eq!(store.get_flow_execution(original.id.clone()).await.expect("unchanged"), original);
}

#[tokio::test]
async fn execution_rejects_changed_creation_time_without_corrupting_history() {
    let directory = scratch();
    let store = open_store(directory.path());
    let flow = seeded_flow(&store).await;
    let original =
        execution(&flow, "creation-time-run".to_owned(), 10, FlowExecutionState::Running);
    store.create_flow_execution(original.clone()).await.expect("create execution");
    let mut changed = original.clone();
    changed.revision = 1;
    changed.events.push(evidence_event());
    changed.created_at_ms = 11;
    assert!(matches!(
        store.update_flow_execution(changed.clone(), 0).await,
        Err(Error::Flow { reason: FlowRejection::ExecutionChanged })
    ));
    assert_eq!(store.get_flow_execution(original.id.clone()).await.expect("unchanged"), original);
    changed.created_at_ms = original.created_at_ms;
    store.update_flow_execution(changed.clone(), 0).await.expect("update with original time");
    assert_eq!(store.get_flow_execution(original.id.clone()).await.expect("updated"), changed);
}

#[tokio::test]
async fn execution_update_with_stale_revision_is_rejected() {
    let directory = scratch();
    let store = open_store(directory.path());
    let flow = seeded_flow(&store).await;
    let original = execution(&flow, "stale-run".to_owned(), 10, FlowExecutionState::Running);
    store.create_flow_execution(original.clone()).await.expect("create execution");
    let mut first = original.clone();
    first.revision = 1;
    first.events.push(evidence_event());
    store.update_flow_execution(first, 0).await.expect("first update");
    let mut second = original.clone();
    second.revision = 1;
    second.events.push(evidence_event());
    assert!(matches!(
        store.update_flow_execution(second, 0).await,
        Err(Error::Flow { reason: FlowRejection::ExecutionChanged })
    ));
}

#[tokio::test]
async fn duplicate_execution_id_and_unsaved_version_are_rejected() {
    let directory = scratch();
    let store = open_store(directory.path());
    let flow = definition();
    store.create_flow(flow.clone()).await.expect("create flow");
    let unsaved = execution(&flow, "unsaved-run".to_owned(), 10, FlowExecutionState::Running);
    assert!(matches!(
        store.create_flow_execution(unsaved).await,
        Err(Error::Flow { reason: FlowRejection::VersionNotFound })
    ));
    store.save_flow_version(flow.id.clone(), |_| Ok(())).await.expect("save version");
    let saved = execution(&flow, "dup-run".to_owned(), 10, FlowExecutionState::Running);
    store.create_flow_execution(saved.clone()).await.expect("create execution");
    assert!(matches!(
        store.create_flow_execution(saved).await,
        Err(Error::Flow { reason: FlowRejection::DuplicateId })
    ));
}

#[tokio::test]
async fn saved_versions_remain_immutable_when_the_draft_changes() {
    let directory = scratch();
    let store = open_store(directory.path());
    let first = definition();
    store.create_flow(first.clone()).await.expect("create");
    let version_one =
        store.save_flow_version(first.id.clone(), |_| Ok(())).await.expect("first version");
    assert_eq!(version_one.number, 1);
    let mut revised = first.clone();
    revised.name = "Revised".to_owned();
    revised.nodes[1].label = "Different worker".to_owned();
    store.save_flow_draft(revised.clone()).await.expect("save draft");
    let version_two =
        store.save_flow_version(first.id.clone(), |_| Ok(())).await.expect("second version");
    assert_eq!(version_two.number, 2);
    let record = store.get_flow(first.id.clone()).await.expect("read");
    assert_eq!(record.versions.len(), 2);
    assert_eq!(record.versions[0].definition, first);
    assert_eq!(record.versions[1].definition, revised);
    assert_eq!(record.draft, revised);
}

fn require_node_role(draft: &FlowDefinition) -> shared_errors::Result<()> {
    if draft.nodes[1].settings.role.is_none() {
        return Err(Error::Flow { reason: FlowRejection::Settings });
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn version_save_prevents_draft_replacement_between_validation_and_write() {
    const COMPETING_ROUNDS: usize = 16;
    let directory = scratch();
    let store = Arc::new(open_store(directory.path()));
    let flow = seeded_flow(&store).await;
    let mut invalid = flow.clone();
    invalid.nodes[1].settings.role = None;
    let mut attempts = 0;
    for _ in 0..COMPETING_ROUNDS {
        let saving = {
            let store = Arc::clone(&store);
            let id = flow.id.clone();
            tokio::spawn(async move { store.save_flow_version(id, require_node_role).await })
        };
        let replacing = {
            let store = Arc::clone(&store);
            let invalid = invalid.clone();
            tokio::spawn(async move { store.save_flow_draft(invalid).await })
        };
        replacing.await.expect("replacement joined").expect("replacement saved");
        saving.await.expect("version joined").ok();
        store.save_flow_draft(flow.clone()).await.expect("restore draft");
        attempts += 1;
    }
    assert_eq!(attempts, COMPETING_ROUNDS);
    let record = store.get_flow(flow.id.clone()).await.expect("read flow");
    assert!(record.versions.len() >= 2);
    assert!(
        record.versions.iter().all(|version| version.definition.nodes[1].settings.role.is_some())
    );
}

#[tokio::test]
async fn archive_restore_preserves_versions_and_simulations() {
    let directory = scratch();
    let store = open_store(directory.path());
    let flow = seeded_flow(&store).await;
    let simulation = FlowSimulation {
        definition: flow.clone(),
        choices: Default::default(),
        events: vec![FlowSimulationEvent {
            node_id: "start".to_owned(),
            outcome: Some("received".to_owned()),
            attempt: 0,
        }],
    };
    store.record_flow_simulation(flow.id.clone(), simulation.clone()).await.expect("simulation");
    assert!(store.set_flow_archived(flow.id.clone(), true).await.expect("archive").archived);
    assert!(!store.set_flow_archived(flow.id.clone(), false).await.expect("restore").archived);
    let record = store.get_flow(flow.id.clone()).await.expect("read");
    assert_eq!(record.versions.len(), 1);
    assert_eq!(record.simulations, vec![simulation]);
}

#[tokio::test]
async fn flows_survive_reopening_the_store() {
    let directory = scratch();
    let flow = {
        let store = open_store(directory.path());
        seeded_flow(&store).await
    };
    let reopened = open_store(directory.path());
    let record = reopened.get_flow(flow.id.clone()).await.expect("read after reopen");
    assert_eq!(record.draft, flow);
    assert_eq!(record.versions.len(), 1);
    assert_eq!(reopened.list_flows().await.expect("list").len(), 1);
}

#[cfg(unix)]
#[test]
fn execution_driver_lock_is_exclusive_and_released_on_drop() {
    const EXECUTION_ID: &str = "00000000000000000000000000000001";
    const OTHER_EXECUTION_ID: &str = "00000000000000000000000000000002";

    let directory = scratch();
    let first = store::open_peer_sql_store(directory.path()).expect("open first peer store");
    let second = store::open_peer_sql_store(directory.path()).expect("open second peer store");
    let first_guard = first
        .try_lock_flow_execution_driver(EXECUTION_ID)
        .expect("lock first driver")
        .expect("driver was free");
    assert!(
        second.try_lock_flow_execution_driver(EXECUTION_ID).expect("probe live driver").is_none()
    );
    let other_guard = second
        .try_lock_flow_execution_driver(OTHER_EXECUTION_ID)
        .expect("lock other driver")
        .expect("different execution was free");
    assert!(matches!(
        second.try_lock_flow_execution_driver("../escape"),
        Err(Error::Flow { reason: FlowRejection::Identity })
    ));
    drop(first_guard);
    let resumed = second
        .try_lock_flow_execution_driver(EXECUTION_ID)
        .expect("probe released driver")
        .expect("released driver was free");
    drop(other_guard);
    drop(resumed);
}

#[cfg(unix)]
fn assert_cancelled_lock_wait_releases_blocking_capacity<F, R>(wait: F, release: R)
where
    F: Future<Output = shared_errors::Result<()>>,
    R: FnOnce(),
{
    const CANCELLATION_DEADLINE: Duration = Duration::from_secs(5);

    let runtime = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .enable_time()
        .build()
        .expect("single blocking worker runtime");
    runtime.block_on(async {
        let mut wait = Box::pin(wait);
        std::future::poll_fn(|context| match wait.as_mut().poll(context) {
            Poll::Pending => Poll::Ready(()),
            Poll::Ready(result) => panic!("contended lock wait completed: {result:?}"),
        })
        .await;
        drop(wait);
        let available =
            tokio::time::timeout(CANCELLATION_DEADLINE, tokio::task::spawn_blocking(|| ())).await;
        release();
        available
            .expect("cancelled wait retained the only blocking worker")
            .expect("blocking worker task");
    });
}

#[cfg(unix)]
#[test]
fn cancelled_driver_wait_does_not_hold_blocking_worker() {
    const EXECUTION_ID: &str = "00000000000000000000000000000001";

    let directory = scratch();
    let first = store::open_peer_sql_store(directory.path()).expect("open first peer store");
    let second = store::open_peer_sql_store(directory.path()).expect("open second peer store");
    let held = first
        .try_lock_flow_execution_driver(EXECUTION_ID)
        .expect("driver lock")
        .expect("free driver lock");
    assert_cancelled_lock_wait_releases_blocking_capacity(
        async {
            second.wait_for_flow_execution_driver_lock(EXECUTION_ID.to_owned()).await.map(|_| ())
        },
        move || drop(held),
    );
}

#[cfg(unix)]
#[test]
fn cancelled_decision_wait_does_not_hold_blocking_worker() {
    const EXECUTION_ID: &str = "00000000000000000000000000000001";

    let directory = scratch();
    let first = store::open_peer_sql_store(directory.path()).expect("open first peer store");
    let second = store::open_peer_sql_store(directory.path()).expect("open second peer store");
    let held = first
        .try_lock_flow_execution_decision(EXECUTION_ID)
        .expect("decision lock")
        .expect("free decision lock");
    assert_cancelled_lock_wait_releases_blocking_capacity(
        async {
            second.wait_for_flow_execution_decision_lock(EXECUTION_ID.to_owned()).await.map(|_| ())
        },
        move || drop(held),
    );
}

#[cfg(unix)]
#[test]
fn cancelled_lock_waits_allow_unrelated_flow() {
    const EXECUTION_ID: &str = "00000000000000000000000000000001";
    const OTHER_EXECUTION_ID: &str = "00000000000000000000000000000002";
    const CAPACITY_DEADLINE: Duration = Duration::from_secs(5);
    const CANCELLATION_ATTEMPTS: usize = 24;

    let directory = scratch();
    let first = store::open_peer_sql_store(directory.path()).expect("open first peer store");
    let second = store::open_peer_sql_store(directory.path()).expect("open second peer store");
    let driver = first
        .try_lock_flow_execution_driver(EXECUTION_ID)
        .expect("driver lock")
        .expect("free driver lock");
    let decision = first
        .try_lock_flow_execution_decision(EXECUTION_ID)
        .expect("decision lock")
        .expect("free decision lock");
    let unrelated_decision = first
        .try_lock_flow_execution_decision(OTHER_EXECUTION_ID)
        .expect("unrelated decision lock")
        .expect("free unrelated decision lock");
    let runtime =
        tokio::runtime::Builder::new_current_thread().enable_time().build().expect("runtime");
    runtime.block_on(async {
        for attempt in 0..CANCELLATION_ATTEMPTS {
            let mut wait = Box::pin(async {
                if attempt % 2 == 0 {
                    second.wait_for_flow_execution_driver_lock(EXECUTION_ID.to_owned()).await?;
                } else {
                    second.wait_for_flow_execution_decision_lock(EXECUTION_ID.to_owned()).await?;
                }
                Ok::<(), Error>(())
            });
            std::future::poll_fn(|context| match wait.as_mut().poll(context) {
                Poll::Pending => Poll::Ready(()),
                Poll::Ready(result) => panic!("contended wait completed: {result:?}"),
            })
            .await;
            drop(wait);
        }
        let mut unrelated_wait =
            Box::pin(second.wait_for_flow_execution_decision_lock(OTHER_EXECUTION_ID.to_owned()));
        std::future::poll_fn(|context| match unrelated_wait.as_mut().poll(context) {
            Poll::Pending => Poll::Ready(()),
            Poll::Ready(result) => {
                panic!("contended unrelated wait completed: {:?}", result.map(|_| ()))
            }
        })
        .await;
        drop(unrelated_decision);
        drop(
            tokio::time::timeout(CAPACITY_DEADLINE, unrelated_wait)
                .await
                .expect("cancelled waits exhausted decision capacity")
                .expect("unrelated decision wait"),
        );
    });
    drop(driver);
    drop(decision);
}

#[cfg(unix)]
#[test]
fn released_flow_locks_are_free_while_duplicated_descriptors_remain_open() {
    const EXECUTION_ID: &str = "00000000000000000000000000000001";

    let directory = scratch();
    let store = store::open_peer_sql_store(directory.path()).expect("open flow store");
    let driver = store
        .try_lock_flow_execution_driver(EXECUTION_ID)
        .expect("driver lock attempt")
        .expect("driver lock");
    let decision = store
        .try_lock_flow_execution_decision(EXECUTION_ID)
        .expect("decision lock attempt")
        .expect("decision lock");
    let duplicated_driver = driver.duplicate_descriptor_for_test().expect("duplicate driver");
    let duplicated_decision = decision.duplicate_descriptor_for_test().expect("duplicate decision");
    assert!(store.try_lock_flow_execution_driver(EXECUTION_ID).expect("held driver").is_none());
    assert!(store.try_lock_flow_execution_decision(EXECUTION_ID).expect("held decision").is_none());

    drop(driver);
    drop(decision);

    let next_driver = store
        .try_lock_flow_execution_driver(EXECUTION_ID)
        .expect("released driver attempt")
        .expect("released driver lock");
    let next_decision = store
        .try_lock_flow_execution_decision(EXECUTION_ID)
        .expect("released decision attempt")
        .expect("released decision lock");
    rustix::fs::fstat(&duplicated_driver).expect("driver descriptor remains open");
    rustix::fs::fstat(&duplicated_decision).expect("decision descriptor remains open");
    drop(next_driver);
    drop(next_decision);
}

#[cfg(unix)]
const PEER_LOCK_HOLDER_DIRECTORY: &str = "NGG_FLOW_LOCK_HOLDER_DIRECTORY";
#[cfg(unix)]
const PEER_LOCK_HOLDER_TEST: &str = "sql_flows::cancelled_peer_lock_waits_release_capacity";
#[cfg(unix)]
const PEER_LOCK_HOLDER_READY: &str = "FLOW_LOCKS_HELD";
#[cfg(unix)]
const PEER_LOCK_HOLDER_RELEASED: &str = "OTHER_LOCK_RELEASED";
#[cfg(unix)]
const PEER_LOCK_HOLDER_RELEASE_COMMAND: u8 = 1;
#[cfg(unix)]
const PEER_LOCK_HOLDER_MODE: &str = "NGG_FLOW_LOCK_HOLDER_MODE";
#[cfg(unix)]
const PEER_LOCK_HOLDER_BARE_FLOCK: &str = "bare-flock";
#[cfg(unix)]
const PEER_LOCK_HOLDER_DISTINCT_FLOCKS: &str = "distinct-flocks";
#[cfg(unix)]
const DISTINCT_PEER_LOCK_COUNT: usize = 24;
#[cfg(unix)]
const PEER_DRIVER_LOCK_SUFFIX: &str = "-flow-execution-00000000000000000000000000000001.lock";
#[cfg(unix)]
const PEER_DECISION_LOCK_SUFFIX: &str =
    "-flow-execution-00000000000000000000000000000001-decision.lock";
#[cfg(unix)]
#[cfg(unix)]
struct PeerLockHolder {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
}

#[cfg(unix)]
impl PeerLockHolder {
    fn start(directory: &Path) -> Self {
        Self::start_with_mode(directory, None)
    }

    fn start_with_mode(directory: &Path, mode: Option<&str>) -> Self {
        let mut child = Command::new(std::env::current_exe().expect("test executable"))
            .args(["--exact", PEER_LOCK_HOLDER_TEST, "--nocapture"])
            .env(PEER_LOCK_HOLDER_DIRECTORY, directory)
            .envs(mode.map(|value| (PEER_LOCK_HOLDER_MODE, value)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn peer lock holder");
        let stdin = child.stdin.take().expect("peer input");
        let stdout = child.stdout.take().expect("peer output");
        let mut holder = Self { child, stdin: Some(stdin), stdout: BufReader::new(stdout) };
        holder.read_marker(PEER_LOCK_HOLDER_READY);
        holder
    }

    fn read_marker(&mut self, marker: &str) {
        loop {
            let mut line = String::new();
            assert!(self.stdout.read_line(&mut line).expect("read peer output") > 0);
            if line.contains(marker) {
                return;
            }
        }
    }

    fn release_unrelated(&mut self) {
        self.stdin
            .as_mut()
            .expect("peer input")
            .write_all(&[PEER_LOCK_HOLDER_RELEASE_COMMAND])
            .expect("release unrelated peer lock");
        self.read_marker(PEER_LOCK_HOLDER_RELEASED);
    }

    fn finish(mut self) {
        drop(self.stdin.take());
        assert!(self.child.wait().expect("peer exit").success());
    }

    fn terminate(&mut self) {
        self.child.kill().expect("kill peer lock holder");
        assert!(!self.child.wait().expect("terminated peer exit").success());
    }
}

#[cfg(unix)]
impl Drop for PeerLockHolder {
    fn drop(&mut self) {
        let _killed = self.child.kill();
        let _waited = self.child.wait();
    }
}

#[cfg(unix)]
fn hold_peer_flow_locks() -> bool {
    const EXECUTION_ID: &str = "00000000000000000000000000000001";
    const OTHER_EXECUTION_ID: &str = "00000000000000000000000000000002";

    let Some(directory) = std::env::var_os(PEER_LOCK_HOLDER_DIRECTORY) else {
        return false;
    };
    let directory = PathBuf::from(directory);
    if matches!(
        std::env::var(PEER_LOCK_HOLDER_MODE),
        Ok(mode) if mode == PEER_LOCK_HOLDER_BARE_FLOCK
    ) {
        let database = durable_engine_path(&directory);
        let driver_path = store::sidecar_path(&database, PEER_DRIVER_LOCK_SUFFIX);
        let decision_path = store::sidecar_path(&database, PEER_DECISION_LOCK_SUFFIX);
        let driver = rustix::fs::open(
            &driver_path,
            rustix::fs::OFlags::RDWR | rustix::fs::OFlags::NOFOLLOW,
            rustix::fs::Mode::empty(),
        )
        .expect("open bare driver lock");
        let decision = rustix::fs::open(
            &decision_path,
            rustix::fs::OFlags::RDWR | rustix::fs::OFlags::NOFOLLOW,
            rustix::fs::Mode::empty(),
        )
        .expect("open bare decision lock");
        rustix::fs::flock(&driver, rustix::fs::FlockOperation::LockExclusive)
            .expect("hold bare driver lock");
        rustix::fs::flock(&decision, rustix::fs::FlockOperation::LockExclusive)
            .expect("hold bare decision lock");
        println!("{PEER_LOCK_HOLDER_READY}");
        std::io::stdout().flush().expect("flush bare lock readiness");
        std::io::stdin().read_to_end(&mut Vec::new()).expect("wait for bare lock shutdown");
        drop(driver);
        drop(decision);
        return true;
    }
    if matches!(
        std::env::var(PEER_LOCK_HOLDER_MODE),
        Ok(mode) if mode == PEER_LOCK_HOLDER_DISTINCT_FLOCKS
    ) {
        let peer = store::open_peer_sql_store(&directory).expect("open distinct lock holder");
        let mut locks = Vec::new();
        for index in 0..DISTINCT_PEER_LOCK_COUNT {
            let id = format!("{:032x}", index + 1);
            locks.push(
                peer.try_lock_flow_execution_decision(&id)
                    .expect("distinct peer decision lock")
                    .expect("free distinct peer decision lock"),
            );
        }
        assert_eq!(locks.len(), DISTINCT_PEER_LOCK_COUNT);
        println!("{PEER_LOCK_HOLDER_READY}");
        std::io::stdout().flush().expect("flush distinct lock readiness");
        std::io::stdin().read_to_end(&mut Vec::new()).expect("wait for distinct lock shutdown");
        drop(locks);
        return true;
    }
    let peer = store::open_peer_sql_store(&directory).expect("open peer lock holder");
    let driver = peer
        .try_lock_flow_execution_driver(EXECUTION_ID)
        .expect("peer driver lock")
        .expect("free peer driver lock");
    let decision = peer
        .try_lock_flow_execution_decision(EXECUTION_ID)
        .expect("peer decision lock")
        .expect("free peer decision lock");
    let unrelated = peer
        .try_lock_flow_execution_decision(OTHER_EXECUTION_ID)
        .expect("unrelated peer decision lock")
        .expect("free unrelated peer decision lock");
    println!("{PEER_LOCK_HOLDER_READY}");
    std::io::stdout().flush().expect("flush peer readiness");
    let mut input = std::io::stdin();
    let mut command = [0];
    input.read_exact(&mut command).expect("release command");
    match command[0] {
        PEER_LOCK_HOLDER_RELEASE_COMMAND => {
            drop(unrelated);
            println!("{PEER_LOCK_HOLDER_RELEASED}");
        }
        other => panic!("unexpected peer command: {other}"),
    }
    std::io::stdout().flush().expect("flush peer release");
    input.read_to_end(&mut Vec::new()).expect("wait for peer shutdown");
    drop(driver);
    drop(decision);
    true
}

#[cfg(unix)]
#[test]
fn cancelled_peer_lock_waits_release_capacity() {
    const EXECUTION_ID: &str = "00000000000000000000000000000001";
    const OTHER_EXECUTION_ID: &str = "00000000000000000000000000000002";
    const CAPACITY_DEADLINE: Duration = Duration::from_secs(5);
    const CANCELLATION_ATTEMPTS: usize = 24;

    if hold_peer_flow_locks() {
        return;
    }
    let directory = scratch();
    let store = store::open_peer_sql_store(directory.path()).expect("open waiting peer store");
    let mut peer = PeerLockHolder::start(directory.path());
    assert!(
        store.try_lock_flow_execution_driver(EXECUTION_ID).expect("probe peer driver").is_none()
    );
    assert!(
        store
            .try_lock_flow_execution_decision(EXECUTION_ID)
            .expect("probe peer decision")
            .is_none()
    );
    assert!(
        store
            .try_lock_flow_execution_decision(OTHER_EXECUTION_ID)
            .expect("probe unrelated peer decision")
            .is_none()
    );
    let runtime =
        tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
    runtime.block_on(async {
        for attempt in 0..CANCELLATION_ATTEMPTS {
            let mut wait = Box::pin(async {
                if attempt % 2 == 0 {
                    store.wait_for_flow_execution_driver_lock(EXECUTION_ID.to_owned()).await?;
                } else {
                    store.wait_for_flow_execution_decision_lock(EXECUTION_ID.to_owned()).await?;
                }
                Ok::<(), Error>(())
            });
            std::future::poll_fn(|context| match wait.as_mut().poll(context) {
                Poll::Pending => Poll::Ready(()),
                Poll::Ready(result) => panic!("peer lock wait completed: {result:?}"),
            })
            .await;
            drop(wait);
        }
        let mut unrelated_wait =
            Box::pin(store.wait_for_flow_execution_decision_lock(OTHER_EXECUTION_ID.to_owned()));
        std::future::poll_fn(|context| match unrelated_wait.as_mut().poll(context) {
            Poll::Pending => Poll::Ready(()),
            Poll::Ready(result) => {
                panic!("unrelated peer wait completed: {:?}", result.map(|_| ()))
            }
        })
        .await;
        peer.release_unrelated();
        drop(
            tokio::time::timeout(CAPACITY_DEADLINE, unrelated_wait)
                .await
                .expect("cancelled peer waits exhausted decision capacity")
                .expect("unrelated peer decision wait"),
        );
    });
    peer.finish();
}

#[cfg(unix)]
#[test]
fn cancelled_peer_waits_exceed_blocking_capacity_without_blocking_new_work() {
    const EXECUTION_ID: &str = "00000000000000000000000000000001";
    const CANCELLATION_ATTEMPTS: usize = 24;
    const MAX_BLOCKING_THREADS: usize = 1;
    const CAPACITY_DEADLINE: Duration = Duration::from_secs(5);

    let directory = scratch();
    let store = store::open_peer_sql_store(directory.path()).expect("open waiting store");
    let mut peer = PeerLockHolder::start(directory.path());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(MAX_BLOCKING_THREADS)
        .enable_time()
        .build()
        .expect("limited blocking runtime");
    runtime.block_on(async {
        let mut cancelled_waits = 0;
        while cancelled_waits < CANCELLATION_ATTEMPTS {
            let mut wait =
                Box::pin(store.wait_for_flow_execution_decision_lock(EXECUTION_ID.to_owned()));
            std::future::poll_fn(|context| match wait.as_mut().poll(context) {
                Poll::Pending => Poll::Ready(()),
                Poll::Ready(result) => panic!("contended wait completed: {:?}", result.map(|_| ())),
            })
            .await;
            drop(wait);
            cancelled_waits += 1;
        }
        assert!(cancelled_waits > MAX_BLOCKING_THREADS);
        let available =
            tokio::time::timeout(CAPACITY_DEADLINE, tokio::task::spawn_blocking(|| ())).await;
        let mut fresh =
            Box::pin(store.wait_for_flow_execution_decision_lock(EXECUTION_ID.to_owned()));
        std::future::poll_fn(|context| match fresh.as_mut().poll(context) {
            Poll::Pending => Poll::Ready(()),
            Poll::Ready(result) => {
                panic!("fresh waiter completed before peer exit: {:?}", result.map(|_| ()))
            }
        })
        .await;
        peer.terminate();
        available.expect("cancelled waits exhausted blocking capacity").expect("blocking task");
        drop(fresh.await.expect("fresh waiter after peer exit"));
    });
}

#[cfg(unix)]
#[test]
fn cancelled_distinct_peer_waits_use_one_thread_per_path() {
    const IDLE_DEADLINE: Duration = Duration::from_secs(5);

    if hold_peer_flow_locks() {
        return;
    }
    let directory = scratch();
    let store = Arc::new(store::open_peer_sql_store(directory.path()).expect("open waiting store"));
    let mut peer =
        PeerLockHolder::start_with_mode(directory.path(), Some(PEER_LOCK_HOLDER_DISTINCT_FLOCKS));
    let runtime =
        tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
    runtime.block_on(async {
        let ids: Vec<String> =
            (0..DISTINCT_PEER_LOCK_COUNT).map(|index| format!("{:032x}", index + 1)).collect();
        let mut waits = Vec::new();
        let mut pending_waits = 0;
        for id in &ids {
            let mut wait = Box::pin(store.wait_for_flow_execution_decision_lock(id.clone()));
            std::future::poll_fn(|context| match wait.as_mut().poll(context) {
                Poll::Pending => Poll::Ready(()),
                Poll::Ready(result) => {
                    panic!("distinct peer wait completed: {:?}", result.map(|_| ()))
                }
            })
            .await;
            pending_waits += 1;
            waits.push(wait);
        }
        assert_eq!(pending_waits, waits.len());
        assert_eq!(pending_waits, DISTINCT_PEER_LOCK_COUNT);
        assert_eq!(
            store.pending_flow_execution_decision_wait_paths_for_test(&ids).expect("pending paths"),
            pending_waits
        );
        assert!(store.active_flow_execution_wait_threads_for_test() >= pending_waits);
        drop(waits);
        assert_eq!(
            store.pending_flow_execution_decision_wait_paths_for_test(&ids).expect("held paths"),
            pending_waits
        );
        peer.terminate();
        let idle_store = Arc::clone(&store);
        let idle_ids = ids.clone();
        tokio::time::timeout(
            IDLE_DEADLINE,
            tokio::task::spawn_blocking(move || {
                idle_store.wait_for_flow_execution_decision_wait_paths_idle_for_test(&idle_ids)
            }),
        )
        .await
        .expect("released distinct paths retained a worker")
        .expect("idle observer")
        .expect("wait for distinct paths idle");
        assert_eq!(
            store.pending_flow_execution_decision_wait_paths_for_test(&ids).expect("idle paths"),
            0
        );
    });
}

#[cfg(unix)]
#[test]
fn live_peer_waits_do_not_block_unrelated_flow() {
    const EXECUTION_ID: &str = "00000000000000000000000000000001";
    const OTHER_EXECUTION_ID: &str = "00000000000000000000000000000002";
    const STALLED_PEER_WAITS: usize = 8;
    const UNRELATED_DEADLINE: Duration = Duration::from_secs(5);

    let directory = scratch();
    let store = store::open_peer_sql_store(directory.path()).expect("open waiting peer store");
    let mut peer = PeerLockHolder::start(directory.path());
    let runtime =
        tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
    runtime.block_on(async {
        let mut stalled: Vec<FlowLockWait<'_>> = Vec::new();
        for attempt in 0..STALLED_PEER_WAITS {
            let mut wait: FlowLockWait<'_> = if attempt % 2 == 0 {
                Box::pin(async {
                    store.wait_for_flow_execution_driver_lock(EXECUTION_ID.to_owned()).await?;
                    Ok(())
                })
            } else {
                Box::pin(async {
                    store.wait_for_flow_execution_decision_lock(EXECUTION_ID.to_owned()).await?;
                    Ok(())
                })
            };
            std::future::poll_fn(|context| match wait.as_mut().poll(context) {
                Poll::Pending => Poll::Ready(()),
                Poll::Ready(result) => panic!("stalled peer wait completed: {result:?}"),
            })
            .await;
            stalled.push(wait);
        }
        assert_eq!(stalled.len(), STALLED_PEER_WAITS);
        let mut unrelated =
            Box::pin(store.wait_for_flow_execution_decision_lock(OTHER_EXECUTION_ID.to_owned()));
        std::future::poll_fn(|context| match unrelated.as_mut().poll(context) {
            Poll::Pending => Poll::Ready(()),
            Poll::Ready(result) => {
                panic!("unrelated peer wait completed early: {:?}", result.map(|_| ()))
            }
        })
        .await;
        peer.release_unrelated();
        drop(
            tokio::time::timeout(UNRELATED_DEADLINE, unrelated)
                .await
                .expect("stalled peer waits blocked unrelated flow")
                .expect("unrelated peer decision wait"),
        );
        assert_eq!(stalled.len(), STALLED_PEER_WAITS);
        drop(stalled);
    });
    peer.finish();
}

#[cfg(unix)]
#[test]
fn peer_kill_releases_pending_driver_and_decision_waits_without_runtime_timer() {
    const EXECUTION_ID: &str = "00000000000000000000000000000001";

    let directory = scratch();
    let store = store::open_peer_sql_store(directory.path()).expect("open waiting store");
    drop(
        store
            .try_lock_flow_execution_driver(EXECUTION_ID)
            .expect("create driver lock file")
            .expect("free driver lock file"),
    );
    drop(
        store
            .try_lock_flow_execution_decision(EXECUTION_ID)
            .expect("create decision lock file")
            .expect("free decision lock file"),
    );
    let mut peer =
        PeerLockHolder::start_with_mode(directory.path(), Some(PEER_LOCK_HOLDER_BARE_FLOCK));
    assert!(store.try_lock_flow_execution_driver(EXECUTION_ID).expect("peer driver").is_none());
    assert!(store.try_lock_flow_execution_decision(EXECUTION_ID).expect("peer decision").is_none());
    let runtime =
        tokio::runtime::Builder::new_current_thread().enable_io().build().expect("runtime");
    runtime.block_on(async {
        let mut driver_wait =
            Box::pin(store.wait_for_flow_execution_driver_lock(EXECUTION_ID.to_owned()));
        let mut decision_wait =
            Box::pin(store.wait_for_flow_execution_decision_lock(EXECUTION_ID.to_owned()));
        std::future::poll_fn(|context| {
            assert!(driver_wait.as_mut().poll(context).is_pending());
            assert!(decision_wait.as_mut().poll(context).is_pending());
            Poll::Ready(())
        })
        .await;
        peer.terminate();
        let (driver_lock, decision_lock) = tokio::join!(driver_wait, decision_wait);
        drop(driver_lock.expect("driver wait"));
        drop(decision_lock.expect("decision wait"));
    });
}

fn legacy_run_migration(json: &str) -> (tempfile::TempDir, PathBuf) {
    use redb::{Database, TableDefinition};
    use store::engine::{
        DEFAULT_COMMIT_LIMITS, Engine, FLOW_EXECUTIONS, MigrationBackup, RecordKey,
    };
    const RECORDS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("engine_records");
    let directory = scratch();
    let path = durable_engine_path(directory.path());
    Engine::open_at(&path, DEFAULT_COMMIT_LIMITS, 13, &[], MigrationBackup::Retain)
        .expect("legacy engine")
        .close()
        .expect("close");
    let payload =
        postcard::to_allocvec(&("execution", "flow", 1_i64, 0_u64, json)).expect("legacy record");
    let stored = [1_u64.to_be_bytes().as_slice(), &[1], payload.as_slice()].concat();
    let key =
        [FLOW_EXECUTIONS.prefix().bytes, RecordKey::new().text("execution").as_bytes()].concat();
    let database = Database::create(&path).expect("raw engine");
    let transaction = database.begin_write().expect("write");
    {
        let mut table = transaction.open_table(RECORDS).expect("records");
        table.insert(key.as_slice(), stored.as_slice()).expect("legacy execution");
    }
    transaction.commit().expect("commit");
    (directory, path)
}

fn legacy_execution_json(run_ids: &[&str], pull_request_ids: &[&str]) -> serde_json::Value {
    serde_json::json!({
        "definition": {"nodes": [{"id": "worker", "type": "agents.run"}]},
        "nodes": [{"nodeId": "worker", "agentRunIds": run_ids, "localPullRequestIds": pull_request_ids}]
    })
}

#[test]
fn flow_run_migration_preserves_over_cap_json_without_blocking_store_open() {
    use store::engine::{DEFAULT_COMMIT_LIMITS, Engine, FLOW_EXECUTIONS, RecordKey};
    let mut legacy = legacy_execution_json(&["author"], &["pr"]);
    legacy["padding"] = serde_json::Value::String(String::new());
    let empty_len = legacy.to_string().len();
    legacy["padding"] = serde_json::Value::String("x".repeat(MAX_EXECUTION_JSON_BYTES - empty_len));
    let json = legacy.to_string();
    assert_eq!(json.len(), MAX_EXECUTION_JSON_BYTES);
    let (directory, path) = legacy_run_migration(&json);
    for _ in 0..2 {
        let engine = Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("open store");
        let row = engine
            .snapshot()
            .expect("snapshot")
            .get(&FLOW_EXECUTIONS, &RecordKey::new().text("execution"))
            .expect("lookup")
            .expect("preserved execution");
        let value = serde_json::to_value(row.value).expect("execution value");
        let json = value["execution_json"].as_str().expect("json");
        assert!(json.len() > MAX_EXECUTION_JSON_BYTES);
        let migrated: serde_json::Value = serde_json::from_str(json).expect("upgraded json");
        assert_eq!(migrated["padding"], legacy["padding"]);
        assert_eq!(migrated["nodes"][0]["runs"].as_array().expect("runs").len(), 1);
        assert_eq!(migrated["nodes"][0]["runs"][0]["runId"], "author");
        engine.close().expect("close");
    }
    let store = open_store(directory.path());
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    assert!(matches!(
        runtime.block_on(store.get_flow_execution("execution".to_owned())),
        Err(Error::Flow { reason: FlowRejection::Size })
    ));
}

#[test]
fn flow_run_migration_pairs_author_runs_and_rejects_unpaired_pull_requests() {
    use store::engine::{DEFAULT_COMMIT_LIMITS, Engine, FLOW_EXECUTIONS, RecordKey};
    let legacy = legacy_execution_json(&["author-a", "author-b"], &["pr-a"]);
    let (_directory, path) = legacy_run_migration(&legacy.to_string());
    let engine = Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("migrate");
    let row = engine
        .snapshot()
        .expect("snapshot")
        .get(&FLOW_EXECUTIONS, &RecordKey::new().text("execution"))
        .expect("lookup")
        .expect("execution");
    let value = serde_json::to_value(row.value).expect("execution value");
    let json: serde_json::Value =
        serde_json::from_str(value["execution_json"].as_str().expect("json"))
            .expect("migrated json");
    assert_eq!(
        json["nodes"][0]["runs"],
        serde_json::json!([
            {"runId": "author-a", "role": "author", "localPullRequestId": "pr-a"},
            {"runId": "author-b", "role": "author", "localPullRequestId": null}
        ])
    );
    engine.close().expect("close");
    let legacy = legacy_execution_json(&["author-a"], &["pr-a", "pr-b"]);
    let (_directory, path) = legacy_run_migration(&legacy.to_string());
    assert!(matches!(Engine::open(&path, DEFAULT_COMMIT_LIMITS), Err(Error::Store { .. })));
}
