use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::Arc;

use shared_errors::{Error, ProgrammeRejection, Result};
use shared_types::flow::{FlowExecution, FlowPackage, ProgrammeFlowApproval};
use shared_types::programme::{
    ProgrammeApproval, ProgrammeApprovalReceipt, ProgrammeApprovalState, ProgrammeBuildState,
    ProgrammeCiStatus, ProgrammeDependencyKind, ProgrammePr, ProgrammePrApprovalState,
    ProgrammePrStatus, ProgrammeQueuedBuild, ProgrammeRepositoryState, ProgrammeSnapshot,
    ProgrammeVerifyOutcome,
};

use crate::flow_execution::FlowNodeRunner;
use crate::flow_service::FlowService;
use crate::flows;
use crate::unix_millis;

const LOCAL_APPROVER: &str = "local";
const SHA256_HEX_LENGTH: usize = 64;

fn rejected(reason: ProgrammeRejection) -> Error {
    Error::Programme { reason }
}

fn now_ms() -> Result<i64> {
    unix_millis::now().map_err(|_| rejected(ProgrammeRejection::TimestampUnavailable))
}

fn snapshot(store: &store::SqlStore, id: &str) -> Result<ProgrammeSnapshot> {
    store::load_programme(store, id)?.ok_or_else(|| rejected(ProgrammeRejection::NotFound))
}

fn pr_by_key<'a>(snapshot: &'a ProgrammeSnapshot, key: &str) -> Result<&'a ProgrammePr> {
    let mut matches = snapshot.prs.iter().filter(|pr| pr.key == key);
    let pr = matches.next().ok_or_else(|| rejected(ProgrammeRejection::PrNotFound))?;
    if matches.next().is_some() {
        return Err(rejected(ProgrammeRejection::PrNotFound));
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
        return Err(rejected(ProgrammeRejection::BlockingCycle));
    }
    Ok(())
}

fn current_decisions(snapshot: &ProgrammeSnapshot, pr_id: &str) -> Result<Vec<String>> {
    let mut decision_ids = Vec::new();
    for question in
        snapshot.questions.iter().filter(|question| question.pr_id.as_deref() == Some(pr_id))
    {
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
        .ok_or_else(|| rejected(ProgrammeRejection::PrNotFound))?;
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
        .ok_or_else(|| rejected(ProgrammeRejection::PrNotFound))?;
    let Some(approval) = snapshot.approvals.iter().find(|approval| approval.pr_id == pr_id) else {
        return Ok(ProgrammeApprovalState::Pending);
    };
    let decision_ids = current_decisions(snapshot, pr_id);
    if approval.approved_content_hash == pr.content_hash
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

pub fn load_queued_builds(
    store: &store::SqlStore,
    programme_id: &str,
) -> Result<Vec<ProgrammeQueuedBuild>> {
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
    store::save_programme_if_revision(store, snapshot, expected_revision)?;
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
        return Err(rejected(ProgrammeRejection::Stale));
    }
    let pr = pr_by_key(snapshot, pr_key)?;
    if pr.content_hash != expected_content_hash {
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

pub fn change_content_hash(
    store: &store::SqlStore,
    programme_id: &str,
    pr_id: &str,
    expected_revision: i64,
    content_hash: &str,
) -> Result<ProgrammeSnapshot> {
    let mut snapshot = snapshot(store, programme_id)?;
    let changed = change_content_hash_snapshot(
        &mut snapshot,
        pr_id,
        expected_revision,
        content_hash,
        now_ms()?,
    )?;
    if changed {
        store::save_programme_if_revision(store, snapshot.clone(), expected_revision)?;
    }
    Ok(snapshot)
}

pub fn change_content_hash_snapshot(
    snapshot: &mut ProgrammeSnapshot,
    pr_id: &str,
    expected_revision: i64,
    content_hash: &str,
    updated_at_ms: i64,
) -> Result<bool> {
    if content_hash.len() != SHA256_HEX_LENGTH
        || !content_hash.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(rejected(ProgrammeRejection::Stale));
    }
    if snapshot.programme.revision != expected_revision {
        return Err(rejected(ProgrammeRejection::Stale));
    }
    let pr = snapshot
        .prs
        .iter_mut()
        .find(|pr| pr.id == pr_id)
        .ok_or_else(|| rejected(ProgrammeRejection::PrNotFound))?;
    if pr.status == ProgrammePrStatus::Merged {
        return Err(rejected(ProgrammeRejection::AlreadyMerged));
    }
    if pr.content_hash == content_hash {
        return Ok(false);
    }
    pr.content_hash = content_hash.to_owned();
    pr.updated_at_ms = updated_at_ms;
    snapshot.programme.revision = snapshot
        .programme
        .revision
        .checked_add(1)
        .ok_or_else(|| rejected(ProgrammeRejection::Stale))?;
    snapshot.programme.updated_at_ms = updated_at_ms;
    Ok(true)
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
        .ok_or_else(|| rejected(ProgrammeRejection::PrNotFound))?;
    if pr.content_hash != gate.approved_content_hash
        || approval_state(snapshot, &pr.id)? != ProgrammeApprovalState::Approved
    {
        return Err(rejected(ProgrammeRejection::ApprovalRequired));
    }
    if matches!(pr.status, ProgrammePrStatus::Merged | ProgrammePrStatus::ReadyMerge) {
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

pub async fn start_ready_build(
    store: Arc<store::SqlStore>,
    runner: Arc<dyn FlowNodeRunner>,
    gate: ProgrammeFlowApproval,
    repository_path: String,
    target_branch: String,
    configured_flow_id: Option<String>,
) -> Result<FlowExecution> {
    require_current_approval(&store, &gate, &repository_path).await?;
    let snapshot = snapshot(&store, &gate.programme_id)?;
    let pr = approval_gate(&snapshot, &gate)?;
    if pr.status == ProgrammePrStatus::InProgress {
        return Err(rejected(ProgrammeRejection::BuildBlocked));
    }
    let flow_id = match configured_flow_id {
        Some(id) => id,
        None => flows::BUILTIN_FLOW_ID.to_owned(),
    };
    flows::ensure_builtin(&store).await?;
    let flow = store.get_flow(flow_id.clone()).await?;
    let brief = format!(
        "Implement approved programme PR {} at content hash {}.\n{}",
        pr.id,
        pr.content_hash,
        pr.steps.iter().map(|step| step.label.as_str()).collect::<Vec<_>>().join("\n")
    );
    require_current_approval(&store, &gate, &repository_path).await?;
    let package = FlowPackage {
        repository_path,
        title: pr.title.clone(),
        brief,
        target_branch,
        plan: None,
        programme_approval: Some(gate),
    };
    FlowService::new(store, runner).start(flow_id, flow.summary.latest_version, package).await
}
