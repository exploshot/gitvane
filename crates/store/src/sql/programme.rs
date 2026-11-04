use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;

use diesel::prelude::*;
use serde::Serialize;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use shared_errors::{Error, ProgrammeRejection, Result};
use shared_types::programme::{
    Programme, ProgrammeApproval, ProgrammeBuildWindow, ProgrammeCiStatus, ProgrammeDecision,
    ProgrammeDependency, ProgrammeDependencyKind, ProgrammeGroup, ProgrammePr, ProgrammePrSource,
    ProgrammePrStatus, ProgrammeQuestion, ProgrammeQuestionOption, ProgrammeQuestionSource,
    ProgrammeQuestionState, ProgrammeReadMark, ProgrammeRepositoryState, ProgrammeSize,
    ProgrammeSnapshot, ProgrammeStep, ProgrammeVerifyCheck, ProviderPrIdentity,
};
use shared_types::repository_unavailable::RepositoryUnavailableReason;

use crate::durable::DURABLE_RECORD_BUDGET_BYTES;
use crate::sql::error::{map_backend_error, write_transaction};
use crate::sql::schema::{
    programme, programme_approval, programme_build_window, programme_decision,
    programme_dependency, programme_group, programme_pr, programme_question, programme_read_mark,
    repository,
};
use crate::sql::worker::SqlStore;

const SAVE: &str = "save_programme";
const LOAD: &str = "load_programme";
const DELETE: &str = "delete_programme";
const INVALID: &str = "programme record is invalid";
const MAX_ID_BYTES: usize = 256;
const MAX_TEXT_BYTES: usize = 65_536;
const MAX_PROGRAMME_ENTRIES: usize = 4_096;
const PROGRAMME_QUERY_LIMIT: i64 = (MAX_PROGRAMME_ENTRIES + 1) as i64;
const SHA256_HEX_BYTES: usize = 64;
const MIN_WEEKDAY: i32 = 0;
const MAX_WEEKDAY: i32 = 6;

