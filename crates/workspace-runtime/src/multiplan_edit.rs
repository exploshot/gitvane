use std::collections::HashSet;
use std::path::Path;

use shared_errors::{Error, MultiplanRejection, Result};
use shared_types::multiplan::{
    MultiplanAnalysis, MultiplanDependency, MultiplanDependencyKind, MultiplanEdit, MultiplanGroup,
    MultiplanPr, MultiplanPrSource, MultiplanPrStatus, MultiplanQuestionState, MultiplanSize,
    MultiplanSnapshot, MultiplanStep, ProviderPrIdentity,
};
use store::{LocalDirectoryPath, RecordId, SqlStore};
use team_docs::{MAX_PLAN_MINUTES, MAX_PROGRAMME_PLANS, MAX_PROGRAMME_TEXT_BYTES};

use crate::multiplan::{analyse_multiplan, refuse_active_builds, rejected};
use crate::multiplan_actions::{checked_analysis, commit};
use crate::multiplan_imports::{
    current_analysis, ensure_group, group_id, included, nearby, stable_id,
};
use crate::multiplan_patch::{
    add_pr, apply, change_pr, local_pr_id, pr_index, step_id, step_index,
};
use crate::multiplan_questions::text_valid;
use crate::multiplan_selectors::attach;

const REPOSITORY_NOT_REGISTERED: &str = "selected repository is not registered";
const GROUP_SEGMENT: &str = "group";
const PLANNED_BRANCH_FALLBACK: &str = "pull-request";
const PLANNED_BRANCH_MAX_CHARS: usize = 40;
const FIRST_NUMBERED_NAME: usize = 2;

fn invalid() -> Error {
    rejected(MultiplanRejection::InvalidEdit)
}

pub async fn registered_repository(store: &SqlStore, path: &Path) -> Result<RecordId> {
    let root = git_engine::discover_repository_root(path, false)?;
    let text = |path: &Path| path.to_str().map(str::to_owned).ok_or_else(invalid);
    let identity = text(&git_engine::repository_identity(&text(&root)?)?)?;
    let repository = store
        .find_repository_by_canonical_git_dir(LocalDirectoryPath::parse(&identity)?)
        .await?
        .ok_or_else(|| Error::RecordNotFound {
            table: store::REPOSITORY_TABLE,
            detail: REPOSITORY_NOT_REGISTERED.to_owned(),
        })?;
    Ok(repository.id)
}

pub(crate) fn plan_text(raw: &str) -> Result<String> {
    let text = raw.trim();
    if text_valid(text, MAX_PROGRAMME_TEXT_BYTES) { Ok(text.to_owned()) } else { Err(invalid()) }
}

fn branch_from(title: &str) -> String {
    let words: Vec<String> = title
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    let name: String = words.join("-").chars().take(PLANNED_BRANCH_MAX_CHARS).collect();
    match name.trim_end_matches('-') {
        "" => PLANNED_BRANCH_FALLBACK.to_owned(),
        name => name.to_owned(),
    }
}

fn free_key(snapshot: &MultiplanSnapshot, repository_id: &str, name: &str) -> Result<String> {
    std::iter::once(name.to_owned())
        .chain(
            (FIRST_NUMBERED_NAME..=MAX_PROGRAMME_PLANS + 1)
                .map(|number| format!("{name}-{number}")),
        )
        .find(|key| {
            let id = local_pr_id(snapshot, repository_id, key);
            snapshot.prs.iter().all(|pr| pr.key != *key && pr.id != id)
        })
        .ok_or_else(invalid)
}

