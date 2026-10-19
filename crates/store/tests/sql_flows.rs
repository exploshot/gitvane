use std::cell::RefCell;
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
use std::task::Poll;
use std::time::Duration;

use diesel::connection::SimpleConnection;
use diesel::sql_types::{BigInt, Text};
use diesel::{Connection, QueryableByName, RunQueryDsl, SqliteConnection, sql_query};
use shared_errors::{Error, FlowRejection};
use shared_types::flow::{
    FlowDefinition, FlowEdge, FlowExecution, FlowExecutionEvent, FlowExecutionState, FlowLimits,
    FlowNode, FlowNodeExecution, FlowNodeSettings, FlowNodeState, FlowNodeType, FlowPackage,
    FlowPosition, FlowSimulation, FlowSimulationEvent,
};
use store::{
    FLOW_EXECUTION_PAGE_SIZE, create_flow, create_flow_execution, get_flow, list_flow_executions,
    list_flow_executions_page, list_running_flow_executions, record_flow_simulation,
    save_flow_draft, save_flow_version, set_flow_archived, sql_database_path,
    update_flow_execution,
};

use crate::sql_support::{open_in, scratch};

const REPLACE_DRAFT_SQL: &str = "UPDATE flow_definitions SET draft_json = ? WHERE id = ?";

#[cfg(unix)]
type FlowLockWait<'a> = Pin<Box<dyn Future<Output = Result<(), Error>> + 'a>>;

thread_local! {
    static DRAFT_REPLACEMENT: RefCell<Option<(PathBuf, String, bool)>> = const { RefCell::new(None) };
}

fn validate_while_attempting_draft_replacement(
    draft: &FlowDefinition,
) -> shared_errors::Result<()> {
    if draft.nodes[1].settings.role.is_none() {
        return Err(Error::Flow { reason: FlowRejection::Settings });
    }
    DRAFT_REPLACEMENT.with(|attempt| {
        let mut attempt = attempt.borrow_mut();
        let (path, replacement, succeeded) = attempt.as_mut().expect("replacement configured");
        let database_path = path.to_str().expect("database path");
        let mut competitor =
            SqliteConnection::establish(database_path).expect("competing connection");
        competitor.batch_execute("PRAGMA busy_timeout = 0").expect("nonblocking write");
        *succeeded = sql_query(REPLACE_DRAFT_SQL)
            .bind::<Text, _>(&*replacement)
            .bind::<Text, _>(&draft.id)
            .execute(&mut competitor)
            .is_ok();
    });
    Ok(())
}

fn definition() -> FlowDefinition {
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

#[derive(QueryableByName)]
struct ExecutionCount {
    #[diesel(sql_type = BigInt)]
    value: i64,
}

fn execution(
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
        },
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

#[test]
fn execution_history_paginates_beyond_one_hundred_rows() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let flow = definition();
    create_flow(&mut connection, &flow).expect("create flow");
    save_flow_version(&mut connection, &flow.id, |_| Ok(())).expect("save flow version");
    let page_size = i64::try_from(FLOW_EXECUTION_PAGE_SIZE).expect("page size fits SQL integer");
    for index in 0..=page_size {
        let execution =
            execution(&flow, format!("execution-{index:03}"), index, FlowExecutionState::Completed);
        create_flow_execution(&mut connection, &execution).expect("save flow execution");
    }
    let stored: ExecutionCount =
        sql_query("SELECT COUNT(*) AS value FROM flow_executions WHERE flow_id = 'flow-example'")
            .get_result(&mut connection)
            .expect("count stored executions");
    assert_eq!(stored.value, page_size + 1);
    assert!(stored.value > page_size);

    let first = list_flow_executions_page(&mut connection, &flow.id, 0).expect("first page");
    let second = list_flow_executions_page(
        &mut connection,
        &flow.id,
        u64::try_from(FLOW_EXECUTION_PAGE_SIZE).expect("page size fits offset"),
    )
    .expect("second page");
    let all = list_flow_executions(&mut connection, &flow.id).expect("complete history");
    assert_eq!(first.len(), FLOW_EXECUTION_PAGE_SIZE);
    assert_eq!(second.len(), 1);
    assert_eq!(all.len(), usize::try_from(stored.value).expect("stored count fits usize"));
    assert_eq!(first[0].id, format!("execution-{page_size:03}"));
    assert_eq!(second[0].id, "execution-000");
    assert_eq!(all[0].id, first[0].id);
    assert_eq!(all[FLOW_EXECUTION_PAGE_SIZE].id, second[0].id);
}

