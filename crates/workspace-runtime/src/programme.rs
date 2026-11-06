use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::Arc;

use serde::Serialize;
use sha2::{Digest, Sha256};
use shared_errors::{Error, ProgrammeRejection, Result};
use shared_types::flow::{
    FlowExecution, FlowExecutionState, FlowNodeState, FlowNodeType, FlowPackage,
    ProgrammeFlowApproval,
};
use shared_types::programme::{
    Programme, ProgrammeAnalysis, ProgrammeApproval, ProgrammeApprovalReceipt,
    ProgrammeApprovalState, ProgrammeApprovedDecision, ProgrammeBlockingCycle, ProgrammeBoardGroup,
    ProgrammeBucket, ProgrammeBuildState, ProgrammeCiStatus, ProgrammeCriticalPath,
    ProgrammeDependency, ProgrammeDependencyKind, ProgrammeGraphSnapshot, ProgrammePr,
    ProgrammePrApprovalState, ProgrammePrSource, ProgrammePrStatus, ProgrammeQuestion,
    ProgrammeQuestionState, ProgrammeQueuedBuild, ProgrammeRankReason, ProgrammeRankedPr,
    ProgrammeRepositoryState, ProgrammeSnapshot, ProgrammeUnavailableRepository,
    ProgrammeVerifyOutcome,
};
use shared_types::repository_unavailable::RepositoryUnavailableReason;

use crate::flow_execution::{self, FlowNodeRunner};
use crate::flow_service::FlowService;
use crate::flows;
use crate::unix_millis;

const LOCAL_APPROVER: &str = "local";
const APPROVED_BUILD_INSTRUCTIONS: &str = "Implement the approved programme PR described by this JSON. Follow its selected decisions and verification definitions.";
const LOCAL_BRANCH_PREFIX: &str = "refs/heads/";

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

fn rejected(reason: ProgrammeRejection) -> Error {
    Error::Programme { reason }
}

fn now_ms() -> Result<i64> {
    unix_millis::now().map_err(|_| rejected(ProgrammeRejection::TimestampUnavailable))
}

fn snapshot(store: &store::SqlStore, id: &str) -> Result<ProgrammeSnapshot> {
    store::load_programme(store, id)?.ok_or_else(|| rejected(ProgrammeRejection::NotFound))
}

pub fn list(store: &store::SqlStore) -> Result<Vec<Programme>> {
    store::list_programmes(store)
}

pub fn show(store: &store::SqlStore, programme_id: &str) -> Result<ProgrammeSnapshot> {
    snapshot(store, programme_id)
}

fn pr_by_key<'a>(snapshot: &'a ProgrammeSnapshot, key: &str) -> Result<&'a ProgrammePr> {
    let mut matches = snapshot.prs.iter().filter(|pr| pr.key == key);
    let pr = matches.next().ok_or_else(|| rejected(ProgrammeRejection::PullRequestNotFound))?;
    if matches.next().is_some() {
        return Err(rejected(ProgrammeRejection::AmbiguousPullRequestKey));
    }
    Ok(pr)
}

fn validate_blocking_graph(snapshot: &ProgrammeSnapshot) -> Result<()> {
    let prs: HashMap<&str, &ProgrammePr> =
        snapshot.prs.iter().map(|pr| (pr.id.as_str(), pr)).collect();
    if prs.len() != snapshot.prs.len() {
        return Err(rejected(ProgrammeRejection::InvalidDependency));
    }
    let mut incoming: HashMap<&str, usize> = prs.keys().map(|id| (*id, 0)).collect();
    let mut outgoing: HashMap<&str, Vec<&str>> = HashMap::new();
    for edge in &snapshot.dependencies {
        let from = prs
            .get(edge.from_pr_id.as_str())
            .ok_or_else(|| rejected(ProgrammeRejection::InvalidDependency))?;
        let to = prs
            .get(edge.to_pr_id.as_str())
            .ok_or_else(|| rejected(ProgrammeRejection::InvalidDependency))?;
        if from.id == to.id {
            return Err(rejected(ProgrammeRejection::InvalidDependency));
        }
        if edge.kind == ProgrammeDependencyKind::Stack && from.repository_id != to.repository_id {
            return Err(rejected(ProgrammeRejection::CrossRepositoryStack));
        }
        if edge.kind != ProgrammeDependencyKind::Relates {
            let count = incoming
                .get_mut(edge.to_pr_id.as_str())
                .ok_or_else(|| rejected(ProgrammeRejection::InvalidDependency))?;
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
                    .ok_or_else(|| rejected(ProgrammeRejection::InvalidDependency))?;
                *count -= 1;
                if *count == 0 {
                    queue.push_back(to);
                }
            }
        }
    }
    if visited != prs.len() {
        return Err(rejected(ProgrammeRejection::DependencyCycle));
    }
    Ok(())
}

