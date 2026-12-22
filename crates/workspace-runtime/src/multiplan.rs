use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::Arc;

use serde::Serialize;
use sha2::{Digest, Sha256};
use shared_errors::{Error, MultiplanRejection, Result};
use shared_types::flow::{
    FlowExecution, FlowExecutionState, FlowNodeState, FlowNodeType, FlowPackage,
    MultiplanFlowApproval,
};
use shared_types::multiplan::{
    Multiplan, MultiplanAnalysis, MultiplanApproval, MultiplanApprovalReceipt,
    MultiplanApprovalState, MultiplanApprovedDecision, MultiplanBlockingCycle, MultiplanBoardGroup,
    MultiplanBucket, MultiplanBuildState, MultiplanCiStatus, MultiplanCriticalPath,
    MultiplanDependency, MultiplanDependencyKind, MultiplanFailure, MultiplanGraphSnapshot,
    MultiplanPr, MultiplanPrApprovalState, MultiplanPrSource, MultiplanPrStatus, MultiplanQuestion,
    MultiplanQuestionState, MultiplanQueuedBuild, MultiplanRankReason, MultiplanRankedPr,
    MultiplanRepositoryState, MultiplanSnapshot, MultiplanStanding, MultiplanStandingState,
    MultiplanUnavailableReason, MultiplanUnavailableRepository, MultiplanVerifyOutcome,
};
use shared_types::{PrReviewDecision, PullRequestMergeability};

use crate::flow_execution::{self, FlowNodeRunner};
use crate::flow_service::FlowService;
use crate::flows;
use crate::multiplan_questions::closed_pr_proceeds;
use crate::repository_scope::RepositoryScope;
use crate::space_programmes::SharedProgramme;
use crate::unix_millis;

const LOCAL_APPROVER: &str = "local";
const APPROVED_BUILD_INSTRUCTIONS: &str = "Implement the approved multiplan PR described by this JSON. Follow its selected decisions and verification definitions.";
pub(crate) const LOCAL_BRANCH_PREFIX: &str = "refs/heads/";

const TOP_FIVE: usize = 5;
const REASON_KEY_LIMIT: usize = 3;
const COST_SAME_REPOSITORY_AND_GROUP: u8 = 0;
const COST_SAME_GROUP: u8 = 1;
const COST_SAME_REPOSITORY: u8 = 2;
const COST_OTHER: u8 = 3;
const PROVIDER_IDENTITY: u8 = 0;
const LOCAL_IDENTITY: u8 = 1;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ApprovedPackageStage {
    Build,
    MergedRecovery,
}

pub fn rejected(reason: MultiplanRejection) -> Error {
    Error::Multiplan { reason }
}

pub fn now_ms() -> Result<i64> {
    unix_millis::now().map_err(|_| rejected(MultiplanRejection::TimestampUnavailable))
}

fn snapshot(store: &store::SqlStore, id: &str) -> Result<MultiplanSnapshot> {
    store::load_multiplan(store, id)?.ok_or_else(|| rejected(MultiplanRejection::NotFound))
}

pub fn list(store: &store::SqlStore) -> Result<Vec<Multiplan>> {
    store::list_multiplans(store)
}

pub(crate) fn pr_by_key<'a>(snapshot: &'a MultiplanSnapshot, key: &str) -> Result<&'a MultiplanPr> {
    let mut matches = snapshot.prs.iter().filter(|pr| pr.key == key);
    let pr = matches.next().ok_or_else(|| rejected(MultiplanRejection::PullRequestNotFound))?;
    if matches.next().is_some() {
        return Err(rejected(MultiplanRejection::AmbiguousPullRequestKey));
    }
    Ok(pr)
}

fn validate_blocking_graph(snapshot: &MultiplanSnapshot) -> Result<()> {
    let prs: HashMap<&str, &MultiplanPr> =
        snapshot.prs.iter().map(|pr| (pr.id.as_str(), pr)).collect();
    if prs.len() != snapshot.prs.len() {
        return Err(rejected(MultiplanRejection::InvalidDependency));
    }
    let mut incoming: HashMap<&str, usize> = prs.keys().map(|id| (*id, 0)).collect();
    let mut outgoing: HashMap<&str, Vec<&str>> = HashMap::new();
    for edge in &snapshot.dependencies {
        let from = prs
            .get(edge.from_pr_id.as_str())
            .ok_or_else(|| rejected(MultiplanRejection::InvalidDependency))?;
        let to = prs
            .get(edge.to_pr_id.as_str())
            .ok_or_else(|| rejected(MultiplanRejection::InvalidDependency))?;
        if from.id == to.id {
            return Err(rejected(MultiplanRejection::InvalidDependency));
        }
        if edge.kind == MultiplanDependencyKind::Stack && from.repository_id != to.repository_id {
            return Err(rejected(MultiplanRejection::CrossRepositoryStack));
        }
        if edge.kind != MultiplanDependencyKind::Relates {
            let count = incoming
                .get_mut(edge.to_pr_id.as_str())
                .ok_or_else(|| rejected(MultiplanRejection::InvalidDependency))?;
            *count += 1;
            outgoing.entry(edge.from_pr_id.as_str()).or_default().push(edge.to_pr_id.as_str());
        }
    }
    let mut queue: VecDeque<&str> =
        incoming.iter().filter_map(|(id, count)| (*count == 0).then_some(*id)).collect();
    let mut visited = 0;
    while let Some(id) = queue.pop_front() {
        visited += 1;
        if let Some(edges) = outgoing.get(id) {
            for to in edges {
                let count = incoming
                    .get_mut(to)
                    .ok_or_else(|| rejected(MultiplanRejection::InvalidDependency))?;
                *count -= 1;
                if *count == 0 {
                    queue.push_back(to);
                }
            }
        }
    }
    if visited != prs.len() {
        return Err(rejected(MultiplanRejection::DependencyCycle));
    }
    Ok(())
}

fn current_decisions(
    snapshot: &MultiplanSnapshot,
    pr_id: &str,
) -> Result<Vec<MultiplanApprovedDecision>> {
    let mut decisions = Vec::new();
    for question in snapshot.questions.iter().filter(|question| {
        question.pr_id.as_deref() == Some(pr_id)
            && matches!(
                question.state,
                MultiplanQuestionState::Open | MultiplanQuestionState::Answered
            )
    }) {
        if question.content_hash != store::question_content_hash(question)? {
            return Err(rejected(MultiplanRejection::Stale));
        }
        let decision = current_decision(snapshot, question);
        if question.required && decision.is_none() {
            return Err(rejected(MultiplanRejection::QuestionsOpen));
        }
        if let Some(decision) = decision {
            decisions.push(MultiplanApprovedDecision {
                question_id: decision.question_id.clone(),
                option_id: decision.option_id.clone(),
                note: decision.note.clone(),
                question_content_hash: decision.question_content_hash.clone(),
            });
        }
    }
    Ok(decisions)
}

pub fn build_state(snapshot: &MultiplanSnapshot, pr_id: &str) -> Result<MultiplanBuildState> {
    validate_blocking_graph(snapshot)?;
    let pr = snapshot
        .prs
        .iter()
        .find(|pr| pr.id == pr_id)
        .ok_or_else(|| rejected(MultiplanRejection::PullRequestNotFound))?;
    let mut waiting_on_pr_ids = Vec::new();
    let mut seen = HashSet::new();
    for dependency in snapshot.dependencies.iter().filter(|edge| edge.to_pr_id == pr_id) {
        let ready = snapshot
            .prs
            .iter()
            .find(|pr| pr.id == dependency.from_pr_id)
            .ok_or_else(|| rejected(MultiplanRejection::InvalidDependency))?;
        if !dependency_satisfied(snapshot, dependency.kind, ready)?
            && seen.insert(dependency.from_pr_id.as_str())
        {
            waiting_on_pr_ids.push(dependency.from_pr_id.clone());
        }
    }
    waiting_on_pr_ids.sort();
    let waiting_on_checks = pr.status == MultiplanPrStatus::NeedsFix
        || pr.ci == MultiplanCiStatus::Red
        || pr.verify_checks.iter().any(|check| check.outcome == MultiplanVerifyOutcome::Failed);
    if waiting_on_pr_ids.is_empty() && !waiting_on_checks {
        Ok(MultiplanBuildState::Ready)
    } else {
        Ok(MultiplanBuildState::Queued { waiting_on_pr_ids, waiting_on_checks })
    }
}