async fn plan_pr(
    store: &SqlStore,
    snapshot: &mut MultiplanSnapshot,
    title: String,
    repository_id: String,
    branch: Option<String>,
    now_ms: i64,
) -> Result<()> {
    if snapshot.prs.len() >= MAX_PROGRAMME_PLANS {
        return Err(invalid());
    }
    let (key, branch) = match branch {
        Some(branch) => (free_key(snapshot, &repository_id, &branch)?, branch),
        None => {
            let key = free_key(snapshot, &repository_id, &branch_from(&title))?;
            (key.clone(), key)
        }
    };
    let id = add_pr(store, snapshot, key, title, repository_id, branch, now_ms).await?;
    change_pr(snapshot, &id, now_ms, |pr| {
        pr.status = MultiplanPrStatus::NotStarted;
        Ok(())
    })
}

async fn link_pr(
    store: &SqlStore,
    snapshot: &mut MultiplanSnapshot,
    pr: &str,
    identity: ProviderPrIdentity,
) -> Result<()> {
    let index = pr_index(snapshot, pr)?;
    if !matches!(snapshot.prs[index].source, MultiplanPrSource::Local { .. }) {
        return Err(invalid());
    }
    if included(snapshot, &identity) {
        return Err(rejected(MultiplanRejection::DuplicatePr {
            pr_id: identity.remote_pull_request_id,
        }));
    }
    let found = nearby(store, &snapshot.multiplan.id)
        .await?
        .into_iter()
        .find(|candidate| {
            matches!(&candidate.source, MultiplanPrSource::Provider { identity: known } if *known == identity)
        })
        .ok_or_else(|| rejected(MultiplanRejection::PullRequestNotFound))?;
    if found.repository_id != snapshot.prs[index].repository_id {
        return Err(invalid());
    }
    attach(snapshot, index, identity);
    let planned = &mut snapshot.prs[index];
    planned.key = found.key;
    planned.repository = found.repository;
    planned.repository_state = found.repository_state;
    planned.ci = found.ci;
    planned.updated_at_ms = found.updated_at_ms;
    Ok(())
}

async fn remove_pr(store: &SqlStore, snapshot: &mut MultiplanSnapshot, pr: &str) -> Result<()> {
    let index = pr_index(snapshot, pr)?;
    let multiplan_id = snapshot.multiplan.id.clone();
    refuse_active_builds(store, &multiplan_id, &snapshot.prs[index].id).await?;
    let removed = snapshot.prs.remove(index);
    snapshot
        .dependencies
        .retain(|edge| edge.from_pr_id != removed.id && edge.to_pr_id != removed.id);
    snapshot.questions.retain(|question| question.pr_id.as_ref() != Some(&removed.id));
    let questions: HashSet<&str> =
        snapshot.questions.iter().map(|question| question.id.as_str()).collect();
    snapshot.decisions.retain(|decision| questions.contains(decision.question_id.as_str()));
    snapshot.approvals.retain(|approval| approval.pr_id != removed.id);
    snapshot.read_marks.retain(|mark| mark.pr_id != removed.id);
    if snapshot.prs.iter().all(|pr| pr.repository_id != removed.repository_id) {
        snapshot.multiplan.repository_ids.retain(|id| *id != removed.repository_id);
    }
    Ok(())
}

fn group_index(snapshot: &MultiplanSnapshot, group: &str) -> Result<usize> {
    let index = snapshot
        .groups
        .iter()
        .position(|known| known.id == group)
        .or_else(|| snapshot.groups.iter().position(|known| known.label == group))
        .ok_or_else(invalid)?;
    if snapshot.groups[index].id == group_id(snapshot) { Err(invalid()) } else { Ok(index) }
}

fn free_label(snapshot: &MultiplanSnapshot, label: &str) -> Result<String> {
    let label = plan_text(label)?;
    match snapshot.groups.iter().find(|group| group.label == label) {
        Some(group) => {
            Err(rejected(MultiplanRejection::DuplicateGroup { group_id: group.id.clone() }))
        }
        None => Ok(label),
    }
}

