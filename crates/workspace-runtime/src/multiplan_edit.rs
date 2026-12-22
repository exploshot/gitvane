use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

use shared_errors::{Error, MultiplanRejection, Result};
use shared_types::multiplan::{
    MultiplanAnalysis, MultiplanDependencyKind, MultiplanEdit, MultiplanGroup, MultiplanPr,
    MultiplanPrSource, MultiplanQuestionState, MultiplanSize, MultiplanSnapshot, MultiplanStep,
    ProviderPrIdentity,
};
use store::{LocalDirectoryPath, RecordId, SqlStore};
use team_docs::{MAX_PLAN_MINUTES, MAX_PROGRAMME_PLANS, MAX_PROGRAMME_TEXT_BYTES};

use crate::multiplan::{analyse_multiplan, is_building, multiplan_history, rejected};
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
    add_pr(store, snapshot, key, title, repository_id, branch, now_ms).await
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

fn remove_pr(snapshot: &mut MultiplanSnapshot, pr: &str) -> Result<()> {
    let index = pr_index(snapshot, pr)?;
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
    drop_empty_group(snapshot, &removed.group_id);
    Ok(())
}

fn drop_empty_group(snapshot: &mut MultiplanSnapshot, group: &str) {
    if group != group_id(snapshot) && snapshot.prs.iter().all(|pr| pr.group_id != group) {
        snapshot.groups.retain(|known| known.id != group);
    }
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

fn rename_group(snapshot: &mut MultiplanSnapshot, group: &str, label: &str) -> Result<()> {
    let index = group_index(snapshot, group)?;
    let label = plan_text(label)?;
    let mut others = snapshot.groups.iter().enumerate().filter(|(other, _)| *other != index);
    if let Some((_, taken)) = others.find(|(_, other)| other.label == label) {
        return Err(rejected(MultiplanRejection::DuplicateGroup { group_id: taken.id.clone() }));
    }
    snapshot.groups[index].label = label;
    Ok(())
}

fn labelled_group(snapshot: &mut MultiplanSnapshot, label: &str) -> Result<String> {
    if let Some(group) = snapshot.groups.iter().find(|group| group.label == label.trim()) {
        return Ok(group.id.clone());
    }
    let label = plan_text(label)?;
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
    let index = pr_index(snapshot, pr)?;
    let left = std::mem::replace(&mut snapshot.prs[index].group_id, group);
    snapshot.prs[index].updated_at_ms = now_ms;
    drop_empty_group(snapshot, &left);
    Ok(())
}

fn remove_group(snapshot: &mut MultiplanSnapshot, group: &str) -> Result<()> {
    let removed = snapshot.groups[group_index(snapshot, group)?].id.clone();
    ensure_group(snapshot);
    let fallback = group_id(snapshot);
    for pr in snapshot.prs.iter_mut().filter(|pr| pr.group_id == removed) {
        pr.group_id.clone_from(&fallback);
    }
    drop_empty_group(snapshot, &removed);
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
        if pr.steps.iter().enumerate().any(|(at, step)| at != index && step.id == renamed) {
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
        MultiplanEdit::RemovePr { pr } => remove_pr(snapshot, &pr),
        MultiplanEdit::SetGroup { pr, label } => set_group(snapshot, &pr, label, now_ms),
        MultiplanEdit::RenameGroup { group, label } => rename_group(snapshot, &group, &label),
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
    let current = checked_analysis(store, multiplan_id, expected_revision).await?.snapshot;
    let mut snapshot = current.clone();
    for change in edits {
        apply_edit(store, &mut snapshot, change, now_ms).await?;
    }
    if analyse_multiplan(&snapshot, None)?.graph.blocking_cycle.is_some() {
        return Err(rejected(MultiplanRejection::DependencyCycle));
    }
    refuse_building_changes(store, &current, &snapshot).await?;
    commit(store, snapshot, expected_revision, now_ms)
}

#[derive(PartialEq, Eq)]
struct PlannedPr<'a> {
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
    groups: BTreeMap<&'a str, &'a str>,
    dependencies: BTreeSet<(&'a str, &'a str, MultiplanDependencyKind)>,
    prs: BTreeMap<&'a str, PlannedPr<'a>>,
}

fn plan_content(snapshot: &MultiplanSnapshot) -> PlanContent<'_> {
    PlanContent {
        title: &snapshot.multiplan.title,
        goal: snapshot.multiplan.goal.as_deref(),
        groups: snapshot
            .groups
            .iter()
            .map(|group| (group.id.as_str(), group.label.as_str()))
            .collect(),
        dependencies: snapshot
            .dependencies
            .iter()
            .map(|edge| (edge.from_pr_id.as_str(), edge.to_pr_id.as_str(), edge.kind))
            .collect(),
        prs: snapshot
            .prs
            .iter()
            .map(|pr| {
                let planned = PlannedPr {
                    key: &pr.key,
                    title: &pr.title,
                    source: &pr.source,
                    group: &pr.group_id,
                    steps: &pr.steps,
                    size: pr.size,
                    estimated_minutes: pr.estimated_minutes,
                };
                (pr.id.as_str(), planned)
            })
            .collect(),
    }
}

async fn refuse_building_changes(
    store: &SqlStore,
    current: &MultiplanSnapshot,
    next: &MultiplanSnapshot,
) -> Result<()> {
    let (held, wanted) = (plan_content(current), plan_content(next));
    let ordered: BTreeSet<&str> = held
        .dependencies
        .symmetric_difference(&wanted.dependencies)
        .flat_map(|(from, to, _)| [*from, *to])
        .collect();
    for (id, pr) in &held.prs {
        let changed = ordered.contains(id) || wanted.prs.get(id) != Some(pr);
        if changed && is_building(store, &current.multiplan.id, id).await? {
            let pr_key = pr.key.to_owned();
            return Err(rejected(MultiplanRejection::PullRequestBuilding { pr_key }));
        }
    }
    Ok(())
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

fn before_edit(
    store: &SqlStore,
    current: &MultiplanSnapshot,
    edited_revision: Option<i64>,
) -> Result<MultiplanSnapshot> {
    let id = &current.multiplan.id;
    let unavailable = || rejected(MultiplanRejection::UndoUnavailable);
    let saved = |revision: i64| -> Result<MultiplanSnapshot> {
        store::load_multiplan_at_revision(store, id, revision)?.ok_or_else(unavailable)
    };
    let planned = plan_content(current);
    let revisions = match edited_revision {
        Some(edited) => {
            if plan_content(&saved(edited)?) != planned {
                return Err(unavailable());
            }
            vec![edited.saturating_sub(1)]
        }
        None => multiplan_history(store, id)?,
    };
    for revision in revisions.into_iter().rev() {
        let earlier = saved(revision)?;
        if plan_content(&earlier) != planned {
            return Ok(earlier);
        }
    }
    Err(unavailable())
}

pub async fn undo(
    store: &SqlStore,
    multiplan_id: &str,
    edited_revision: Option<i64>,
    now_ms: i64,
) -> Result<MultiplanAnalysis> {
    let current = current_analysis(store, multiplan_id, None).await?.snapshot;
    let earlier = before_edit(store, &current, edited_revision)?;
    let revision = current.multiplan.revision;
    let next = restored(current.clone(), earlier);
    refuse_building_changes(store, &current, &next).await?;
    commit(store, next, revision, now_ms)
}