fn dependency_satisfied(
    snapshot: &MultiplanSnapshot,
    kind: MultiplanDependencyKind,
    predecessor: &MultiplanPr,
) -> Result<bool> {
    Ok(match kind {
        MultiplanDependencyKind::Relates => true,
        MultiplanDependencyKind::Stack | MultiplanDependencyKind::MergeFirst => {
            predecessor.status == MultiplanPrStatus::Merged
                || (predecessor.status == MultiplanPrStatus::Closed
                    && closed_pr_proceeds(snapshot, &predecessor.id)?)
        }
        MultiplanDependencyKind::Production => {
            predecessor.status == MultiplanPrStatus::Merged
                || (predecessor.status == MultiplanPrStatus::Closed
                    && closed_pr_proceeds(snapshot, &predecessor.id)?)
                || (predecessor.status == MultiplanPrStatus::ReadyMerge
                    && !predecessor.live_state.is_some_and(|live| {
                        live.review_decision == Some(PrReviewDecision::ChangesRequested)
                    })
                    && approval_state(snapshot, &predecessor.id)?
                        == MultiplanApprovalState::Approved)
        }
    })
}

pub fn approval_state(snapshot: &MultiplanSnapshot, pr_id: &str) -> Result<MultiplanApprovalState> {
    let pr = snapshot
        .prs
        .iter()
        .find(|pr| pr.id == pr_id)
        .ok_or_else(|| rejected(MultiplanRejection::PullRequestNotFound))?;
    let Some(approval) = snapshot.approvals.iter().find(|approval| approval.pr_id == pr_id) else {
        return Ok(MultiplanApprovalState::Pending);
    };
    let decisions = current_decisions(snapshot, pr_id);
    if approval.approved_content_hash == pr.content_hash
        && pr.content_hash == store::pr_content_hash(snapshot, pr_id)?
        && decisions.is_ok_and(|decisions| {
            decisions.len() == approval.decisions.len()
                && decisions.iter().all(|decision| approval.decisions.contains(decision))
        })
        && approved(snapshot, pr)
    {
        Ok(MultiplanApprovalState::Approved)
    } else {
        Ok(MultiplanApprovalState::Changed)
    }
}

pub fn queued_builds(snapshot: &MultiplanSnapshot) -> Result<Vec<MultiplanQueuedBuild>> {
    validate_blocking_graph(snapshot)?;
    let mut builds = Vec::new();
    for pr in &snapshot.prs {
        if !matches!(
            pr.status,
            MultiplanPrStatus::Merged
                | MultiplanPrStatus::Closed
                | MultiplanPrStatus::InProgress
                | MultiplanPrStatus::ReadyMerge
        ) && approval_state(snapshot, &pr.id)? == MultiplanApprovalState::Approved
        {
            builds.push(MultiplanQueuedBuild {
                pr_id: pr.id.clone(),
                build_state: build_state(snapshot, &pr.id)?,
            });
        }
    }
    Ok(builds)
}

pub async fn load_queued_builds(
    store: &store::SqlStore,
    multiplan_id: &str,
) -> Result<Vec<MultiplanQueuedBuild>> {
    crate::flow_service::reconcile_multiplan_builds(store, multiplan_id).await?;
    queued_builds(&snapshot(store, multiplan_id)?)
}

pub fn approval_states(snapshot: &MultiplanSnapshot) -> Result<Vec<MultiplanPrApprovalState>> {
    snapshot
        .prs
        .iter()
        .map(|pr| {
            Ok(MultiplanPrApprovalState {
                pr_id: pr.id.clone(),
                state: approval_state(snapshot, &pr.id)?,
            })
        })
        .collect()
}

pub fn approve(
    store: &store::SqlStore,
    multiplan_id: &str,
    pr_key: &str,
    expected_revision: i64,
    expected_content_hash: &str,
) -> Result<MultiplanApprovalReceipt> {
    let mut snapshot = snapshot(store, multiplan_id)?;
    let receipt = approve_snapshot(
        &mut snapshot,
        pr_key,
        expected_revision,
        expected_content_hash,
        now_ms()?,
    )?;
    store::save_multiplan_at_revision(store, snapshot, expected_revision)?;
    Ok(receipt)
}

pub fn approve_snapshot(
    snapshot: &mut MultiplanSnapshot,
    pr_key: &str,
    expected_revision: i64,
    expected_content_hash: &str,
    approved_at_ms: i64,
) -> Result<MultiplanApprovalReceipt> {
    if snapshot.multiplan.revision != expected_revision {
        return Err(rejected(MultiplanRejection::StaleRevision));
    }
    let pr = pr_by_key(snapshot, pr_key)?;
    if pr.content_hash != expected_content_hash
        || pr.content_hash != store::pr_content_hash(snapshot, &pr.id)?
    {
        return Err(rejected(MultiplanRejection::Stale));
    }
    if pr.status == MultiplanPrStatus::Merged {
        return Err(rejected(MultiplanRejection::AlreadyMerged));
    }
    if pr.status == MultiplanPrStatus::Closed {
        return Err(rejected(MultiplanRejection::InvalidState));
    }
    if pr.repository_state != MultiplanRepositoryState::Available {
        return Err(rejected(MultiplanRejection::RepositoryUnavailable));
    }
    let pr_id = pr.id.clone();
    let invalidate_build = pr.status == MultiplanPrStatus::ReadyMerge
        && approval_state(snapshot, &pr_id)? != MultiplanApprovalState::Approved;
    let decisions = current_decisions(snapshot, &pr_id)?;
    let build_state = build_state(snapshot, &pr_id)?;
    let approval = MultiplanApproval {
        pr_id: pr_id.clone(),
        approved_content_hash: expected_content_hash.to_owned(),
        approved_by: LOCAL_APPROVER.to_owned(),
        approved_at_ms,
        decisions,
    };
    if invalidate_build {
        let pr = snapshot
            .prs
            .iter_mut()
            .find(|pr| pr.id == pr_id)
            .ok_or_else(|| rejected(MultiplanRejection::PullRequestNotFound))?;
        pr.status = MultiplanPrStatus::NotStarted;
        pr.updated_at_ms = approved_at_ms;
    }
    snapshot.approvals.retain(|entry| entry.pr_id != pr_id);
    snapshot.approvals.push(approval.clone());
    snapshot.multiplan.revision = snapshot
        .multiplan
        .revision
        .checked_add(1)
        .ok_or_else(|| rejected(MultiplanRejection::Stale))?;
    snapshot.multiplan.updated_at_ms = approval.approved_at_ms;
    let multiplan_revision = snapshot.multiplan.revision;
    Ok(MultiplanApprovalReceipt { approval, multiplan_revision, build_state })
}

pub async fn require_current_approval(
    store: &store::SqlStore,
    gate: &MultiplanFlowApproval,
    repository_path: &str,
) -> Result<()> {
    let snapshot = snapshot(store, &gate.multiplan_id)?;
    let pr = approval_gate(&snapshot, gate)?;
    require_repository_binding(store, pr, repository_path).await
}

async fn require_repository_binding(
    store: &store::SqlStore,
    pr: &MultiplanPr,
    repository_path: &str,
) -> Result<()> {
    if pr.repository_state != MultiplanRepositoryState::Available {
        return Err(rejected(MultiplanRejection::RepositoryUnavailable));
    }
    let id = store::RecordId::parse(&pr.repository_id)
        .map_err(|_| rejected(MultiplanRejection::BuildUnavailable))?;
    let repository = store
        .find_repository(id)
        .await?
        .ok_or_else(|| rejected(MultiplanRejection::RepositoryUnavailable))?;
    let metadata = git_engine::repository_metadata(repository_path)?;
    if metadata.common() != Path::new(repository.canonical_git_dir.as_str()) {
        return Err(rejected(MultiplanRejection::BuildUnavailable));
    }
    Ok(())
}

