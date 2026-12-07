use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use git2::{Oid, Repository, Signature};
use shared_errors::{Error, FlowRejection, Result};
use shared_types::flow::{
    FlowExecution, FlowExecutionState, FlowNode, FlowNodeRunRole, FlowNodeState, FlowNodeType,
    FlowPackage,
};
use shared_types::{
    LocalCheckResult, LocalCheckRun, LocalCheckStatus, LocalCheckVerdict, LocalCommitOid,
    LocalPullRequestId, LocalRepositoryIdentity,
};
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunServices};
use workspace_runtime::flow_execution::{self, FlowNodeResult, FlowNodeRunner, FlowProgress};
use workspace_runtime::flow_live::LiveFlowRunner;

const TARGET_BRANCH: &str = "flow-proof";
const TARGET_REF: &str = "refs/heads/flow-proof";
const ACTIVE_REF: &str = "refs/heads/phase4";
const PR_ID: &str = "flow-delivery";
const LABEL: &str = "NGG-2165 flow delivery";
const AUTHOR: &str = "Flow Fixture";
const EMAIL: &str = "flow@example.test";
const FILE_NAME: &str = "flow-proof.md";
const BASE_CONTENT: &[u8] = b"base\n";
const HEAD_CONTENT: &[u8] = b"delivered\n";
const DIRTY_CONTENT: &[u8] = b"active checkout edit\n";
const FILE_MODE: i32 = 0o100644;
const FLOW_VERSION: u32 = 1;
const START_TIME: i64 = 1;
const REVIEW_TIME: i64 = 2;
const DELIVERY_TIME: i64 = 3;
const WORKERS: usize = 1;
const POPULATION_FLOOR: usize = 1;
const NODE_POPULATION_FLOOR: usize = 9;
const EVENT_POPULATION_FLOOR: usize = 14;
const MERGE_PARENTS: usize = 2;
const OUTCOME_COMPLETED: &str = "completed";
const OUTCOME_ACCEPTED: &str = "accepted";
const OUTCOME_PASSED: &str = "passed";
const GREEN_GATE: &str = "Green";

struct StoredProgress {
    store: Arc<store::SqlStore>,
    revision: tokio::sync::Mutex<u64>,
}

impl FlowProgress for StoredProgress {
    fn persist<'a>(
        &'a self,
        execution: &'a FlowExecution,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        Box::pin(async move {
            let mut revision = self.revision.lock().await;
            self.store.update_flow_execution(execution.clone(), *revision).await?;
            *revision = execution.revision;
            Ok(())
        })
    }
}

struct PreparedFlowRunner {
    live: LiveFlowRunner,
    failed_author: Option<String>,
}

impl FlowNodeRunner for PreparedFlowRunner {
    fn execute<'a>(
        &'a self,
        node: &'a FlowNode,
        execution: &'a mut FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<FlowNodeResult>> + Send + 'a>> {
        Box::pin(async move {
            let mut result = FlowNodeResult::new(OUTCOME_COMPLETED);
            match node.kind {
                FlowNodeType::AgentsPlan => result.plan = Some(vec![LABEL.to_owned()]),
                FlowNodeType::AgentsRun => {
                    let run_id = shared_types::agent_runtime::AgentRunId::generate()
                        .expect("run id")
                        .to_hex();
                    progress.record_run(execution, run_id.clone(), FlowNodeRunRole::Author).await?;
                    if self.failed_author.as_deref() == Some(node.id.as_str()) {
                        result.outcome = "failed".to_owned();
                    } else {
                        progress.record_task(execution, run_id, PR_ID.to_owned()).await?;
                    }
                }
                FlowNodeType::AgentsReview => {
                    result.outcome = OUTCOME_ACCEPTED.to_owned();
                    result.review_verdict = Some(OUTCOME_ACCEPTED.to_owned());
                }
                FlowNodeType::DeliveryIntegrate => {
                    result.outcome = OUTCOME_PASSED.to_owned();
                    result.gate_result = Some(GREEN_GATE.to_owned());
                }
                FlowNodeType::DeliveryHarvest | FlowNodeType::DeliveryCleanup => {
                    return self.live.execute(node, execution, progress).await;
                }
                _ => return Err(Error::Flow { reason: FlowRejection::UnknownNode }),
            }
            Ok(result)
        })
    }

    fn integrate<'a>(
        &'a self,
        execution: &'a FlowExecution,
        progress: &'a dyn FlowProgress,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
        self.live.integrate(execution, progress)
    }
}

fn commit(
    repository: &Repository,
    content: &[u8],
    parent: Option<Oid>,
) -> std::result::Result<Oid, git2::Error> {
    let blob = repository.blob(content)?;
    let mut builder = repository.treebuilder(None)?;
    builder.insert(FILE_NAME, blob, FILE_MODE)?;
    let tree = repository.find_tree(builder.write()?)?;
    let signature = Signature::now(AUTHOR, EMAIL)?;
    let parent = parent.map(|oid| repository.find_commit(oid)).transpose()?;
    let parents: Vec<_> = parent.iter().collect();
    repository.commit(None, &signature, &signature, LABEL, &tree, &parents)
}

