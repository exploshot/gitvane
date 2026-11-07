use std::collections::{HashMap, HashSet};
use std::path::Path;

use diesel::prelude::*;
use jiff::tz::TimeZone;
use serde::Serialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use shared_errors::{Error, MultiplanRejection, Result};
use shared_types::multiplan::{
    Multiplan, MultiplanApproval, MultiplanApprovedDecision, MultiplanBuildWindow,
    MultiplanCiStatus, MultiplanDecision, MultiplanDependency, MultiplanDependencyKind,
    MultiplanGroup, MultiplanPr, MultiplanPrSource, MultiplanPrStatus, MultiplanQuestion,
    MultiplanQuestionOption, MultiplanQuestionSource, MultiplanQuestionState, MultiplanReadMark,
    MultiplanRepository, MultiplanRepositoryState, MultiplanSize, MultiplanSnapshot, MultiplanStep,
    MultiplanVerifyCheck, ProviderPrIdentity,
};
use shared_types::repository_unavailable::RepositoryUnavailableReason;

use crate::durable::DURABLE_RECORD_BUDGET_BYTES;
use crate::sql::error::{map_backend_error, transaction, write_transaction};
use crate::sql::schema::{
    multiplan, multiplan_approval, multiplan_build_window, multiplan_decision,
    multiplan_dependency, multiplan_group, multiplan_pr, multiplan_question, multiplan_read_mark,
    provider_repository, repository, repository_provider_link,
};
use crate::sql::tables::{
    MULTIPLAN_APPROVAL_TABLE, MULTIPLAN_BUILD_WINDOW_TABLE, MULTIPLAN_DECISION_TABLE,
    MULTIPLAN_DEPENDENCY_TABLE, MULTIPLAN_GROUP_TABLE, MULTIPLAN_PR_TABLE,
    MULTIPLAN_QUESTION_TABLE, MULTIPLAN_READ_MARK_TABLE, MULTIPLAN_TABLE,
    PROVIDER_REPOSITORY_TABLE, REPOSITORY_PROVIDER_LINK_TABLE, REPOSITORY_TABLE,
};
use crate::sql::worker::{SqlStore, payload_bytes_of};

const SAVE: &str = "save_multiplan";
const LOAD: &str = "load_multiplan";
const DELETE: &str = "delete_multiplan";
const INVALID: &str = "multiplan record is invalid";
const MAX_ID_BYTES: usize = 256;
const MAX_TEXT_BYTES: usize = 65_536;
const MAX_MULTIPLAN_ENTRIES: usize = 4_096;
const MULTIPLAN_QUERY_LIMIT: i64 = (MAX_MULTIPLAN_ENTRIES + 1) as i64;
const SHA256_HEX_BYTES: usize = 64;
const MIN_WEEKDAY: i32 = 0;
const MAX_WEEKDAY: i32 = 6;
const CLOCK_FIELD_BYTES: usize = 2;
const HOURS_PER_DAY: u8 = 24;
const MINUTES_PER_HOUR: u8 = 60;
const INVALIDATED_APPROVAL_PREFIX: &str = "invalidated:";

#[derive(Queryable, Selectable, Insertable)]
#[diesel(table_name = multiplan)]
struct MultiplanRow {
    id: String,
    title: String,
    revision: i64,
    content_hash: String,
    repository_ids_json: String,
    agent_questions_enabled: i32,
    created_at_ms: i64,
    updated_at_ms: i64,
}

#[derive(Queryable, Selectable, Insertable)]
#[diesel(table_name = multiplan_group)]
struct GroupRow {
    id: String,
    multiplan_id: String,
    label: String,
    sort_order: i64,
}