fn labelled_group(snapshot: &mut MultiplanSnapshot, label: &str) -> Result<String> {
    if let Some(group) = snapshot.groups.iter().find(|group| group.label == label.trim()) {
        return Ok(group.id.clone());
    }
    let label = free_label(snapshot, label)?;
    let revision = snapshot.multiplan.revision.to_string();
    let id = stable_id(&[&snapshot.multiplan.id, GROUP_SEGMENT, &label, &revision]);
    let order = snapshot.groups.iter().map(|group| group.order).max().map_or(0, |last| last + 1);
    snapshot.groups.push(MultiplanGroup {
        id: id.clone(),
        multiplan_id: snapshot.multiplan.id.clone(),
        label,
        order,
    });
    Ok(id)
}

fn set_group(
    snapshot: &mut MultiplanSnapshot,
    pr: &str,
    label: Option<String>,
    now_ms: i64,
) -> Result<()> {
    let group = match label {
        Some(label) => labelled_group(snapshot, &label)?,
        None => {
            ensure_group(snapshot);
            group_id(snapshot)
        }
    };
    change_pr(snapshot, pr, now_ms, |pr| {
        pr.group_id = group;
        Ok(())
    })
}

fn remove_group(snapshot: &mut MultiplanSnapshot, group: &str) -> Result<()> {
    let removed = snapshot.groups[group_index(snapshot, group)?].id.clone();
    ensure_group(snapshot);
    let fallback = group_id(snapshot);
    for pr in snapshot.prs.iter_mut().filter(|pr| pr.group_id == removed) {
        pr.group_id.clone_from(&fallback);
    }
    snapshot.groups.retain(|group| group.id != removed);
    Ok(())
}

fn rename_step(
    snapshot: &mut MultiplanSnapshot,
    pr: &str,
    id: &str,
    label: &str,
    now_ms: i64,
) -> Result<()> {
    let label = plan_text(label)?;
    let plan_id = snapshot.multiplan.id.clone();
    change_pr(snapshot, pr, now_ms, |pr| {
        let index = step_index(pr, id)?;
        let renamed = step_id(&plan_id, &pr.id, &label);
        if pr.steps.iter().any(|step| step.id == renamed && step.id != id) {
            return Err(rejected(MultiplanRejection::DuplicateStep));
        }
        let step = &mut pr.steps[index];
        step.id = renamed;
        step.label = label;
        Ok(())
    })
}

async fn apply_edit(
    store: &SqlStore,
    snapshot: &mut MultiplanSnapshot,
    change: MultiplanEdit,
    now_ms: i64,
) -> Result<()> {
    match change {
        MultiplanEdit::Patch(op) => apply(store, snapshot, op, now_ms).await,
        MultiplanEdit::SetTitle { title } => {
            snapshot.multiplan.title = plan_text(&title)?;
            Ok(())
        }
        MultiplanEdit::PlanPr { title, repository_id, branch } => {
            plan_pr(store, snapshot, title, repository_id, branch, now_ms).await
        }
        MultiplanEdit::LinkPr { pr, identity } => link_pr(store, snapshot, &pr, identity).await,
        MultiplanEdit::RenamePr { pr, title } => {
            let title = plan_text(&title)?;
            change_pr(snapshot, &pr, now_ms, |pr| {
                pr.title = title;
                Ok(())
            })
        }
        MultiplanEdit::RemovePr { pr } => remove_pr(store, snapshot, &pr).await,
        MultiplanEdit::SetGroup { pr, label } => set_group(snapshot, &pr, label, now_ms),
        MultiplanEdit::RenameGroup { group, label } => {
            let label = free_label(snapshot, &label)?;
            let index = group_index(snapshot, &group)?;
            snapshot.groups[index].label = label;
            Ok(())
        }
        MultiplanEdit::RemoveGroup { group } => remove_group(snapshot, &group),
        MultiplanEdit::SetSize { pr, size } => change_pr(snapshot, &pr, now_ms, |pr| {
            pr.size = size;
            Ok(())
        }),
        MultiplanEdit::SetEstimate { pr, minutes } => change_pr(snapshot, &pr, now_ms, |pr| {
            if minutes.is_some_and(|minutes| !(0..=MAX_PLAN_MINUTES).contains(&minutes)) {
                return Err(rejected(MultiplanRejection::InvalidEstimatedMinutes {
                    pr_id: pr.id.clone(),
                }));
            }
            pr.estimated_minutes = minutes;
            Ok(())
        }),
        MultiplanEdit::RenameStep { pr, step_id, label } => {
            rename_step(snapshot, &pr, &step_id, &label, now_ms)
        }
        MultiplanEdit::SetStepDone { pr, step_id, done } => {
            change_pr(snapshot, &pr, now_ms, |pr| {
                let index = step_index(pr, &step_id)?;
                pr.steps[index].done = done;
                Ok(())
            })
        }
        MultiplanEdit::MoveStep { pr, step_id, position } => {
            change_pr(snapshot, &pr, now_ms, |pr| {
                let index = step_index(pr, &step_id)?;
                if position >= pr.steps.len() {
                    return Err(invalid());
                }
                let step = pr.steps.remove(index);
                pr.steps.insert(position, step);
                Ok(())
            })
        }
    }
}