pub async fn repository_memberships(
    store: &store::SqlStore,
    repository_path: &str,
) -> Result<Vec<(String, String)>> {
    let metadata = git_engine::repository_metadata(repository_path)?;
    let common = metadata
        .common()
        .to_str()
        .ok_or_else(|| rejected(MultiplanRejection::RepositoryUnavailable))?;
    let path = store::LocalDirectoryPath::parse(common)
        .map_err(|_| rejected(MultiplanRejection::RepositoryUnavailable))?;
    let Some(repository) = store.find_repository_by_canonical_git_dir(path).await? else {
        return Ok(Vec::new());
    };
    store::multiplan_prs_for_repository(store, repository.id.as_str())
}

pub async fn require_flow_package(store: &store::SqlStore, package: &FlowPackage) -> Result<()> {
    require_bound_flow_package(store, package).await?;
    if let Some(gate) = &package.multiplan_approval {
        let snapshot = snapshot(store, &gate.multiplan_id)?;
        let pr = approval_gate(&snapshot, gate)?;
        if matches!(pr.status, MultiplanPrStatus::InProgress | MultiplanPrStatus::ReadyMerge) {
            return Err(rejected(MultiplanRejection::BuildBlocked));
        }
    }
    Ok(())
}

pub(crate) async fn require_bound_flow_package(
    store: &store::SqlStore,
    package: &FlowPackage,
) -> Result<()> {
    if let Some(gate) = &package.multiplan_approval {
        require_current_approval(store, gate, &package.repository_path).await?;
        let snapshot = snapshot(store, &gate.multiplan_id)?;
        let pr = approval_gate(&snapshot, gate)?;
        if *package
            != approved_flow_package(
                store,
                &snapshot,
                pr,
                gate,
                package.repository_path.clone(),
                ApprovedPackageStage::Build,
            )
            .await?
        {
            return Err(rejected(MultiplanRejection::ApprovalRequired));
        }
    }
    Ok(())
}

pub(crate) async fn require_resumable_flow_execution(
    store: &store::SqlStore,
    execution: &FlowExecution,
) -> Result<()> {
    let package = &execution.package;
    let Some(gate) = &package.multiplan_approval else {
        return Ok(());
    };
    let snapshot = snapshot(store, &gate.multiplan_id)?;
    let pr = approved_pr(&snapshot, gate)?;
    require_repository_binding(store, pr, &package.repository_path).await?;
    if !merged_delivery_recovery(execution)? {
        return require_bound_flow_package(store, package).await;
    }
    if *package
        != approved_flow_package(
            store,
            &snapshot,
            pr,
            gate,
            package.repository_path.clone(),
            ApprovedPackageStage::MergedRecovery,
        )
        .await?
    {
        return Err(rejected(MultiplanRejection::ApprovalRequired));
    }
    store.set_multiplan_merged_from_artifact(execution.id.clone(), now_ms()?).await
}

fn merged_delivery_recovery(execution: &FlowExecution) -> Result<bool> {
    let node = execution
        .definition
        .nodes
        .iter()
        .find(|node| node.id == execution.current_node_id)
        .ok_or_else(|| rejected(MultiplanRejection::BuildUnavailable))?;
    let recoverable = match node.kind {
        FlowNodeType::DeliveryIntegrate => {
            matches!(
                execution.state,
                FlowExecutionState::Interrupted | FlowExecutionState::Unavailable
            ) && flow_execution::delivery_approved(execution)
        }
        _ => {
            execution.state == FlowExecutionState::Interrupted
                && execution.definition.nodes.iter().any(|node| {
                    node.kind == FlowNodeType::DeliveryIntegrate
                        && flow_execution::delivery_approved_for(execution, &node.id)
                        && execution.nodes.iter().any(|entry| {
                            entry.node_id == node.id && entry.state == FlowNodeState::Completed
                        })
                        && execution
                            .events
                            .iter()
                            .rev()
                            .find(|event| event.node_id == node.id)
                            .is_some_and(|event| {
                                event.state == FlowNodeState::Completed
                                    && event.outcome.as_deref()
                                        == Some(flow_execution::OUTCOME_PASSED)
                            })
                })
        }
    };
    if !recoverable {
        return Ok(false);
    }
    let id = multiplan_build_local_pr_id(execution)?;
    let mut recorded = false;
    for entry in &execution.nodes {
        for artifact_id in entry.local_pull_request_ids() {
            if *artifact_id != id {
                return Err(rejected(MultiplanRejection::ApprovalRequired));
            }
            recorded = true;
        }
    }
    if !recorded {
        return Ok(false);
    }
    let id = git_engine::LocalPullRequestId::parse(&id)?;
    let artifact =
        match git_engine::open_local_pull_request(&execution.package.repository_path, &id)? {
            git_engine::OpenLocalPullRequestOutcome::Found(artifact) => artifact,
            git_engine::OpenLocalPullRequestOutcome::Missing => return Ok(false),
            git_engine::OpenLocalPullRequestOutcome::Refused(_) => {
                return Err(rejected(MultiplanRejection::BuildUnavailable));
            }
        };
    if artifact.state != git_engine::LocalPullRequestState::Merged {
        return Ok(false);
    }
    let target = git_engine::resolve_revision(
        &execution.package.repository_path,
        &execution.package.target_branch,
    )?;
    let merged = artifact
        .merge_oid
        .as_deref()
        .ok_or_else(|| rejected(MultiplanRejection::BuildUnavailable))?;
    if merged != target
        && (node.kind == FlowNodeType::DeliveryIntegrate
            || git_engine::resolve_merge_base(&execution.package.repository_path, merged, &target)?
                != merged)
    {
        return Err(rejected(MultiplanRejection::BuildUnavailable));
    }
    Ok(true)
}

pub struct MultiplanMergeGuard {
    pub multiplan_id: String,
    pub revision: i64,
    pub execution_id: String,
}

pub async fn merge_guard(
    store: &store::SqlStore,
    repository_path: &str,
    local_pr_id: &str,
    target_branch: &str,
) -> Result<Option<MultiplanMergeGuard>> {
    let memberships = repository_memberships(store, repository_path).await?;
    let mut match_entry = None;
    for (multiplan_id, pr_id) in &memberships {
        if multiplan_local_pr_id(multiplan_id, pr_id)? == local_pr_id {
            return Err(rejected(MultiplanRejection::ApprovalRequired));
        }
        for (index, execution) in store
            .list_multiplan_flow_executions(multiplan_id.clone(), pr_id.clone())
            .await?
            .into_iter()
            .enumerate()
        {
            for node in &execution.nodes {
                for run_id in node.run_ids() {
                    let run_id = shared_types::agent_runtime::AgentRunId::try_from(run_id.clone())?;
                    if crate::agent_author::local_pr_id_for_run(run_id) == local_pr_id {
                        return Err(rejected(MultiplanRejection::ApprovalRequired));
                    }
                }
            }
            if multiplan_build_local_pr_id(&execution)? != local_pr_id {
                continue;
            }
            if index != 0
                || match_entry.is_some()
                || execution.package.target_branch != target_branch
                || !execution
                    .nodes
                    .iter()
                    .any(|node| node.local_pull_request_ids().any(|id| id == local_pr_id))
            {
                return Err(rejected(MultiplanRejection::ApprovalRequired));
            }
            let gate = execution
                .package
                .multiplan_approval
                .as_ref()
                .ok_or_else(|| rejected(MultiplanRejection::ApprovalRequired))?;
            require_current_approval(store, gate, repository_path).await?;
            let snapshot = snapshot(store, multiplan_id)?;
            approval_gate(&snapshot, gate)?;
            match_entry = Some(MultiplanMergeGuard {
                multiplan_id: multiplan_id.clone(),
                revision: snapshot.multiplan.revision,
                execution_id: execution.id,
            });
        }
    }
    Ok(match_entry)
}

pub fn approval_gate<'a>(
    snapshot: &'a MultiplanSnapshot,
    gate: &MultiplanFlowApproval,
) -> Result<&'a MultiplanPr> {
    let pr = approved_pr(snapshot, gate)?;
    if pr.status == MultiplanPrStatus::Merged {
        return Err(rejected(MultiplanRejection::AlreadyMerged));
    }
    if pr.status == MultiplanPrStatus::Closed {
        return Err(rejected(MultiplanRejection::InvalidState));
    }
    if pr.repository_state != MultiplanRepositoryState::Available {
        return Err(rejected(MultiplanRejection::RepositoryUnavailable));
    }
    if build_state(snapshot, &pr.id)? != MultiplanBuildState::Ready {
        return Err(rejected(MultiplanRejection::BuildBlocked));
    }
    Ok(pr)
}