fn current_decisions(
    snapshot: &ProgrammeSnapshot,
    pr_id: &str,
) -> Result<Vec<ProgrammeApprovedDecision>> {
    let mut decisions = Vec::new();
    for question in snapshot.questions.iter().filter(|question| {
        question.pr_id.as_deref() == Some(pr_id)
            && matches!(
                question.state,
                ProgrammeQuestionState::Open | ProgrammeQuestionState::Answered
            )
    }) {
        if question.content_hash != store::question_content_hash(question)? {
            return Err(rejected(ProgrammeRejection::Stale));
        }
        let decision = current_decision(snapshot, question);
        if question.required && decision.is_none() {
            return Err(rejected(ProgrammeRejection::QuestionsOpen));
        }
        if let Some(decision) = decision {
            decisions.push(ProgrammeApprovedDecision {
                question_id: decision.question_id.clone(),
                option_id: decision.option_id.clone(),
                note: decision.note.clone(),
                question_content_hash: decision.question_content_hash.clone(),
            });
        }
    }
    Ok(decisions)
}

pub fn build_state(snapshot: &ProgrammeSnapshot, pr_id: &str) -> Result<ProgrammeBuildState> {
    validate_blocking_graph(snapshot)?;
    let pr = snapshot
        .prs
        .iter()
        .find(|pr| pr.id == pr_id)
        .ok_or_else(|| rejected(ProgrammeRejection::PullRequestNotFound))?;
    let mut waiting_on_pr_ids = Vec::new();
    let mut seen = HashSet::new();
    for dependency in snapshot.dependencies.iter().filter(|edge| edge.to_pr_id == pr_id) {
        let ready = snapshot
            .prs
            .iter()
            .find(|pr| pr.id == dependency.from_pr_id)
            .ok_or_else(|| rejected(ProgrammeRejection::InvalidDependency))?;
        if !dependency_satisfied(snapshot, dependency.kind, ready)?
            && seen.insert(dependency.from_pr_id.as_str())
        {
            waiting_on_pr_ids.push(dependency.from_pr_id.clone());
        }
    }
    waiting_on_pr_ids.sort();
    let waiting_on_checks = pr.status == ProgrammePrStatus::NeedsFix
        || pr.ci == ProgrammeCiStatus::Red
        || pr.verify_checks.iter().any(|check| check.outcome == ProgrammeVerifyOutcome::Failed);
    if waiting_on_pr_ids.is_empty() && !waiting_on_checks {
        Ok(ProgrammeBuildState::Ready)
    } else {
        Ok(ProgrammeBuildState::Queued { waiting_on_pr_ids, waiting_on_checks })
    }
}

fn dependency_satisfied(
    snapshot: &ProgrammeSnapshot,
    kind: ProgrammeDependencyKind,
    predecessor: &ProgrammePr,
) -> Result<bool> {
    Ok(match kind {
        ProgrammeDependencyKind::Relates => true,
        ProgrammeDependencyKind::Stack => predecessor.status == ProgrammePrStatus::Merged,
        ProgrammeDependencyKind::Production => {
            predecessor.status == ProgrammePrStatus::Merged
                || (predecessor.status == ProgrammePrStatus::ReadyMerge
                    && approval_state(snapshot, &predecessor.id)?
                        == ProgrammeApprovalState::Approved)
        }
    })
}

pub fn approval_state(snapshot: &ProgrammeSnapshot, pr_id: &str) -> Result<ProgrammeApprovalState> {
    let pr = snapshot
        .prs
        .iter()
        .find(|pr| pr.id == pr_id)
        .ok_or_else(|| rejected(ProgrammeRejection::PullRequestNotFound))?;
    let Some(approval) = snapshot.approvals.iter().find(|approval| approval.pr_id == pr_id) else {
        return Ok(ProgrammeApprovalState::Pending);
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
        Ok(ProgrammeApprovalState::Approved)
    } else {
        Ok(ProgrammeApprovalState::Changed)
    }
}

pub fn queued_builds(snapshot: &ProgrammeSnapshot) -> Result<Vec<ProgrammeQueuedBuild>> {
    validate_blocking_graph(snapshot)?;
    let mut builds = Vec::new();
    for pr in &snapshot.prs {
        if !matches!(
            pr.status,
            ProgrammePrStatus::Merged
                | ProgrammePrStatus::InProgress
                | ProgrammePrStatus::ReadyMerge
        ) && approval_state(snapshot, &pr.id)? == ProgrammeApprovalState::Approved
        {
            builds.push(ProgrammeQueuedBuild {
                pr_id: pr.id.clone(),
                build_state: build_state(snapshot, &pr.id)?,
            });
        }
    }
    Ok(builds)
}

pub async fn load_queued_builds(
    store: &store::SqlStore,
    programme_id: &str,
) -> Result<Vec<ProgrammeQueuedBuild>> {
    crate::flow_service::reconcile_programme_builds(store, programme_id).await?;
    queued_builds(&snapshot(store, programme_id)?)
}