#[test]
fn running_execution_recovery_scans_all_pages_and_archived_flows() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let archived_flow = definition();
    let mut active_flow = definition();
    active_flow.id = "flow-active".to_owned();
    create_flow(&mut connection, &archived_flow).expect("create archived flow");
    save_flow_version(&mut connection, &archived_flow.id, |_| Ok(()))
        .expect("save archived version");
    create_flow(&mut connection, &active_flow).expect("create active flow");
    save_flow_version(&mut connection, &active_flow.id, |_| Ok(())).expect("save active version");
    let page_size = i64::try_from(FLOW_EXECUTION_PAGE_SIZE).expect("page size fits SQL integer");
    for index in 0..=page_size {
        let saved = execution(
            &archived_flow,
            format!("archived-run-{index:03}"),
            index,
            FlowExecutionState::Running,
        );
        create_flow_execution(&mut connection, &saved).expect("save archived execution");
    }
    let active = execution(
        &active_flow,
        "active-run".to_owned(),
        page_size + 1,
        FlowExecutionState::Running,
    );
    create_flow_execution(&mut connection, &active).expect("save active execution");
    let completed = execution(
        &active_flow,
        "completed-run".to_owned(),
        page_size + 2,
        FlowExecutionState::Completed,
    );
    create_flow_execution(&mut connection, &completed).expect("save completed execution");
    set_flow_archived(&mut connection, &archived_flow.id, true).expect("archive flow");

    let stored: ExecutionCount = sql_query("SELECT COUNT(*) AS value FROM flow_executions")
        .get_result(&mut connection)
        .expect("count persisted executions");
    assert_eq!(stored.value, page_size + 3);
    assert!(stored.value > page_size);
    let running = list_running_flow_executions(&mut connection).expect("list running executions");
    assert_eq!(running.len(), usize::try_from(stored.value - 1).expect("count fits usize"));
    assert!(running.iter().all(|item| item.state == FlowExecutionState::Running));
    assert!(running.iter().any(|item| item.id == "archived-run-000"));
    assert!(running.iter().any(|item| item.id == "active-run"));
}

#[test]
fn execution_rejects_rewritten_plan_and_node_evidence() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let flow = definition();
    create_flow(&mut connection, &flow).expect("create flow");
    save_flow_version(&mut connection, &flow.id, |_| Ok(())).expect("save version");
    let mut original = execution(&flow, "evidence-run".to_owned(), 10, FlowExecutionState::Running);
    original.plan = vec!["original task".to_owned()];
    original.nodes = vec![FlowNodeExecution {
        node_id: "worker".to_owned(),
        state: FlowNodeState::Waiting,
        attempts: 1,
        started_at_ms: Some(10),
        finished_at_ms: None,
        agent_run_ids: Vec::new(),
        local_pull_request_ids: Vec::new(),
        review_verdicts: vec!["accepted".to_owned()],
        gate_results: vec!["green".to_owned()],
    }];
    assert!(!original.plan.is_empty());
    assert!(!original.nodes.is_empty());
    create_flow_execution(&mut connection, &original).expect("create execution");
    let mut changed = original.clone();
    changed.revision = 1;
    changed.events.push(FlowExecutionEvent {
        sequence: 1,
        node_id: "worker".to_owned(),
        state: FlowNodeState::Completed,
        outcome: Some("completed".to_owned()),
        attempt: 1,
        at_ms: 11,
    });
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
            update_flow_execution(&mut connection, &rewrite, 0),
            Err(Error::Flow { reason: FlowRejection::ExecutionChanged })
        ));
    }
    let persisted =
        store::get_flow_execution(&mut connection, &original.id).expect("read unchanged execution");
    assert_eq!(persisted, original);
}