fn approved_pr<'a>(
    snapshot: &'a MultiplanSnapshot,
    gate: &MultiplanFlowApproval,
) -> Result<&'a MultiplanPr> {
    if snapshot.multiplan.id != gate.multiplan_id {
        return Err(rejected(MultiplanRejection::NotFound));
    }
    let pr = snapshot
        .prs
        .iter()
        .find(|pr| pr.id == gate.pr_id)
        .ok_or_else(|| rejected(MultiplanRejection::PullRequestNotFound))?;
    if pr.content_hash != gate.approved_content_hash
        || approval_state(snapshot, &pr.id)? != MultiplanApprovalState::Approved
    {
        return Err(rejected(MultiplanRejection::ApprovalRequired));
    }
    Ok(pr)
}

pub fn require_flow_merge_identity(execution: &FlowExecution, local_pr_id: &str) -> Result<()> {
    if multiplan_build_local_pr_id(execution)? != local_pr_id {
        return Err(rejected(MultiplanRejection::ApprovalRequired));
    }
    Ok(())
}

pub fn multiplan_build_local_pr_id(execution: &FlowExecution) -> Result<String> {
    if execution.package.multiplan_approval.is_none() {
        return Err(rejected(MultiplanRejection::ApprovalRequired));
    }
    match &execution.multiplan_build_local_pr_id {
        Some(id)
            if id.len() == flow_execution::SHA256_HEX_BYTES
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()) =>
        {
            Ok(id.clone())
        }
        _ => Err(rejected(MultiplanRejection::BuildUnavailable)),
    }
}

pub fn mint_build_local_pr_id(execution_id: &str, package: &FlowPackage) -> Result<Option<String>> {
    let Some(gate) = &package.multiplan_approval else {
        return Ok(None);
    };
    let binding = serde_json::to_vec(&(
        execution_id,
        &gate.multiplan_id,
        &gate.pr_id,
        &gate.approved_content_hash,
        &package.target_branch,
    ))
    .map_err(|_| rejected(MultiplanRejection::BuildUnavailable))?;
    Ok(Some(format!("{:x}", Sha256::digest(binding))))
}

pub(crate) async fn reconcile_merged_artifact(
    store: &store::SqlStore,
    execution: &FlowExecution,
) -> Result<bool> {
    let id = multiplan_build_local_pr_id(execution)?;
    if !execution.nodes.iter().any(|node| node.local_pull_request_ids().any(|linked| *linked == id))
    {
        return Ok(false);
    }
    let id = git_engine::LocalPullRequestId::parse(&id)?;
    match git_engine::open_local_pull_request(&execution.package.repository_path, &id)? {
        git_engine::OpenLocalPullRequestOutcome::Found(artifact) => {
            if artifact.state != git_engine::LocalPullRequestState::Merged {
                return Ok(false);
            }
            store.set_multiplan_merged_from_artifact(execution.id.clone(), now_ms()?).await?;
            Ok(true)
        }
        git_engine::OpenLocalPullRequestOutcome::Missing => Ok(false),
        git_engine::OpenLocalPullRequestOutcome::Refused(_) => {
            Err(rejected(MultiplanRejection::BuildUnavailable))
        }
    }
}

pub fn multiplan_local_pr_id(multiplan_id: &str, pr_id: &str) -> Result<String> {
    let binding = serde_json::to_vec(&(multiplan_id, pr_id))
        .map_err(|_| rejected(MultiplanRejection::BuildUnavailable))?;
    Ok(format!("{:x}", Sha256::digest(binding)))
}

pub async fn repository_path(store: &store::SqlStore, repository_id: &str) -> Result<String> {
    let id = store::RecordId::parse(repository_id)
        .map_err(|_| rejected(MultiplanRejection::RepositoryUnavailable))?;
    store
        .list_worktrees(id)
        .await?
        .into_iter()
        .max_by_key(|worktree| worktree.last_seen_at)
        .map(|worktree| worktree.last_known_path.as_str().to_owned())
        .ok_or_else(|| rejected(MultiplanRejection::RepositoryUnavailable))
}

pub fn ready_build_gate(
    store: &store::SqlStore,
    multiplan_id: &str,
    pr_key: &str,
) -> Result<MultiplanFlowApproval> {
    let snapshot = snapshot(store, multiplan_id)?;
    let pr = pr_by_key(&snapshot, pr_key)?;
    let gate = MultiplanFlowApproval {
        multiplan_id: multiplan_id.to_owned(),
        pr_id: pr.id.clone(),
        approved_content_hash: pr.content_hash.clone(),
    };
    approval_gate(&snapshot, &gate)?;
    Ok(gate)
}

#[derive(Serialize)]
struct ApprovedDecision<'a> {
    question: &'a str,
    selected_option: &'a str,
    note: &'a Option<String>,
}

#[derive(Serialize)]
struct ApprovedBuildBrief<'a> {
    pr_id: &'a str,
    title: &'a str,
    approved_content_hash: &'a str,
    source: &'a MultiplanPrSource,
    steps: Vec<(&'a str, &'a str)>,
    verification: Vec<(&'a str, &'a str, shared_types::multiplan::MultiplanVerifyLocation)>,
    decisions: Vec<ApprovedDecision<'a>>,
}

pub async fn build_target_branch(
    store: &store::SqlStore,
    multiplan_id: &str,
    pr_key: &str,
) -> Result<String> {
    let snapshot = snapshot(store, multiplan_id)?;
    let pr = pr_by_key(&snapshot, pr_key)?;
    Ok(declared_target(store, pr).await?.0)
}

async fn declared_target(
    store: &store::SqlStore,
    pr: &MultiplanPr,
) -> Result<(String, Option<store::PullRequestRecord>)> {
    match &pr.source {
        MultiplanPrSource::Local { branch_ref } => Ok((branch_ref.clone(), None)),
        MultiplanPrSource::Provider { identity } => {
            let account = store::RecordId::parse(&identity.provider_account_id)
                .map_err(|_| rejected(MultiplanRejection::BuildUnavailable))?;
            let repository = store
                .find_provider_repository_by_remote_id(
                    account,
                    identity.repository_remote_id.clone(),
                )
                .await?
                .ok_or_else(|| rejected(MultiplanRejection::BuildUnavailable))?;
            let link = store
                .find_repository_provider_link_by_provider_repository(repository.id.clone())
                .await?
                .ok_or_else(|| rejected(MultiplanRejection::RepositoryUnavailable))?;
            if link.local_repository_id.as_str() != pr.repository_id {
                return Err(rejected(MultiplanRejection::RepositoryUnavailable));
            }
            let pull_request = store
                .find_pull_request_by_provider_repository_and_remote_id(
                    repository.id,
                    identity.remote_pull_request_id.clone(),
                )
                .await?
                .ok_or_else(|| rejected(MultiplanRejection::BuildUnavailable))?;
            let branch = pull_request
                .facts
                .head_ref_name
                .as_ref()
                .ok_or_else(|| rejected(MultiplanRejection::BuildUnavailable))?;
            Ok((format!("{LOCAL_BRANCH_PREFIX}{branch}"), Some(pull_request)))
        }
    }
}

async fn build_target(
    store: &store::SqlStore,
    pr: &MultiplanPr,
    repository_path: &str,
    stage: ApprovedPackageStage,
) -> Result<String> {
    let (branch, pull_request) = declared_target(store, pr).await?;
    if let Some(pull_request) = pull_request.filter(|_| stage == ApprovedPackageStage::Build) {
        if pull_request.state != store::PullRequestState::Open {
            return Err(rejected(MultiplanRejection::BuildUnavailable));
        }
        let head = git_engine::resolve_revision(repository_path, &branch)
            .map_err(|_| rejected(MultiplanRejection::BuildUnavailable))?;
        if head != pull_request.head_oid.as_str() {
            return Err(rejected(MultiplanRejection::BuildUnavailable));
        }
    }
    Ok(branch)
}