pub fn approval_states(snapshot: &ProgrammeSnapshot) -> Result<Vec<ProgrammePrApprovalState>> {
    snapshot
        .prs
        .iter()
        .map(|pr| {
            Ok(ProgrammePrApprovalState {
                pr_id: pr.id.clone(),
                state: approval_state(snapshot, &pr.id)?,
            })
        })
        .collect()
}

pub fn load_approval_states(
    store: &store::SqlStore,
    programme_id: &str,
) -> Result<Vec<ProgrammePrApprovalState>> {
    approval_states(&snapshot(store, programme_id)?)
}

pub fn approve(
    store: &store::SqlStore,
    programme_id: &str,
    pr_key: &str,
    expected_revision: i64,
    expected_content_hash: &str,
) -> Result<ProgrammeApprovalReceipt> {
    let mut snapshot = snapshot(store, programme_id)?;
    let receipt = approve_snapshot(
        &mut snapshot,
        pr_key,
        expected_revision,
        expected_content_hash,
        now_ms()?,
    )?;
    store::save_programme_at_revision(store, snapshot, expected_revision)?;
    Ok(receipt)
}

pub fn approve_snapshot(
    snapshot: &mut ProgrammeSnapshot,
    pr_key: &str,
    expected_revision: i64,
    expected_content_hash: &str,
    approved_at_ms: i64,
) -> Result<ProgrammeApprovalReceipt> {
    if snapshot.programme.revision != expected_revision {
        return Err(rejected(ProgrammeRejection::StaleRevision));
    }
    let pr = pr_by_key(snapshot, pr_key)?;
    if pr.content_hash != expected_content_hash
        || pr.content_hash != store::pr_content_hash(snapshot, &pr.id)?
    {
        return Err(rejected(ProgrammeRejection::Stale));
    }
    if pr.status == ProgrammePrStatus::Merged {
        return Err(rejected(ProgrammeRejection::AlreadyMerged));
    }
    if pr.repository_state != ProgrammeRepositoryState::Available {
        return Err(rejected(ProgrammeRejection::RepositoryUnavailable));
    }
    let pr_id = pr.id.clone();
    let invalidate_build = pr.status == ProgrammePrStatus::ReadyMerge
        && approval_state(snapshot, &pr_id)? != ProgrammeApprovalState::Approved;
    let decisions = current_decisions(snapshot, &pr_id)?;
    let build_state = build_state(snapshot, &pr_id)?;
    let approval = ProgrammeApproval {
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
            .ok_or_else(|| rejected(ProgrammeRejection::PullRequestNotFound))?;
        pr.status = ProgrammePrStatus::NotStarted;
        pr.updated_at_ms = approved_at_ms;
    }
    snapshot.approvals.retain(|entry| entry.pr_id != pr_id);
    snapshot.approvals.push(approval.clone());
    snapshot.programme.revision = snapshot
        .programme
        .revision
        .checked_add(1)
        .ok_or_else(|| rejected(ProgrammeRejection::Stale))?;
    snapshot.programme.updated_at_ms = approval.approved_at_ms;
    let programme_revision = snapshot.programme.revision;
    Ok(ProgrammeApprovalReceipt { approval, programme_revision, build_state })
}

pub async fn require_current_approval(
    store: &store::SqlStore,
    gate: &ProgrammeFlowApproval,
    repository_path: &str,
) -> Result<()> {
    let snapshot = snapshot(store, &gate.programme_id)?;
    let pr = approval_gate(&snapshot, gate)?;
    require_repository_binding(store, pr, repository_path).await
}

async fn require_repository_binding(
    store: &store::SqlStore,
    pr: &ProgrammePr,
    repository_path: &str,
) -> Result<()> {
    if pr.repository_state != ProgrammeRepositoryState::Available {
        return Err(rejected(ProgrammeRejection::RepositoryUnavailable));
    }
    let id = store::RecordId::parse(&pr.repository_id)
        .map_err(|_| rejected(ProgrammeRejection::BuildUnavailable))?;
    let repository = store
        .find_repository(id)
        .await?
        .ok_or_else(|| rejected(ProgrammeRejection::RepositoryUnavailable))?;
    let metadata = git_engine::repository_metadata(repository_path)?;
    if metadata.common() != Path::new(repository.canonical_git_dir.as_str()) {
        return Err(rejected(ProgrammeRejection::BuildUnavailable));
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
        .ok_or_else(|| rejected(ProgrammeRejection::RepositoryUnavailable))?;
    let path = store::LocalDirectoryPath::parse(common)
        .map_err(|_| rejected(ProgrammeRejection::RepositoryUnavailable))?;
    let Some(repository) = store.find_repository_by_canonical_git_dir(path).await? else {
        return Ok(Vec::new());
    };
    store::programme_prs_for_repository(store, repository.id.as_str())
}

pub async fn require_flow_package(store: &store::SqlStore, package: &FlowPackage) -> Result<()> {
    require_bound_flow_package(store, package).await?;
    if let Some(gate) = &package.programme_approval {
        let snapshot = snapshot(store, &gate.programme_id)?;
        let pr = approval_gate(&snapshot, gate)?;
        if matches!(pr.status, ProgrammePrStatus::InProgress | ProgrammePrStatus::ReadyMerge) {
            return Err(rejected(ProgrammeRejection::BuildBlocked));
        }
    }
    Ok(())
}

pub(crate) async fn require_bound_flow_package(
    store: &store::SqlStore,
    package: &FlowPackage,
) -> Result<()> {
    if let Some(gate) = &package.programme_approval {
        require_current_approval(store, gate, &package.repository_path).await?;
        let snapshot = snapshot(store, &gate.programme_id)?;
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
            return Err(rejected(ProgrammeRejection::ApprovalRequired));
        }
    }
    Ok(())
}