#[test]
fn execution_rejects_changed_creation_time_without_corrupting_history() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let flow = definition();
    create_flow(&mut connection, &flow).expect("create flow");
    save_flow_version(&mut connection, &flow.id, |_| Ok(())).expect("save version");
    let original =
        execution(&flow, "creation-time-run".to_owned(), 10, FlowExecutionState::Running);
    create_flow_execution(&mut connection, &original).expect("create execution");
    let mut changed = original.clone();
    changed.revision = 1;
    changed.events.push(FlowExecutionEvent {
        sequence: 1,
        node_id: "worker".to_owned(),
        state: FlowNodeState::Completed,
        outcome: Some("completed".to_owned()),
        attempt: 1,
        at_ms: 11,
    });
    changed.created_at_ms = 11;
    assert!(matches!(
        update_flow_execution(&mut connection, &changed, 0),
        Err(Error::Flow { reason: FlowRejection::ExecutionChanged })
    ));
    assert_eq!(
        store::get_flow_execution(&mut connection, &original.id).expect("read unchanged execution"),
        original
    );
    changed.created_at_ms = original.created_at_ms;
    update_flow_execution(&mut connection, &changed, 0)
        .expect("update with original creation time");
    assert_eq!(
        store::get_flow_execution(&mut connection, &original.id).expect("read updated execution"),
        changed
    );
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
fn cancelled_distinct_peer_lock_waits_stop_their_monitors() {
    const DISTINCT_LOCKS: usize = 8;

    let directory = scratch();
    let store = store::open_peer_sql_store(directory.path()).expect("open waiting peer store");
    let mut peer = PeerLockHolder::start_with_extra_locks(directory.path(), DISTINCT_LOCKS);
    let ids: Vec<String> = (PEER_LOCK_HOLDER_FIRST_EXTRA_ID
        ..PEER_LOCK_HOLDER_FIRST_EXTRA_ID + DISTINCT_LOCKS)
        .map(|id| format!("{id:032x}"))
        .collect();
    assert_eq!(ids.len(), DISTINCT_LOCKS);
    let runtime =
        tokio::runtime::Builder::new_current_thread().enable_io().build().expect("runtime");
    runtime.block_on(async {
        let mut waits: Vec<FlowLockWait<'_>> = Vec::new();
        for (index, id) in ids.iter().enumerate() {
            let mut wait: FlowLockWait<'_> = if index % 2 == 0 {
                assert!(
                    store.try_lock_flow_execution_driver(id).expect("probe peer driver").is_none()
                );
                Box::pin(async {
                    store.wait_for_flow_execution_driver_lock(id.clone()).await?;
                    Ok(())
                })
            } else {
                assert!(
                    store
                        .try_lock_flow_execution_decision(id)
                        .expect("probe peer decision")
                        .is_none()
                );
                Box::pin(async {
                    store.wait_for_flow_execution_decision_lock(id.clone()).await?;
                    Ok(())
                })
            };
            std::future::poll_fn(|context| match wait.as_mut().poll(context) {
                Poll::Pending => Poll::Ready(()),
                Poll::Ready(result) => panic!("contended wait completed: {result:?}"),
            })
            .await;
            waits.push(wait);
        }
        assert_eq!(waits.len(), ids.len());
        assert_eq!(
            store.active_flow_execution_lock_monitors_for_test(&ids).expect("active monitors"),
            ids.len()
        );
        drop(waits);
        assert_eq!(
            store.active_flow_execution_lock_monitors_for_test(&ids).expect("cancelled monitors"),
            0
        );
        for id in &ids {
            assert!(
                store
                    .try_lock_flow_execution_driver(id)
                    .expect("peer driver remains held")
                    .is_none()
            );
            assert!(
                store
                    .try_lock_flow_execution_decision(id)
                    .expect("peer decision remains held")
                    .is_none()
            );
        }
    });
    peer.release_unrelated();
    peer.finish();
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
const PEER_LOCK_HOLDER_MISSED_WAKE: &str = "missed-wake";
#[cfg(unix)]
const PEER_LOCK_HOLDER_WAKE_MODE: &str = "NGG_FLOW_LOCK_HOLDER_WAKE_MODE";
#[cfg(unix)]
const PEER_LOCK_HOLDER_EXTRA_LOCKS: &str = "NGG_FLOW_LOCK_HOLDER_EXTRA_LOCKS";
#[cfg(unix)]
const PEER_LOCK_HOLDER_FIRST_EXTRA_ID: usize = 3;
#[cfg(unix)]
const PEER_LOCK_HOLDER_MISSED_WAKE_COMMAND: u8 = 2;
#[cfg(unix)]
const PEER_LOCK_HOLDER_MISSED_WAKE_RELEASED: &str = "FLOW_LOCKS_RELEASED_WITHOUT_WAKE";
#[cfg(unix)]
const PEER_LOCK_HOLDER_EOF_BEFORE_RELEASE: &str = "eof-before-release";
#[cfg(unix)]
const PEER_LOCK_HOLDER_CLOSE_WAKE_COMMAND: u8 = 3;
#[cfg(unix)]
const PEER_LOCK_HOLDER_RELEASE_AFTER_EOF_COMMAND: u8 = 4;
#[cfg(unix)]
const PEER_LOCK_HOLDER_WAKE_CLOSED: &str = "FLOW_LOCK_WAKE_WRITERS_CLOSED";
#[cfg(unix)]
const PEER_LOCK_HOLDER_LOCKS_RELEASED: &str = "FLOW_LOCKS_RELEASED_AFTER_EOF";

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
        Self::start_with_settings(directory, mode, None)
    }

    fn start_with_extra_locks(directory: &Path, count: usize) -> Self {
        Self::start_with_settings(directory, None, Some(count))
    }

    fn start_with_settings(directory: &Path, mode: Option<&str>, extra: Option<usize>) -> Self {
        let mut child = Command::new(std::env::current_exe().expect("test executable"))
            .args(["--exact", PEER_LOCK_HOLDER_TEST, "--nocapture"])
            .env(PEER_LOCK_HOLDER_DIRECTORY, directory)
            .envs(mode.map(|value| (PEER_LOCK_HOLDER_WAKE_MODE, value)))
            .envs(extra.map(|count| (PEER_LOCK_HOLDER_EXTRA_LOCKS, count.to_string())))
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

    fn release_without_wake(&mut self) {
        self.stdin
            .as_mut()
            .expect("peer input")
            .write_all(&[PEER_LOCK_HOLDER_MISSED_WAKE_COMMAND])
            .expect("release peer locks without wake");
        self.read_marker(PEER_LOCK_HOLDER_MISSED_WAKE_RELEASED);
    }

    fn close_wake_before_release(&mut self) {
        self.stdin
            .as_mut()
            .expect("peer input")
            .write_all(&[PEER_LOCK_HOLDER_CLOSE_WAKE_COMMAND])
            .expect("close peer wake writers");
        self.read_marker(PEER_LOCK_HOLDER_WAKE_CLOSED);
    }

    fn release_after_eof(&mut self) {
        self.stdin
            .as_mut()
            .expect("peer input")
            .write_all(&[PEER_LOCK_HOLDER_RELEASE_AFTER_EOF_COMMAND])
            .expect("release peer locks after EOF");
        self.read_marker(PEER_LOCK_HOLDER_LOCKS_RELEASED);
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
    let peer = store::open_peer_sql_store(&directory).expect("open peer lock holder");
    let mut driver = peer
        .try_lock_flow_execution_driver(EXECUTION_ID)
        .expect("peer driver lock")
        .expect("free peer driver lock");
    let mut decision = peer
        .try_lock_flow_execution_decision(EXECUTION_ID)
        .expect("peer decision lock")
        .expect("free peer decision lock");
    let unrelated = peer
        .try_lock_flow_execution_decision(OTHER_EXECUTION_ID)
        .expect("unrelated peer decision lock")
        .expect("free unrelated peer decision lock");
    let extra_count = match std::env::var(PEER_LOCK_HOLDER_EXTRA_LOCKS) {
        Ok(count) => count.parse::<usize>().expect("extra lock count"),
        Err(std::env::VarError::NotPresent) => 0,
        Err(error) => panic!("extra lock setting: {error}"),
    };
    let mut extra_locks = Vec::new();
    for id in PEER_LOCK_HOLDER_FIRST_EXTRA_ID..PEER_LOCK_HOLDER_FIRST_EXTRA_ID + extra_count {
        let id = format!("{id:032x}");
        let driver = peer
            .try_lock_flow_execution_driver(&id)
            .expect("extra peer driver lock")
            .expect("free extra peer driver lock");
        let decision = peer
            .try_lock_flow_execution_decision(&id)
            .expect("extra peer decision lock")
            .expect("free extra peer decision lock");
        extra_locks.push((driver, decision));
    }
    assert_eq!(extra_locks.len(), extra_count);
    let retained_wake = if matches!(
        std::env::var(PEER_LOCK_HOLDER_WAKE_MODE),
        Ok(mode) if mode == PEER_LOCK_HOLDER_MISSED_WAKE
    ) {
        Some((
            driver.duplicate_wake_for_test().expect("retain driver writer"),
            decision.duplicate_wake_for_test().expect("retain decision writer"),
        ))
    } else {
        None
    };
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
        PEER_LOCK_HOLDER_MISSED_WAKE_COMMAND => {
            assert!(retained_wake.is_some());
            driver.suppress_wake_for_test();
            decision.suppress_wake_for_test();
            drop(driver);
            drop(decision);
            println!("{PEER_LOCK_HOLDER_MISSED_WAKE_RELEASED}");
        }
        PEER_LOCK_HOLDER_CLOSE_WAKE_COMMAND => {
            assert!(matches!(
                std::env::var(PEER_LOCK_HOLDER_WAKE_MODE),
                Ok(mode) if mode == PEER_LOCK_HOLDER_EOF_BEFORE_RELEASE
            ));
            driver.close_wake_for_test();
            decision.close_wake_for_test();
            println!("{PEER_LOCK_HOLDER_WAKE_CLOSED}");
            std::io::stdout().flush().expect("flush closed wake writers");
            input.read_exact(&mut command).expect("release after EOF command");
            assert_eq!(command, [PEER_LOCK_HOLDER_RELEASE_AFTER_EOF_COMMAND]);
            drop(driver);
            drop(decision);
            println!("{PEER_LOCK_HOLDER_LOCKS_RELEASED}");
        }
        other => panic!("unexpected peer command: {other}"),
    }
    std::io::stdout().flush().expect("flush peer release");
    input.read_to_end(&mut Vec::new()).expect("wait for peer shutdown");
    drop(retained_wake);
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
fn peer_exit_releases_pending_driver_and_decision_waits() {
    const EXECUTION_ID: &str = "00000000000000000000000000000001";
    const PEER_EXIT_DEADLINE: Duration = Duration::from_secs(5);

    let directory = scratch();
    let store = store::open_peer_sql_store(directory.path()).expect("open waiting peer store");
    let mut peer = PeerLockHolder::start(directory.path());
    let runtime =
        tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
    runtime.block_on(async {
        let mut driver =
            Box::pin(store.wait_for_flow_execution_driver_lock(EXECUTION_ID.to_owned()));
        let mut decision =
            Box::pin(store.wait_for_flow_execution_decision_lock(EXECUTION_ID.to_owned()));
        std::future::poll_fn(|context| {
            assert!(driver.as_mut().poll(context).is_pending());
            assert!(decision.as_mut().poll(context).is_pending());
            Poll::Ready(())
        })
        .await;
        peer.terminate();
        let (driver_lock, decision_lock) =
            tokio::time::timeout(PEER_EXIT_DEADLINE, async { tokio::join!(driver, decision) })
                .await
                .expect("peer exit left flow lock waits pending");
        drop(driver_lock.expect("driver lock after peer exit"));
        drop(decision_lock.expect("decision lock after peer exit"));
    });
}

#[cfg(unix)]
#[test]
fn peer_flow_lock_waits_do_not_require_runtime_timer() {
    const EXECUTION_ID: &str = "00000000000000000000000000000001";

    let directory = scratch();
    let store = store::open_peer_sql_store(directory.path()).expect("open waiting store");
    let mut peer = PeerLockHolder::start(directory.path());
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

#[cfg(unix)]
#[test]
fn peer_flow_lock_waits_complete_without_release_notifications() {
    const EXECUTION_ID: &str = "00000000000000000000000000000001";

    let directory = scratch();
    let store = store::open_peer_sql_store(directory.path()).expect("open waiting store");
    let mut peer =
        PeerLockHolder::start_with_mode(directory.path(), Some(PEER_LOCK_HOLDER_MISSED_WAKE));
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
        peer.release_without_wake();
        let (driver_lock, decision_lock) = tokio::join!(driver_wait, decision_wait);
        drop(driver_lock.expect("driver lock after missed wake"));
        drop(decision_lock.expect("decision lock after missed wake"));
    });
    peer.finish();
}