#[derive(Queryable, Selectable, Insertable)]
#[diesel(table_name = multiplan_pr)]
struct PrRow {
    id: String,
    multiplan_id: String,
    key: String,
    provider_account_id: Option<String>,
    repository_remote_id: Option<String>,
    remote_pull_request_id: Option<String>,
    local_branch_ref: Option<String>,
    repository_id: String,
    group_id: String,
    title: String,
    stack_id: Option<String>,
    stack_position: Option<i64>,
    status: String,
    ci: String,
    content_hash: String,
    steps_json: String,
    verify_checks_json: String,
    size: String,
    estimated_minutes: Option<i64>,
    updated_at_ms: i64,
}

#[derive(Queryable, Selectable, Insertable)]
#[diesel(table_name = multiplan_dependency)]
struct DependencyRow {
    multiplan_id: String,
    from_pr_id: String,
    to_pr_id: String,
    kind: String,
    evidence: Option<String>,
    id: String,
}

#[derive(Queryable, Selectable, Insertable)]
#[diesel(table_name = multiplan_question)]
struct QuestionRow {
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

#[derive(Queryable, Selectable, Insertable)]
#[diesel(table_name = multiplan_decision)]
struct DecisionRow {
    question_id: String,
    option_id: String,
    note: Option<String>,
    answered_by: String,
    answered_at_ms: i64,
    question_content_hash: String,
}

#[derive(Queryable, Selectable, Insertable)]
#[diesel(table_name = multiplan_approval)]
struct ApprovalRow {
    pr_id: String,
    approved_content_hash: String,
    approved_by: String,
    approved_at_ms: i64,
    decisions_json: String,
}

#[derive(Queryable, Selectable, Insertable)]
#[diesel(table_name = multiplan_read_mark)]
struct ReadMarkRow {
    pr_id: String,
    read_content_hash: String,
    read_by: String,
    read_at_ms: i64,
}

#[derive(Queryable, Selectable, Insertable)]
#[diesel(table_name = multiplan_build_window)]
struct BuildWindowRow {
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

fn multiplan_repository(
    connection: &mut diesel::sqlite::SqliteConnection,
    repository_id: &str,
) -> Result<(MultiplanRepository, MultiplanRepositoryState)> {
    let git_directory: Option<String> = repository::table
        .find(repository_id)
        .select(repository::canonical_git_dir)
        .first(connection)
        .optional()
        .map_err(|error| map_backend_error(LOAD, REPOSITORY_TABLE, error))?;
    let full_path: Option<String> = match git_directory {
        Some(_) => repository_provider_link::table
            .inner_join(provider_repository::table)
            .filter(repository_provider_link::local_repository_id.eq(repository_id))
            .select(provider_repository::full_path)
            .first(connection)
            .optional()
            .map_err(|error| map_backend_error(LOAD, REPOSITORY_PROVIDER_LINK_TABLE, error))?,
        None => provider_repository::table
            .find(repository_id)
            .select(provider_repository::full_path)
            .first(connection)
            .optional()
            .map_err(|error| map_backend_error(LOAD, PROVIDER_REPOSITORY_TABLE, error))?,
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
        MultiplanDependencyKind::Relates => "relates",
    }
}

fn dependency_from(value: &str) -> Result<MultiplanDependencyKind> {
    match value {
        "stack" => Ok(MultiplanDependencyKind::Stack),
        "production" => Ok(MultiplanDependencyKind::Production),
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

impl TryFrom<MultiplanRow> for Multiplan {
    type Error = Error;

    fn try_from(value: MultiplanRow) -> Result<Self> {
        let agent_questions_enabled = match value.agent_questions_enabled {
            0 => false,
            1 => true,
            _ => return Err(invalid()),
        };
        Ok(Self {
            id: value.id,
            title: value.title,
            revision: value.revision,
            content_hash: value.content_hash,
            repository_ids: decode(&value.repository_ids_json)?,
            agent_questions_enabled,
            created_at_ms: value.created_at_ms,
            updated_at_ms: value.updated_at_ms,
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

pub fn save_multiplan_at_revision(
    store: &SqlStore,
    snapshot: MultiplanSnapshot,
    expected_revision: impl Into<Option<i64>>,
) -> Result<()> {
    let expected_revision = expected_revision.into();
    validate_snapshot(&snapshot)?;
    if expected_revision.is_some_and(|revision| {
        revision < 0 || revision.checked_add(1) != Some(snapshot.multiplan.revision)
    }) {
        return Err(invalid());
    }
    store.write_blocking(payload_bytes_of(&snapshot)?, move |connection| {
        write_transaction(connection, SAVE, MULTIPLAN_TABLE, |connection| {
            let actual_revision: Option<i64> = multiplan::table
                .find(&snapshot.multiplan.id)
                .select(multiplan::revision)
                .first(connection)
                .optional()
                .map_err(|error| map_backend_error(SAVE, MULTIPLAN_TABLE, error))?;
            if actual_revision != expected_revision {
                return Err(Error::MultiplanRevisionStale {
                    multiplan_id: snapshot.multiplan.id.clone(),
                    expected_revision,
                    actual_revision,
                });
            }
            diesel::delete(multiplan::table.filter(multiplan::id.eq(&snapshot.multiplan.id)))
                .execute(connection)
                .map_err(|error| map_backend_error(SAVE, MULTIPLAN_TABLE, error))?;
            diesel::insert_into(multiplan::table)
                .values(MultiplanRow::try_from(snapshot.multiplan)?)
                .execute(connection)
                .map_err(|error| map_backend_error(SAVE, MULTIPLAN_TABLE, error))?;
            for group in snapshot.groups {
                diesel::insert_into(multiplan_group::table)
                    .values(GroupRow::from(group))
                    .execute(connection)
                    .map_err(|error| map_backend_error(SAVE, MULTIPLAN_GROUP_TABLE, error))?;
            }
            for pr in snapshot.prs {
                diesel::insert_into(multiplan_pr::table)
                    .values(PrRow::from_pr(pr)?)
                    .execute(connection)
                    .map_err(|error| map_backend_error(SAVE, MULTIPLAN_PR_TABLE, error))?;
            }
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
            for dependency in dependencies {
                if !dependency_identities.insert((
                    dependency.from_pr_id.clone(),
                    dependency.to_pr_id.clone(),
                    dependency_text(dependency.kind),
                )) {
                    continue;
                }
                diesel::insert_into(multiplan_dependency::table)
                    .values(DependencyRow::from(dependency))
                    .execute(connection)
                    .map_err(|error| map_backend_error(SAVE, MULTIPLAN_DEPENDENCY_TABLE, error))?;
            }
            for question in snapshot.questions {
                diesel::insert_into(multiplan_question::table)
                    .values(QuestionRow::from_question(question)?)
                    .execute(connection)
                    .map_err(|error| map_backend_error(SAVE, MULTIPLAN_QUESTION_TABLE, error))?;
            }
            for decision in snapshot.decisions {
                diesel::insert_into(multiplan_decision::table)
                    .values(DecisionRow::from(decision))
                    .execute(connection)
                    .map_err(|error| map_backend_error(SAVE, MULTIPLAN_DECISION_TABLE, error))?;
            }
            for approval in snapshot.approvals {
                diesel::insert_into(multiplan_approval::table)
                    .values(ApprovalRow::from_approval(approval)?)
                    .execute(connection)
                    .map_err(|error| map_backend_error(SAVE, MULTIPLAN_APPROVAL_TABLE, error))?;
            }
            for mark in snapshot.read_marks {
                diesel::insert_into(multiplan_read_mark::table)
                    .values(ReadMarkRow::from(mark))
                    .execute(connection)
                    .map_err(|error| map_backend_error(SAVE, MULTIPLAN_READ_MARK_TABLE, error))?;
            }
            if let Some(window) = snapshot.build_window {
                diesel::insert_into(multiplan_build_window::table)
                    .values(BuildWindowRow::from_window(window)?)
                    .execute(connection)
                    .map_err(|error| {
                        map_backend_error(SAVE, MULTIPLAN_BUILD_WINDOW_TABLE, error)
                    })?;
            }
            Ok(())
        })
    })
}

pub fn multiplan_prs_for_repository(
    store: &SqlStore,
    repository_id: &str,
) -> Result<Vec<(String, String)>> {
    if !id_ok(repository_id) {
        return Err(invalid());
    }
    let repository_id = repository_id.to_owned();
    store.read_blocking(move |connection| {
        let ids = multiplan_pr::table
            .filter(multiplan_pr::repository_id.eq(repository_id))
            .order(multiplan_pr::id.asc())
            .limit(MULTIPLAN_QUERY_LIMIT)
            .select((multiplan_pr::multiplan_id, multiplan_pr::id))
            .load::<(String, String)>(connection)
            .map_err(|error| map_backend_error(LOAD, MULTIPLAN_PR_TABLE, error))?;
        if ids.len() > MAX_MULTIPLAN_ENTRIES {
            return Err(invalid());
        }
        Ok(ids)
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
    std::thread::scope(|scope| {
        let (admitted, admission) = std::sync::mpsc::sync_channel(0);
        let (completed, completion) = std::sync::mpsc::sync_channel(0);
        let guard = std::thread::Builder::new()
            .spawn_scoped(scope, move || {
                store.exclusive_write_blocking(move |connection| {
                    write_transaction(connection, SAVE, MULTIPLAN_TABLE, |connection| {
                        let current: Option<i64> = multiplan::table
                            .find(&multiplan_id)
                            .select(multiplan::revision)
                            .first(connection)
                            .optional()
                            .map_err(|error| map_backend_error(LOAD, MULTIPLAN_TABLE, error))?;
                        if current != Some(expected_revision) {
                            return Err(Error::Multiplan {
                                reason: MultiplanRejection::StaleRevision,
                            });
                        }
                        if let Some((execution_id, _)) = &merge {
                            crate::sql::multiplan_flow_executions::require_merge_execution(
                                connection,
                                &multiplan_id,
                                execution_id,
                            )?;
                        }
                        admitted.send(()).map_err(|_| invalid())?;
                        let merged = completion.recv().map_err(|_| invalid())?;
                        if merged {
                            let (execution_id, at_ms) = merge.ok_or_else(invalid)?;
                            crate::sql::multiplan_flow_executions::set_latest_status(
                                connection,
                                &execution_id,
                                MultiplanPrStatus::Merged,
                                at_ms,
                                true,
                            )?;
                        }
                        Ok(())
                    })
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

pub fn load_multiplan(store: &SqlStore, id: &str) -> Result<Option<MultiplanSnapshot>> {
    if !id_ok(id) {
        return Err(invalid());
    }
    let id = id.to_owned();
    store.write_blocking(payload_bytes_of(&id)?, move |connection| {
        transaction(connection, LOAD, MULTIPLAN_TABLE, |connection| {
            let row: Option<MultiplanRow> = multiplan::table
                .find(&id)
                .select(MultiplanRow::as_select())
                .first(connection)
                .optional()
                .map_err(|error| map_backend_error(LOAD, MULTIPLAN_TABLE, error))?;
            let Some(row) = row else {
                return Ok(None);
            };
            let groups = multiplan_group::table
                .filter(multiplan_group::multiplan_id.eq(&id))
                .order((multiplan_group::sort_order.asc(), multiplan_group::id.asc()))
                .select(GroupRow::as_select())
                .load::<GroupRow>(connection)
                .map_err(|error| map_backend_error(LOAD, MULTIPLAN_GROUP_TABLE, error))?
                .into_iter()
                .map(MultiplanGroup::from)
                .collect();
            let pr_rows = multiplan_pr::table
                .filter(multiplan_pr::multiplan_id.eq(&id))
                .order(multiplan_pr::id.asc())
                .select(PrRow::as_select())
                .load::<PrRow>(connection)
                .map_err(|error| map_backend_error(LOAD, MULTIPLAN_PR_TABLE, error))?;
            let mut prs = Vec::with_capacity(pr_rows.len());
            for pr in pr_rows {
                let (repository, state) = multiplan_repository(connection, &pr.repository_id)?;
                prs.push(pr.into_pr(repository, state)?);
            }
            let dependencies = multiplan_dependency::table
                .filter(multiplan_dependency::multiplan_id.eq(&id))
                .order((
                    multiplan_dependency::from_pr_id.asc(),
                    multiplan_dependency::to_pr_id.asc(),
                    multiplan_dependency::kind.asc(),
                ))
                .select(DependencyRow::as_select())
                .load::<DependencyRow>(connection)
                .map_err(|error| map_backend_error(LOAD, MULTIPLAN_DEPENDENCY_TABLE, error))?
                .into_iter()
                .map(MultiplanDependency::try_from)
                .collect::<Result<Vec<_>>>()?;
            let questions = multiplan_question::table
                .filter(multiplan_question::multiplan_id.eq(&id))
                .order(multiplan_question::id.asc())
                .select(QuestionRow::as_select())
                .load::<QuestionRow>(connection)
                .map_err(|error| map_backend_error(LOAD, MULTIPLAN_QUESTION_TABLE, error))?
                .into_iter()
                .map(QuestionRow::into_question)
                .collect::<Result<Vec<_>>>()?;
            let question_ids: Vec<&str> =
                questions.iter().map(|question| question.id.as_str()).collect();
            let decisions = multiplan_decision::table
                .filter(multiplan_decision::question_id.eq_any(&question_ids))
                .order(multiplan_decision::question_id.asc())
                .select(DecisionRow::as_select())
                .load::<DecisionRow>(connection)
                .map_err(|error| map_backend_error(LOAD, MULTIPLAN_DECISION_TABLE, error))?
                .into_iter()
                .map(MultiplanDecision::from)
                .collect();
            let pr_ids: Vec<&str> = prs.iter().map(|pr| pr.id.as_str()).collect();
            let approvals = multiplan_approval::table
                .filter(multiplan_approval::pr_id.eq_any(&pr_ids))
                .order(multiplan_approval::pr_id.asc())
                .select(ApprovalRow::as_select())
                .load::<ApprovalRow>(connection)
                .map_err(|error| map_backend_error(LOAD, MULTIPLAN_APPROVAL_TABLE, error))?
                .into_iter()
                .map(ApprovalRow::into_approval)
                .collect::<Result<Vec<_>>>()?;
            let read_marks = multiplan_read_mark::table
                .filter(multiplan_read_mark::pr_id.eq_any(&pr_ids))
                .order((multiplan_read_mark::pr_id.asc(), multiplan_read_mark::read_by.asc()))
                .select(ReadMarkRow::as_select())
                .load::<ReadMarkRow>(connection)
                .map_err(|error| map_backend_error(LOAD, MULTIPLAN_READ_MARK_TABLE, error))?
                .into_iter()
                .map(MultiplanReadMark::from)
                .collect();
            let build_window: Option<BuildWindowRow> = multiplan_build_window::table
                .find(&id)
                .select(BuildWindowRow::as_select())
                .first(connection)
                .optional()
                .map_err(|error| map_backend_error(LOAD, MULTIPLAN_BUILD_WINDOW_TABLE, error))?;
            let mut snapshot = MultiplanSnapshot {
                multiplan: Multiplan::try_from(row)?,
                groups,
                prs,
                dependencies,
                questions,
                decisions,
                approvals,
                read_marks,
                build_window: build_window.map(BuildWindowRow::into_window).transpose()?,
            };
            migrate_loaded_hashes(connection, &mut snapshot)?;
            Ok(Some(snapshot))
        })
    })
}

fn migrate_loaded_hashes(
    connection: &mut diesel::sqlite::SqliteConnection,
    snapshot: &mut MultiplanSnapshot,
) -> Result<()> {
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
    let mut pr_changes = Vec::new();
    for pr_id in snapshot.prs.iter().map(|pr| pr.id.clone()).collect::<Vec<_>>() {
        let hash = pr_content_hash(snapshot, &pr_id)?;
        let pr = snapshot.prs.iter_mut().find(|pr| pr.id == pr_id).ok_or_else(invalid)?;
        if pr.content_hash != hash {
            pr_changes.push((pr.id.clone(), pr.content_hash.clone(), hash.clone()));
            pr.content_hash = hash;
        }
    }
    let old_multiplan_hash = snapshot.multiplan.content_hash.clone();
    snapshot.multiplan.content_hash = multiplan_hash(snapshot)?;
    if question_changes.is_empty()
        && pr_changes.is_empty()
        && snapshot.multiplan.content_hash == old_multiplan_hash
    {
        return Ok(());
    }
    transaction(connection, SAVE, MULTIPLAN_TABLE, |connection| {
        for (id, old, hash) in question_changes {
            let changed = diesel::update(
                multiplan_question::table
                    .find(&id)
                    .filter(multiplan_question::content_hash.eq(&old)),
            )
            .set(multiplan_question::content_hash.eq(&hash))
            .execute(connection)
            .map_err(|error| map_backend_error(SAVE, MULTIPLAN_QUESTION_TABLE, error))?;
            if changed != 1 {
                return Err(Error::Multiplan { reason: MultiplanRejection::StaleRevision });
            }
            diesel::update(
                multiplan_decision::table
                    .filter(multiplan_decision::question_id.eq(&id))
                    .filter(multiplan_decision::question_content_hash.eq(&old)),
            )
            .set(multiplan_decision::question_content_hash.eq(&hash))
            .execute(connection)
            .map_err(|error| map_backend_error(SAVE, MULTIPLAN_DECISION_TABLE, error))?;
        }
        for (id, old, hash) in pr_changes {
            let changed = diesel::update(
                multiplan_pr::table.find(&id).filter(multiplan_pr::content_hash.eq(&old)),
            )
            .set(multiplan_pr::content_hash.eq(&hash))
            .execute(connection)
            .map_err(|error| map_backend_error(SAVE, MULTIPLAN_PR_TABLE, error))?;
            if changed != 1 {
                return Err(Error::Multiplan { reason: MultiplanRejection::StaleRevision });
            }
        }
        let changed = diesel::update(
            multiplan::table
                .find(&snapshot.multiplan.id)
                .filter(multiplan::revision.eq(snapshot.multiplan.revision))
                .filter(multiplan::content_hash.eq(&old_multiplan_hash)),
        )
        .set(multiplan::content_hash.eq(&snapshot.multiplan.content_hash))
        .execute(connection)
        .map_err(|error| map_backend_error(SAVE, MULTIPLAN_TABLE, error))?;
        if changed != 1 {
            return Err(Error::Multiplan { reason: MultiplanRejection::StaleRevision });
        }
        Ok(())
    })
}

pub fn list_multiplans(store: &SqlStore) -> Result<Vec<Multiplan>> {
    store.read_blocking(|connection| {
        let rows = multiplan::table
            .order((multiplan::updated_at_ms.desc(), multiplan::id.asc()))
            .limit(MULTIPLAN_QUERY_LIMIT)
            .select(MultiplanRow::as_select())
            .load::<MultiplanRow>(connection)
            .map_err(|error| map_backend_error(LOAD, MULTIPLAN_TABLE, error))?;
        if rows.len() > MAX_MULTIPLAN_ENTRIES {
            return Err(invalid());
        }
        rows.into_iter().map(Multiplan::try_from).collect()
    })
}

pub fn delete_multiplan(store: &SqlStore, id: &str) -> Result<bool> {
    if !id_ok(id) {
        return Err(invalid());
    }
    let id = id.to_owned();
    store.write_blocking(payload_bytes_of(&id)?, move |connection| {
        let deleted = diesel::delete(multiplan::table.filter(multiplan::id.eq(&id)))
            .execute(connection)
            .map_err(|error| map_backend_error(DELETE, MULTIPLAN_TABLE, error))?;
        Ok(deleted != 0)
    })
}