pub(crate) async fn require_resumable_flow_execution(
    store: &store::SqlStore,
    execution: &FlowExecution,
) -> Result<()> {
    let package = &execution.package;
    let Some(gate) = &package.programme_approval else {
        return Ok(());
    };
    let snapshot = snapshot(store, &gate.programme_id)?;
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
        return Err(rejected(ProgrammeRejection::ApprovalRequired));
    }
    store.set_programme_merged_from_artifact(execution.id.clone(), now_ms()?).await
}

fn merged_delivery_recovery(execution: &FlowExecution) -> Result<bool> {
    let node = execution
        .definition
        .nodes
        .iter()
        .find(|node| node.id == execution.current_node_id)
        .ok_or_else(|| rejected(ProgrammeRejection::BuildUnavailable))?;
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
    let id = programme_build_local_pr_id(execution)?;
    let mut recorded = false;
    for entry in &execution.nodes {
        for artifact_id in &entry.local_pull_request_ids {
            if *artifact_id != id {
                return Err(rejected(ProgrammeRejection::ApprovalRequired));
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
                return Err(rejected(ProgrammeRejection::BuildUnavailable));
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
        .ok_or_else(|| rejected(ProgrammeRejection::BuildUnavailable))?;
    if merged != target
        && (node.kind == FlowNodeType::DeliveryIntegrate
            || git_engine::resolve_merge_base(&execution.package.repository_path, merged, &target)?
                != merged)
    {
        return Err(rejected(ProgrammeRejection::BuildUnavailable));
    }
    Ok(true)
}

pub struct ProgrammeMergeGuard {
    pub programme_id: String,
    pub revision: i64,
    pub execution_id: String,
}

pub async fn merge_guard(
    store: &store::SqlStore,
    repository_path: &str,
    local_pr_id: &str,
    target_branch: &str,
) -> Result<Option<ProgrammeMergeGuard>> {
    let memberships = repository_memberships(store, repository_path).await?;
    let mut match_entry = None;
    for (programme_id, pr_id) in &memberships {
        if programme_local_pr_id(programme_id, pr_id)? == local_pr_id {
            return Err(rejected(ProgrammeRejection::ApprovalRequired));
        }
        for (index, execution) in store
            .list_programme_flow_executions(programme_id.clone(), pr_id.clone())
            .await?
            .into_iter()
            .enumerate()
        {
            for node in &execution.nodes {
                for run_id in &node.agent_run_ids {
                    let run_id = shared_types::agent_runtime::AgentRunId::try_from(run_id.clone())?;
                    if crate::agent_author::local_pr_id_for_run(run_id) == local_pr_id {
                        return Err(rejected(ProgrammeRejection::ApprovalRequired));
                    }
                }
            }
            if programme_build_local_pr_id(&execution)? != local_pr_id {
                continue;
            }
            if index != 0
                || match_entry.is_some()
                || execution.package.target_branch != target_branch
                || !execution
                    .nodes
                    .iter()
                    .any(|node| node.local_pull_request_ids.iter().any(|id| id == local_pr_id))
            {
                return Err(rejected(ProgrammeRejection::ApprovalRequired));
            }
            let gate = execution
                .package
                .programme_approval
                .as_ref()
                .ok_or_else(|| rejected(ProgrammeRejection::ApprovalRequired))?;
            require_current_approval(store, gate, repository_path).await?;
            let snapshot = snapshot(store, programme_id)?;
            approval_gate(&snapshot, gate)?;
            match_entry = Some(ProgrammeMergeGuard {
                programme_id: programme_id.clone(),
                revision: snapshot.programme.revision,
                execution_id: execution.id,
            });
        }
    }
    Ok(match_entry)
}

pub fn approval_gate<'a>(
    snapshot: &'a ProgrammeSnapshot,
    gate: &ProgrammeFlowApproval,
) -> Result<&'a ProgrammePr> {
    let pr = approved_pr(snapshot, gate)?;
    if pr.status == ProgrammePrStatus::Merged {
        return Err(rejected(ProgrammeRejection::AlreadyMerged));
    }
    if pr.repository_state != ProgrammeRepositoryState::Available {
        return Err(rejected(ProgrammeRejection::RepositoryUnavailable));
    }
    if build_state(snapshot, &pr.id)? != ProgrammeBuildState::Ready {
        return Err(rejected(ProgrammeRejection::BuildBlocked));
    }
    Ok(pr)
}

fn approved_pr<'a>(
    snapshot: &'a ProgrammeSnapshot,
    gate: &ProgrammeFlowApproval,
) -> Result<&'a ProgrammePr> {
    if snapshot.programme.id != gate.programme_id {
        return Err(rejected(ProgrammeRejection::NotFound));
    }
    let pr = snapshot
        .prs
        .iter()
        .find(|pr| pr.id == gate.pr_id)
        .ok_or_else(|| rejected(ProgrammeRejection::PullRequestNotFound))?;
    if pr.content_hash != gate.approved_content_hash
        || approval_state(snapshot, &pr.id)? != ProgrammeApprovalState::Approved
    {
        return Err(rejected(ProgrammeRejection::ApprovalRequired));
    }
    Ok(pr)
}

