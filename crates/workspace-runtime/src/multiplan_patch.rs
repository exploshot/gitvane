use shared_errors::{MultiplanRejection, Result};
use shared_types::multiplan::{
    MultiplanAnalysis, MultiplanCiStatus, MultiplanDependency, MultiplanDependencyKind,
    MultiplanEdit, MultiplanPatchOp, MultiplanPr, MultiplanPrSource, MultiplanPrStatus,
    MultiplanSize, MultiplanSnapshot, MultiplanStep,
};
use shared_types::review_target::valid_branch_name;
use store::{RecordId, SqlStore};
use team_docs::MAX_PROGRAMME_STEPS;

use crate::multiplan::{LOCAL_BRANCH_PREFIX, rejected};
use crate::multiplan_edit::{edit, plan_text};
use crate::multiplan_imports::{ensure_group, group_id, repository_binding, stable_id};
use crate::multiplan_questions::add_scope_question;

const LOCAL_PR_SEGMENT: &str = "local";

pub(crate) fn pr_index(snapshot: &MultiplanSnapshot, key: &str) -> Result<usize> {
    if let Some(index) = snapshot.prs.iter().position(|pr| pr.id == key) {
        return Ok(index);
    }
    let mut found = snapshot.prs.iter().enumerate().filter(|(_, pr)| pr.key == key);
    let (index, _) =
        found.next().ok_or_else(|| rejected(MultiplanRejection::PullRequestNotFound))?;
    if found.next().is_some() {
        return Err(rejected(MultiplanRejection::AmbiguousPullRequestKey));
    }
    Ok(index)
}

pub(crate) fn step_index(pr: &MultiplanPr, step_id: &str) -> Result<usize> {
    pr.steps
        .iter()
        .position(|step| step.id == step_id)
        .or_else(|| pr.steps.iter().position(|step| step.label == step_id))
        .ok_or_else(|| rejected(MultiplanRejection::StepNotFound))
}

pub(crate) fn step_id(plan_id: &str, pr_id: &str, label: &str) -> String {
    stable_id(&[plan_id, pr_id, label])
}

fn dependency_id(from: &str, to: &str) -> String {
    stable_id(&[from, to])
}

pub(crate) fn local_pr_id(
    snapshot: &MultiplanSnapshot,
    repository_id: &str,
    branch: &str,
) -> String {
    let branch_ref = format!("{LOCAL_BRANCH_PREFIX}{branch}");
    stable_id(&[&snapshot.multiplan.id, LOCAL_PR_SEGMENT, repository_id, &branch_ref])
}

pub(crate) async fn add_pr(
    store: &SqlStore,
    snapshot: &mut MultiplanSnapshot,
    key: String,
    title: String,
    repository_id: String,
    branch: String,
    now_ms: i64,
) -> Result<String> {
    if !valid_branch_name(&branch) {
        return Err(rejected(MultiplanRejection::InvalidEdit));
    }
    let title = plan_text(&title)?;
    let id = local_pr_id(snapshot, &repository_id, &branch);
    let branch_ref = format!("{LOCAL_BRANCH_PREFIX}{branch}");
    if snapshot.prs.iter().any(|pr| pr.id == id || pr.key == key) {
        return Err(rejected(MultiplanRejection::DuplicatePr { pr_id: key }));
    }
    let (repository, repository_state) =
        repository_binding(store, &RecordId::parse(&repository_id)?, None).await?;
    ensure_group(snapshot);
    if !snapshot.multiplan.repository_ids.contains(&repository_id) {
        snapshot.multiplan.repository_ids.push(repository_id.clone());
    }
    let pr = MultiplanPr {
        id: id.clone(),
        multiplan_id: snapshot.multiplan.id.clone(),
        key,
        source: MultiplanPrSource::Local { branch_ref },
        repository_id,
        repository,
        repository_state,
        group_id: group_id(snapshot),
        title,
        stack_id: None,
        stack_position: None,
        status: MultiplanPrStatus::WaitsYou,
        ci: MultiplanCiStatus::Unknown,
        live_state: None,
        content_hash: String::new(),
        steps: Vec::new(),
        verify_checks: Vec::new(),
        size: MultiplanSize::M,
        estimated_minutes: None,
        updated_at_ms: now_ms,
    };
    snapshot.prs.push(pr);
    Ok(id)
}