#[derive(Queryable, Selectable, Insertable)]
#[diesel(table_name = programme)]
struct ProgrammeRow {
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
#[diesel(table_name = programme_group)]
struct GroupRow {
    id: String,
    programme_id: String,
    label: String,
    sort_order: i64,
}

#[derive(Queryable, Selectable, Insertable)]
#[diesel(table_name = programme_pr)]
struct PrRow {
    id: String,
    programme_id: String,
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
#[diesel(table_name = programme_dependency)]
struct DependencyRow {
    programme_id: String,
    from_pr_id: String,
    to_pr_id: String,
    kind: String,
    evidence: Option<String>,
}

#[derive(Queryable, Selectable, Insertable)]
#[diesel(table_name = programme_question)]
struct QuestionRow {
    id: String,
    programme_id: String,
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

fn question_source_text(source: ProgrammeQuestionSource) -> &'static str {
    match source {
        ProgrammeQuestionSource::Rule => "rule",
        ProgrammeQuestionSource::Manual => "manual",
        ProgrammeQuestionSource::Agent => "agent",
    }
}

fn question_source_from(source: &str) -> Result<ProgrammeQuestionSource> {
    match source {
        "rule" => Ok(ProgrammeQuestionSource::Rule),
        "manual" => Ok(ProgrammeQuestionSource::Manual),
        "agent" => Ok(ProgrammeQuestionSource::Agent),
        _ => Err(invalid()),
    }
}

fn question_state_text(state: ProgrammeQuestionState) -> &'static str {
    match state {
        ProgrammeQuestionState::Open => "open",
        ProgrammeQuestionState::Suggested => "suggested",
        ProgrammeQuestionState::Answered => "answered",
        ProgrammeQuestionState::Withdrawn => "withdrawn",
    }
}

fn question_state_from(state: &str) -> Result<ProgrammeQuestionState> {
    match state {
        "open" => Ok(ProgrammeQuestionState::Open),
        "suggested" => Ok(ProgrammeQuestionState::Suggested),
        "answered" => Ok(ProgrammeQuestionState::Answered),
        "withdrawn" => Ok(ProgrammeQuestionState::Withdrawn),
        _ => Err(invalid()),
    }
}

#[derive(Queryable, Selectable, Insertable)]
#[diesel(table_name = programme_decision)]
struct DecisionRow {
    question_id: String,
    option_id: String,
    note: Option<String>,
    answered_by: String,
    answered_at_ms: i64,
    question_content_hash: String,
}

#[derive(Queryable, Selectable, Insertable)]
#[diesel(table_name = programme_approval)]
struct ApprovalRow {
    pr_id: String,
    approved_content_hash: String,
    approved_by: String,
    approved_at_ms: i64,
    decision_ids_json: String,
}

#[derive(Queryable, Selectable, Insertable)]
#[diesel(table_name = programme_read_mark)]
struct ReadMarkRow {
    pr_id: String,
    read_content_hash: String,
    read_by: String,
    read_at_ms: i64,
}

#[derive(Queryable, Selectable, Insertable)]
#[diesel(table_name = programme_build_window)]
struct BuildWindowRow {
    programme_id: String,
    zone: String,
    local_start: String,
    local_end: Option<String>,
    days_json: String,
    enabled: i32,
}

fn invalid() -> Error {
    Error::Validation { reason: INVALID.to_owned() }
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

fn hash_ok(value: &str) -> bool {
    value.len() == SHA256_HEX_BYTES
        && value.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

pub fn question_content_hash(question: &ProgrammeQuestion) -> Result<String> {
    let material = serde_json::to_vec(&(
        &question.prompt,
        &question.options,
        &question.recommended_option_id,
        &question.recommendation_note,
        question.required,
        question.source,
        &question.rule_id,
    ))
    .map_err(|_| invalid())?;
    Ok(format!("{:x}", Sha256::digest(material)))
}

pub fn pr_content_hash(snapshot: &ProgrammeSnapshot, pr_id: &str) -> Result<String> {
    let pr = snapshot.prs.iter().find(|pr| pr.id == pr_id).ok_or_else(invalid)?;
    let mut questions: Vec<_> = snapshot
        .questions
        .iter()
        .filter(|question| {
            question.pr_id.as_deref() == Some(pr_id)
                && matches!(
                    question.state,
                    ProgrammeQuestionState::Open | ProgrammeQuestionState::Answered
                )
        })
        .collect();
    questions.sort_by(|left, right| left.id.cmp(&right.id));
    let mut decisions: Vec<_> = snapshot
        .decisions
        .iter()
        .filter(|decision| questions.iter().any(|question| question.id == decision.question_id))
        .map(|decision| (&decision.question_id, &decision.option_id, &decision.note))
        .collect();
    decisions.sort_by(|left, right| left.0.cmp(right.0));
    let mut dependencies: Vec<_> = snapshot
        .dependencies
        .iter()
        .filter(|dependency| dependency.from_pr_id == pr_id || dependency.to_pr_id == pr_id)
        .collect();
    dependencies.sort_by_key(|dependency| {
        (&dependency.from_pr_id, &dependency.to_pr_id, dependency_text(dependency.kind))
    });
    let mut dependency_ids = HashSet::new();
    dependencies.retain(|dependency| {
        dependency_ids.insert((
            dependency.from_pr_id.as_str(),
            dependency.to_pr_id.as_str(),
            dependency_text(dependency.kind),
        ))
    });
    let checks: Vec<_> = pr
        .verify_checks
        .iter()
        .map(|check| (&check.id, &check.label, check.where_to_run))
        .collect();
    let material = serde_json::to_vec(&(
        &pr.id,
        &pr.repository_id,
        &pr.source,
        &pr.title,
        &pr.steps,
        checks,
        questions,
        decisions,
        dependencies,
    ))
    .map_err(|_| invalid())?;
    Ok(format!("{:x}", Sha256::digest(material)))
}

pub(crate) fn status_text(value: ProgrammePrStatus) -> &'static str {
    match value {
        ProgrammePrStatus::NotStarted => "not-started",
        ProgrammePrStatus::WaitsYou => "waits-you",
        ProgrammePrStatus::NeedsFix => "needs-fix",
        ProgrammePrStatus::ReadyMerge => "ready-merge",
        ProgrammePrStatus::InProgress => "in-progress",
        ProgrammePrStatus::Merged => "merged",
    }
}

pub(crate) fn status_from(value: &str) -> Result<ProgrammePrStatus> {
    match value {
        "not-started" => Ok(ProgrammePrStatus::NotStarted),
        "waits-you" => Ok(ProgrammePrStatus::WaitsYou),
        "needs-fix" => Ok(ProgrammePrStatus::NeedsFix),
        "ready-merge" => Ok(ProgrammePrStatus::ReadyMerge),
        "in-progress" => Ok(ProgrammePrStatus::InProgress),
        "merged" => Ok(ProgrammePrStatus::Merged),
        _ => Err(invalid()),
    }
}

fn ci_text(value: ProgrammeCiStatus) -> &'static str {
    match value {
        ProgrammeCiStatus::Green => "green",
        ProgrammeCiStatus::Red => "red",
        ProgrammeCiStatus::Running => "running",
        ProgrammeCiStatus::Flaky => "flaky",
        ProgrammeCiStatus::Unknown => "unknown",
    }
}

fn ci_from(value: &str) -> Result<ProgrammeCiStatus> {
    match value {
        "green" => Ok(ProgrammeCiStatus::Green),
        "red" => Ok(ProgrammeCiStatus::Red),
        "running" => Ok(ProgrammeCiStatus::Running),
        "flaky" => Ok(ProgrammeCiStatus::Flaky),
        "unknown" => Ok(ProgrammeCiStatus::Unknown),
        _ => Err(invalid()),
    }
}

fn size_text(value: ProgrammeSize) -> &'static str {
    match value {
        ProgrammeSize::S => "S",
        ProgrammeSize::M => "M",
        ProgrammeSize::L => "L",
    }
}