#[cfg(unix)]
#[test]
fn peer_flow_lock_eof_retries_until_contending_holder_releases() {
    const EXECUTION_ID: &str = "00000000000000000000000000000001";
    const EOF_DEADLINE: Duration = Duration::from_secs(5);

    let directory = scratch();
    let store = store::open_peer_sql_store(directory.path()).expect("open waiting store");
    let mut peer = PeerLockHolder::start_with_mode(
        directory.path(),
        Some(PEER_LOCK_HOLDER_EOF_BEFORE_RELEASE),
    );
    let driver_eof =
        store.observe_flow_execution_driver_eof_for_test(EXECUTION_ID).expect("observe driver EOF");
    let decision_eof = store
        .observe_flow_execution_decision_eof_for_test(EXECUTION_ID)
        .expect("observe decision EOF");
    let runtime =
        tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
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
        peer.close_wake_before_release();
        tokio::time::timeout(EOF_DEADLINE, async {
            tokio::select! {
                () = async { tokio::join!(driver_eof.notified(), decision_eof.notified()); } => {}
                result = &mut driver_wait => {
                    panic!("driver wait completed before peer release: {:?}", result.map(|_| ()))
                }
                result = &mut decision_wait => {
                    panic!("decision wait completed before peer release: {:?}", result.map(|_| ()))
                }
            }
        })
        .await
        .expect("waits did not observe peer writer EOF");
        std::future::poll_fn(|context| {
            assert!(driver_wait.as_mut().poll(context).is_pending());
            assert!(decision_wait.as_mut().poll(context).is_pending());
            Poll::Ready(())
        })
        .await;
        peer.release_after_eof();
        let (driver_lock, decision_lock) =
            tokio::time::timeout(EOF_DEADLINE, async { tokio::join!(driver_wait, decision_wait) })
                .await
                .expect("released peer locks left EOF waits pending");
        drop(driver_lock.expect("driver lock after EOF"));
        drop(decision_lock.expect("decision lock after EOF"));
    });
    peer.finish();
}