#[tokio::test]
async fn integrate_approval_delivers_to_non_checked_out_package_branch()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    deliver_with_authors(None, false).await
}

#[tokio::test]
async fn live_delivery_uses_successful_author_when_first_definition_author_is_unvisited()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    deliver_with_authors(Some(false), false).await
}

#[tokio::test]
async fn live_delivery_uses_successful_fallback_after_failed_author()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    deliver_with_authors(Some(true), false).await
}

#[tokio::test]
async fn live_delivery_rejects_earlier_success_after_latest_author_failed()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    deliver_with_authors(Some(true), true).await
}

async fn deliver_with_authors(
    alternate: Option<bool>,
    failed_latest: bool,
) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("repository");
    let repository = Repository::init(&path)?;
    let path = path.canonicalize()?;
    let repository_path = path.to_str().ok_or("repository path is not UTF-8")?.to_owned();
    let mut config = repository.config()?;
    config.set_str("user.name", AUTHOR)?;
    config.set_str("user.email", EMAIL)?;
    let base = commit(&repository, BASE_CONTENT, None)?;
    let head = commit(&repository, HEAD_CONTENT, Some(base))?;
    repository.reference(ACTIVE_REF, base, false, LABEL)?;
    repository.reference(TARGET_REF, base, false, LABEL)?;
    repository.set_head(ACTIVE_REF)?;
    repository.checkout_head(None)?;
    std::fs::write(path.join(FILE_NAME), DIRTY_CONTENT)?;
    let index_tree = repository.index()?.write_tree()?;
    let worktrees = git_engine::list_worktrees(&repository_path)?;
    assert!(worktrees.len() >= POPULATION_FLOOR);
    assert!(worktrees.iter().all(|tree| tree.branch_name.as_deref() != Some(TARGET_BRANCH)));
    let id = git_engine::LocalPullRequestId::parse(PR_ID)?;
    let created = git_engine::create_local_pull_request(
        &repository_path,
        &git_engine::CreateLocalPullRequestRequest {
            id: id.clone(),
            title: LABEL.to_owned(),
            base: base.to_string(),
            head: head.to_string(),
        },
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )?;
    assert!(matches!(created, git_engine::CreateLocalPullRequestOutcome::Created(_)));
    let store = Arc::new(store::open_app_sql_store(&directory.path().join("data"))?);
    let common = git_engine::repository_identity(&repository_path)?;
    let identity = LocalRepositoryIdentity::new(common.to_str().ok_or("common path is not UTF-8")?);
    store
        .record_local_check_run(
            identity.clone(),
            LocalPullRequestId::new(PR_ID),
            LocalCheckRun {
                head_oid: LocalCommitOid::new(head.to_string()),
                started_at: START_TIME,
                finished_at: REVIEW_TIME,
                checks: vec![LocalCheckResult {
                    name: LABEL.to_owned(),
                    status: LocalCheckStatus::Passed,
                    output_excerpt: String::new(),
                }],
                verdict: LocalCheckVerdict::Green,
            },
        )
        .await?;
    let stored_gate = store
        .latest_local_check_run(
            identity,
            LocalPullRequestId::new(PR_ID),
            LocalCommitOid::new(head.to_string()),
        )
        .await?
        .ok_or("stored gate is missing")?;
    assert!(stored_gate.checks.len() >= POPULATION_FLOOR);
    assert!(stored_gate.checks.iter().all(|check| check.status == LocalCheckStatus::Passed));
    assert_eq!(stored_gate.verdict, LocalCheckVerdict::Green);
    let services = RunServices::new(
        Arc::new(workspace_runtime::repository_scope::RepositoryScope::default()),
        Arc::clone(&store),
        workspace_runtime::jobs::GitScheduler::new(Default::default())?,
        Arc::new(agents::LeaseService::new(WORKERS, Arc::new(agents::SystemLeaseClock))?),
        DEFAULT_RUN_CAPACITY,
        workspace_runtime::agent_run_launch::RunLaunchConfig::default(),
    )?;
    let runner = PreparedFlowRunner {
        live: LiveFlowRunner::new(Arc::new(services), Arc::clone(&store), None),
        failed_author: if failed_latest {
            Some("alternative-author".to_owned())
        } else {
            alternate.filter(|failed| *failed).map(|_| "implement".to_owned())
        },
    };
    let mut definition = workspace_runtime::flows::built_in_definition();
    if let Some(failed) = alternate {
        let mut author = definition
            .nodes
            .iter()
            .find(|node| node.kind == FlowNodeType::AgentsRun)
            .ok_or("author missing")?
            .clone();
        author.id = "alternative-author".to_owned();
        let edges: Vec<_> = definition
            .edges
            .iter()
            .filter(|edge| edge.from == "implement")
            .cloned()
            .map(|mut edge| {
                edge.from = author.id.clone();
                edge
            })
            .collect();
        assert_eq!(edges.len(), 2);
        definition.nodes.insert(0, author);
        definition
            .edges
            .iter_mut()
            .find(|edge| edge.from == "implement" && edge.outcome == "failed")
            .ok_or("failure edge missing")?
            .to = "alternative-author".to_owned();
        if failed {
            definition.nodes.reverse();
        }
        definition.edges.extend(edges);
    }
    if failed_latest {
        for edge in &mut definition.edges {
            if edge.from == "implement" && edge.outcome == "completed" {
                edge.to = "alternative-author".to_owned();
            }
            if edge.from == "alternative-author" && edge.outcome == "failed" {
                edge.to = "review".to_owned();
            }
        }
    }
    definition.id = PR_ID.to_owned();
    workspace_runtime::flows::validate(&definition)?;
    store.create_flow(definition.clone()).await?;
    store.save_flow_version(PR_ID.to_owned(), workspace_runtime::flows::validate).await?;
    let mut execution = flow_execution::start(
        PR_ID.to_owned(),
        FLOW_VERSION,
        definition,
        FlowPackage {
            repository_path: repository_path.clone(),
            title: LABEL.to_owned(),
            brief: LABEL.to_owned(),
            target_branch: TARGET_BRANCH.to_owned(),
            plan: None,
            multiplan_approval: None,
        },
        START_TIME,
    )?;
    execution = store.create_flow_execution(execution).await?;
    let progress = StoredProgress {
        store: Arc::clone(&store),
        revision: tokio::sync::Mutex::new(execution.revision),
    };
    flow_execution::drive_with_progress(&runner, &progress, &mut execution, START_TIME).await?;
    assert_eq!(execution.state, FlowExecutionState::WaitingReview);
    if let Some(failed) = alternate {
        let alternative = execution
            .nodes
            .iter()
            .find(|node| node.node_id == "alternative-author")
            .ok_or("alternative missing")?;
        assert_eq!(alternative.attempts, u32::from(failed));
        let first = execution
            .nodes
            .iter()
            .find(|node| node.node_id == "implement")
            .ok_or("first author missing")?;
        assert_eq!(first.attempts, 1);
        assert_eq!(first.local_pull_request_ids().count(), usize::from(failed_latest || !failed));
    }
    flow_execution::approve_with_progress(&runner, &progress, &mut execution, REVIEW_TIME).await?;
    if failed_latest {
        assert_eq!(execution.state, FlowExecutionState::Unavailable);
        let failure = execution.events.last().ok_or("harvest failure missing")?;
        assert_eq!(failure.state, FlowNodeState::Failed);
        assert_eq!(failure.node_id, "harvest");
        assert_eq!(
            failure.outcome,
            Some(Error::Flow { reason: FlowRejection::ExecutionUnavailable }.to_string())
        );
        assert_eq!(repository.refname_to_id(TARGET_REF)?, base);
        assert_eq!(repository.refname_to_id(ACTIVE_REF)?, base);
        assert_eq!(repository.index()?.write_tree()?, index_tree);
        assert_eq!(std::fs::read(path.join(FILE_NAME))?, DIRTY_CONTENT);
        return Ok(());
    }
    assert_eq!(execution.state, FlowExecutionState::WaitingDelivery);
    assert_eq!(execution.package.target_branch, TARGET_BRANCH);
    assert!(execution.nodes.len() >= NODE_POPULATION_FLOOR);
    let delivery = execution
        .nodes
        .iter()
        .find(|node| node.node_id == execution.current_node_id)
        .ok_or("delivery node is missing")?;
    assert!(delivery.gate_results.len() >= POPULATION_FLOOR);
    assert!(delivery.gate_results.iter().all(|gate| gate == GREEN_GATE));
    assert_eq!(repository.refname_to_id(TARGET_REF)?, base);
    flow_execution::approve_with_progress(&runner, &progress, &mut execution, DELIVERY_TIME)
        .await?;
    assert_eq!(execution.state, FlowExecutionState::Completed);
    assert!(execution.events.len() >= EVENT_POPULATION_FLOOR);
    assert!(execution.events.iter().all(|event| event.state != FlowNodeState::Failed));
    let merged = repository.refname_to_id(TARGET_REF)?;
    assert_ne!(merged, base);
    let commit = repository.find_commit(merged)?;
    assert_eq!(commit.parent_count(), MERGE_PARENTS);
    assert_eq!(commit.parent_id(0)?, base);
    assert_eq!(commit.parent_id(1)?, head);
    let tree = commit.tree()?;
    let entry = tree.get_name(FILE_NAME).ok_or("delivered file is missing")?;
    assert_eq!(repository.find_blob(entry.id())?.content(), HEAD_CONTENT);
    let git_engine::OpenLocalPullRequestOutcome::Found(record) =
        git_engine::open_local_pull_request(&repository_path, &id)?
    else {
        return Err("merged local PR is missing".into());
    };
    assert_eq!(record.state, git_engine::LocalPullRequestState::Merged);
    assert_eq!(record.merge_oid, Some(merged.to_string()));
    assert_eq!(repository.head()?.name()?, ACTIVE_REF);
    assert_eq!(repository.refname_to_id(ACTIVE_REF)?, base);
    assert_eq!(repository.index()?.write_tree()?, index_tree);
    assert_eq!(std::fs::read(path.join(FILE_NAME))?, DIRTY_CONTENT);
    Ok(())
}