fn add_dependency(
    snapshot: &mut MultiplanSnapshot,
    from_key: &str,
    to_key: &str,
    kind: MultiplanDependencyKind,
) -> Result<()> {
    let from = snapshot.prs[pr_index(snapshot, from_key)?].id.clone();
    let to = snapshot.prs[pr_index(snapshot, to_key)?].id.clone();
    let id = dependency_id(&from, &to);
    if snapshot.dependencies.iter().any(|edge| edge.id == id) {
        return Err(rejected(MultiplanRejection::DuplicateDependencyId { edge_id: id }));
    }
    snapshot.dependencies.push(MultiplanDependency {
        id,
        multiplan_id: snapshot.multiplan.id.clone(),
        from_pr_id: from,
        to_pr_id: to,
        kind,
        evidence: None,
    });
    Ok(())
}

fn remove_dependency(snapshot: &mut MultiplanSnapshot, from_key: &str, to_key: &str) -> Result<()> {
    let from = &snapshot.prs[pr_index(snapshot, from_key)?].id;
    let to = &snapshot.prs[pr_index(snapshot, to_key)?].id;
    let id = dependency_id(from, to);
    let before = snapshot.dependencies.len();
    snapshot.dependencies.retain(|edge| edge.id != id);
    if snapshot.dependencies.len() == before {
        return Err(rejected(MultiplanRejection::InvalidDependency));
    }
    Ok(())
}

pub(crate) fn change_pr(
    snapshot: &mut MultiplanSnapshot,
    pr_key: &str,
    now_ms: i64,
    change: impl FnOnce(&mut MultiplanPr) -> Result<()>,
) -> Result<()> {
    let index = pr_index(snapshot, pr_key)?;
    let pr = &mut snapshot.prs[index];
    change(pr)?;
    pr.updated_at_ms = now_ms;
    Ok(())
}

pub(crate) async fn apply(
    store: &SqlStore,
    snapshot: &mut MultiplanSnapshot,
    op: MultiplanPatchOp,
    now_ms: i64,
) -> Result<()> {
    match op {
        MultiplanPatchOp::AddPr { key, title, repository_id, branch } => {
            let id = add_pr(store, snapshot, key, title, repository_id, branch, now_ms).await?;
            add_scope_question(snapshot, &id)
        }
        MultiplanPatchOp::AddStep { pr_key, label, selector } => {
            let label = plan_text(&label)?;
            let plan_id = snapshot.multiplan.id.clone();
            change_pr(snapshot, &pr_key, now_ms, |pr| {
                if pr.steps.len() >= MAX_PROGRAMME_STEPS {
                    return Err(rejected(MultiplanRejection::InvalidEdit));
                }
                let id = step_id(&plan_id, &pr.id, &label);
                if pr.steps.iter().any(|step| step.id == id) {
                    return Err(rejected(MultiplanRejection::DuplicateStep));
                }
                pr.steps.push(MultiplanStep { id, label, done: false, evidence: None, selector });
                Ok(())
            })
        }
        MultiplanPatchOp::RemoveStep { pr_key, step_id } => {
            change_pr(snapshot, &pr_key, now_ms, |pr| {
                let index = step_index(pr, &step_id)?;
                pr.steps.remove(index);
                Ok(())
            })
        }
        MultiplanPatchOp::SetSelector { pr_key, step_id, selector } => {
            change_pr(snapshot, &pr_key, now_ms, |pr| {
                let index = step_index(pr, &step_id)?;
                pr.steps[index].selector = selector;
                Ok(())
            })
        }
        MultiplanPatchOp::AddDependency { from_pr_key, to_pr_key, kind } => {
            add_dependency(snapshot, &from_pr_key, &to_pr_key, kind)
        }
        MultiplanPatchOp::RemoveDependency { from_pr_key, to_pr_key } => {
            remove_dependency(snapshot, &from_pr_key, &to_pr_key)
        }
    }
}

pub async fn patch(
    store: &SqlStore,
    multiplan_id: &str,
    ops: Vec<MultiplanPatchOp>,
    expected_revision: i64,
    now_ms: i64,
) -> Result<MultiplanAnalysis> {
    let edits = ops.into_iter().map(MultiplanEdit::Patch).collect();
    edit(store, multiplan_id, edits, expected_revision, now_ms).await
}