async fn approved_flow_package(
    store: &store::SqlStore,
    snapshot: &MultiplanSnapshot,
    pr: &MultiplanPr,
    gate: &MultiplanFlowApproval,
    repository_path: String,
    stage: ApprovedPackageStage,
) -> Result<FlowPackage> {
    let target_branch = build_target(store, pr, &repository_path, stage).await?;
    let mut decisions = Vec::new();
    for binding in current_decisions(snapshot, &pr.id)? {
        let id = binding.question_id;
        let question = snapshot
            .questions
            .iter()
            .find(|question| question.id == id)
            .ok_or_else(|| rejected(MultiplanRejection::QuestionsOpen))?;
        let decision = snapshot
            .decisions
            .iter()
            .find(|decision| decision.question_id == id)
            .ok_or_else(|| rejected(MultiplanRejection::QuestionsOpen))?;
        let option = question
            .options
            .iter()
            .find(|option| option.id == decision.option_id)
            .ok_or_else(|| rejected(MultiplanRejection::QuestionsOpen))?;
        decisions.push(ApprovedDecision {
            question: &question.prompt,
            selected_option: &option.label,
            note: &decision.note,
        });
    }
    let instructions = ApprovedBuildBrief {
        pr_id: &pr.id,
        title: &pr.title,
        approved_content_hash: &gate.approved_content_hash,
        source: &pr.source,
        steps: pr.steps.iter().map(|step| (step.id.as_str(), step.label.as_str())).collect(),
        verification: pr
            .verify_checks
            .iter()
            .map(|check| (check.id.as_str(), check.label.as_str(), check.where_to_run))
            .collect(),
        decisions,
    };
    let content = serde_json::to_string(&instructions)
        .map_err(|_| rejected(MultiplanRejection::BuildUnavailable))?;
    let brief = format!("{APPROVED_BUILD_INSTRUCTIONS}\n{content}");
    Ok(FlowPackage {
        repository_path,
        title: pr.title.clone(),
        brief: brief.clone(),
        target_branch,
        plan: Some(vec![brief]),
        multiplan_approval: Some(gate.clone()),
    })
}

pub async fn ready_build_package(
    store: &store::SqlStore,
    gate: &MultiplanFlowApproval,
    repository_path: String,
) -> Result<FlowPackage> {
    require_current_approval(store, gate, &repository_path).await?;
    let snapshot = snapshot(store, &gate.multiplan_id)?;
    let pr = approval_gate(&snapshot, gate)?;
    approved_flow_package(store, &snapshot, pr, gate, repository_path, ApprovedPackageStage::Build)
        .await
}

pub async fn start_approved_build<F>(
    store: Arc<store::SqlStore>,
    scope: &RepositoryScope,
    runner_for: F,
    multiplan_id: &str,
    pr_key: &str,
    repository_id: &str,
    expected_target_branch: Option<&str>,
) -> Result<FlowExecution>
where
    F: FnOnce(&str) -> Result<Arc<dyn FlowNodeRunner>>,
{
    let path = repository_path(&store, repository_id).await?;
    scope.require_granted_repository_path(Path::new(&path))?;
    let gate = ready_build_gate(&store, multiplan_id, pr_key)?;
    let package = ready_build_package(&store, &gate, path.clone()).await?;
    if expected_target_branch.is_some_and(|expected| expected != package.target_branch) {
        return Err(rejected(MultiplanRejection::ApprovalRequired));
    }
    let runner = runner_for(&path)?;
    start_package(store, runner, package, None).await
}

pub async fn start_package(
    store: Arc<store::SqlStore>,
    runner: Arc<dyn FlowNodeRunner>,
    package: FlowPackage,
    configured_flow_id: Option<String>,
) -> Result<FlowExecution> {
    let flow_id = match configured_flow_id {
        Some(id) => id,
        None => flows::BUILTIN_FLOW_ID.to_owned(),
    };
    flows::ensure_builtin(&store).await?;
    let flow = store.get_flow(flow_id.clone()).await?;
    FlowService::new(store, runner).start(flow_id, flow.summary.latest_version, package).await
}

fn stable_identity(pr: &MultiplanPr) -> (u8, &str, &str, &str) {
    match &pr.source {
        MultiplanPrSource::Provider { identity } => (
            PROVIDER_IDENTITY,
            &identity.provider_account_id,
            &identity.repository_remote_id,
            &identity.remote_pull_request_id,
        ),
        MultiplanPrSource::Local { branch_ref } => {
            (LOCAL_IDENTITY, &pr.repository_id, branch_ref, &pr.id)
        }
    }
}

fn edge_order(
    edge: &MultiplanDependency,
) -> (&str, &str, MultiplanDependencyKind, bool, Option<&str>, &str) {
    (
        &edge.from_pr_id,
        &edge.to_pr_id,
        edge.kind,
        edge.evidence.is_none(),
        edge.evidence.as_deref(),
        &edge.id,
    )
}

struct Graph<'a> {
    prs: &'a [MultiplanPr],
    edges: Vec<MultiplanDependency>,
    outgoing: Vec<Vec<usize>>,
    incoming: Vec<Vec<usize>>,
    index: BTreeMap<&'a str, usize>,
}

impl<'a> Graph<'a> {
    fn new(snapshot: &'a MultiplanSnapshot) -> Result<Self> {
        let mut group_ids = BTreeSet::new();
        for group in &snapshot.groups {
            if !group_ids.insert(group.id.as_str()) {
                return Err(rejected(MultiplanRejection::DuplicateGroup {
                    group_id: group.id.clone(),
                }));
            }
        }
        let mut index = BTreeMap::new();
        for (position, pr) in snapshot.prs.iter().enumerate() {
            if pr.estimated_minutes.is_some_and(|minutes| minutes < 0) {
                return Err(rejected(MultiplanRejection::InvalidEstimatedMinutes {
                    pr_id: pr.id.clone(),
                }));
            }
            if index.insert(pr.id.as_str(), position).is_some() {
                return Err(rejected(MultiplanRejection::DuplicatePr { pr_id: pr.id.clone() }));
            }
            if !group_ids.contains(pr.group_id.as_str()) {
                return Err(rejected(MultiplanRejection::UnknownGroup {
                    pr_id: pr.id.clone(),
                    group_id: pr.group_id.clone(),
                }));
            }
        }
        let mut edges = snapshot.dependencies.clone();
        edges.sort_by(|left, right| edge_order(left).cmp(&edge_order(right)));
        edges.dedup_by(|left, right| {
            left.from_pr_id == right.from_pr_id
                && left.to_pr_id == right.to_pr_id
                && left.kind == right.kind
        });
        let mut edge_ids = BTreeSet::new();
        let mut outgoing = vec![Vec::new(); snapshot.prs.len()];
        let mut incoming = vec![Vec::new(); snapshot.prs.len()];
        for (edge_index, edge) in edges.iter().enumerate() {
            if edge.id.is_empty() || !edge_ids.insert(edge.id.as_str()) {
                return Err(rejected(MultiplanRejection::DuplicateDependencyId {
                    edge_id: edge.id.clone(),
                }));
            }
            let from = index.get(edge.from_pr_id.as_str()).copied().ok_or_else(|| {
                rejected(MultiplanRejection::UnknownEndpoint { pr_id: edge.from_pr_id.clone() })
            })?;
            let to = index.get(edge.to_pr_id.as_str()).copied().ok_or_else(|| {
                rejected(MultiplanRejection::UnknownEndpoint { pr_id: edge.to_pr_id.clone() })
            })?;
            if from == to {
                return Err(rejected(MultiplanRejection::SelfEdge {
                    pr_id: edge.from_pr_id.clone(),
                }));
            }
            if edge.kind == MultiplanDependencyKind::Stack {
                let parent = &snapshot.prs[from];
                let child = &snapshot.prs[to];
                if parent.repository_id != child.repository_id {
                    return Err(rejected(MultiplanRejection::CrossRepositoryStack));
                }
                if parent.stack_id.is_none()
                    || parent.stack_id != child.stack_id
                    || !matches!((parent.stack_position, child.stack_position), (Some(a), Some(b)) if a < b)
                {
                    return Err(rejected(MultiplanRejection::InvalidStackRelation {
                        from_pr_id: parent.id.clone(),
                        to_pr_id: child.id.clone(),
                    }));
                }
            }
            if edge.kind == MultiplanDependencyKind::MergeFirst {
                let parent = &snapshot.prs[from];
                let child = &snapshot.prs[to];
                if parent.stack_id.is_some() && parent.stack_id == child.stack_id {
                    return Err(rejected(MultiplanRejection::MergeFirstWithinStack {
                        from_pr_id: parent.id.clone(),
                        to_pr_id: child.id.clone(),
                    }));
                }
            }
            if edge.kind != MultiplanDependencyKind::Relates {
                outgoing[from].push(edge_index);
                incoming[to].push(edge_index);
            }
        }
        Ok(Self { prs: &snapshot.prs, edges, outgoing, incoming, index })
    }