pub fn require_flow_merge_identity(execution: &FlowExecution, local_pr_id: &str) -> Result<()> {
    if programme_build_local_pr_id(execution)? != local_pr_id {
        return Err(rejected(ProgrammeRejection::ApprovalRequired));
    }
    Ok(())
}

pub fn programme_build_local_pr_id(execution: &FlowExecution) -> Result<String> {
    let gate = execution
        .package
        .programme_approval
        .as_ref()
        .ok_or_else(|| rejected(ProgrammeRejection::ApprovalRequired))?;
    let binding = serde_json::to_vec(&(&execution.id, gate, &execution.package.target_branch))
        .map_err(|_| rejected(ProgrammeRejection::BuildUnavailable))?;
    Ok(format!("{:x}", Sha256::digest(binding)))
}

pub(crate) async fn reconcile_merged_artifact(
    store: &store::SqlStore,
    execution: &FlowExecution,
) -> Result<bool> {
    let id = programme_build_local_pr_id(execution)?;
    if !execution.nodes.iter().any(|node| node.local_pull_request_ids.contains(&id)) {
        return Ok(false);
    }
    let id = git_engine::LocalPullRequestId::parse(&id)?;
    match git_engine::open_local_pull_request(&execution.package.repository_path, &id)? {
        git_engine::OpenLocalPullRequestOutcome::Found(artifact) => {
            if artifact.state != git_engine::LocalPullRequestState::Merged {
                return Ok(false);
            }
            store.set_programme_merged_from_artifact(execution.id.clone(), now_ms()?).await?;
            Ok(true)
        }
        git_engine::OpenLocalPullRequestOutcome::Missing => Ok(false),
        git_engine::OpenLocalPullRequestOutcome::Refused(_) => {
            Err(rejected(ProgrammeRejection::BuildUnavailable))
        }
    }
}

pub fn programme_local_pr_id(programme_id: &str, pr_id: &str) -> Result<String> {
    let binding = serde_json::to_vec(&(programme_id, pr_id))
        .map_err(|_| rejected(ProgrammeRejection::BuildUnavailable))?;
    Ok(format!("{:x}", Sha256::digest(binding)))
}