#[test]
fn saved_versions_remain_immutable_when_the_draft_changes() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let first = definition();
    create_flow(&mut connection, &first).expect("create");
    let version_one =
        save_flow_version(&mut connection, &first.id, |_| Ok(())).expect("save first version");
    assert_eq!(version_one.number, 1);
    let overwritten = sql_query("UPDATE flow_versions SET definition_json = '{}' WHERE flow_id = 'flow-example' AND number = 1")
        .execute(&mut connection);
    assert!(overwritten.is_err());

    let mut revised = first.clone();
    revised.name = "Revised".to_owned();
    revised.nodes[1].label = "Different worker".to_owned();
    save_flow_draft(&mut connection, &revised).expect("save draft");
    let version_two =
        save_flow_version(&mut connection, &first.id, |_| Ok(())).expect("save second version");
    assert_eq!(version_two.number, 2);

    let record = get_flow(&mut connection, &first.id).expect("read");
    assert_eq!(record.versions.len(), 2);
    assert_eq!(record.versions[0].definition, first);
    assert_eq!(record.versions[1].definition, revised);
    assert_eq!(record.draft, revised);
}

#[test]
fn archive_restore_preserves_versions_and_simulations() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let flow = definition();
    create_flow(&mut connection, &flow).expect("create");
    save_flow_version(&mut connection, &flow.id, |_| Ok(())).expect("save version");
    let simulation = FlowSimulation {
        definition: flow.clone(),
        choices: Default::default(),
        events: vec![FlowSimulationEvent {
            node_id: "start".to_owned(),
            outcome: Some("received".to_owned()),
            attempt: 0,
        }],
    };
    record_flow_simulation(&mut connection, &flow.id, &simulation).expect("record simulation");

    let archived = set_flow_archived(&mut connection, &flow.id, true).expect("archive");
    assert!(archived.archived);
    let restored = set_flow_archived(&mut connection, &flow.id, false).expect("restore");
    assert!(!restored.archived);
    let record = get_flow(&mut connection, &flow.id).expect("read");
    assert_eq!(record.versions.len(), 1);
    assert_eq!(record.simulations.len(), 1);
    assert_eq!(record.simulations[0], simulation);
}

#[test]
fn version_save_prevents_draft_replacement_between_validation_and_write() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let flow = definition();
    create_flow(&mut connection, &flow).expect("create");
    save_flow_version(&mut connection, &flow.id, |_| Ok(())).expect("save initial version");

    let mut invalid = flow.clone();
    invalid.nodes[1].settings.role = None;
    DRAFT_REPLACEMENT.with(|attempt| {
        *attempt.borrow_mut() = Some((
            sql_database_path(directory.path()),
            serde_json::to_string(&invalid).expect("replacement JSON"),
            false,
        ));
    });
    let saved =
        save_flow_version(&mut connection, &flow.id, validate_while_attempting_draft_replacement)
            .expect("save version");
    let replaced =
        DRAFT_REPLACEMENT.with(|attempt| attempt.borrow_mut().take().expect("attempt recorded").2);
    assert!(!replaced);
    assert_eq!(saved.number, 2);
    assert_eq!(saved.definition, flow);

    let record = get_flow(&mut connection, &flow.id).expect("read flow");
    assert_eq!(record.versions.len(), 2);
    assert_eq!(record.versions[0].definition, flow);
    assert_eq!(record.versions[1].definition, flow);
    assert_eq!(record.draft, flow);
}