    fn to(&self, edge_index: usize) -> usize {
        self.index[self.edges[edge_index].to_pr_id.as_str()]
    }

    fn from(&self, edge_index: usize) -> usize {
        self.index[self.edges[edge_index].from_pr_id.as_str()]
    }

    fn topological_order(&self) -> Vec<usize> {
        let mut indegree: Vec<usize> = self.incoming.iter().map(Vec::len).collect();
        let mut ready = BTreeSet::new();
        for (index, degree) in indegree.iter().enumerate() {
            if *degree == 0 {
                ready.insert((self.prs[index].id.as_str(), index));
            }
        }
        let mut order = Vec::with_capacity(self.prs.len());
        while let Some((_, index)) = ready.pop_first() {
            order.push(index);
            for edge_index in &self.outgoing[index] {
                let next = self.to(*edge_index);
                indegree[next] -= 1;
                if indegree[next] == 0 {
                    ready.insert((self.prs[next].id.as_str(), next));
                }
            }
        }
        order
    }

    fn cycle(&self) -> Option<MultiplanBlockingCycle> {
        let mut visited = vec![false; self.prs.len()];
        let mut finish = Vec::with_capacity(self.prs.len());
        for start in 0..self.prs.len() {
            if visited[start] {
                continue;
            }
            visited[start] = true;
            let mut stack = vec![(start, 0usize)];
            while let Some((node, next_edge)) = stack.last_mut() {
                if let Some(edge_index) = self.outgoing[*node].get(*next_edge) {
                    *next_edge += 1;
                    let next = self.to(*edge_index);
                    if !visited[next] {
                        visited[next] = true;
                        stack.push((next, 0));
                    }
                } else {
                    finish.push(*node);
                    stack.pop();
                }
            }
        }
        let mut component = vec![None; self.prs.len()];
        let mut cyclic_components = BTreeSet::new();
        let mut component_sizes = Vec::new();
        for start in finish.into_iter().rev() {
            if component[start].is_some() {
                continue;
            }
            let component_id = component_sizes.len();
            let mut size = 0usize;
            let mut stack = vec![start];
            component[start] = Some(component_id);
            while let Some(node) = stack.pop() {
                size += 1;
                for edge_index in &self.incoming[node] {
                    let previous = self.from(*edge_index);
                    if component[previous].is_none() {
                        component[previous] = Some(component_id);
                        stack.push(previous);
                    }
                }
            }
            component_sizes.push(size);
            if size > 1 {
                cyclic_components.insert(component_id);
            }
        }
        let edge_ids: Vec<_> = self
            .edges
            .iter()
            .filter(|edge| edge.kind != MultiplanDependencyKind::Relates)
            .filter(|edge| {
                let from = self.index[edge.from_pr_id.as_str()];
                let to = self.index[edge.to_pr_id.as_str()];
                component[from] == component[to]
                    && component[from].is_some_and(|id| cyclic_components.contains(&id))
            })
            .map(|edge| edge.id.clone())
            .collect();
        if edge_ids.is_empty() { None } else { Some(MultiplanBlockingCycle { edge_ids }) }
    }

    fn critical_path(&self, order: &[usize]) -> Result<MultiplanCriticalPath> {
        let mut minutes = vec![0i64; self.prs.len()];
        let mut previous = vec![None; self.prs.len()];
        for &node in order {
            let own: i64 = self.prs[node].estimated_minutes.into_iter().sum();
            let best_predecessor = self.incoming[node]
                .iter()
                .map(|edge_index| self.from(*edge_index))
                .max_by(|left, right| {
                    minutes[*left]
                        .cmp(&minutes[*right])
                        .then_with(|| self.prs[*right].id.cmp(&self.prs[*left].id))
                });
            let before = best_predecessor.map_or(0, |index| minutes[index]);
            minutes[node] = before
                .checked_add(own)
                .ok_or_else(|| rejected(MultiplanRejection::CriticalPathOverflow))?;
            previous[node] = best_predecessor;
        }
        let end = order.iter().copied().max_by(|left, right| {
            minutes[*left]
                .cmp(&minutes[*right])
                .then_with(|| self.prs[*right].id.cmp(&self.prs[*left].id))
        });
        let mut path = Vec::new();
        let mut cursor = end;
        while let Some(index) = cursor {
            path.push(index);
            cursor = previous[index];
        }
        path.reverse();
        let edge_ids = path
            .windows(2)
            .filter_map(|pair| {
                self.outgoing[pair[0]]
                    .iter()
                    .find(|edge_index| self.to(**edge_index) == pair[1])
                    .map(|edge_index| self.edges[*edge_index].id.clone())
            })
            .collect();
        let unknown_minute_pr_ids = path
            .iter()
            .filter(|index| self.prs[**index].estimated_minutes.is_none())
            .map(|index| self.prs[*index].id.clone())
            .collect();
        let total = end.map_or(0, |index| minutes[index]);
        Ok(MultiplanCriticalPath {
            pr_ids: path.iter().map(|index| self.prs[*index].id.clone()).collect(),
            edge_ids,
            minutes: total,
            unknown_minute_pr_ids,
        })
    }

    fn descendants(&self, start: usize) -> Vec<usize> {
        reached(start, |node| {
            self.outgoing[node].iter().map(move |edge_index| self.to(*edge_index))
        })
        .into_iter()
        .filter(|index| {
            *index != start
                && !matches!(
                    self.prs[*index].status,
                    MultiplanPrStatus::Merged | MultiplanPrStatus::Closed
                )
        })
        .collect()
    }
}

pub fn reached<T: Copy + Ord, N: IntoIterator<Item = T>>(
    start: T,
    next: impl Fn(T) -> N,
) -> BTreeSet<T> {
    let mut seen = BTreeSet::from([start]);
    let mut pending = vec![start];
    while let Some(node) = pending.pop() {
        pending.extend(next(node).into_iter().filter(|other| seen.insert(*other)));
    }
    seen
}

fn active_question(question: &MultiplanQuestion, pr: &MultiplanPr) -> bool {
    matches!(question.state, MultiplanQuestionState::Open | MultiplanQuestionState::Answered)
        && question.pr_id.as_deref() == Some(pr.id.as_str())
}

fn current_decision<'a>(
    snapshot: &'a MultiplanSnapshot,
    question: &MultiplanQuestion,
) -> Option<&'a shared_types::multiplan::MultiplanDecision> {
    if question.state != MultiplanQuestionState::Answered {
        return None;
    }
    snapshot.decisions.iter().find(|decision| {
        decision.question_id == question.id
            && decision.question_content_hash == question.content_hash
            && question.options.iter().any(|option| option.id == decision.option_id)
    })
}

fn unanswered(snapshot: &MultiplanSnapshot, pr: &MultiplanPr) -> bool {
    snapshot
        .questions
        .iter()
        .filter(|question| active_question(question, pr) && question.required)
        .any(|question| current_decision(snapshot, question).is_none())
}

fn approved(snapshot: &MultiplanSnapshot, pr: &MultiplanPr) -> bool {
    !unanswered(snapshot, pr)
        && snapshot.approvals.iter().any(|approval| {
            approval.pr_id == pr.id
                && approval.approved_content_hash == pr.content_hash
                && snapshot.questions.iter().filter(|question| active_question(question, pr)).all(
                    |question| match current_decision(snapshot, question) {
                        Some(decision) => approval.decisions.iter().any(|binding| {
                            binding.question_id == decision.question_id
                                && binding.option_id == decision.option_id
                                && binding.note == decision.note
                                && binding.question_content_hash == decision.question_content_hash
                        }),
                        None => {
                            question.state == MultiplanQuestionState::Open
                                && !question.required
                                && !approval
                                    .decisions
                                    .iter()
                                    .any(|binding| binding.question_id == question.id)
                        }
                    },
                )
                && approval.decisions.iter().all(|binding| {
                    snapshot.questions.iter().any(|question| {
                        active_question(question, pr)
                            && current_decision(snapshot, question).is_some_and(|decision| {
                                binding.question_id == decision.question_id
                                    && binding.option_id == decision.option_id
                                    && binding.note == decision.note
                                    && binding.question_content_hash
                                        == decision.question_content_hash
                            })
                    })
                })
        })
}

