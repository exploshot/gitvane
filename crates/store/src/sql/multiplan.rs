use std::collections::{HashMap, HashSet};
use std::path::Path;

use jiff::tz::TimeZone;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::{Error, MultiplanRejection, Result};
use shared_types::multiplan::{
    MULTIPLAN_GOAL_MAX_CHARS, Multiplan, MultiplanApproval, MultiplanApprovedDecision,
    MultiplanBuildWindow, MultiplanCiStatus, MultiplanDecision, MultiplanDependency,
    MultiplanDependencyKind, MultiplanGroup, MultiplanPr, MultiplanPrSource, MultiplanPrStatus,
    MultiplanQuestion, MultiplanQuestionOption, MultiplanQuestionSource, MultiplanQuestionState,
    MultiplanReadMark, MultiplanRepository, MultiplanRepositoryState, MultiplanSelector,
    MultiplanSelectorMatch, MultiplanSize, MultiplanSnapshot, MultiplanStep, MultiplanVerifyCheck,
    ProviderPrIdentity,
};
use shared_types::repository_unavailable::RepositoryUnavailableReason;

use crate::durable::DURABLE_RECORD_BUDGET_BYTES;
use crate::engine::{
    MULTIPLAN_ENTITY_OWNERS, MULTIPLAN_PR_HEADS, MULTIPLAN_REPOSITORY_PRS, MULTIPLAN_REVISIONS,
    MULTIPLANS, RecordKey, RecordVersion, Snapshot, WriteSet,
};
use crate::sql::error::sql_failure;
use crate::sql::multiplan_flow_executions::is_building;
use crate::sql::repositories::{provider_repository, repository, repository_provider_link};
use crate::sql::types::RecordId;
use crate::sql::worker::{SqlStore, payload_bytes_of};