fn size_from(value: &str) -> Result<ProgrammeSize> {
    match value {
        "S" => Ok(ProgrammeSize::S),
        "M" => Ok(ProgrammeSize::M),
        "L" => Ok(ProgrammeSize::L),
        _ => Err(invalid()),
    }
}

fn dependency_text(value: ProgrammeDependencyKind) -> &'static str {
    match value {
        ProgrammeDependencyKind::Stack => "stack",
        ProgrammeDependencyKind::Production => "production",
        ProgrammeDependencyKind::Relates => "relates",
    }
}

fn dependency_from(value: &str) -> Result<ProgrammeDependencyKind> {
    match value {
        "stack" => Ok(ProgrammeDependencyKind::Stack),
        "production" => Ok(ProgrammeDependencyKind::Production),
        "relates" => Ok(ProgrammeDependencyKind::Relates),
        _ => Err(invalid()),
    }
}

fn validate_snapshot(snapshot: &ProgrammeSnapshot) -> Result<()> {
    let programme = &snapshot.programme;
    if !id_ok(&programme.id)
        || !text_ok(&programme.title, MAX_TEXT_BYTES)
        || !hash_ok(&programme.content_hash)
        || programme.revision < 0
        || programme.created_at_ms < 0
        || programme.updated_at_ms < programme.created_at_ms
        || programme.repository_ids.len() > MAX_PROGRAMME_ENTRIES
        || snapshot.groups.len() > MAX_PROGRAMME_ENTRIES
        || snapshot.prs.len() > MAX_PROGRAMME_ENTRIES
        || snapshot.dependencies.len() > MAX_PROGRAMME_ENTRIES
        || snapshot.questions.len() > MAX_PROGRAMME_ENTRIES
        || snapshot.decisions.len() > MAX_PROGRAMME_ENTRIES
        || snapshot.approvals.len() > MAX_PROGRAMME_ENTRIES
        || snapshot.read_marks.len() > MAX_PROGRAMME_ENTRIES
    {
        return Err(invalid());
    }
    let mut repository_ids = HashSet::new();
    for id in &programme.repository_ids {
        if !id_ok(id) || !repository_ids.insert(id.as_str()) {
            return Err(invalid());
        }
    }
    let mut group_ids = HashSet::new();
    for group in &snapshot.groups {
        if group.programme_id != programme.id
            || !id_ok(&group.id)
            || !group_ids.insert(group.id.as_str())
            || !text_ok(&group.label, MAX_TEXT_BYTES)
            || group.order < 0
        {
            return Err(invalid());
        }
    }
    let mut pr_repositories = HashMap::new();
    let mut provider_sources = HashSet::new();
    let mut local_sources = HashSet::new();
    for pr in &snapshot.prs {
        if pr.programme_id != programme.id
            || !id_ok(&pr.id)
            || pr_repositories.insert(pr.id.as_str(), pr.repository_id.as_str()).is_some()
            || !group_ids.contains(pr.group_id.as_str())
            || !id_ok(&pr.repository_id)
            || !repository_ids.contains(pr.repository_id.as_str())
            || !text_ok(&pr.key, MAX_ID_BYTES)
            || !text_ok(&pr.title, MAX_TEXT_BYTES)
            || !hash_ok(&pr.content_hash)
            || pr.updated_at_ms < 0
            || pr.stack_position.is_some_and(|position| position < 0)
            || pr.estimated_minutes.is_some_and(|minutes| minutes < 0)
            || pr.steps.len() > MAX_PROGRAMME_ENTRIES
            || pr.verify_checks.len() > MAX_PROGRAMME_ENTRIES
        {
            return Err(invalid());
        }
        match &pr.source {
            ProgrammePrSource::Provider { identity } => {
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
            ProgrammePrSource::Local { branch_ref } => {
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
            {
                return Err(invalid());
            }
        }
        let mut check_ids = HashSet::new();
        for check in &pr.verify_checks {
            if !id_ok(&check.id)
                || !check_ids.insert(check.id.as_str())
                || !text_ok(&check.label, MAX_TEXT_BYTES)
                || check.observed_at_ms.is_some_and(|timestamp| timestamp < 0)
            {
                return Err(invalid());
            }
        }
    }
    for pr in &snapshot.prs {
        if pr.content_hash != pr_content_hash(snapshot, &pr.id)? {
            return Err(invalid());
        }
    }
    for dependency in &snapshot.dependencies {
        if dependency.programme_id != programme.id
            || !pr_repositories.contains_key(dependency.from_pr_id.as_str())
            || !pr_repositories.contains_key(dependency.to_pr_id.as_str())
            || dependency.from_pr_id == dependency.to_pr_id
        {
            return Err(invalid());
        }
        if dependency.kind == ProgrammeDependencyKind::Stack
            && pr_repositories.get(dependency.from_pr_id.as_str())
                != pr_repositories.get(dependency.to_pr_id.as_str())
        {
            return Err(Error::Programme { reason: ProgrammeRejection::CrossRepositoryStack });
        }
    }
    let mut question_ids = HashSet::new();
    for question in &snapshot.questions {
        if question.programme_id != programme.id
            || !id_ok(&question.id)
            || !question_ids.insert(question.id.as_str())
            || question.pr_id.as_ref().is_some_and(|id| !pr_repositories.contains_key(id.as_str()))
            || !text_ok(&question.prompt, MAX_TEXT_BYTES)
            || !hash_ok(&question.content_hash)
            || question.content_hash != question_content_hash(question)?
            || question.options.len() > MAX_PROGRAMME_ENTRIES
            || question.options.is_empty()
            || question.rule_id.as_ref().is_some_and(|id| !id_ok(id))
            || (question.source == ProgrammeQuestionSource::Rule) != question.rule_id.is_some()
            || (question.source == ProgrammeQuestionSource::Agent
                && question.state == ProgrammeQuestionState::Suggested
                && !programme.agent_questions_enabled)
            || (question.source != ProgrammeQuestionSource::Agent
                && question.state == ProgrammeQuestionState::Suggested)
            || question.recommendation_note.as_ref().is_some_and(|note| note.len() > MAX_TEXT_BYTES)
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
            || decision.note.as_ref().is_some_and(|note| note.len() > MAX_TEXT_BYTES)
            || question.state != ProgrammeQuestionState::Answered
            || decision.question_content_hash != question.content_hash
        {
            return Err(invalid());
        }
    }
    if snapshot.questions.iter().any(|question| {
        question.state == ProgrammeQuestionState::Answered
            && !decision_ids.contains(question.id.as_str())
    }) {
        return Err(invalid());
    }
    let mut approval_ids = HashSet::new();
    for approval in &snapshot.approvals {
        if !pr_repositories.contains_key(approval.pr_id.as_str())
            || !approval_ids.insert(approval.pr_id.as_str())
            || !id_ok(&approval.approved_by)
            || !hash_ok(&approval.approved_content_hash)
            || approval.approved_at_ms < 0
            || approval.decision_ids.len() > MAX_PROGRAMME_ENTRIES
            || approval.decision_ids.iter().any(|id| !decision_ids.contains(id.as_str()))
        {
            return Err(invalid());
        }
    }
    let mut mark_ids = HashSet::new();
    for mark in &snapshot.read_marks {
        if !pr_repositories.contains_key(mark.pr_id.as_str())
            || !mark_ids.insert(mark.pr_id.as_str())
            || !id_ok(&mark.read_by)
            || !hash_ok(&mark.read_content_hash)
            || mark.read_at_ms < 0
        {
            return Err(invalid());
        }
    }
    if let Some(window) = &snapshot.build_window
        && (window.programme_id != programme.id
            || !id_ok(&window.zone)
            || !text_ok(&window.local_start, MAX_ID_BYTES)
            || window.local_end.as_ref().is_some_and(|end| !text_ok(end, MAX_ID_BYTES))
            || window.days.iter().any(|day| !(MIN_WEEKDAY..=MAX_WEEKDAY).contains(day))
            || window.days.iter().copied().collect::<HashSet<_>>().len() != window.days.len())
    {
        return Err(invalid());
    }
    Ok(())
}

impl TryFrom<Programme> for ProgrammeRow {
    type Error = Error;

    fn try_from(value: Programme) -> Result<Self> {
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

impl TryFrom<ProgrammeRow> for Programme {
    type Error = Error;

    fn try_from(value: ProgrammeRow) -> Result<Self> {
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

impl From<ProgrammeGroup> for GroupRow {
    fn from(value: ProgrammeGroup) -> Self {
        Self {
            id: value.id,
            programme_id: value.programme_id,
            label: value.label,
            sort_order: value.order,
        }
    }
}

impl From<GroupRow> for ProgrammeGroup {
    fn from(value: GroupRow) -> Self {
        Self {
            id: value.id,
            programme_id: value.programme_id,
            label: value.label,
            order: value.sort_order,
        }
    }
}

impl PrRow {
    fn from_pr(value: ProgrammePr) -> Result<Self> {
        let (provider_account_id, repository_remote_id, remote_pull_request_id, local_branch_ref) =
            match value.source {
                ProgrammePrSource::Provider { identity } => (
                    Some(identity.provider_account_id),
                    Some(identity.repository_remote_id),
                    Some(identity.remote_pull_request_id),
                    None,
                ),
                ProgrammePrSource::Local { branch_ref } => (None, None, None, Some(branch_ref)),
            };
        Ok(Self {
            id: value.id,
            programme_id: value.programme_id,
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

    fn into_pr(self, repository_state: ProgrammeRepositoryState) -> Result<ProgrammePr> {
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
            ) => ProgrammePrSource::Provider {
                identity: ProviderPrIdentity {
                    provider_account_id,
                    repository_remote_id,
                    remote_pull_request_id,
                },
            },
            (None, None, None, Some(branch_ref)) => ProgrammePrSource::Local { branch_ref },
            _ => return Err(invalid()),
        };
        Ok(ProgrammePr {
            id: self.id,
            programme_id: self.programme_id,
            key: self.key,
            source,
            repository_id: self.repository_id,
            repository_state,
            group_id: self.group_id,
            title: self.title,
            stack_id: self.stack_id,
            stack_position: self.stack_position,
            status: status_from(&self.status)?,
            ci: ci_from(&self.ci)?,
            content_hash: self.content_hash,
            steps: decode::<Vec<ProgrammeStep>>(&self.steps_json)?,
            verify_checks: decode::<Vec<ProgrammeVerifyCheck>>(&self.verify_checks_json)?,
            size: size_from(&self.size)?,
            estimated_minutes: self.estimated_minutes,
            updated_at_ms: self.updated_at_ms,
        })
    }
}

impl From<ProgrammeDependency> for DependencyRow {
    fn from(value: ProgrammeDependency) -> Self {
        Self {
            programme_id: value.programme_id,
            from_pr_id: value.from_pr_id,
            to_pr_id: value.to_pr_id,
            kind: dependency_text(value.kind).to_owned(),
            evidence: value.evidence,
        }
    }
}

impl TryFrom<DependencyRow> for ProgrammeDependency {
    type Error = Error;

    fn try_from(value: DependencyRow) -> Result<Self> {
        Ok(Self {
            programme_id: value.programme_id,
            from_pr_id: value.from_pr_id,
            to_pr_id: value.to_pr_id,
            kind: dependency_from(&value.kind)?,
            evidence: value.evidence,
        })
    }
}

impl QuestionRow {
    fn from_question(value: ProgrammeQuestion) -> Result<Self> {
        Ok(Self {
            id: value.id,
            programme_id: value.programme_id,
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

    fn into_question(self) -> Result<ProgrammeQuestion> {
        let required = match self.required {
            0 => false,
            1 => true,
            _ => return Err(invalid()),
        };
        Ok(ProgrammeQuestion {
            id: self.id,
            programme_id: self.programme_id,
            pr_id: self.pr_id,
            prompt: self.prompt,
            options: decode::<Vec<ProgrammeQuestionOption>>(&self.options_json)?,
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

impl From<ProgrammeDecision> for DecisionRow {
    fn from(value: ProgrammeDecision) -> Self {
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

impl From<DecisionRow> for ProgrammeDecision {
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
    fn from_approval(value: ProgrammeApproval) -> Result<Self> {
        Ok(Self {
            pr_id: value.pr_id,
            approved_content_hash: value.approved_content_hash,
            approved_by: value.approved_by,
            approved_at_ms: value.approved_at_ms,
            decision_ids_json: encode(&value.decision_ids)?,
        })
    }

    fn into_approval(self) -> Result<ProgrammeApproval> {
        Ok(ProgrammeApproval {
            pr_id: self.pr_id,
            approved_content_hash: self.approved_content_hash,
            approved_by: self.approved_by,
            approved_at_ms: self.approved_at_ms,
            decision_ids: decode::<Vec<String>>(&self.decision_ids_json)?,
        })
    }
}

impl From<ProgrammeReadMark> for ReadMarkRow {
    fn from(value: ProgrammeReadMark) -> Self {
        Self {
            pr_id: value.pr_id,
            read_content_hash: value.read_content_hash,
            read_by: value.read_by,
            read_at_ms: value.read_at_ms,
        }
    }
}

impl From<ReadMarkRow> for ProgrammeReadMark {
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
    fn from_window(value: ProgrammeBuildWindow) -> Result<Self> {
        Ok(Self {
            programme_id: value.programme_id,
            zone: value.zone,
            local_start: value.local_start,
            local_end: value.local_end,
            days_json: encode(&value.days)?,
            enabled: i32::from(value.enabled),
        })
    }

    fn into_window(self) -> Result<ProgrammeBuildWindow> {
        let enabled = match self.enabled {
            0 => false,
            1 => true,
            _ => return Err(invalid()),
        };
        Ok(ProgrammeBuildWindow {
            programme_id: self.programme_id,
            zone: self.zone,
            local_start: self.local_start,
            local_end: self.local_end,
            days: decode::<Vec<i32>>(&self.days_json)?,
            enabled,
        })
    }
}

pub fn save_programme(store: &SqlStore, snapshot: ProgrammeSnapshot) -> Result<()> {
    save_programme_inner(store, snapshot, None)
}

pub fn save_programme_at_revision(
    store: &SqlStore,
    snapshot: ProgrammeSnapshot,
    expected_revision: i64,
) -> Result<()> {
    save_programme_inner(store, snapshot, Some(expected_revision))
}

fn save_programme_inner(
    store: &SqlStore,
    snapshot: ProgrammeSnapshot,
    expected_revision: Option<i64>,
) -> Result<()> {
    validate_snapshot(&snapshot)?;
    store.call_blocking(move |connection| {
        write_transaction(connection, SAVE, "programme", |connection| {
            let current: Option<i64> = programme::table
                .find(&snapshot.programme.id)
                .select(programme::revision)
                .first(connection)
                .optional()
                .map_err(|error| map_backend_error(SAVE, "programme", error))?;
            if let Some(expected_revision) = expected_revision {
                if current != Some(expected_revision)
                    || expected_revision.checked_add(1) != Some(snapshot.programme.revision)
                {
                    return Err(Error::Programme { reason: ProgrammeRejection::StaleRevision });
                }
            } else if current.is_some_and(|revision| snapshot.programme.revision < revision) {
                return Err(Error::Programme { reason: ProgrammeRejection::StaleRevision });
            }
            diesel::delete(programme::table.filter(programme::id.eq(&snapshot.programme.id)))
                .execute(connection)
                .map_err(|error| map_backend_error(SAVE, "programme", error))?;
            diesel::insert_into(programme::table)
                .values(ProgrammeRow::try_from(snapshot.programme)?)
                .execute(connection)
                .map_err(|error| map_backend_error(SAVE, "programme", error))?;
            for group in snapshot.groups {
                diesel::insert_into(programme_group::table)
                    .values(GroupRow::from(group))
                    .execute(connection)
                    .map_err(|error| map_backend_error(SAVE, "programme_group", error))?;
            }
            for pr in snapshot.prs {
                diesel::insert_into(programme_pr::table)
                    .values(PrRow::from_pr(pr)?)
                    .execute(connection)
                    .map_err(|error| map_backend_error(SAVE, "programme_pr", error))?;
            }
            let mut dependency_ids = HashSet::new();
            for dependency in snapshot.dependencies {
                if !dependency_ids.insert((
                    dependency.from_pr_id.clone(),
                    dependency.to_pr_id.clone(),
                    dependency_text(dependency.kind),
                )) {
                    continue;
                }
                diesel::insert_into(programme_dependency::table)
                    .values(DependencyRow::from(dependency))
                    .execute(connection)
                    .map_err(|error| map_backend_error(SAVE, "programme_dependency", error))?;
            }
            for question in snapshot.questions {
                diesel::insert_into(programme_question::table)
                    .values(QuestionRow::from_question(question)?)
                    .execute(connection)
                    .map_err(|error| map_backend_error(SAVE, "programme_question", error))?;
            }
            for decision in snapshot.decisions {
                diesel::insert_into(programme_decision::table)
                    .values(DecisionRow::from(decision))
                    .execute(connection)
                    .map_err(|error| map_backend_error(SAVE, "programme_decision", error))?;
            }
            for approval in snapshot.approvals {
                diesel::insert_into(programme_approval::table)
                    .values(ApprovalRow::from_approval(approval)?)
                    .execute(connection)
                    .map_err(|error| map_backend_error(SAVE, "programme_approval", error))?;
            }
            for mark in snapshot.read_marks {
                diesel::insert_into(programme_read_mark::table)
                    .values(ReadMarkRow::from(mark))
                    .execute(connection)
                    .map_err(|error| map_backend_error(SAVE, "programme_read_mark", error))?;
            }
            if let Some(window) = snapshot.build_window {
                diesel::insert_into(programme_build_window::table)
                    .values(BuildWindowRow::from_window(window)?)
                    .execute(connection)
                    .map_err(|error| map_backend_error(SAVE, "programme_build_window", error))?;
            }
            Ok(())
        })
    })
}

pub fn programme_prs_for_repository(
    store: &SqlStore,
    repository_id: &str,
) -> Result<Vec<(String, String)>> {
    if !id_ok(repository_id) {
        return Err(invalid());
    }
    let repository_id = repository_id.to_owned();
    store.call_blocking(move |connection| {
        let ids = programme_pr::table
            .filter(programme_pr::repository_id.eq(repository_id))
            .order(programme_pr::id.asc())
            .limit(PROGRAMME_QUERY_LIMIT)
            .select((programme_pr::programme_id, programme_pr::id))
            .load::<(String, String)>(connection)
            .map_err(|error| map_backend_error(LOAD, "programme_pr", error))?;
        if ids.len() > MAX_PROGRAMME_ENTRIES {
            return Err(invalid());
        }
        Ok(ids)
    })
}

pub fn with_programme_revision_guard<T, F>(
    store: &SqlStore,
    programme_id: String,
    expected_revision: i64,
    work: F,
) -> Result<T>
where
    F: FnOnce() -> Result<T>,
{
    with_programme_guard(store, programme_id, expected_revision, None, || {
        work().map(|outcome| (outcome, false))
    })
}

pub fn with_programme_merge_guard<T, F>(
    store: &SqlStore,
    programme_id: String,
    expected_revision: i64,
    execution_id: String,
    updated_at_ms: i64,
    work: F,
) -> Result<T>
where
    F: FnOnce() -> Result<(T, bool)>,
{
    with_programme_guard(
        store,
        programme_id,
        expected_revision,
        Some((execution_id, updated_at_ms)),
        work,
    )
}

fn with_programme_guard<T, F>(
    store: &SqlStore,
    programme_id: String,
    expected_revision: i64,
    merge: Option<(String, i64)>,
    work: F,
) -> Result<T>
where
    F: FnOnce() -> Result<(T, bool)>,
{
    if !id_ok(&programme_id) {
        return Err(invalid());
    }
    std::thread::scope(|scope| {
        let (admitted, admission) = std::sync::mpsc::sync_channel(0);
        let (completed, completion) = std::sync::mpsc::sync_channel(0);
        let guard = std::thread::Builder::new()
            .spawn_scoped(scope, move || {
                store.call_blocking(move |connection| {
                    write_transaction(connection, SAVE, "programme", |connection| {
                        let current: Option<i64> = programme::table
                            .find(&programme_id)
                            .select(programme::revision)
                            .first(connection)
                            .optional()
                            .map_err(|error| map_backend_error(LOAD, "programme", error))?;
                        if current != Some(expected_revision) {
                            return Err(Error::Programme {
                                reason: ProgrammeRejection::StaleRevision,
                            });
                        }
                        if let Some((execution_id, _)) = &merge {
                            crate::sql::programme_flow_executions::require_merge_execution(
                                connection,
                                &programme_id,
                                execution_id,
                            )?;
                        }
                        admitted.send(()).map_err(|_| invalid())?;
                        let merged = completion.recv().map_err(|_| invalid())?;
                        if merged {
                            let (execution_id, at_ms) = merge.ok_or_else(invalid)?;
                            crate::sql::programme_flow_executions::set_latest_status(
                                connection,
                                &execution_id,
                                ProgrammePrStatus::Merged,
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

pub fn load_programme(store: &SqlStore, id: &str) -> Result<Option<ProgrammeSnapshot>> {
    if !id_ok(id) {
        return Err(invalid());
    }
    let id = id.to_owned();
    store.call_blocking(move |connection| {
        let row: Option<ProgrammeRow> = programme::table
            .find(&id)
            .select(ProgrammeRow::as_select())
            .first(connection)
            .optional()
            .map_err(|error| map_backend_error(LOAD, "programme", error))?;
        let Some(row) = row else {
            return Ok(None);
        };
        let groups = programme_group::table
            .filter(programme_group::programme_id.eq(&id))
            .order((programme_group::sort_order.asc(), programme_group::id.asc()))
            .select(GroupRow::as_select())
            .load::<GroupRow>(connection)
            .map_err(|error| map_backend_error(LOAD, "programme_group", error))?
            .into_iter()
            .map(ProgrammeGroup::from)
            .collect();
        let pr_rows = programme_pr::table
            .filter(programme_pr::programme_id.eq(&id))
            .order(programme_pr::id.asc())
            .select(PrRow::as_select())
            .load::<PrRow>(connection)
            .map_err(|error| map_backend_error(LOAD, "programme_pr", error))?;
        let mut prs = Vec::with_capacity(pr_rows.len());
        for pr in pr_rows {
            let repository_path: Option<String> = repository::table
                .find(&pr.repository_id)
                .select(repository::canonical_git_dir)
                .first(connection)
                .optional()
                .map_err(|error| map_backend_error(LOAD, "repository", error))?;
            let repository_state = match repository_path {
                None => ProgrammeRepositoryState::Unavailable {
                    reason: RepositoryUnavailableReason::Missing,
                },
                Some(path) => match fs::metadata(path) {
                    Ok(metadata) if metadata.is_dir() => ProgrammeRepositoryState::Available,
                    Ok(_) => ProgrammeRepositoryState::Unavailable {
                        reason: RepositoryUnavailableReason::InvalidRepository,
                    },
                    Err(error) => ProgrammeRepositoryState::Unavailable {
                        reason: match error.kind() {
                            ErrorKind::NotFound => RepositoryUnavailableReason::Missing,
                            ErrorKind::PermissionDenied => {
                                RepositoryUnavailableReason::PermissionDenied
                            }
                            _ => RepositoryUnavailableReason::InvalidRepository,
                        },
                    },
                },
            };
            prs.push(pr.into_pr(repository_state)?);
        }
        let dependencies = programme_dependency::table
            .filter(programme_dependency::programme_id.eq(&id))
            .order((
                programme_dependency::from_pr_id.asc(),
                programme_dependency::to_pr_id.asc(),
                programme_dependency::kind.asc(),
            ))
            .select(DependencyRow::as_select())
            .load::<DependencyRow>(connection)
            .map_err(|error| map_backend_error(LOAD, "programme_dependency", error))?
            .into_iter()
            .map(ProgrammeDependency::try_from)
            .collect::<Result<Vec<_>>>()?;
        let questions = programme_question::table
            .filter(programme_question::programme_id.eq(&id))
            .order(programme_question::id.asc())
            .select(QuestionRow::as_select())
            .load::<QuestionRow>(connection)
            .map_err(|error| map_backend_error(LOAD, "programme_question", error))?
            .into_iter()
            .map(QuestionRow::into_question)
            .collect::<Result<Vec<_>>>()?;
        let question_ids: Vec<&str> =
            questions.iter().map(|question| question.id.as_str()).collect();
        let decisions = programme_decision::table
            .filter(programme_decision::question_id.eq_any(&question_ids))
            .order(programme_decision::question_id.asc())
            .select(DecisionRow::as_select())
            .load::<DecisionRow>(connection)
            .map_err(|error| map_backend_error(LOAD, "programme_decision", error))?
            .into_iter()
            .map(ProgrammeDecision::from)
            .collect();
        let pr_ids: Vec<&str> = prs.iter().map(|pr| pr.id.as_str()).collect();
        let approvals = programme_approval::table
            .filter(programme_approval::pr_id.eq_any(&pr_ids))
            .order(programme_approval::pr_id.asc())
            .select(ApprovalRow::as_select())
            .load::<ApprovalRow>(connection)
            .map_err(|error| map_backend_error(LOAD, "programme_approval", error))?
            .into_iter()
            .map(ApprovalRow::into_approval)
            .collect::<Result<Vec<_>>>()?;
        let read_marks = programme_read_mark::table
            .filter(programme_read_mark::pr_id.eq_any(&pr_ids))
            .order(programme_read_mark::pr_id.asc())
            .select(ReadMarkRow::as_select())
            .load::<ReadMarkRow>(connection)
            .map_err(|error| map_backend_error(LOAD, "programme_read_mark", error))?
            .into_iter()
            .map(ProgrammeReadMark::from)
            .collect();
        let build_window: Option<BuildWindowRow> = programme_build_window::table
            .find(&id)
            .select(BuildWindowRow::as_select())
            .first(connection)
            .optional()
            .map_err(|error| map_backend_error(LOAD, "programme_build_window", error))?;
        let mut snapshot = ProgrammeSnapshot {
            programme: Programme::try_from(row)?,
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
}

fn migrate_loaded_hashes(
    connection: &mut diesel::sqlite::SqliteConnection,
    snapshot: &mut ProgrammeSnapshot,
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
    if question_changes.is_empty() && pr_changes.is_empty() {
        return Ok(());
    }
    write_transaction(connection, SAVE, "programme", |connection| {
        for (id, old, hash) in question_changes {
            let changed = diesel::update(
                programme_question::table
                    .find(&id)
                    .filter(programme_question::content_hash.eq(&old)),
            )
            .set(programme_question::content_hash.eq(&hash))
            .execute(connection)
            .map_err(|error| map_backend_error(SAVE, "programme_question", error))?;
            if changed != 1 {
                return Err(Error::Programme { reason: ProgrammeRejection::StaleRevision });
            }
            diesel::update(
                programme_decision::table
                    .filter(programme_decision::question_id.eq(&id))
                    .filter(programme_decision::question_content_hash.eq(&old)),
            )
            .set(programme_decision::question_content_hash.eq(&hash))
            .execute(connection)
            .map_err(|error| map_backend_error(SAVE, "programme_decision", error))?;
        }
        for (id, old, hash) in pr_changes {
            let changed = diesel::update(
                programme_pr::table.find(&id).filter(programme_pr::content_hash.eq(&old)),
            )
            .set(programme_pr::content_hash.eq(&hash))
            .execute(connection)
            .map_err(|error| map_backend_error(SAVE, "programme_pr", error))?;
            if changed != 1 {
                return Err(Error::Programme { reason: ProgrammeRejection::StaleRevision });
            }
        }
        Ok(())
    })
}

pub fn list_programmes(store: &SqlStore) -> Result<Vec<Programme>> {
    store.call_blocking(|connection| {
        let rows = programme::table
            .order((programme::updated_at_ms.desc(), programme::id.asc()))
            .limit(PROGRAMME_QUERY_LIMIT)
            .select(ProgrammeRow::as_select())
            .load::<ProgrammeRow>(connection)
            .map_err(|error| map_backend_error(LOAD, "programme", error))?;
        if rows.len() > MAX_PROGRAMME_ENTRIES {
            return Err(invalid());
        }
        rows.into_iter().map(Programme::try_from).collect()
    })
}

pub fn delete_programme(store: &SqlStore, id: &str) -> Result<bool> {
    if !id_ok(id) {
        return Err(invalid());
    }
    let id = id.to_owned();
    store.call_blocking(move |connection| {
        let deleted = diesel::delete(programme::table.filter(programme::id.eq(&id)))
            .execute(connection)
            .map_err(|error| map_backend_error(DELETE, "programme", error))?;
        Ok(deleted != 0)
    })
}