pub fn ready_build_gate(
    store: &store::SqlStore,
    programme_id: &str,
    pr_key: &str,
) -> Result<ProgrammeFlowApproval> {
    let snapshot = snapshot(store, programme_id)?;
    let pr = pr_by_key(&snapshot, pr_key)?;
    let gate = ProgrammeFlowApproval {
        programme_id: programme_id.to_owned(),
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
    source: &'a ProgrammePrSource,
    steps: Vec<(&'a str, &'a str)>,
    verification: Vec<(&'a str, &'a str, shared_types::programme::ProgrammeVerifyLocation)>,
    decisions: Vec<ApprovedDecision<'a>>,
}

async fn build_target(
    store: &store::SqlStore,
    pr: &ProgrammePr,
    repository_path: &str,
    stage: ApprovedPackageStage,
) -> Result<String> {
    match &pr.source {
        ProgrammePrSource::Local { branch_ref } => Ok(branch_ref.clone()),
        ProgrammePrSource::Provider { identity } => {
            let account = store::RecordId::parse(&identity.provider_account_id)
                .map_err(|_| rejected(ProgrammeRejection::BuildUnavailable))?;
            let repository = store
                .find_provider_repository_by_remote_id(
                    account,
                    identity.repository_remote_id.clone(),
                )
                .await?
                .ok_or_else(|| rejected(ProgrammeRejection::BuildUnavailable))?;
            let link = store
                .find_repository_provider_link_by_provider_repository(repository.id.clone())
                .await?
                .ok_or_else(|| rejected(ProgrammeRejection::RepositoryUnavailable))?;
            if link.local_repository_id.as_str() != pr.repository_id {
                return Err(rejected(ProgrammeRejection::RepositoryUnavailable));
            }
            let pull_requests = store.list_pull_requests(repository.id).await?;
            let mut matches = pull_requests.iter().filter(|pull_request| {
                pull_request.remote_pull_request_id == identity.remote_pull_request_id
            });
            let pull_request =
                matches.next().ok_or_else(|| rejected(ProgrammeRejection::BuildUnavailable))?;
            if matches.next().is_some()
                || (stage == ApprovedPackageStage::Build
                    && pull_request.state != store::PullRequestState::Open)
            {
                return Err(rejected(ProgrammeRejection::BuildUnavailable));
            }
            let branch = pull_request
                .facts
                .head_ref_name
                .as_ref()
                .ok_or_else(|| rejected(ProgrammeRejection::BuildUnavailable))?;
            let branch = format!("{LOCAL_BRANCH_PREFIX}{branch}");
            if stage == ApprovedPackageStage::Build {
                let head = git_engine::resolve_revision(repository_path, &branch)
                    .map_err(|_| rejected(ProgrammeRejection::BuildUnavailable))?;
                if head != pull_request.head_oid.as_str() {
                    return Err(rejected(ProgrammeRejection::BuildUnavailable));
                }
            }
            Ok(branch)
        }
    }
}

async fn approved_flow_package(
    store: &store::SqlStore,
    snapshot: &ProgrammeSnapshot,
    pr: &ProgrammePr,
    gate: &ProgrammeFlowApproval,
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
            .ok_or_else(|| rejected(ProgrammeRejection::QuestionsOpen))?;
        let decision = snapshot
            .decisions
            .iter()
            .find(|decision| decision.question_id == id)
            .ok_or_else(|| rejected(ProgrammeRejection::QuestionsOpen))?;
        let option = question
            .options
            .iter()
            .find(|option| option.id == decision.option_id)
            .ok_or_else(|| rejected(ProgrammeRejection::QuestionsOpen))?;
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
        .map_err(|_| rejected(ProgrammeRejection::BuildUnavailable))?;
    let brief = format!("{APPROVED_BUILD_INSTRUCTIONS}\n{content}");
    Ok(FlowPackage {
        repository_path,
        title: pr.title.clone(),
        brief: brief.clone(),
        target_branch,
        plan: Some(vec![brief]),
        programme_approval: Some(gate.clone()),
    })
}

pub async fn ready_build_package(
    store: &store::SqlStore,
    gate: &ProgrammeFlowApproval,
    repository_path: String,
) -> Result<FlowPackage> {
    require_current_approval(store, gate, &repository_path).await?;
    let snapshot = snapshot(store, &gate.programme_id)?;
    let pr = approval_gate(&snapshot, gate)?;
    approved_flow_package(store, &snapshot, pr, gate, repository_path, ApprovedPackageStage::Build)
        .await
}

pub async fn start_ready_build(
    store: Arc<store::SqlStore>,
    runner: Arc<dyn FlowNodeRunner>,
    gate: ProgrammeFlowApproval,
    repository_path: String,
    target_branch: String,
    configured_flow_id: Option<String>,
) -> Result<FlowExecution> {
    let package = ready_build_package(&store, &gate, repository_path).await?;
    if package.target_branch != target_branch {
        return Err(rejected(ProgrammeRejection::ApprovalRequired));
    }
    let flow_id = match configured_flow_id {
        Some(id) => id,
        None => flows::BUILTIN_FLOW_ID.to_owned(),
    };
    flows::ensure_builtin(&store).await?;
    let flow = store.get_flow(flow_id.clone()).await?;
    FlowService::new(store, runner).start(flow_id, flow.summary.latest_version, package).await
}

fn stable_identity(pr: &ProgrammePr) -> (u8, &str, &str, &str) {
    match &pr.source {
        ProgrammePrSource::Provider { identity } => (
            PROVIDER_IDENTITY,
            &identity.provider_account_id,
            &identity.repository_remote_id,
            &identity.remote_pull_request_id,
        ),
        ProgrammePrSource::Local { branch_ref } => {
            (LOCAL_IDENTITY, &pr.repository_id, branch_ref, &pr.id)
        }
    }
}

fn edge_order(
    edge: &ProgrammeDependency,
) -> (&str, &str, ProgrammeDependencyKind, bool, Option<&str>, &str) {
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
    prs: &'a [ProgrammePr],
    edges: Vec<ProgrammeDependency>,
    outgoing: Vec<Vec<usize>>,
    incoming: Vec<Vec<usize>>,
    index: BTreeMap<&'a str, usize>,
}

impl<'a> Graph<'a> {
    fn new(snapshot: &'a ProgrammeSnapshot) -> Result<Self> {
        let mut group_ids = BTreeSet::new();
        for group in &snapshot.groups {
            if !group_ids.insert(group.id.as_str()) {
                return Err(rejected(ProgrammeRejection::DuplicateGroup {
                    group_id: group.id.clone(),
                }));
            }
        }
        let mut index = BTreeMap::new();
        for (position, pr) in snapshot.prs.iter().enumerate() {
            if pr.estimated_minutes.is_some_and(|minutes| minutes < 0) {
                return Err(rejected(ProgrammeRejection::InvalidEstimatedMinutes {
                    pr_id: pr.id.clone(),
                }));
            }
            if index.insert(pr.id.as_str(), position).is_some() {
                return Err(rejected(ProgrammeRejection::DuplicatePr { pr_id: pr.id.clone() }));
            }
            if !group_ids.contains(pr.group_id.as_str()) {
                return Err(rejected(ProgrammeRejection::UnknownGroup {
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
                return Err(rejected(ProgrammeRejection::DuplicateDependencyId {
                    edge_id: edge.id.clone(),
                }));
            }
            let from = index.get(edge.from_pr_id.as_str()).copied().ok_or_else(|| {
                rejected(ProgrammeRejection::UnknownEndpoint { pr_id: edge.from_pr_id.clone() })
            })?;
            let to = index.get(edge.to_pr_id.as_str()).copied().ok_or_else(|| {
                rejected(ProgrammeRejection::UnknownEndpoint { pr_id: edge.to_pr_id.clone() })
            })?;
            if from == to {
                return Err(rejected(ProgrammeRejection::SelfEdge {
                    pr_id: edge.from_pr_id.clone(),
                }));
            }
            if edge.kind == ProgrammeDependencyKind::Stack {
                let parent = &snapshot.prs[from];
                let child = &snapshot.prs[to];
                if parent.repository_id != child.repository_id {
                    return Err(rejected(ProgrammeRejection::CrossRepositoryStack));
                }
                if parent.stack_id.is_none()
                    || parent.stack_id != child.stack_id
                    || !matches!((parent.stack_position, child.stack_position), (Some(a), Some(b)) if a < b)
                {
                    return Err(rejected(ProgrammeRejection::InvalidStackRelation {
                        from_pr_id: parent.id.clone(),
                        to_pr_id: child.id.clone(),
                    }));
                }
            }
            if edge.kind != ProgrammeDependencyKind::Relates {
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

    fn cycle(&self) -> Option<ProgrammeBlockingCycle> {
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
            .filter(|edge| edge.kind != ProgrammeDependencyKind::Relates)
            .filter(|edge| {
                let from = self.index[edge.from_pr_id.as_str()];
                let to = self.index[edge.to_pr_id.as_str()];
                component[from] == component[to]
                    && component[from].is_some_and(|id| cyclic_components.contains(&id))
            })
            .map(|edge| edge.id.clone())
            .collect();
        if edge_ids.is_empty() { None } else { Some(ProgrammeBlockingCycle { edge_ids }) }
    }

    fn critical_path(&self, order: &[usize]) -> Result<ProgrammeCriticalPath> {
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
                .ok_or_else(|| rejected(ProgrammeRejection::CriticalPathOverflow))?;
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
        Ok(ProgrammeCriticalPath {
            pr_ids: path.iter().map(|index| self.prs[*index].id.clone()).collect(),
            edge_ids,
            minutes: total,
            unknown_minute_pr_ids,
        })
    }

    fn descendants(&self, start: usize) -> Vec<usize> {
        let mut seen = BTreeSet::new();
        let mut pending = vec![start];
        while let Some(node) = pending.pop() {
            for edge_index in &self.outgoing[node] {
                let next = self.to(*edge_index);
                if next != start && seen.insert(next) {
                    pending.push(next);
                }
            }
        }
        seen.into_iter()
            .filter(|index| self.prs[*index].status != ProgrammePrStatus::Merged)
            .collect()
    }
}

fn active_question(question: &ProgrammeQuestion, pr: &ProgrammePr) -> bool {
    matches!(question.state, ProgrammeQuestionState::Open | ProgrammeQuestionState::Answered)
        && question.pr_id.as_deref() == Some(pr.id.as_str())
}

fn current_decision<'a>(
    snapshot: &'a ProgrammeSnapshot,
    question: &ProgrammeQuestion,
) -> Option<&'a shared_types::programme::ProgrammeDecision> {
    if question.state != ProgrammeQuestionState::Answered {
        return None;
    }
    snapshot.decisions.iter().find(|decision| {
        decision.question_id == question.id
            && decision.question_content_hash == question.content_hash
            && question.options.iter().any(|option| option.id == decision.option_id)
    })
}

fn unanswered(snapshot: &ProgrammeSnapshot, pr: &ProgrammePr) -> bool {
    snapshot
        .questions
        .iter()
        .filter(|question| active_question(question, pr) && question.required)
        .any(|question| current_decision(snapshot, question).is_none())
}

fn approved(snapshot: &ProgrammeSnapshot, pr: &ProgrammePr) -> bool {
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
                            question.state == ProgrammeQuestionState::Open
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
    snapshot: &ProgrammeSnapshot,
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

fn failed(pr: &ProgrammePr) -> bool {
    pr.status == ProgrammePrStatus::NeedsFix
        || pr.ci == ProgrammeCiStatus::Red
        || pr.verify_checks.iter().any(|check| check.outcome == ProgrammeVerifyOutcome::Failed)
}

fn window_enabled(snapshot: &ProgrammeSnapshot) -> bool {
    snapshot.build_window.as_ref().is_some_and(|window| window.enabled && !window.days.is_empty())
}

fn bucket(
    snapshot: &ProgrammeSnapshot,
    graph: &Graph<'_>,
    index: usize,
) -> Result<ProgrammeBucket> {
    let pr = &graph.prs[index];
    Ok(if pr.status == ProgrammePrStatus::InProgress {
        ProgrammeBucket::InProgress
    } else if pr.status == ProgrammePrStatus::WaitsYou || unanswered(snapshot, pr) {
        ProgrammeBucket::NeedsAnswer
    } else if !matches!(pr.repository_state, ProgrammeRepositoryState::Available)
        || blocked_by_pr(snapshot, graph, index, None)?
        || failed(pr)
    {
        ProgrammeBucket::Waiting
    } else if !approved(snapshot, pr) {
        ProgrammeBucket::NeedsApproval
    } else if window_enabled(snapshot) {
        ProgrammeBucket::ReadyToBuild
    } else {
        ProgrammeBucket::Waiting
    })
}

fn eligible_after(
    snapshot: &ProgrammeSnapshot,
    graph: &Graph<'_>,
    index: usize,
    parent: usize,
) -> Result<bool> {
    let pr = &graph.prs[index];
    Ok(pr.status != ProgrammePrStatus::InProgress
        && pr.status != ProgrammePrStatus::WaitsYou
        && matches!(pr.repository_state, ProgrammeRepositoryState::Available)
        && !failed(pr)
        && !blocked_by_pr(snapshot, graph, index, Some(parent))?
        && approved(snapshot, pr)
        && window_enabled(snapshot))
}

fn context_cost(pr: &ProgrammePr, current: Option<&ProgrammePr>) -> u8 {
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

pub fn analyse_programme(
    snapshot: &ProgrammeSnapshot,
    current_pr_id: Option<&str>,
) -> Result<ProgrammeAnalysis> {
    if let Some(window) = &snapshot.build_window {
        store::validate_programme_build_window(window)?;
    }
    let mut canonical = snapshot.clone();
    canonical.dependencies = Graph::new(snapshot)?.edges;
    store::refresh_programme_content_hashes(&mut canonical)?;
    let snapshot = &canonical;
    let graph = Graph::new(snapshot)?;
    let current = current_pr_id
        .map(|id| {
            graph.index.get(id).map(|index| &graph.prs[*index]).ok_or_else(|| {
                rejected(ProgrammeRejection::UnknownWorkContext { pr_id: id.to_owned() })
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
        if edge.kind == ProgrammeDependencyKind::Relates {
            relates_edges.push(edge.clone());
        } else {
            blocking_edges.push(edge.clone());
        }
    }
    let mut board = Vec::new();
    for kind in [
        ProgrammeBucket::NeedsAnswer,
        ProgrammeBucket::NeedsApproval,
        ProgrammeBucket::ReadyToBuild,
        ProgrammeBucket::Waiting,
        ProgrammeBucket::InProgress,
    ] {
        let mut pr_ids = Vec::new();
        for &index in &node_order {
            if graph.prs[index].status != ProgrammePrStatus::Merged
                && bucket(snapshot, &graph, index)? == kind
            {
                pr_ids.push(graph.prs[index].id.clone());
            }
        }
        board.push(ProgrammeBoardGroup { bucket: kind, pr_ids });
    }
    let mut ranked = Vec::new();
    for index in 0..graph.prs.len() {
        let pr = &graph.prs[index];
        if matches!(pr.status, ProgrammePrStatus::Merged | ProgrammePrStatus::InProgress) {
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
        let reason = ProgrammeRankReason {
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
        ranked.push(ProgrammeRankedPr {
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
            ProgrammeRepositoryState::Available => None,
            ProgrammeRepositoryState::NotOpenedLocally => Some(ProgrammeUnavailableRepository {
                repository_id: pr.repository_id.clone(),
                reason: RepositoryUnavailableReason::Missing,
            }),
            ProgrammeRepositoryState::Unavailable { reason } => {
                Some(ProgrammeUnavailableRepository {
                    repository_id: pr.repository_id.clone(),
                    reason: *reason,
                })
            }
        })
        .collect();
    unavailable_repositories.sort_by(|left, right| left.repository_id.cmp(&right.repository_id));
    unavailable_repositories.dedup_by(|left, right| left.repository_id == right.repository_id);
    Ok(ProgrammeAnalysis {
        snapshot: snapshot.clone(),
        board,
        next: ranked,
        graph: ProgrammeGraphSnapshot {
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

pub fn load_and_analyse_programme(
    store: &store::SqlStore,
    programme_id: &str,
    current_pr_id: Option<&str>,
) -> Result<ProgrammeAnalysis> {
    let snapshot = store::load_programme(store, programme_id)?
        .ok_or_else(|| rejected(ProgrammeRejection::NotFound))?;
    analyse_programme(&snapshot, current_pr_id)
}