const GROUP_ENTITY: &str = "multiplan_group";
const PR_ENTITY: &str = "multiplan_pr";
const QUESTION_ENTITY: &str = "multiplan_question";
const DEPENDENCY_ENTITY: &str = "multiplan_dependency";
const ENTITY_ID_TAKEN: &str = "row violates a uniqueness constraint";
const SAVE: &str = "save_multiplan";
const INVALID: &str = "multiplan record is invalid";
const MAX_ID_BYTES: usize = 256;
const MAX_TEXT_BYTES: usize = 65_536;
const MAX_MULTIPLAN_ENTRIES: usize = 4_096;
const MAX_RETAINED_REVISIONS: i64 = 64;
const SHA256_HEX_BYTES: usize = 64;
const MIN_WEEKDAY: i32 = 0;
const MAX_WEEKDAY: i32 = 6;
const CLOCK_FIELD_BYTES: usize = 2;
const HOURS_PER_DAY: u8 = 24;
const MINUTES_PER_HOUR: u8 = 60;
pub const INVALIDATED_APPROVAL_PREFIX: &str = "invalidated:";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct MultiplanRow {
    id: String,
    title: String,
    pub(crate) revision: i64,
    content_hash: String,
    repository_ids_json: String,
    agent_questions_enabled: i32,
    created_at_ms: i64,
    pub(crate) updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct GroupRow {
    id: String,
    multiplan_id: String,
    label: String,
    sort_order: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct PrRow {
    pub(crate) id: String,
    multiplan_id: String,
    key: String,
    pub(crate) provider_account_id: Option<String>,
    repository_remote_id: Option<String>,
    remote_pull_request_id: Option<String>,
    local_branch_ref: Option<String>,
    repository_id: String,
    group_id: String,
    title: String,
    stack_id: Option<String>,
    stack_position: Option<i64>,
    pub(crate) status: String,
    ci: String,
    pub(crate) content_hash: String,
    steps_json: String,
    verify_checks_json: String,
    size: String,
    estimated_minutes: Option<i64>,
    pub(crate) updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct DependencyRow {
    multiplan_id: String,
    from_pr_id: String,
    to_pr_id: String,
    kind: String,
    evidence: Option<String>,
    id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct QuestionRow {
    id: String,
    multiplan_id: String,
    pr_id: Option<String>,
    prompt: String,
    options_json: String,
    recommended_option_id: Option<String>,
    recommendation_note: Option<String>,
    required: i32,
    content_hash: String,
    source: String,
    rule_id: Option<String>,
    state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct DecisionRow {
    question_id: String,
    option_id: String,
    note: Option<String>,
    answered_by: String,
    answered_at_ms: i64,
    question_content_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ApprovalRow {
    pub(crate) pr_id: String,
    pub(crate) approved_content_hash: String,
    approved_by: String,
    approved_at_ms: i64,
    decisions_json: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ReadMarkRow {
    pr_id: String,
    read_content_hash: String,
    read_by: String,
    read_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct BuildWindowRow {
    multiplan_id: String,
    zone: String,
    local_start: String,
    local_end: Option<String>,
    days_json: String,
    enabled: i32,
}

fn invalid() -> Error {
    Error::Validation { reason: INVALID.to_owned() }
}

fn rejected(reason: MultiplanRejection) -> Error {
    Error::Multiplan { reason }
}

fn repository_state(path: Option<&str>) -> MultiplanRepositoryState {
    match path {
        None => MultiplanRepositoryState::NotOpenedLocally,
        Some(path) if !Path::new(path).is_absolute() => MultiplanRepositoryState::Unavailable {
            reason: RepositoryUnavailableReason::InvalidRepository,
        },
        Some(path) => match git_engine::git_directory_unavailable_reason(Path::new(path)) {
            None => MultiplanRepositoryState::Available,
            Some(reason) => MultiplanRepositoryState::Unavailable { reason },
        },
    }
}

fn resolve_repository_names(
    snapshot: &Snapshot,
    repository_id: &RecordId,
) -> Result<(Option<String>, Option<String>)> {
    let git_directory = repository::find(snapshot, repository_id)?
        .map(|record| record.canonical_git_dir.as_str().to_owned());
    let provider_repository_id = match git_directory {
        Some(_) => repository_provider_link::find_by_local_repository(snapshot, repository_id)?
            .map(|link| link.provider_repository_id),
        None => Some(repository_id.clone()),
    };
    let full_path = match provider_repository_id {
        Some(provider_repository_id) => {
            provider_repository::find_history(snapshot, &provider_repository_id)?
                .map(|history| history.repository.full_path)
        }
        None => None,
    };
    Ok((full_path, git_directory))
}

fn multiplan_repository(
    snapshot: &Snapshot,
    repository_id: &str,
) -> Result<(MultiplanRepository, MultiplanRepositoryState)> {
    let (full_path, git_directory) = match RecordId::parse(repository_id) {
        Ok(id) => resolve_repository_names(snapshot, &id)?,
        Err(Error::Validation { .. }) => (None, None),
        Err(error) => return Err(error),
    };
    let repository = match (full_path.as_deref(), git_directory.as_deref()) {
        (Some(full_path), git_directory) => {
            MultiplanRepository::from_full_path(full_path, git_directory)?
        }
        (None, Some(git_directory)) => {
            match MultiplanRepository::from_git_directory(git_directory) {
                Ok(repository) => repository,
                Err(Error::Validation { .. }) => {
                    return Ok((
                        MultiplanRepository::nameless(repository_id, git_directory),
                        MultiplanRepositoryState::Unavailable {
                            reason: RepositoryUnavailableReason::InvalidRepository,
                        },
                    ));
                }
                Err(error) => return Err(error),
            }
        }
        (None, None) => MultiplanRepository::unresolved(repository_id),
    };
    Ok((repository, repository_state(git_directory.as_deref())))
}

fn invalid_dependency() -> Error {
    Error::Multiplan { reason: MultiplanRejection::InvalidDependency }
}

fn encode<T: Serialize>(value: &T) -> Result<String> {
    let encoded = serde_json::to_string(value).map_err(|_| invalid())?;
    if encoded.len() > DURABLE_RECORD_BUDGET_BYTES {
        return Err(invalid());
    }
    Ok(encoded)
}

fn decode<T: DeserializeOwned>(value: &str) -> Result<T> {
    if value.len() > DURABLE_RECORD_BUDGET_BYTES {
        return Err(invalid());
    }
    serde_json::from_str(value).map_err(|_| invalid())
}

fn text_ok(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

fn goal_ok(goal: Option<&str>) -> bool {
    goal.is_none_or(|goal| {
        goal.trim() == goal
            && goal.chars().count() <= MULTIPLAN_GOAL_MAX_CHARS
            && text_ok(goal, MAX_TEXT_BYTES)
    })
}

fn selector_ok(selector: &MultiplanSelector) -> bool {
    let matcher_text = match &selector.matcher {
        MultiplanSelectorMatch::HeadRef { pattern } => pattern,
        MultiplanSelectorMatch::TitleToken { token } => token,
    };
    text_ok(&selector.repository, MAX_ID_BYTES) && text_ok(matcher_text, MAX_ID_BYTES)
}

fn id_ok(value: &str) -> bool {
    text_ok(value, MAX_ID_BYTES)
}

fn optional_text_ok(value: Option<&str>) -> bool {
    value.is_none_or(|text| {
        text.len() <= MAX_TEXT_BYTES
            && !text
                .chars()
                .any(|character| character.is_control() && character != '\n' && character != '\r')
            && text.as_bytes().iter().enumerate().all(|(index, byte)| {
                *byte != b'\r' || text.as_bytes().get(index + 1) == Some(&b'\n')
            })
    })
}

fn blocking_dependencies_acyclic(snapshot: &MultiplanSnapshot) -> Result<()> {
    let mut predecessors: HashMap<&str, usize> =
        snapshot.prs.iter().map(|pr| (pr.id.as_str(), 0)).collect();
    let mut dependents: HashMap<&str, Vec<&str>> = HashMap::new();
    for dependency in &snapshot.dependencies {
        if dependency.kind == MultiplanDependencyKind::Relates {
            continue;
        }
        let count =
            predecessors.get_mut(dependency.to_pr_id.as_str()).ok_or_else(invalid_dependency)?;
        *count += 1;
        dependents
            .entry(dependency.from_pr_id.as_str())
            .or_default()
            .push(dependency.to_pr_id.as_str());
    }
    let mut ready: Vec<&str> =
        predecessors.iter().filter_map(|(id, count)| (*count == 0).then_some(*id)).collect();
    let mut visited = 0;
    while let Some(id) = ready.pop() {
        visited += 1;
        if let Some(children) = dependents.get(id) {
            for child in children {
                let count = predecessors.get_mut(child).ok_or_else(invalid_dependency)?;
                *count = count.checked_sub(1).ok_or_else(invalid_dependency)?;
                if *count == 0 {
                    ready.push(child);
                }
            }
        }
    }
    if visited != snapshot.prs.len() {
        return Err(Error::Multiplan { reason: MultiplanRejection::DependencyCycle });
    }
    Ok(())
}

fn hash_ok(value: &str) -> bool {
    value.len() == SHA256_HEX_BYTES
        && value.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

fn canonical_hash<T: Serialize>(value: &T) -> Result<String> {
    let bytes = serde_json::to_vec(value).map_err(|_| invalid())?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

pub fn question_content_hash(question: &MultiplanQuestion) -> Result<String> {
    canonical_hash(&(
        &question.prompt,
        &question.options,
        &question.recommended_option_id,
        &question.recommendation_note,
        question.required,
        question.source,
        &question.rule_id,
    ))
}

pub fn pr_content_hash(snapshot: &MultiplanSnapshot, pr_id: &str) -> Result<String> {
    let pr = snapshot.prs.iter().find(|pr| pr.id == pr_id).ok_or_else(invalid)?;
    let steps: Vec<_> = pr.steps.iter().map(|step| (&step.id, &step.label)).collect();
    let checks: Vec<_> = pr
        .verify_checks
        .iter()
        .map(|check| (&check.id, &check.label, check.where_to_run))
        .collect();
    let mut questions: Vec<_> = snapshot
        .questions
        .iter()
        .filter(|question| {
            question.pr_id.as_deref() == Some(pr.id.as_str())
                && matches!(
                    question.state,
                    MultiplanQuestionState::Open | MultiplanQuestionState::Answered
                )
        })
        .map(|question| (&question.id, &question.content_hash))
        .collect();
    questions.sort();
    let mut decisions: Vec<_> = snapshot
        .decisions
        .iter()
        .filter(|decision| {
            questions.iter().any(|(id, _)| id.as_str() == decision.question_id.as_str())
        })
        .map(|decision| {
            (
                &decision.question_id,
                &decision.option_id,
                &decision.note,
                &decision.question_content_hash,
            )
        })
        .collect();
    decisions.sort();
    let mut dependencies: Vec<_> = snapshot
        .dependencies
        .iter()
        .filter(|dependency| dependency.from_pr_id == pr.id || dependency.to_pr_id == pr.id)
        .collect();
    dependencies.sort_by(|left, right| {
        (
            &left.from_pr_id,
            &left.to_pr_id,
            dependency_text(left.kind),
            left.evidence.is_none(),
            &left.evidence,
            &left.id,
        )
            .cmp(&(
                &right.from_pr_id,
                &right.to_pr_id,
                dependency_text(right.kind),
                right.evidence.is_none(),
                &right.evidence,
                &right.id,
            ))
    });
    dependencies.dedup_by(|left, right| {
        left.from_pr_id == right.from_pr_id
            && left.to_pr_id == right.to_pr_id
            && left.kind == right.kind
    });
    let dependencies: Vec<_> = dependencies
        .iter()
        .map(|dependency| {
            (
                &dependency.from_pr_id,
                &dependency.to_pr_id,
                dependency_text(dependency.kind),
                &dependency.evidence,
            )
        })
        .collect();
    canonical_hash(&(
        &pr.id,
        &pr.title,
        &pr.source,
        &pr.repository_id,
        &pr.stack_id,
        pr.stack_position,
        steps,
        checks,
        questions,
        decisions,
        dependencies,
        pr.size,
        pr.estimated_minutes,
    ))
}

fn multiplan_hash(snapshot: &MultiplanSnapshot) -> Result<String> {
    let mut repositories = snapshot.multiplan.repository_ids.clone();
    repositories.sort();
    let mut groups: Vec<_> =
        snapshot.groups.iter().map(|group| (&group.id, &group.label, group.order)).collect();
    groups.sort();
    let mut prs: Vec<_> = snapshot.prs.iter().map(|pr| (&pr.id, &pr.content_hash)).collect();
    prs.sort();
    let mut questions: Vec<_> = snapshot
        .questions
        .iter()
        .filter(|question| {
            question.pr_id.is_none()
                && matches!(
                    question.state,
                    MultiplanQuestionState::Open | MultiplanQuestionState::Answered
                )
        })
        .map(|question| (&question.id, &question.content_hash))
        .collect();
    questions.sort();
    canonical_hash(&(
        &snapshot.multiplan.id,
        &snapshot.multiplan.title,
        repositories,
        groups,
        prs,
        questions,
        &snapshot.build_window,
    ))
}

pub fn refresh_multiplan_content_hashes(snapshot: &mut MultiplanSnapshot) -> Result<()> {
    for question in &mut snapshot.questions {
        question.content_hash = question_content_hash(question)?;
    }
    let hashes = snapshot
        .prs
        .iter()
        .map(|pr| pr_content_hash(snapshot, &pr.id))
        .collect::<Result<Vec<_>>>()?;
    for (pr, hash) in snapshot.prs.iter_mut().zip(hashes) {
        pr.content_hash = hash;
    }
    snapshot.multiplan.content_hash = multiplan_hash(snapshot)?;
    Ok(())
}

fn validate_content_hashes(snapshot: &MultiplanSnapshot) -> Result<()> {
    for question in &snapshot.questions {
        if question.content_hash != question_content_hash(question)? {
            return Err(invalid());
        }
    }
    for pr in &snapshot.prs {
        if pr.content_hash != pr_content_hash(snapshot, &pr.id)? {
            return Err(invalid());
        }
    }
    if snapshot.multiplan.content_hash != multiplan_hash(snapshot)? {
        return Err(invalid());
    }
    Ok(())
}

fn local_clock_ok(value: &str) -> bool {
    let Some((hours, minutes)) = value.split_once(':') else {
        return false;
    };
    hours.len() == CLOCK_FIELD_BYTES
        && minutes.len() == CLOCK_FIELD_BYTES
        && hours.bytes().all(|byte| byte.is_ascii_digit())
        && minutes.bytes().all(|byte| byte.is_ascii_digit())
        && hours.parse::<u8>().is_ok_and(|hour| hour < HOURS_PER_DAY)
        && minutes.parse::<u8>().is_ok_and(|minute| minute < MINUTES_PER_HOUR)
}

pub(crate) fn status_text(value: MultiplanPrStatus) -> &'static str {
    match value {
        MultiplanPrStatus::NotStarted => "not-started",
        MultiplanPrStatus::WaitsYou => "waits-you",
        MultiplanPrStatus::NeedsFix => "needs-fix",
        MultiplanPrStatus::ReadyMerge => "ready-merge",
        MultiplanPrStatus::InProgress => "in-progress",
        MultiplanPrStatus::Merged => "merged",
        MultiplanPrStatus::Closed => "closed",
    }
}

pub(crate) fn status_from(value: &str) -> Result<MultiplanPrStatus> {
    match value {
        "not-started" => Ok(MultiplanPrStatus::NotStarted),
        "waits-you" => Ok(MultiplanPrStatus::WaitsYou),
        "needs-fix" => Ok(MultiplanPrStatus::NeedsFix),
        "ready-merge" => Ok(MultiplanPrStatus::ReadyMerge),
        "in-progress" => Ok(MultiplanPrStatus::InProgress),
        "merged" => Ok(MultiplanPrStatus::Merged),
        "closed" => Ok(MultiplanPrStatus::Closed),
        _ => Err(invalid()),
    }
}

fn ci_text(value: MultiplanCiStatus) -> &'static str {
    match value {
        MultiplanCiStatus::Green => "green",
        MultiplanCiStatus::Red => "red",
        MultiplanCiStatus::Running => "running",
        MultiplanCiStatus::Flaky => "flaky",
        MultiplanCiStatus::Unknown => "unknown",
    }
}

fn ci_from(value: &str) -> Result<MultiplanCiStatus> {
    match value {
        "green" => Ok(MultiplanCiStatus::Green),
        "red" => Ok(MultiplanCiStatus::Red),
        "running" => Ok(MultiplanCiStatus::Running),
        "flaky" => Ok(MultiplanCiStatus::Flaky),
        "unknown" => Ok(MultiplanCiStatus::Unknown),
        _ => Err(invalid()),
    }
}

fn size_text(value: MultiplanSize) -> &'static str {
    match value {
        MultiplanSize::S => "S",
        MultiplanSize::M => "M",
        MultiplanSize::L => "L",
    }
}

fn size_from(value: &str) -> Result<MultiplanSize> {
    match value {
        "S" => Ok(MultiplanSize::S),
        "M" => Ok(MultiplanSize::M),
        "L" => Ok(MultiplanSize::L),
        _ => Err(invalid()),
    }
}

fn dependency_text(value: MultiplanDependencyKind) -> &'static str {
    match value {
        MultiplanDependencyKind::Stack => "stack",
        MultiplanDependencyKind::Production => "production",
        MultiplanDependencyKind::MergeFirst => "merge-first",
        MultiplanDependencyKind::Relates => "relates",
    }
}

fn dependency_from(value: &str) -> Result<MultiplanDependencyKind> {
    match value {
        "stack" => Ok(MultiplanDependencyKind::Stack),
        "production" => Ok(MultiplanDependencyKind::Production),
        "merge-first" => Ok(MultiplanDependencyKind::MergeFirst),
        "relates" => Ok(MultiplanDependencyKind::Relates),
        _ => Err(invalid()),
    }
}

fn question_source_text(value: MultiplanQuestionSource) -> &'static str {
    match value {
        MultiplanQuestionSource::Rule => "rule",
        MultiplanQuestionSource::Manual => "manual",
        MultiplanQuestionSource::Agent => "agent",
    }
}

fn question_source_from(value: &str) -> Result<MultiplanQuestionSource> {
    match value {
        "rule" => Ok(MultiplanQuestionSource::Rule),
        "manual" => Ok(MultiplanQuestionSource::Manual),
        "agent" => Ok(MultiplanQuestionSource::Agent),
        _ => Err(invalid()),
    }
}

fn question_state_text(value: MultiplanQuestionState) -> &'static str {
    match value {
        MultiplanQuestionState::Open => "open",
        MultiplanQuestionState::Suggested => "suggested",
        MultiplanQuestionState::Answered => "answered",
        MultiplanQuestionState::Withdrawn => "withdrawn",
    }
}

fn question_state_from(value: &str) -> Result<MultiplanQuestionState> {
    match value {
        "open" => Ok(MultiplanQuestionState::Open),
        "suggested" => Ok(MultiplanQuestionState::Suggested),
        "answered" => Ok(MultiplanQuestionState::Answered),
        "withdrawn" => Ok(MultiplanQuestionState::Withdrawn),
        _ => Err(invalid()),
    }
}

pub fn validate_multiplan_build_window(window: &MultiplanBuildWindow) -> Result<()> {
    if !id_ok(&window.zone)
        || TimeZone::get(&window.zone).is_err()
        || !local_clock_ok(&window.local_start)
        || window.local_end.as_ref().is_some_and(|end| !local_clock_ok(end))
        || window.days.iter().any(|day| !(MIN_WEEKDAY..=MAX_WEEKDAY).contains(day))
        || window.days.iter().copied().collect::<HashSet<_>>().len() != window.days.len()
    {
        return Err(invalid());
    }
    Ok(())
}

fn validate_snapshot(snapshot: &MultiplanSnapshot) -> Result<()> {
    let multiplan = &snapshot.multiplan;
    if !id_ok(&multiplan.id)
        || !text_ok(&multiplan.title, MAX_TEXT_BYTES)
        || !goal_ok(multiplan.goal.as_deref())
        || !hash_ok(&multiplan.content_hash)
        || multiplan.revision < 0
        || multiplan.created_at_ms < 0
        || multiplan.updated_at_ms < multiplan.created_at_ms
        || multiplan.repository_ids.len() > MAX_MULTIPLAN_ENTRIES
        || snapshot.groups.len() > MAX_MULTIPLAN_ENTRIES
        || snapshot.prs.len() > MAX_MULTIPLAN_ENTRIES
        || snapshot.dependencies.len() > MAX_MULTIPLAN_ENTRIES
        || snapshot.questions.len() > MAX_MULTIPLAN_ENTRIES
        || snapshot.decisions.len() > MAX_MULTIPLAN_ENTRIES
        || snapshot.approvals.len() > MAX_MULTIPLAN_ENTRIES
        || snapshot.read_marks.len() > MAX_MULTIPLAN_ENTRIES
    {
        return Err(invalid());
    }
    let mut repository_ids = HashSet::new();
    for id in &multiplan.repository_ids {
        if !id_ok(id) || !repository_ids.insert(id.as_str()) {
            return Err(invalid());
        }
    }
    let mut group_ids = HashSet::new();
    for group in &snapshot.groups {
        if group.multiplan_id != multiplan.id
            || !id_ok(&group.id)
            || !group_ids.insert(group.id.as_str())
            || !text_ok(&group.label, MAX_TEXT_BYTES)
            || group.order < 0
        {
            return Err(invalid());
        }
    }
    let mut pr_ids = HashMap::new();
    let mut provider_sources = HashSet::new();
    let mut local_sources = HashSet::new();
    for pr in &snapshot.prs {
        if pr.multiplan_id != multiplan.id
            || !id_ok(&pr.id)
            || pr_ids.insert(pr.id.as_str(), pr).is_some()
            || !group_ids.contains(pr.group_id.as_str())
            || !id_ok(&pr.repository_id)
            || !repository_ids.contains(pr.repository_id.as_str())
            || !text_ok(&pr.key, MAX_ID_BYTES)
            || !text_ok(&pr.title, MAX_TEXT_BYTES)
            || pr.stack_id.as_deref().is_some_and(|id| !id_ok(id))
            || !hash_ok(&pr.content_hash)
            || pr.updated_at_ms < 0
            || pr.stack_position.is_some_and(|position| position < 0)
            || pr.estimated_minutes.is_some_and(|minutes| minutes < 0)
            || pr.steps.len() > MAX_MULTIPLAN_ENTRIES
            || pr.verify_checks.len() > MAX_MULTIPLAN_ENTRIES
        {
            return Err(invalid());
        }
        match &pr.source {
            MultiplanPrSource::Provider { identity } => {
                if !id_ok(&identity.provider_account_id)
                    || !id_ok(&identity.repository_remote_id)
                    || !id_ok(&identity.remote_pull_request_id)
                    || !provider_sources.insert((
                        identity.provider_account_id.as_str(),
                        identity.repository_remote_id.as_str(),
                        identity.remote_pull_request_id.as_str(),
                    ))
                {
                    return Err(invalid());
                }
            }
            MultiplanPrSource::Local { branch_ref } => {
                if !id_ok(branch_ref)
                    || !local_sources.insert((pr.repository_id.as_str(), branch_ref.as_str()))
                {
                    return Err(invalid());
                }
            }
        }
        let mut step_ids = HashSet::new();
        for step in &pr.steps {
            if !id_ok(&step.id)
                || !step_ids.insert(step.id.as_str())
                || !text_ok(&step.label, MAX_TEXT_BYTES)
                || !optional_text_ok(step.evidence.as_deref())
                || !step.selector.as_ref().is_none_or(selector_ok)
            {
                return Err(invalid());
            }
        }
        let mut check_ids = HashSet::new();
        for check in &pr.verify_checks {
            if !id_ok(&check.id)
                || !check_ids.insert(check.id.as_str())
                || !text_ok(&check.label, MAX_TEXT_BYTES)
                || !optional_text_ok(check.evidence.as_deref())
                || check.observed_at_ms.is_some_and(|timestamp| timestamp < 0)
            {
                return Err(invalid());
            }
        }
    }
    let mut dependency_ids = HashMap::new();
    for dependency in &snapshot.dependencies {
        if !id_ok(&dependency.id) || !optional_text_ok(dependency.evidence.as_deref()) {
            return Err(invalid());
        }
        if dependency.multiplan_id != multiplan.id
            || !pr_ids.contains_key(dependency.from_pr_id.as_str())
            || !pr_ids.contains_key(dependency.to_pr_id.as_str())
            || dependency.from_pr_id == dependency.to_pr_id
        {
            return Err(invalid_dependency());
        }
        let identity =
            (dependency.from_pr_id.as_str(), dependency.to_pr_id.as_str(), dependency.kind);
        if dependency_ids
            .insert(dependency.id.as_str(), identity)
            .is_some_and(|prior| prior != identity)
        {
            return Err(rejected(MultiplanRejection::DuplicateDependencyId {
                edge_id: dependency.id.clone(),
            }));
        }
        if dependency.kind == MultiplanDependencyKind::Stack {
            let from = pr_ids[dependency.from_pr_id.as_str()];
            let to = pr_ids[dependency.to_pr_id.as_str()];
            if from.repository_id != to.repository_id {
                return Err(rejected(MultiplanRejection::CrossRepositoryStack));
            }
            if from.stack_id.is_none()
                || from.stack_id != to.stack_id
                || !matches!((from.stack_position, to.stack_position), (Some(a), Some(b)) if a < b)
            {
                return Err(invalid_dependency());
            }
        }
    }
    blocking_dependencies_acyclic(snapshot)?;
    let mut question_ids = HashSet::new();
    for question in &snapshot.questions {
        if question.multiplan_id != multiplan.id
            || !id_ok(&question.id)
            || !question_ids.insert(question.id.as_str())
            || question.pr_id.as_ref().is_some_and(|id| !pr_ids.contains_key(id.as_str()))
            || !text_ok(&question.prompt, MAX_TEXT_BYTES)
            || !hash_ok(&question.content_hash)
            || question.options.len() > MAX_MULTIPLAN_ENTRIES
            || match question.source {
                MultiplanQuestionSource::Rule => {
                    !question.rule_id.as_ref().is_some_and(|id| id_ok(id))
                }
                MultiplanQuestionSource::Manual | MultiplanQuestionSource::Agent => {
                    question.rule_id.is_some()
                }
            }
            || (question.state == MultiplanQuestionState::Suggested
                && question.source != MultiplanQuestionSource::Agent)
            || question.options.is_empty()
            || (question.source == MultiplanQuestionSource::Agent
                && question.state == MultiplanQuestionState::Suggested
                && !multiplan.agent_questions_enabled)
            || !optional_text_ok(question.recommendation_note.as_deref())
            || (question.recommendation_note.is_some() && question.recommended_option_id.is_none())
        {
            return Err(invalid());
        }
        let mut option_ids = HashSet::new();
        let mut option_labels = HashSet::new();
        for option in &question.options {
            if !id_ok(&option.id)
                || !option_ids.insert(option.id.as_str())
                || !option_labels.insert(option.label.as_str())
                || !text_ok(&option.label, MAX_TEXT_BYTES)
            {
                return Err(invalid());
            }
        }
        if question
            .recommended_option_id
            .as_ref()
            .is_some_and(|id| !option_ids.contains(id.as_str()))
        {
            return Err(invalid());
        }
    }
    let mut decision_ids = HashSet::new();
    for decision in &snapshot.decisions {
        let question =
            snapshot.questions.iter().find(|question| question.id == decision.question_id);
        let Some(question) = question else {
            return Err(invalid());
        };
        if !decision_ids.insert(decision.question_id.as_str())
            || !question.options.iter().any(|option| option.id == decision.option_id)
            || !id_ok(&decision.answered_by)
            || !hash_ok(&decision.question_content_hash)
            || decision.answered_at_ms < 0
            || !optional_text_ok(decision.note.as_deref())
            || question.state != MultiplanQuestionState::Answered
            || decision.question_content_hash != question.content_hash
        {
            return Err(invalid());
        }
    }
    if snapshot.questions.iter().any(|question| {
        question.state == MultiplanQuestionState::Answered
            && !decision_ids.contains(question.id.as_str())
    }) {
        return Err(invalid());
    }
    let mut approval_ids = HashSet::new();
    for approval in &snapshot.approvals {
        let pr = snapshot.prs.iter().find(|pr| pr.id == approval.pr_id).ok_or_else(invalid)?;
        let current = approval.approved_content_hash == pr.content_hash;
        if !approval_ids.insert(approval.pr_id.as_str())
            || !id_ok(&approval.approved_by)
            || !(hash_ok(&approval.approved_content_hash)
                || approval
                    .approved_content_hash
                    .strip_prefix(INVALIDATED_APPROVAL_PREFIX)
                    .is_some_and(hash_ok))
            || approval.approved_at_ms < 0
            || approval.decisions.len() > MAX_MULTIPLAN_ENTRIES
        {
            return Err(invalid());
        }
        let mut approval_question_ids = HashSet::new();
        for binding in &approval.decisions {
            if !id_ok(&binding.question_id)
                || !id_ok(&binding.option_id)
                || !hash_ok(&binding.question_content_hash)
                || !approval_question_ids.insert(binding.question_id.as_str())
                || (current && !decision_ids.contains(binding.question_id.as_str()))
                || !optional_text_ok(binding.note.as_deref())
                || !snapshot.questions.iter().any(|question| {
                    question.id == binding.question_id
                        && question.pr_id.as_deref() == Some(approval.pr_id.as_str())
                })
            {
                return Err(invalid());
            }
        }
    }
    let mut mark_ids = HashSet::new();
    for mark in &snapshot.read_marks {
        if !pr_ids.contains_key(mark.pr_id.as_str())
            || !mark_ids.insert((mark.pr_id.as_str(), mark.read_by.as_str()))
            || !id_ok(&mark.read_by)
            || !hash_ok(&mark.read_content_hash)
            || mark.read_at_ms < 0
        {
            return Err(invalid());
        }
    }
    if let Some(window) = &snapshot.build_window {
        if window.multiplan_id != multiplan.id || window.days.is_empty() {
            return Err(invalid());
        }
        validate_multiplan_build_window(window)?;
    }
    validate_content_hashes(snapshot)?;
    Ok(())
}

impl TryFrom<Multiplan> for MultiplanRow {
    type Error = Error;

    fn try_from(value: Multiplan) -> Result<Self> {
        Ok(Self {
            id: value.id,
            title: value.title,
            revision: value.revision,
            content_hash: value.content_hash,
            repository_ids_json: encode(&value.repository_ids)?,
            agent_questions_enabled: i32::from(value.agent_questions_enabled),
            created_at_ms: value.created_at_ms,
            updated_at_ms: value.updated_at_ms,
        })
    }
}

impl MultiplanRow {
    fn into_multiplan(self, goal: Option<String>) -> Result<Multiplan> {
        let agent_questions_enabled = match self.agent_questions_enabled {
            0 => false,
            1 => true,
            _ => return Err(invalid()),
        };
        Ok(Multiplan {
            id: self.id,
            title: self.title,
            revision: self.revision,
            content_hash: self.content_hash,
            goal,
            repository_ids: decode(&self.repository_ids_json)?,
            agent_questions_enabled,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
        })
    }
}

impl From<MultiplanGroup> for GroupRow {
    fn from(value: MultiplanGroup) -> Self {
        Self {
            id: value.id,
            multiplan_id: value.multiplan_id,
            label: value.label,
            sort_order: value.order,
        }
    }
}

impl From<GroupRow> for MultiplanGroup {
    fn from(value: GroupRow) -> Self {
        Self {
            id: value.id,
            multiplan_id: value.multiplan_id,
            label: value.label,
            order: value.sort_order,
        }
    }
}

impl PrRow {
    fn from_pr(value: MultiplanPr) -> Result<Self> {
        let (provider_account_id, repository_remote_id, remote_pull_request_id, local_branch_ref) =
            match value.source {
                MultiplanPrSource::Provider { identity } => (
                    Some(identity.provider_account_id),
                    Some(identity.repository_remote_id),
                    Some(identity.remote_pull_request_id),
                    None,
                ),
                MultiplanPrSource::Local { branch_ref } => (None, None, None, Some(branch_ref)),
            };
        Ok(Self {
            id: value.id,
            multiplan_id: value.multiplan_id,
            key: value.key,
            provider_account_id,
            repository_remote_id,
            remote_pull_request_id,
            local_branch_ref,
            repository_id: value.repository_id,
            group_id: value.group_id,
            title: value.title,
            stack_id: value.stack_id,
            stack_position: value.stack_position,
            status: status_text(value.status).to_owned(),
            ci: ci_text(value.ci).to_owned(),
            content_hash: value.content_hash,
            steps_json: encode(&value.steps)?,
            verify_checks_json: encode(&value.verify_checks)?,
            size: size_text(value.size).to_owned(),
            estimated_minutes: value.estimated_minutes,
            updated_at_ms: value.updated_at_ms,
        })
    }

    fn into_pr(
        self,
        repository: MultiplanRepository,
        repository_state: MultiplanRepositoryState,
    ) -> Result<MultiplanPr> {
        let source = match (
            self.provider_account_id,
            self.repository_remote_id,
            self.remote_pull_request_id,
            self.local_branch_ref,
        ) {
            (
                Some(provider_account_id),
                Some(repository_remote_id),
                Some(remote_pull_request_id),
                None,
            ) => MultiplanPrSource::Provider {
                identity: ProviderPrIdentity {
                    provider_account_id,
                    repository_remote_id,
                    remote_pull_request_id,
                },
            },
            (None, None, None, Some(branch_ref)) => MultiplanPrSource::Local { branch_ref },
            _ => return Err(invalid()),
        };
        Ok(MultiplanPr {
            id: self.id,
            multiplan_id: self.multiplan_id,
            key: self.key,
            source,
            repository_id: self.repository_id,
            repository,
            repository_state,
            group_id: self.group_id,
            title: self.title,
            stack_id: self.stack_id,
            stack_position: self.stack_position,
            status: status_from(&self.status)?,
            ci: ci_from(&self.ci)?,
            live_state: None,
            content_hash: self.content_hash,
            steps: decode::<Vec<MultiplanStep>>(&self.steps_json)?,
            verify_checks: decode::<Vec<MultiplanVerifyCheck>>(&self.verify_checks_json)?,
            size: size_from(&self.size)?,
            estimated_minutes: self.estimated_minutes,
            updated_at_ms: self.updated_at_ms,
        })
    }
}

impl From<MultiplanDependency> for DependencyRow {
    fn from(value: MultiplanDependency) -> Self {
        Self {
            multiplan_id: value.multiplan_id,
            from_pr_id: value.from_pr_id,
            to_pr_id: value.to_pr_id,
            kind: dependency_text(value.kind).to_owned(),
            evidence: value.evidence,
            id: value.id,
        }
    }
}

impl TryFrom<DependencyRow> for MultiplanDependency {
    type Error = Error;

    fn try_from(value: DependencyRow) -> Result<Self> {
        Ok(Self {
            id: value.id,
            multiplan_id: value.multiplan_id,
            from_pr_id: value.from_pr_id,
            to_pr_id: value.to_pr_id,
            kind: dependency_from(&value.kind)?,
            evidence: value.evidence,
        })
    }
}

impl QuestionRow {
    fn from_question(value: MultiplanQuestion) -> Result<Self> {
        Ok(Self {
            id: value.id,
            multiplan_id: value.multiplan_id,
            pr_id: value.pr_id,
            prompt: value.prompt,
            options_json: encode(&value.options)?,
            recommended_option_id: value.recommended_option_id,
            recommendation_note: value.recommendation_note,
            required: i32::from(value.required),
            content_hash: value.content_hash,
            source: question_source_text(value.source).to_owned(),
            rule_id: value.rule_id,
            state: question_state_text(value.state).to_owned(),
        })
    }

    fn into_question(self) -> Result<MultiplanQuestion> {
        let required = match self.required {
            0 => false,
            1 => true,
            _ => return Err(invalid()),
        };
        Ok(MultiplanQuestion {
            id: self.id,
            multiplan_id: self.multiplan_id,
            pr_id: self.pr_id,
            prompt: self.prompt,
            options: decode::<Vec<MultiplanQuestionOption>>(&self.options_json)?,
            recommended_option_id: self.recommended_option_id,
            recommendation_note: self.recommendation_note,
            required,
            content_hash: self.content_hash,
            source: question_source_from(&self.source)?,
            rule_id: self.rule_id,
            state: question_state_from(&self.state)?,
        })
    }
}

impl From<MultiplanDecision> for DecisionRow {
    fn from(value: MultiplanDecision) -> Self {
        Self {
            question_id: value.question_id,
            option_id: value.option_id,
            note: value.note,
            answered_by: value.answered_by,
            answered_at_ms: value.answered_at_ms,
            question_content_hash: value.question_content_hash,
        }
    }
}

impl From<DecisionRow> for MultiplanDecision {
    fn from(value: DecisionRow) -> Self {
        Self {
            question_id: value.question_id,
            option_id: value.option_id,
            note: value.note,
            answered_by: value.answered_by,
            answered_at_ms: value.answered_at_ms,
            question_content_hash: value.question_content_hash,
        }
    }
}

impl ApprovalRow {
    fn from_approval(value: MultiplanApproval) -> Result<Self> {
        Ok(Self {
            pr_id: value.pr_id,
            approved_content_hash: value.approved_content_hash,
            approved_by: value.approved_by,
            approved_at_ms: value.approved_at_ms,
            decisions_json: encode(&value.decisions)?,
        })
    }

    fn into_approval(self) -> Result<MultiplanApproval> {
        Ok(MultiplanApproval {
            pr_id: self.pr_id,
            approved_content_hash: self.approved_content_hash,
            approved_by: self.approved_by,
            approved_at_ms: self.approved_at_ms,
            decisions: decode::<Vec<MultiplanApprovedDecision>>(&self.decisions_json)?,
        })
    }
}

impl From<MultiplanReadMark> for ReadMarkRow {
    fn from(value: MultiplanReadMark) -> Self {
        Self {
            pr_id: value.pr_id,
            read_content_hash: value.read_content_hash,
            read_by: value.read_by,
            read_at_ms: value.read_at_ms,
        }
    }
}

impl From<ReadMarkRow> for MultiplanReadMark {
    fn from(value: ReadMarkRow) -> Self {
        Self {
            pr_id: value.pr_id,
            read_content_hash: value.read_content_hash,
            read_by: value.read_by,
            read_at_ms: value.read_at_ms,
        }
    }
}

impl BuildWindowRow {
    fn from_window(value: MultiplanBuildWindow) -> Result<Self> {
        Ok(Self {
            multiplan_id: value.multiplan_id,
            zone: value.zone,
            local_start: value.local_start,
            local_end: value.local_end,
            days_json: encode(&value.days)?,
            enabled: i32::from(value.enabled),
        })
    }

    fn into_window(self) -> Result<MultiplanBuildWindow> {
        let enabled = match self.enabled {
            0 => false,
            1 => true,
            _ => return Err(invalid()),
        };
        Ok(MultiplanBuildWindow {
            multiplan_id: self.multiplan_id,
            zone: self.zone,
            local_start: self.local_start,
            local_end: self.local_end,
            days: decode::<Vec<i32>>(&self.days_json)?,
            enabled,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredMultiplan {
    pub(crate) multiplan: MultiplanRow,
    groups: Vec<GroupRow>,
    pub(crate) prs: Vec<PrRow>,
    dependencies: Vec<DependencyRow>,
    questions: Vec<QuestionRow>,
    decisions: Vec<DecisionRow>,
    pub(crate) approvals: Vec<ApprovalRow>,
    read_marks: Vec<ReadMarkRow>,
    build_window: Option<BuildWindowRow>,
    pub(crate) goal: Option<String>,
}

pub(crate) struct LoadedMultiplan {
    pub(crate) stored: StoredMultiplan,
    pub(crate) version: RecordVersion,
}

fn multiplan_key(id: &str) -> RecordKey {
    RecordKey::new().text(id)
}

fn revision_key(id: &str, revision: i64) -> RecordKey {
    multiplan_key(id).i64(revision)
}

fn stage_revision_history(
    writes: &mut WriteSet,
    previous: Option<&LoadedMultiplan>,
    stored: &StoredMultiplan,
) -> Result<()> {
    let id = &stored.multiplan.id;
    let revision = stored.multiplan.revision;
    writes.put(&MULTIPLAN_REVISIONS, &revision_key(id, revision), stored)?;
    if let Some(previous) = previous {
        let first_evicted =
            previous.stored.multiplan.revision.saturating_sub(MAX_RETAINED_REVISIONS) + 1;
        for evicted in first_evicted..=revision.saturating_sub(MAX_RETAINED_REVISIONS) {
            writes.delete(&MULTIPLAN_REVISIONS, &revision_key(id, evicted))?;
        }
    }
    Ok(())
}

fn repository_pr_key(repository_id: &str, multiplan_id: &str, pr_id: &str) -> RecordKey {
    RecordKey::new().text(repository_id).text(multiplan_id).text(pr_id)
}

pub(crate) fn load_stored(snapshot: &Snapshot, id: &str) -> Result<Option<LoadedMultiplan>> {
    Ok(snapshot
        .get(&MULTIPLANS, &multiplan_key(id))?
        .map(|record| LoadedMultiplan { stored: record.value, version: record.version }))
}

fn repository_pr_keys(stored: &StoredMultiplan) -> HashSet<(String, String, String)> {
    stored
        .prs
        .iter()
        .map(|pr| (pr.repository_id.clone(), stored.multiplan.id.clone(), pr.id.clone()))
        .collect()
}

fn entity_owner_key(entity: &str, id: &str) -> RecordKey {
    RecordKey::new().text(entity).text(id)
}

fn entity_ids(stored: &StoredMultiplan) -> HashSet<(&'static str, String)> {
    let groups = stored.groups.iter().map(|row| (GROUP_ENTITY, row.id.clone()));
    let prs = stored.prs.iter().map(|row| (PR_ENTITY, row.id.clone()));
    let questions = stored.questions.iter().map(|row| (QUESTION_ENTITY, row.id.clone()));
    let dependencies = stored.dependencies.iter().map(|row| (DEPENDENCY_ENTITY, row.id.clone()));
    groups.chain(prs).chain(questions).chain(dependencies).collect()
}

fn stage_entity_owners(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    previous: Option<&LoadedMultiplan>,
    stored: &StoredMultiplan,
) -> Result<()> {
    let before = previous.map(|loaded| entity_ids(&loaded.stored)).unwrap_or_default();
    let after = entity_ids(stored);
    for (entity, id) in before.difference(&after) {
        writes.delete(&MULTIPLAN_ENTITY_OWNERS, &entity_owner_key(entity, id))?;
    }
    for (entity, id) in after.difference(&before) {
        let key = entity_owner_key(entity, id);
        if snapshot.get(&MULTIPLAN_ENTITY_OWNERS, &key)?.is_some() {
            return Err(sql_failure(SAVE, entity, format!("{ENTITY_ID_TAKEN}: {entity}.id")));
        }
        writes.put_if(
            &MULTIPLAN_ENTITY_OWNERS,
            &key,
            RecordVersion::ABSENT,
            &stored.multiplan.id,
        )?;
    }
    Ok(())
}

pub(crate) fn stage_multiplan(
    writes: &mut WriteSet,
    previous: Option<&LoadedMultiplan>,
    stored: &StoredMultiplan,
) -> Result<()> {
    let key = multiplan_key(&stored.multiplan.id);
    let expected = previous.map_or(RecordVersion::ABSENT, |loaded| loaded.version);
    writes.put_if(&MULTIPLANS, &key, expected, stored)?;
    stage_revision_history(writes, previous, stored)?;
    let before = previous.map(|loaded| repository_pr_keys(&loaded.stored)).unwrap_or_default();
    let after = repository_pr_keys(stored);
    for (repository_id, multiplan_id, pr_id) in before.difference(&after) {
        writes.delete(
            &MULTIPLAN_REPOSITORY_PRS,
            &repository_pr_key(repository_id, multiplan_id, pr_id),
        )?;
    }
    for (repository_id, multiplan_id, pr_id) in after.difference(&before) {
        writes.put(
            &MULTIPLAN_REPOSITORY_PRS,
            &repository_pr_key(repository_id, multiplan_id, pr_id),
            &(multiplan_id.clone(), pr_id.clone()),
        )?;
    }
    Ok(())
}

fn stored_from(snapshot: MultiplanSnapshot) -> Result<StoredMultiplan> {
    let mut dependencies = snapshot.dependencies;
    dependencies.sort_by(|left, right| {
        (
            &left.from_pr_id,
            &left.to_pr_id,
            left.kind,
            left.evidence.is_none(),
            &left.evidence,
            &left.id,
        )
            .cmp(&(
                &right.from_pr_id,
                &right.to_pr_id,
                right.kind,
                right.evidence.is_none(),
                &right.evidence,
                &right.id,
            ))
    });
    let mut dependency_identities = HashSet::new();
    dependencies.retain(|dependency| {
        dependency_identities.insert((
            dependency.from_pr_id.clone(),
            dependency.to_pr_id.clone(),
            dependency_text(dependency.kind),
        ))
    });
    let mut multiplan = snapshot.multiplan;
    let goal = multiplan.goal.take();
    Ok(StoredMultiplan {
        goal,
        multiplan: MultiplanRow::try_from(multiplan)?,
        groups: snapshot.groups.into_iter().map(GroupRow::from).collect(),
        prs: snapshot.prs.into_iter().map(PrRow::from_pr).collect::<Result<_>>()?,
        dependencies: dependencies.into_iter().map(DependencyRow::from).collect(),
        questions: snapshot
            .questions
            .into_iter()
            .map(QuestionRow::from_question)
            .collect::<Result<_>>()?,
        decisions: snapshot.decisions.into_iter().map(DecisionRow::from).collect(),
        approvals: snapshot
            .approvals
            .into_iter()
            .map(ApprovalRow::from_approval)
            .collect::<Result<_>>()?,
        read_marks: snapshot.read_marks.into_iter().map(ReadMarkRow::from).collect(),
        build_window: snapshot.build_window.map(BuildWindowRow::from_window).transpose()?,
    })
}

fn refuse_building_changes(
    snapshot: &Snapshot,
    held: &StoredMultiplan,
    next: &StoredMultiplan,
) -> Result<()> {
    let kept: HashSet<(&str, &str)> =
        next.prs.iter().map(|pr| (pr.id.as_str(), pr.content_hash.as_str())).collect();
    for pr in &held.prs {
        if !kept.contains(&(pr.id.as_str(), pr.content_hash.as_str()))
            && is_building(snapshot, &held.multiplan.id, &pr.id)?
        {
            return Err(Error::Multiplan {
                reason: MultiplanRejection::PullRequestBuilding { pr_key: pr.key.clone() },
            });
        }
    }
    Ok(())
}

pub fn save_multiplan_at_revision(
    store: &SqlStore,
    snapshot: MultiplanSnapshot,
    expected_revision: impl Into<Option<i64>>,
) -> Result<()> {
    save_multiplan_observing_heads(store, snapshot, expected_revision, Vec::new())
}

pub fn save_multiplan_observing_heads(
    store: &SqlStore,
    snapshot: MultiplanSnapshot,
    expected_revision: impl Into<Option<i64>>,
    heads: Vec<(String, String)>,
) -> Result<()> {
    let expected_revision = expected_revision.into();
    validate_heads(&heads)?;
    validate_snapshot(&snapshot)?;
    if expected_revision.is_some_and(|revision| {
        revision < 0 || revision.checked_add(1) != Some(snapshot.multiplan.revision)
    }) {
        return Err(invalid());
    }
    let durable = store.durable_handle();
    store.write_blocking(payload_bytes_of(&snapshot)?, move || {
        let stored = stored_from(snapshot)?;
        durable.commit_optimistic(|engine_snapshot| {
            let previous = load_stored(engine_snapshot, &stored.multiplan.id)?;
            let actual_revision = previous.as_ref().map(|loaded| loaded.stored.multiplan.revision);
            if actual_revision != expected_revision {
                return Err(Error::MultiplanRevisionStale {
                    multiplan_id: stored.multiplan.id.clone(),
                    expected_revision,
                    actual_revision,
                });
            }
            if let Some(held) = &previous {
                refuse_building_changes(engine_snapshot, &held.stored, &stored)?;
            }
            let mut writes = WriteSet::new();
            stage_entity_owners(engine_snapshot, &mut writes, previous.as_ref(), &stored)?;
            stage_multiplan(&mut writes, previous.as_ref(), &stored)?;
            stage_pr_heads(engine_snapshot, &mut writes, &stored, &heads)?;
            Ok((writes, ()))
        })
    })?;
    store.multiplan_changes().notify_one();
    Ok(())
}

pub fn multiplan_prs_for_repository(
    store: &SqlStore,
    repository_id: &str,
) -> Result<Vec<(String, String)>> {
    if !id_ok(repository_id) {
        return Err(invalid());
    }
    let repository_id = repository_id.to_owned();
    let durable = store.durable_handle();
    store.read_blocking(move || {
        let entries = durable
            .snapshot()?
            .scan_prefix(&MULTIPLAN_REPOSITORY_PRS, &RecordKey::new().text(&repository_id))?;
        if entries.len() > MAX_MULTIPLAN_ENTRIES {
            return Err(invalid());
        }
        let mut ids: Vec<(String, String)> =
            entries.into_iter().map(|(_, record)| record.value).collect();
        ids.sort_by(|left, right| (&left.1, &left.0).cmp(&(&right.1, &right.0)));
        Ok(ids)
    })
}

fn build_snapshot(snapshot: &Snapshot, stored: StoredMultiplan) -> Result<MultiplanSnapshot> {
    let mut groups: Vec<MultiplanGroup> =
        stored.groups.into_iter().map(MultiplanGroup::from).collect();
    groups.sort_by(|left, right| (left.order, &left.id).cmp(&(right.order, &right.id)));
    let mut pr_rows = stored.prs;
    pr_rows.sort_by(|left, right| left.id.cmp(&right.id));
    let mut prs = Vec::with_capacity(pr_rows.len());
    for pr in pr_rows {
        let (repository, state) = multiplan_repository(snapshot, &pr.repository_id)?;
        prs.push(pr.into_pr(repository, state)?);
    }
    let mut dependencies = stored
        .dependencies
        .into_iter()
        .map(MultiplanDependency::try_from)
        .collect::<Result<Vec<_>>>()?;
    dependencies.sort_by(|left, right| {
        (&left.from_pr_id, &left.to_pr_id, dependency_text(left.kind)).cmp(&(
            &right.from_pr_id,
            &right.to_pr_id,
            dependency_text(right.kind),
        ))
    });
    let mut questions =
        stored.questions.into_iter().map(QuestionRow::into_question).collect::<Result<Vec<_>>>()?;
    questions.sort_by(|left, right| left.id.cmp(&right.id));
    let mut decisions: Vec<MultiplanDecision> =
        stored.decisions.into_iter().map(MultiplanDecision::from).collect();
    decisions.sort_by(|left, right| left.question_id.cmp(&right.question_id));
    let mut approvals =
        stored.approvals.into_iter().map(ApprovalRow::into_approval).collect::<Result<Vec<_>>>()?;
    approvals.sort_by(|left, right| left.pr_id.cmp(&right.pr_id));
    let mut read_marks: Vec<MultiplanReadMark> =
        stored.read_marks.into_iter().map(MultiplanReadMark::from).collect();
    read_marks
        .sort_by(|left, right| (&left.pr_id, &left.read_by).cmp(&(&right.pr_id, &right.read_by)));
    Ok(MultiplanSnapshot {
        multiplan: stored.multiplan.into_multiplan(stored.goal)?,
        groups,
        prs,
        dependencies,
        questions,
        decisions,
        approvals,
        read_marks,
        build_window: stored.build_window.map(BuildWindowRow::into_window).transpose()?,
    })
}

pub fn load_multiplan(store: &SqlStore, id: &str) -> Result<Option<MultiplanSnapshot>> {
    if !id_ok(id) {
        return Err(invalid());
    }
    let id = id.to_owned();
    let durable = store.durable_handle();
    store.write_blocking(payload_bytes_of(&id)?, move || {
        durable.commit_optimistic(|engine_snapshot| {
            let Some(loaded) = load_stored(engine_snapshot, &id)? else {
                return Ok((WriteSet::new(), None));
            };
            let mut snapshot = build_snapshot(engine_snapshot, loaded.stored.clone())?;
            let mut writes = WriteSet::new();
            if migrate_loaded_hashes(&mut snapshot)? {
                let migrated = stored_from(snapshot.clone())?;
                stage_multiplan(&mut writes, Some(&loaded), &migrated)?;
            }
            Ok((writes, Some(snapshot)))
        })
    })
}

fn migrate_loaded_hashes(snapshot: &mut MultiplanSnapshot) -> Result<bool> {
    let mut question_changes = Vec::new();
    for question in &mut snapshot.questions {
        let hash = question_content_hash(question)?;
        if question.content_hash != hash {
            question_changes.push((
                question.id.clone(),
                question.content_hash.clone(),
                hash.clone(),
            ));
            question.content_hash = hash;
        }
    }
    for decision in &mut snapshot.decisions {
        if let Some((_, _, hash)) = question_changes.iter().find(|(id, old, _)| {
            id == &decision.question_id && old == &decision.question_content_hash
        }) {
            decision.question_content_hash = hash.clone();
        }
    }
    let mut pr_changed = false;
    for pr_id in snapshot.prs.iter().map(|pr| pr.id.clone()).collect::<Vec<_>>() {
        let hash = pr_content_hash(snapshot, &pr_id)?;
        let pr = snapshot.prs.iter_mut().find(|pr| pr.id == pr_id).ok_or_else(invalid)?;
        if pr.content_hash != hash {
            pr.content_hash = hash;
            pr_changed = true;
        }
    }
    let old_multiplan_hash = snapshot.multiplan.content_hash.clone();
    snapshot.multiplan.content_hash = multiplan_hash(snapshot)?;
    Ok(!question_changes.is_empty()
        || pr_changed
        || snapshot.multiplan.content_hash != old_multiplan_hash)
}

pub fn list_multiplan_revision_numbers(store: &SqlStore, id: &str) -> Result<Vec<i64>> {
    if !id_ok(id) {
        return Err(invalid());
    }
    let id = id.to_owned();
    let durable = store.durable_handle();
    store.read_blocking(move || {
        durable
            .snapshot()?
            .keys_in_prefix(&MULTIPLAN_REVISIONS, &multiplan_key(&id))?
            .iter()
            .map(|key| key.trailing_i64().ok_or_else(invalid))
            .collect()
    })
}

pub fn load_multiplan_at_revision(
    store: &SqlStore,
    id: &str,
    revision: i64,
) -> Result<Option<MultiplanSnapshot>> {
    if !id_ok(id) {
        return Err(invalid());
    }
    let id = id.to_owned();
    let durable = store.durable_handle();
    store.read_blocking(move || {
        let snapshot = durable.snapshot()?;
        snapshot
            .get(&MULTIPLAN_REVISIONS, &revision_key(&id, revision))?
            .map(|record| build_snapshot(&snapshot, record.value))
            .transpose()
    })
}

fn pr_head_key(multiplan_id: &str, pr_id: &str) -> RecordKey {
    multiplan_key(multiplan_id).text(pr_id)
}

pub fn load_multiplan_pr_heads(store: &SqlStore, id: &str) -> Result<HashMap<String, String>> {
    if !id_ok(id) {
        return Err(invalid());
    }
    let id = id.to_owned();
    let durable = store.durable_handle();
    store.read_blocking(move || {
        Ok(durable
            .snapshot()?
            .scan_prefix(&MULTIPLAN_PR_HEADS, &multiplan_key(&id))?
            .into_iter()
            .map(|(_, record)| record.value)
            .collect())
    })
}

fn validate_heads(heads: &[(String, String)]) -> Result<()> {
    if heads.iter().any(|(pr_id, head)| !id_ok(pr_id) || head.is_empty()) {
        return Err(invalid());
    }
    Ok(())
}

fn stage_pr_heads(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    stored: &StoredMultiplan,
    heads: &[(String, String)],
) -> Result<()> {
    let plan_pr_ids: HashSet<&str> = stored.prs.iter().map(|pr| pr.id.as_str()).collect();
    let existing =
        snapshot.scan_prefix(&MULTIPLAN_PR_HEADS, &multiplan_key(&stored.multiplan.id))?;
    for (key, record) in &existing {
        if !plan_pr_ids.contains(record.value.0.as_str()) {
            writes.delete(&MULTIPLAN_PR_HEADS, key)?;
        }
    }
    for head in heads {
        if existing.iter().all(|(_, record)| &record.value != head) {
            writes.put(&MULTIPLAN_PR_HEADS, &pr_head_key(&stored.multiplan.id, &head.0), head)?;
        }
    }
    Ok(())
}

pub fn record_multiplan_pr_heads(
    store: &SqlStore,
    id: &str,
    expected_revision: i64,
    heads: Vec<(String, String)>,
) -> Result<()> {
    if !id_ok(id) {
        return Err(invalid());
    }
    validate_heads(&heads)?;
    let id = id.to_owned();
    let durable = store.durable_handle();
    store.write_blocking(payload_bytes_of(&(&id, &heads))?, move || {
        durable.commit_optimistic(|snapshot| {
            let loaded = load_stored(snapshot, &id)?.ok_or_else(invalid)?;
            if loaded.stored.multiplan.revision != expected_revision {
                return Err(Error::MultiplanRevisionStale {
                    multiplan_id: id.clone(),
                    expected_revision: Some(expected_revision),
                    actual_revision: Some(loaded.stored.multiplan.revision),
                });
            }
            let plan_pr_ids: HashSet<&str> =
                loaded.stored.prs.iter().map(|pr| pr.id.as_str()).collect();
            let mut writes = WriteSet::new();
            for head in heads.iter().filter(|(pr_id, _)| plan_pr_ids.contains(pr_id.as_str())) {
                let key = pr_head_key(&id, &head.0);
                if snapshot.version(&MULTIPLAN_PR_HEADS, &key)? == RecordVersion::ABSENT {
                    writes.put_if(&MULTIPLAN_PR_HEADS, &key, RecordVersion::ABSENT, head)?;
                }
            }
            Ok((writes, ()))
        })
    })
}

pub fn list_multiplans(store: &SqlStore) -> Result<Vec<Multiplan>> {
    let durable = store.durable_handle();
    store.read_blocking(move || {
        let entries = durable.snapshot()?.scan_prefix(&MULTIPLANS, &RecordKey::new())?;
        if entries.len() > MAX_MULTIPLAN_ENTRIES {
            return Err(invalid());
        }
        let mut rows: Vec<(MultiplanRow, Option<String>)> = entries
            .into_iter()
            .map(|(_, record)| (record.value.multiplan, record.value.goal))
            .collect();
        rows.sort_by(|(left, _), (right, _)| {
            (std::cmp::Reverse(left.updated_at_ms), &left.id)
                .cmp(&(std::cmp::Reverse(right.updated_at_ms), &right.id))
        });
        rows.into_iter().map(|(row, goal)| row.into_multiplan(goal)).collect()
    })
}

pub fn delete_multiplan(store: &SqlStore, id: &str) -> Result<bool> {
    if !id_ok(id) {
        return Err(invalid());
    }
    let id = id.to_owned();
    let durable = store.durable_handle();
    store.write_blocking(payload_bytes_of(&id)?, move || {
        durable.commit_optimistic(|snapshot| {
            let Some(loaded) = load_stored(snapshot, &id)? else {
                return Ok((WriteSet::new(), false));
            };
            let mut writes = WriteSet::new();
            writes.delete_if(&MULTIPLANS, &multiplan_key(&id), loaded.version)?;
            writes.delete_prefix(&MULTIPLAN_REVISIONS, &multiplan_key(&id))?;
            writes.delete_prefix(&MULTIPLAN_PR_HEADS, &multiplan_key(&id))?;
            for (entity, entity_id) in entity_ids(&loaded.stored) {
                writes.delete(&MULTIPLAN_ENTITY_OWNERS, &entity_owner_key(entity, &entity_id))?;
            }
            for (repository_id, multiplan_id, pr_id) in repository_pr_keys(&loaded.stored) {
                writes.delete(
                    &MULTIPLAN_REPOSITORY_PRS,
                    &repository_pr_key(&repository_id, &multiplan_id, &pr_id),
                )?;
            }
            Ok((writes, true))
        })
    })
}

pub fn with_multiplan_revision_guard<T, F>(
    store: &SqlStore,
    multiplan_id: String,
    expected_revision: i64,
    work: F,
) -> Result<T>
where
    F: FnOnce() -> Result<T>,
{
    with_multiplan_guard(store, multiplan_id, expected_revision, None, || {
        work().map(|outcome| (outcome, false))
    })
}

pub fn with_multiplan_merge_guard<T, F>(
    store: &SqlStore,
    multiplan_id: String,
    expected_revision: i64,
    execution_id: String,
    updated_at_ms: i64,
    work: F,
) -> Result<T>
where
    F: FnOnce() -> Result<(T, bool)>,
{
    with_multiplan_guard(
        store,
        multiplan_id,
        expected_revision,
        Some((execution_id, updated_at_ms)),
        work,
    )
}

fn with_multiplan_guard<T, F>(
    store: &SqlStore,
    multiplan_id: String,
    expected_revision: i64,
    merge: Option<(String, i64)>,
    work: F,
) -> Result<T>
where
    F: FnOnce() -> Result<(T, bool)>,
{
    if !id_ok(&multiplan_id) {
        return Err(invalid());
    }
    let durable = store.durable_handle();
    std::thread::scope(|scope| {
        let (admitted, admission) = std::sync::mpsc::sync_channel(0);
        let (completed, completion) = std::sync::mpsc::sync_channel(0);
        let guard = std::thread::Builder::new()
            .spawn_scoped(scope, move || {
                store.exclusive_write_blocking(move || {
                    let current = load_stored(&durable.snapshot()?, &multiplan_id)?
                        .map(|loaded| loaded.stored.multiplan.revision);
                    if current != Some(expected_revision) {
                        return Err(Error::Multiplan { reason: MultiplanRejection::StaleRevision });
                    }
                    if let Some((execution_id, _)) = &merge {
                        crate::sql::multiplan_flow_executions::require_merge_execution(
                            &durable.snapshot()?,
                            &multiplan_id,
                            execution_id,
                        )?;
                    }
                    admitted.send(()).map_err(|_| invalid())?;
                    let merged = completion.recv().map_err(|_| invalid())?;
                    if merged {
                        let (execution_id, at_ms) = merge.ok_or_else(invalid)?;
                        crate::sql::multiplan_flow_executions::set_latest_status(
                            &durable,
                            &execution_id,
                            MultiplanPrStatus::Merged,
                            at_ms,
                            true,
                        )?;
                    }
                    Ok(())
                })
            })
            .map_err(|_| invalid())?;
        let outcome = match admission.recv() {
            Ok(()) => {
                let result = work();
                let merged = result.as_ref().is_ok_and(|(_, merged)| *merged);
                completed.send(merged).map_err(|_| invalid())?;
                Some(result.map(|(outcome, _)| outcome))
            }
            Err(_) => None,
        };
        guard.join().map_err(|_| invalid())??;
        outcome.ok_or_else(invalid)?
    })
}