pub async fn edit(
    store: &SqlStore,
    multiplan_id: &str,
    edits: Vec<MultiplanEdit>,
    expected_revision: i64,
    now_ms: i64,
) -> Result<MultiplanAnalysis> {
    if edits.is_empty() {
        return Err(rejected(MultiplanRejection::InvalidState));
    }
    let mut snapshot = checked_analysis(store, multiplan_id, expected_revision).await?.snapshot;
    for change in edits {
        apply_edit(store, &mut snapshot, change, now_ms).await?;
    }
    if analyse_multiplan(&snapshot, None)?.graph.blocking_cycle.is_some() {
        return Err(rejected(MultiplanRejection::DependencyCycle));
    }
    commit(store, snapshot, expected_revision, now_ms)
}

#[derive(PartialEq, Eq)]
struct PlannedPr<'a> {
    id: &'a str,
    key: &'a str,
    title: &'a str,
    source: &'a MultiplanPrSource,
    group: &'a str,
    steps: &'a [MultiplanStep],
    size: MultiplanSize,
    estimated_minutes: Option<i64>,
}

#[derive(PartialEq, Eq)]
struct PlanContent<'a> {
    title: &'a str,
    goal: Option<&'a str>,
    groups: Vec<(&'a str, &'a str)>,
    dependencies: Vec<(&'a str, &'a str, MultiplanDependencyKind)>,
    prs: Vec<PlannedPr<'a>>,
}

fn plan_content(snapshot: &MultiplanSnapshot) -> PlanContent<'_> {
    let mut groups: Vec<_> =
        snapshot.groups.iter().map(|group| (group.id.as_str(), group.label.as_str())).collect();
    groups.sort_unstable();
    let mut edges: Vec<&MultiplanDependency> = snapshot.dependencies.iter().collect();
    edges.sort_by(|left, right| left.id.cmp(&right.id));
    let mut prs: Vec<&MultiplanPr> = snapshot.prs.iter().collect();
    prs.sort_by(|left, right| left.id.cmp(&right.id));
    PlanContent {
        title: &snapshot.multiplan.title,
        goal: snapshot.multiplan.goal.as_deref(),
        groups,
        dependencies: edges
            .into_iter()
            .map(|edge| (edge.from_pr_id.as_str(), edge.to_pr_id.as_str(), edge.kind))
            .collect(),
        prs: prs
            .into_iter()
            .map(|pr| PlannedPr {
                id: &pr.id,
                key: &pr.key,
                title: &pr.title,
                source: &pr.source,
                group: &pr.group_id,
                steps: &pr.steps,
                size: pr.size,
                estimated_minutes: pr.estimated_minutes,
            })
            .collect(),
    }
}

