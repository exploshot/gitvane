#[cfg(unix)]
use std::future::Future;
#[cfg(unix)]
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use shared_errors::{Error, FlowRejection};
use shared_types::flow::{
    FlowDefinition, FlowEdge, FlowExecution, FlowExecutionEvent, FlowExecutionState, FlowLimits,
    FlowNode, FlowNodeExecution, FlowNodeSettings, FlowNodeState, FlowNodeType, FlowPackage,
    FlowPosition,
};
use shared_types::remote_protocol::MAX_RESPONSE_BYTES;
use store::{FLOW_EXECUTION_PAGE_SIZE, MAX_EXECUTION_JSON_BYTES, SqlStore};

use crate::sql_support::scratch;

const _: [(); 1] =
    [(); (FLOW_EXECUTION_PAGE_SIZE * MAX_EXECUTION_JSON_BYTES <= MAX_RESPONSE_BYTES / 2) as usize];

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
        store
            .admit_flow_execution(saved, false, |_| Ok(()))
            .await
            .expect("save archived execution");
    }
    let active = execution(
        &active_flow,
        "active-run".to_owned(),
        page_size + 1,
        FlowExecutionState::Running,
    );
    store.admit_flow_execution(active, false, |_| Ok(())).await.expect("save active execution");
    let completed = execution(
        &active_flow,
        "completed-run".to_owned(),
        page_size + 2,
        FlowExecutionState::Completed,
    );
    store
        .admit_flow_execution(completed, false, |_| Ok(()))
        .await
        .expect("save completed execution");
    store.set_flow_archived(archived_flow.id.clone(), true).await.expect("archive flow");

    let running = store.list_running_flow_executions().await.expect("list running executions");
    assert_eq!(running.len(), FLOW_EXECUTION_PAGE_SIZE + 2);
    assert!(running.iter().all(|item| item.state == FlowExecutionState::Running));
    assert!(running.iter().any(|item| item.id == "archived-run-000"));
    assert!(running.iter().any(|item| item.id == "active-run"));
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
    store
        .admit_flow_execution(original.clone(), false, |_| Ok(()))
        .await
        .expect("create execution");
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
async fn execution_update_with_stale_revision_is_rejected() {
    let directory = scratch();
    let store = open_store(directory.path());
    let flow = seeded_flow(&store).await;
    let original = execution(&flow, "stale-run".to_owned(), 10, FlowExecutionState::Running);
    store
        .admit_flow_execution(original.clone(), false, |_| Ok(()))
        .await
        .expect("create execution");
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
fn released_flow_locks_are_free_while_a_child_holds_inherited_descriptors() {
    const EXECUTION_ID: &str = "00000000000000000000000000000001";
    const INHERITED_LOCK_CHILD_SECONDS: libc::c_uint = 30;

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
    struct InheritedDescriptors(libc::pid_t);
    impl Drop for InheritedDescriptors {
        fn drop(&mut self) {
            unsafe {
                libc::kill(self.0, libc::SIGKILL);
                libc::waitpid(self.0, std::ptr::null_mut(), 0);
            }
        }
    }
    let child = unsafe { libc::fork() };
    assert!(child >= 0, "fork inherited flow descriptors");
    if child == 0 {
        unsafe {
            libc::sleep(INHERITED_LOCK_CHILD_SECONDS);
            libc::_exit(0);
        }
    }
    let child = InheritedDescriptors(child);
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
    assert_eq!(unsafe { libc::kill(child.0, 0) }, 0, "child still holds inherited descriptors");
    drop(next_driver);
    drop(next_decision);
}