fn blocked_by_pr(
    snapshot: &MultiplanSnapshot,
    graph: &Graph<'_>,
    index: usize,
    ignored: Option<usize>,
) -> Result<bool> {
    for edge_index in &graph.incoming[index] {
        let predecessor = graph.from(*edge_index);
        if Some(predecessor) != ignored
            && !dependency_satisfied(
                snapshot,
                graph.edges[*edge_index].kind,
                &graph.prs[predecessor],
            )?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn failure(pr: &MultiplanPr) -> Option<MultiplanFailure> {
    let review = pr.live_state.and_then(|live| live.review_decision);
    let mergeable = pr.live_state.and_then(|live| live.mergeable);
    let checks = &pr.verify_checks;
    if pr.ci == MultiplanCiStatus::Red {
        Some(MultiplanFailure::CiRed)
    } else if mergeable == Some(PullRequestMergeability::Conflicting) {
        Some(MultiplanFailure::Conflicting)
    } else if review == Some(PrReviewDecision::ChangesRequested) {
        Some(MultiplanFailure::ChangesRequested)
    } else if checks.iter().any(|check| check.outcome == MultiplanVerifyOutcome::Failed) {
        Some(MultiplanFailure::ChecksFailed)
    } else {
        (pr.status == MultiplanPrStatus::NeedsFix).then_some(MultiplanFailure::NeedsFix)
    }
}

fn standing_state(
    pr: &MultiplanPr,
    bucket: Option<MultiplanBucket>,
    failing: bool,
    blocked: bool,
    unavailable: bool,
) -> MultiplanStandingState {
    match (pr.status, bucket) {
        (MultiplanPrStatus::Merged, _) => MultiplanStandingState::Merged,
        (MultiplanPrStatus::Closed, _) => MultiplanStandingState::Closed,
        (MultiplanPrStatus::InProgress, _) => MultiplanStandingState::Running,
        (_, Some(MultiplanBucket::NeedsAnswer)) => MultiplanStandingState::NeedsAnswer,
        _ if failing => MultiplanStandingState::Failing,
        _ if blocked => MultiplanStandingState::Blocked,
        _ if unavailable => MultiplanStandingState::Unavailable,
        (_, Some(MultiplanBucket::NeedsApproval)) => MultiplanStandingState::NeedsApproval,
        (MultiplanPrStatus::ReadyMerge, _) => MultiplanStandingState::ReadyToMerge,
        (_, Some(MultiplanBucket::ReadyToBuild)) => MultiplanStandingState::ReadyToBuild,
        _ => MultiplanStandingState::Approved,
    }
}

pub fn standings(
    analysis: &MultiplanAnalysis,
    shared: Option<&SharedProgramme>,
) -> Result<Vec<MultiplanStanding>> {
    let snapshot = &analysis.snapshot;
    let prs: HashMap<&str, &MultiplanPr> =
        snapshot.prs.iter().map(|pr| (pr.id.as_str(), pr)).collect();
    let buckets: HashMap<&str, MultiplanBucket> = analysis
        .board
        .iter()
        .flat_map(|group| group.pr_ids.iter().map(move |id| (id.as_str(), group.bucket)))
        .collect();
    let mut waiting: HashMap<&str, BTreeSet<&str>> = HashMap::new();
    for edge in &analysis.graph.blocking_edges {
        let predecessor = prs
            .get(edge.from_pr_id.as_str())
            .ok_or_else(|| rejected(MultiplanRejection::InvalidDependency))?;
        if !dependency_satisfied(snapshot, edge.kind, predecessor)? {
            waiting.entry(edge.to_pr_id.as_str()).or_default().insert(edge.from_pr_id.as_str());
        }
    }
    Ok(analysis
        .graph
        .nodes
        .iter()
        .map(|pr| {
            let id = pr.id.as_str();
            let open = !matches!(pr.status, MultiplanPrStatus::Merged | MultiplanPrStatus::Closed);
            let failure = failure(pr).filter(|_| open);
            let waits_on: Vec<String> = waiting
                .get(id)
                .filter(|_| open)
                .into_iter()
                .flatten()
                .map(|blocker| (*blocker).to_owned())
                .collect();
            let bucket = buckets.get(id).copied();
            let reported = shared.is_some_and(|shared| shared.plans.contains_key(id));
            let unavailable = !matches!(pr.repository_state, MultiplanRepositoryState::Available)
                && !(reported && pr.status == MultiplanPrStatus::ReadyMerge);
            let blocked = !waits_on.is_empty();
            let state = standing_state(pr, bucket, failure.is_some(), blocked, unavailable);
            MultiplanStanding { pr_id: pr.id.clone(), state, failure, waits_on }
        })
        .collect())
}

fn window_enabled(snapshot: &MultiplanSnapshot) -> bool {
    snapshot.build_window.as_ref().is_some_and(|window| window.enabled && !window.days.is_empty())
}

fn bucket(
    snapshot: &MultiplanSnapshot,
    graph: &Graph<'_>,
    index: usize,
) -> Result<MultiplanBucket> {
    let pr = &graph.prs[index];
    Ok(if pr.status == MultiplanPrStatus::InProgress {
        MultiplanBucket::InProgress
    } else if pr.status == MultiplanPrStatus::WaitsYou || unanswered(snapshot, pr) {
        MultiplanBucket::NeedsAnswer
    } else if !matches!(pr.repository_state, MultiplanRepositoryState::Available)
        || blocked_by_pr(snapshot, graph, index, None)?
        || failure(pr).is_some()
    {
        MultiplanBucket::Waiting
    } else if !approved(snapshot, pr) {
        MultiplanBucket::NeedsApproval
    } else if window_enabled(snapshot) {
        MultiplanBucket::ReadyToBuild
    } else {
        MultiplanBucket::Waiting
    })
}

fn eligible_after(
    snapshot: &MultiplanSnapshot,
    graph: &Graph<'_>,
    index: usize,
    parent: usize,
) -> Result<bool> {
    let pr = &graph.prs[index];
    Ok(pr.status != MultiplanPrStatus::InProgress
        && pr.status != MultiplanPrStatus::WaitsYou
        && matches!(pr.repository_state, MultiplanRepositoryState::Available)
        && failure(pr).is_none()
        && !blocked_by_pr(snapshot, graph, index, Some(parent))?
        && approved(snapshot, pr)
        && window_enabled(snapshot))
}

fn context_cost(pr: &MultiplanPr, current: Option<&MultiplanPr>) -> u8 {
    match current {
        Some(current)
            if current.repository_id == pr.repository_id && current.group_id == pr.group_id =>
        {
            COST_SAME_REPOSITORY_AND_GROUP
        }
        Some(current) if current.group_id == pr.group_id => COST_SAME_GROUP,
        Some(current) if current.repository_id == pr.repository_id => COST_SAME_REPOSITORY,
        _ => COST_OTHER,
    }
}

pub fn analyse_multiplan(
    snapshot: &MultiplanSnapshot,
    current_pr_id: Option<&str>,
) -> Result<MultiplanAnalysis> {
    if let Some(window) = &snapshot.build_window {
        store::validate_multiplan_build_window(window)?;
    }
    let mut canonical = snapshot.clone();
    canonical.dependencies = Graph::new(snapshot)?.edges;
    store::refresh_multiplan_content_hashes(&mut canonical)?;
    let snapshot = &canonical;
    let graph = Graph::new(snapshot)?;
    let current = current_pr_id
        .map(|id| {
            graph.index.get(id).map(|index| &graph.prs[*index]).ok_or_else(|| {
                rejected(MultiplanRejection::UnknownWorkContext { pr_id: id.to_owned() })
            })
        })
        .transpose()?;
    let mut lanes = snapshot.groups.clone();
    lanes.sort_by(|left, right| left.order.cmp(&right.order).then_with(|| left.id.cmp(&right.id)));
    let lane_order: BTreeMap<_, _> =
        lanes.iter().map(|group| (group.id.as_str(), group.order)).collect();
    let lane_position: BTreeMap<_, _> =
        lanes.iter().enumerate().map(|(index, group)| (group.id.as_str(), index)).collect();
    let topological = graph.topological_order();
    let blocking_cycle = graph.cycle();
    let critical_path =
        if blocking_cycle.is_some() { None } else { Some(graph.critical_path(&topological)?) };
    let mut depth = vec![0usize; graph.prs.len()];
    for &node in &topological {
        for edge_index in &graph.outgoing[node] {
            let next = graph.to(*edge_index);
            depth[next] = depth[next].max(depth[node] + 1);
        }
    }
    let mut node_order: Vec<_> = (0..graph.prs.len()).collect();
    node_order.sort_by(|left, right| {
        lane_position[graph.prs[*left].group_id.as_str()]
            .cmp(&lane_position[graph.prs[*right].group_id.as_str()])
            .then_with(|| depth[*left].cmp(&depth[*right]))
            .then_with(|| {
                stable_identity(&graph.prs[*left]).cmp(&stable_identity(&graph.prs[*right]))
            })
    });
    let mut blocking_edges = Vec::new();
    let mut relates_edges = Vec::new();
    for edge in &graph.edges {
        if edge.kind == MultiplanDependencyKind::Relates {
            relates_edges.push(edge.clone());
        } else {
            blocking_edges.push(edge.clone());
        }
    }
    let mut board = Vec::new();
    for kind in [
        MultiplanBucket::NeedsAnswer,
        MultiplanBucket::NeedsApproval,
        MultiplanBucket::ReadyToBuild,
        MultiplanBucket::Waiting,
        MultiplanBucket::InProgress,
    ] {
        let mut pr_ids = Vec::new();
        for &index in &node_order {
            if !matches!(
                graph.prs[index].status,
                MultiplanPrStatus::Merged | MultiplanPrStatus::Closed
            ) && bucket(snapshot, &graph, index)? == kind
            {
                pr_ids.push(graph.prs[index].id.clone());
            }
        }
        board.push(MultiplanBoardGroup { bucket: kind, pr_ids });
    }
    let mut ranked = Vec::new();
    for index in 0..graph.prs.len() {
        let pr = &graph.prs[index];
        if matches!(
            pr.status,
            MultiplanPrStatus::Merged | MultiplanPrStatus::Closed | MultiplanPrStatus::InProgress
        ) {
            continue;
        }
        let descendants = graph.descendants(index);
        let mut eligible_descendant_count = 0;
        for descendant in &descendants {
            if eligible_after(snapshot, &graph, *descendant, index)? {
                eligible_descendant_count += 1;
            }
        }
        let mut keys: Vec<_> = descendants
            .iter()
            .map(|descendant| (&graph.prs[*descendant].key, &graph.prs[*descendant].id))
            .collect();
        keys.sort();
        let reason = MultiplanRankReason {
            unblocked_keys: keys
                .iter()
                .take(REASON_KEY_LIMIT)
                .map(|(key, _)| (*key).clone())
                .collect(),
            unblocked_count: descendants.len(),
            eligible_descendant_count,
            size: pr.size,
            estimated_minutes: pr.estimated_minutes,
            context_switch_cost: context_cost(pr, current),
        };
        ranked.push(MultiplanRankedPr {
            pr_id: pr.id.clone(),
            key: pr.key.clone(),
            bucket: bucket(snapshot, &graph, index)?,
            reason,
        });
    }
    ranked.sort_by(|left, right| {
        let left_pr = &graph.prs[graph.index[left.pr_id.as_str()]];
        let right_pr = &graph.prs[graph.index[right.pr_id.as_str()]];
        left.bucket
            .cmp(&right.bucket)
            .then_with(|| {
                Reverse(left.reason.unblocked_count).cmp(&Reverse(right.reason.unblocked_count))
            })
            .then_with(|| {
                Reverse(left.reason.eligible_descendant_count)
                    .cmp(&Reverse(right.reason.eligible_descendant_count))
            })
            .then_with(|| {
                (left.reason.estimated_minutes.is_none(), left.reason.estimated_minutes).cmp(&(
                    right.reason.estimated_minutes.is_none(),
                    right.reason.estimated_minutes,
                ))
            })
            .then_with(|| left.reason.context_switch_cost.cmp(&right.reason.context_switch_cost))
            .then_with(|| {
                lane_order[left_pr.group_id.as_str()].cmp(&lane_order[right_pr.group_id.as_str()])
            })
            .then_with(|| stable_identity(left_pr).cmp(&stable_identity(right_pr)))
    });
    ranked.truncate(TOP_FIVE);
    let mut unavailable_repositories: Vec<_> = snapshot
        .prs
        .iter()
        .filter_map(|pr| match &pr.repository_state {
            MultiplanRepositoryState::Available => None,
            MultiplanRepositoryState::NotOpenedLocally => Some(MultiplanUnavailableRepository {
                repository_id: pr.repository_id.clone(),
                reason: MultiplanUnavailableReason::NotOpenedLocally,
            }),
            MultiplanRepositoryState::Unavailable { reason } => {
                Some(MultiplanUnavailableRepository {
                    repository_id: pr.repository_id.clone(),
                    reason: MultiplanUnavailableReason::from(*reason),
                })
            }
        })
        .collect();
    unavailable_repositories.sort_by(|left, right| left.repository_id.cmp(&right.repository_id));
    unavailable_repositories.dedup_by(|left, right| left.repository_id == right.repository_id);
    Ok(MultiplanAnalysis {
        snapshot: snapshot.clone(),
        board,
        next: ranked,
        graph: MultiplanGraphSnapshot {
            nodes: node_order.iter().map(|index| graph.prs[*index].clone()).collect(),
            lanes,
            blocking_edges,
            relates_edges,
            critical_path,
            blocking_cycle,
        },
        unavailable_repositories,
    })
}

pub fn load_and_analyse_multiplan(
    store: &store::SqlStore,
    multiplan_id: &str,
    current_pr_id: Option<&str>,
) -> Result<MultiplanAnalysis> {
    let snapshot = store::load_multiplan(store, multiplan_id)?
        .ok_or_else(|| rejected(MultiplanRejection::NotFound))?;
    analyse_multiplan(&snapshot, current_pr_id)
}

pub fn multiplan_history(store: &store::SqlStore, multiplan_id: &str) -> Result<Vec<i64>> {
    let revisions = store::list_multiplan_revision_numbers(store, multiplan_id)?;
    if revisions.is_empty() {
        return Err(rejected(MultiplanRejection::NotFound));
    }
    Ok(revisions)
}

pub(crate) async fn is_building(
    store: &store::SqlStore,
    multiplan_id: &str,
    pr_id: &str,
) -> Result<bool> {
    let executions =
        store.list_multiplan_flow_executions(multiplan_id.to_owned(), pr_id.to_owned()).await?;
    Ok(executions.iter().any(|execution| {
        matches!(
            execution.state,
            FlowExecutionState::Running
                | FlowExecutionState::WaitingReview
                | FlowExecutionState::WaitingGateRetry
        )
    }))
}

pub async fn delete_multiplan(store: &store::SqlStore, multiplan_id: &str) -> Result<()> {
    let snapshot = snapshot(store, multiplan_id)?;
    for pr in &snapshot.prs {
        if is_building(store, multiplan_id, &pr.id).await? {
            return Err(rejected(MultiplanRejection::BuildsActive));
        }
    }
    if store::delete_multiplan(store, multiplan_id)? {
        Ok(())
    } else {
        Err(rejected(MultiplanRejection::NotFound))
    }
}

pub fn analyse_multiplan_at_revision(
    store: &store::SqlStore,
    multiplan_id: &str,
    revision: i64,
) -> Result<MultiplanAnalysis> {
    let snapshot = store::load_multiplan_at_revision(store, multiplan_id, revision)?
        .ok_or_else(|| rejected(MultiplanRejection::NotFound))?;
    analyse_multiplan(&snapshot, None)
}