fn restored_pr(planned: MultiplanPr, live: Option<&MultiplanPr>) -> MultiplanPr {
    match live {
        Some(live) if live.source == planned.source => MultiplanPr {
            key: planned.key,
            title: planned.title,
            group_id: planned.group_id,
            steps: planned.steps,
            size: planned.size,
            estimated_minutes: planned.estimated_minutes,
            ..live.clone()
        },
        _ => planned,
    }
}

fn restored(current: MultiplanSnapshot, earlier: MultiplanSnapshot) -> MultiplanSnapshot {
    let prs: Vec<MultiplanPr> = earlier
        .prs
        .into_iter()
        .map(|planned| {
            let live = current.prs.iter().find(|pr| pr.id == planned.id);
            restored_pr(planned, live)
        })
        .collect();
    let kept: HashSet<&str> = prs
        .iter()
        .map(|pr| pr.id.as_str())
        .filter(|id| current.prs.iter().any(|pr| pr.id == *id))
        .collect();
    let returned: HashSet<&str> =
        prs.iter().map(|pr| pr.id.as_str()).filter(|id| !kept.contains(id)).collect();
    let mut questions = current.questions;
    questions.retain(|question| question.pr_id.as_deref().is_none_or(|pr| kept.contains(pr)));
    questions.extend(
        earlier
            .questions
            .into_iter()
            .filter(|question| question.pr_id.as_deref().is_some_and(|pr| returned.contains(pr)))
            .filter(|question| {
                current.multiplan.agent_questions_enabled
                    || question.state != MultiplanQuestionState::Suggested
            }),
    );
    let mut decisions = current.decisions;
    for decision in earlier.decisions {
        if decisions.iter().all(|known| known.question_id != decision.question_id) {
            decisions.push(decision);
        }
    }
    decisions.retain(|decision| {
        questions.iter().any(|question| {
            question.id == decision.question_id
                && question.content_hash == decision.question_content_hash
                && question.state == MultiplanQuestionState::Answered
        })
    });
    let mut approvals = current.approvals;
    approvals.retain(|approval| kept.contains(approval.pr_id.as_str()));
    let mut read_marks = current.read_marks;
    read_marks.retain(|mark| kept.contains(mark.pr_id.as_str()));
    let mut multiplan = current.multiplan;
    multiplan.title = earlier.multiplan.title;
    multiplan.goal = earlier.multiplan.goal;
    multiplan.repository_ids = earlier.multiplan.repository_ids;
    for pr in &prs {
        if !multiplan.repository_ids.contains(&pr.repository_id) {
            multiplan.repository_ids.push(pr.repository_id.clone());
        }
    }
    MultiplanSnapshot {
        multiplan,
        groups: earlier.groups,
        prs,
        dependencies: earlier.dependencies,
        questions,
        decisions,
        approvals,
        read_marks,
        build_window: current.build_window,
    }
}

pub async fn undo(
    store: &SqlStore,
    multiplan_id: &str,
    edited_revision: i64,
    now_ms: i64,
) -> Result<MultiplanAnalysis> {
    let saved = |revision: i64| -> Result<MultiplanSnapshot> {
        store::load_multiplan_at_revision(store, multiplan_id, revision)?
            .ok_or_else(|| rejected(MultiplanRejection::UndoUnavailable))
    };
    let current = current_analysis(store, multiplan_id, None).await?.snapshot;
    let edited = saved(edited_revision)?;
    if plan_content(&current) != plan_content(&edited) {
        return Err(rejected(MultiplanRejection::UndoUnavailable));
    }
    let earlier = saved(edited_revision.saturating_sub(1))?;
    for pr in &current.prs {
        if earlier.prs.iter().all(|known| known.id != pr.id) {
            refuse_active_builds(store, multiplan_id, &pr.id).await?;
        }
    }
    let revision = current.multiplan.revision;
    commit(store, restored(current, earlier), revision, now_ms)
}
