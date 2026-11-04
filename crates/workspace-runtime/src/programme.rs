use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::Arc;

use serde::Serialize;
use sha2::{Digest, Sha256};
use shared_errors::{Error, ProgrammeRejection, Result};
use shared_types::flow::{FlowExecution, FlowPackage, ProgrammeFlowApproval};
use shared_types::programme::{
    Programme, ProgrammeApproval, ProgrammeApprovalReceipt, ProgrammeApprovalState,
    ProgrammeBuildState, ProgrammeCiStatus, ProgrammeDependencyKind, ProgrammePr,
    ProgrammePrApprovalState, ProgrammePrSource, ProgrammePrStatus, ProgrammeQuestionState,
    ProgrammeQueuedBuild, ProgrammeRepositoryState, ProgrammeSnapshot, ProgrammeVerifyOutcome,
};

use crate::flow_execution::FlowNodeRunner;
use crate::flow_service::FlowService;
use crate::flows;
use crate::unix_millis;

const LOCAL_APPROVER: &str = "local";
const APPROVED_BUILD_INSTRUCTIONS: &str = "Implement the approved programme PR described by this JSON. Follow its selected decisions and verification definitions.";
const LOCAL_BRANCH_PREFIX: &str = "refs/heads/";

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

fn current_decisions(snapshot: &ProgrammeSnapshot, pr_id: &str) -> Result<Vec<String>> {
    let mut decision_ids = Vec::new();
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
        let decision = snapshot.decisions.iter().find(|decision| {
            decision.question_id == question.id
                && decision.question_content_hash == question.content_hash
                && question.options.iter().any(|option| option.id == decision.option_id)
        });
        if question.required && decision.is_none() {
            return Err(rejected(ProgrammeRejection::QuestionsOpen));
        }
        if decision.is_some() {
            decision_ids.push(question.id.clone());
        }
    }
    Ok(decision_ids)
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
        let satisfied = match dependency.kind {
            ProgrammeDependencyKind::Relates => true,
            ProgrammeDependencyKind::Stack => ready.status == ProgrammePrStatus::Merged,
            ProgrammeDependencyKind::Production => {
                matches!(ready.status, ProgrammePrStatus::ReadyMerge | ProgrammePrStatus::Merged)
            }
        };
        if !satisfied && seen.insert(dependency.from_pr_id.as_str()) {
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

pub fn approval_state(snapshot: &ProgrammeSnapshot, pr_id: &str) -> Result<ProgrammeApprovalState> {
    let pr = snapshot
        .prs
        .iter()
        .find(|pr| pr.id == pr_id)
        .ok_or_else(|| rejected(ProgrammeRejection::PullRequestNotFound))?;
    let Some(approval) = snapshot.approvals.iter().find(|approval| approval.pr_id == pr_id) else {
        return Ok(ProgrammeApprovalState::Pending);
    };
    let decision_ids = current_decisions(snapshot, pr_id);
    if approval.approved_content_hash == pr.content_hash
        && pr.content_hash == store::pr_content_hash(snapshot, pr_id)?
        && decision_ids.is_ok_and(|ids| ids == approval.decision_ids)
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
    let decision_ids = current_decisions(snapshot, &pr_id)?;
    let build_state = build_state(snapshot, &pr_id)?;
    let approval = ProgrammeApproval {
        pr_id: pr_id.clone(),
        approved_content_hash: expected_content_hash.to_owned(),
        approved_by: LOCAL_APPROVER.to_owned(),
        approved_at_ms,
        decision_ids,
    };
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
            != approved_flow_package(store, &snapshot, pr, gate, package.repository_path.clone())
                .await?
        {
            return Err(rejected(ProgrammeRejection::ApprovalRequired));
        }
    }
    Ok(())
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
            if matches.next().is_some() || pull_request.state != store::PullRequestState::Open {
                return Err(rejected(ProgrammeRejection::BuildUnavailable));
            }
            let branch = pull_request
                .facts
                .head_ref_name
                .as_ref()
                .ok_or_else(|| rejected(ProgrammeRejection::BuildUnavailable))?;
            let branch = format!("{LOCAL_BRANCH_PREFIX}{branch}");
            let head = git_engine::resolve_revision(repository_path, &branch)
                .map_err(|_| rejected(ProgrammeRejection::BuildUnavailable))?;
            if head != pull_request.head_oid.as_str() {
                return Err(rejected(ProgrammeRejection::BuildUnavailable));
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
) -> Result<FlowPackage> {
    let target_branch = build_target(store, pr, &repository_path).await?;
    let mut decisions = Vec::new();
    for id in current_decisions(snapshot, &pr.id)? {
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
    approved_flow_package(store, &snapshot, pr, gate, repository_path).await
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
