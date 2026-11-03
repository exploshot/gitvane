use std::collections::HashSet;

use serde::Serialize;
use sha2::{Digest, Sha256};
use shared_errors::{Error, ProgrammeRejection, Result};
use shared_types::programme::{
    ProgrammeAgentQuestionsRequest, ProgrammeAnswerRequest, ProgrammeAskRequest, ProgrammeDecision,
    ProgrammePrStatus, ProgrammeQuestion, ProgrammeQuestionCount, ProgrammeQuestionList,
    ProgrammeQuestionMutation, ProgrammeQuestionOption, ProgrammeQuestionSource,
    ProgrammeQuestionState, ProgrammeQuestionTransitionRequest, ProgrammeSnapshot,
    ProgrammeSuggestionResolution, ProgrammeSuggestionResolutionRequest,
};
use store::{SqlStore, load_programme, save_programme_at_revision};

const MAX_PROMPT_BYTES: usize = 4_096;
const MAX_OPTION_BYTES: usize = 1_024;
const MAX_NOTE_BYTES: usize = 4_096;
const MAX_OPTIONS: usize = 16;
const MIN_OPTIONS: usize = 2;
const QUESTION_ID_RANDOM_BYTES: usize = 16;
pub const LOCAL_DECISION_ACTOR: &str = "local-user";
const RULE_DEFER: &str = "Defer";
const RULE_SCOPE_INCLUDE: &str = "Include";
const RULE_SCOPE_EXCLUDE: &str = "Exclude";
const RULE_RESOLVE_THREAD: &str = "Resolve thread";
const RULE_FIX_CHECK: &str = "Fix check";
const RULE_RESOLVE_CONFLICT: &str = "Resolve conflict";
const RULE_LINK_ISSUE: &str = "Link issue";
const RULE_ASSIGN_REVIEWER: &str = "Assign reviewer";
const RULE_SCOPE_PROMPT: &str = "Is this pull request in scope for the programme?";
const RULE_REVIEW_THREAD_PROMPT: &str = "How should the unresolved review thread be handled?";
const RULE_FAILED_CHECK_PROMPT: &str = "How should the failed prerequisite check be handled?";
const RULE_MERGE_CONFLICT_PROMPT: &str = "How should the upstream merge conflict be handled?";
const RULE_TRACKER_PROMPT: &str = "Which tracker issue should this pull request use?";
const RULE_REVIEWER_PROMPT: &str = "Who should review this pull request?";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgrammeRuleObservation {
    pub programme_id: String,
    pub pr_id: String,
    pub rule: ProgrammeQuestionRule,
    pub evidence_id: String,
    pub active: bool,
    pub expected_revision: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgrammeQuestionRule {
    ScopeOnAdd,
    UnresolvedReviewThread,
    FailedBlockingCheck,
    UpstreamMergeConflict,
    MissingTrackerIssue,
    MissingReviewer,
}

impl ProgrammeQuestionRule {
    fn id(self) -> &'static str {
        match self {
            Self::ScopeOnAdd => "scope-on-add",
            Self::UnresolvedReviewThread => "unresolved-review-thread",
            Self::FailedBlockingCheck => "failed-blocking-check",
            Self::UpstreamMergeConflict => "upstream-merge-conflict",
            Self::MissingTrackerIssue => "missing-tracker-issue",
            Self::MissingReviewer => "missing-reviewer",
        }
    }

    fn prompt(self) -> &'static str {
        match self {
            Self::ScopeOnAdd => RULE_SCOPE_PROMPT,
            Self::UnresolvedReviewThread => RULE_REVIEW_THREAD_PROMPT,
            Self::FailedBlockingCheck => RULE_FAILED_CHECK_PROMPT,
            Self::UpstreamMergeConflict => RULE_MERGE_CONFLICT_PROMPT,
            Self::MissingTrackerIssue => RULE_TRACKER_PROMPT,
            Self::MissingReviewer => RULE_REVIEWER_PROMPT,
        }
    }

    fn options(self) -> [&'static str; MIN_OPTIONS] {
        match self {
            Self::ScopeOnAdd => [RULE_SCOPE_INCLUDE, RULE_SCOPE_EXCLUDE],
            Self::UnresolvedReviewThread => [RULE_RESOLVE_THREAD, RULE_DEFER],
            Self::FailedBlockingCheck => [RULE_FIX_CHECK, RULE_DEFER],
            Self::UpstreamMergeConflict => [RULE_RESOLVE_CONFLICT, RULE_DEFER],
            Self::MissingTrackerIssue => [RULE_LINK_ISSUE, RULE_DEFER],
            Self::MissingReviewer => [RULE_ASSIGN_REVIEWER, RULE_DEFER],
        }
    }
}

fn refused(reason: ProgrammeRejection) -> Error {
    Error::Programme { reason }
}

fn text_valid(value: &str, maximum: usize) -> bool {
    !value.trim().is_empty() && value.len() <= maximum && !value.chars().any(char::is_control)
}

fn note_valid(value: &Option<String>) -> bool {
    value.as_ref().is_none_or(|note| note.len() <= MAX_NOTE_BYTES)
}

fn digest<T: Serialize>(value: &T) -> Result<String> {
    let bytes =
        serde_json::to_vec(value).map_err(|_| refused(ProgrammeRejection::InvalidQuestion))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn new_question_id() -> Result<String> {
    let mut bytes = [0_u8; QUESTION_ID_RANDOM_BYTES];
    getrandom::fill(&mut bytes).map_err(|_| refused(ProgrammeRejection::RandomUnavailable))?;
    Ok(format!("question-{:x}", Sha256::digest(bytes)))
}

fn load_required(store: &SqlStore, programme_id: &str) -> Result<ProgrammeSnapshot> {
    load_programme(store, programme_id)?.ok_or_else(|| {
        refused(ProgrammeRejection::NotFound { programme_id: programme_id.to_owned() })
    })
}

fn check_revision(snapshot: &ProgrammeSnapshot, expected_revision: i64) -> Result<()> {
    if snapshot.programme.revision != expected_revision {
        return Err(refused(ProgrammeRejection::StaleRevision {
            programme_id: snapshot.programme.id.clone(),
        }));
    }
    Ok(())
}

fn check_pr(snapshot: &ProgrammeSnapshot, pr_id: Option<&str>) -> Result<()> {
    if let Some(pr_id) = pr_id
        && !snapshot.prs.iter().any(|pr| pr.id == pr_id)
    {
        return Err(refused(ProgrammeRejection::PullRequestNotFound));
    }
    Ok(())
}

pub fn resolve_pr_key(store: &SqlStore, programme_id: &str, key: &str) -> Result<String> {
    let snapshot = load_required(store, programme_id)?;
    let mut matches = snapshot.prs.iter().filter(|pr| pr.key == key);
    let first = matches.next().ok_or_else(|| refused(ProgrammeRejection::PullRequestNotFound))?;
    if matches.next().is_some() {
        return Err(refused(ProgrammeRejection::AmbiguousPullRequestKey));
    }
    Ok(first.id.clone())
}

fn question_index(
    snapshot: &ProgrammeSnapshot,
    question_id: &str,
    pr_id: Option<&str>,
) -> Result<usize> {
    snapshot
        .questions
        .iter()
        .position(|question| question.id == question_id && question.pr_id.as_deref() == pr_id)
        .ok_or_else(|| refused(ProgrammeRejection::QuestionNotFound))
}

fn check_hash(question: &ProgrammeQuestion, expected_hash: &str) -> Result<()> {
    if question.content_hash != expected_hash {
        return Err(refused(ProgrammeRejection::StaleQuestionHash));
    }
    Ok(())
}

pub fn question_counts(snapshot: &ProgrammeSnapshot) -> Vec<ProgrammeQuestionCount> {
    let mut counts = Vec::with_capacity(snapshot.prs.len() + 1);
    counts.push(ProgrammeQuestionCount {
        pr_id: None,
        open_count: snapshot
            .questions
            .iter()
            .filter(|question| question.state == ProgrammeQuestionState::Open)
            .count() as u32,
    });
    for pr in &snapshot.prs {
        counts.push(ProgrammeQuestionCount {
            pr_id: Some(pr.id.clone()),
            open_count: snapshot
                .questions
                .iter()
                .filter(|question| {
                    question.pr_id.as_deref() == Some(pr.id.as_str())
                        && question.state == ProgrammeQuestionState::Open
                })
                .count() as u32,
        });
    }
    counts
}

pub fn list_questions(
    store: &SqlStore,
    programme_id: &str,
    pr_id: Option<&str>,
) -> Result<ProgrammeQuestionList> {
    let snapshot = load_required(store, programme_id)?;
    check_pr(&snapshot, pr_id)?;
    let questions = snapshot
        .questions
        .iter()
        .filter(|question| pr_id.is_none_or(|id| question.pr_id.as_deref() == Some(id)))
        .cloned()
        .collect();
    Ok(ProgrammeQuestionList {
        questions,
        counts: question_counts(&snapshot),
        revision: snapshot.programme.revision,
    })
}

pub fn set_agent_questions_enabled(
    store: &SqlStore,
    request: ProgrammeAgentQuestionsRequest,
    now_ms: i64,
) -> Result<ProgrammeQuestionList> {
    if now_ms < 0 {
        return Err(refused(ProgrammeRejection::InvalidClock));
    }
    let mut snapshot = load_required(store, &request.programme_id)?;
    check_revision(&snapshot, request.expected_revision)?;
    snapshot.programme.agent_questions_enabled = request.enabled;
    if !request.enabled {
        for question in &mut snapshot.questions {
            if question.source == ProgrammeQuestionSource::Agent
                && question.state == ProgrammeQuestionState::Suggested
            {
                question.state = ProgrammeQuestionState::Withdrawn;
            }
        }
    }
    snapshot.programme.revision = request.expected_revision.checked_add(1).ok_or_else(|| {
        refused(ProgrammeRejection::StaleRevision { programme_id: snapshot.programme.id.clone() })
    })?;
    snapshot.programme.updated_at_ms = now_ms.max(snapshot.programme.updated_at_ms);
    let listed = ProgrammeQuestionList {
        questions: snapshot.questions.clone(),
        counts: question_counts(&snapshot),
        revision: snapshot.programme.revision,
    };
    save_programme_at_revision(store, snapshot, request.expected_revision)?;
    Ok(listed)
}

fn refresh_status(snapshot: &mut ProgrammeSnapshot, pr_id: Option<&str>) {
    if let Some(pr_id) = pr_id {
        let has_open = snapshot.questions.iter().any(|question| {
            question.pr_id.as_deref() == Some(pr_id)
                && question.required
                && question.state == ProgrammeQuestionState::Open
        });
        if let Some(pr) = snapshot.prs.iter_mut().find(|pr| pr.id == pr_id) {
            match (pr.status, has_open) {
                (ProgrammePrStatus::WaitsYou, false) => pr.status = ProgrammePrStatus::NotStarted,
                (ProgrammePrStatus::NotStarted, true) => pr.status = ProgrammePrStatus::WaitsYou,
                _ => {}
            }
        }
    }
}

fn refresh_hashes(snapshot: &mut ProgrammeSnapshot, pr_id: Option<&str>) -> Result<()> {
    if let Some(pr_id) = pr_id {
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
            .filter(|edge| edge.from_pr_id == pr_id || edge.to_pr_id == pr_id)
            .collect();
        dependencies.sort_by(|left, right| {
            (&left.from_pr_id, &left.to_pr_id).cmp(&(&right.from_pr_id, &right.to_pr_id))
        });
        let pr = snapshot
            .prs
            .iter_mut()
            .find(|pr| pr.id == pr_id)
            .ok_or_else(|| refused(ProgrammeRejection::PullRequestNotFound))?;
        let checks: Vec<_> = pr
            .verify_checks
            .iter()
            .map(|check| (&check.id, &check.label, check.where_to_run))
            .collect();
        pr.content_hash =
            digest(&(&pr.title, &pr.steps, checks, questions, decisions, dependencies))?;
    }
    let mut pr_hashes: Vec<_> = snapshot.prs.iter().map(|pr| (&pr.id, &pr.content_hash)).collect();
    pr_hashes.sort_by(|left, right| left.0.cmp(right.0));
    let mut programme_questions: Vec<_> = snapshot
        .questions
        .iter()
        .filter(|question| {
            question.pr_id.is_none()
                && matches!(
                    question.state,
                    ProgrammeQuestionState::Open | ProgrammeQuestionState::Answered
                )
        })
        .collect();
    programme_questions.sort_by(|left, right| left.id.cmp(&right.id));
    snapshot.programme.content_hash = digest(&(
        &snapshot.programme.title,
        pr_hashes,
        programme_questions,
        &snapshot.dependencies,
    ))?;
    Ok(())
}

fn commit(
    store: &SqlStore,
    mut snapshot: ProgrammeSnapshot,
    expected_revision: i64,
    question_id: &str,
    now_ms: i64,
    material_changed: bool,
) -> Result<ProgrammeQuestionMutation> {
    if now_ms < 0 {
        return Err(refused(ProgrammeRejection::InvalidClock));
    }
    let question = snapshot
        .questions
        .iter()
        .find(|question| question.id == question_id)
        .ok_or_else(|| refused(ProgrammeRejection::QuestionNotFound))?
        .clone();
    if material_changed {
        refresh_status(&mut snapshot, question.pr_id.as_deref());
        refresh_hashes(&mut snapshot, question.pr_id.as_deref())?;
    }
    snapshot.programme.revision = expected_revision.checked_add(1).ok_or_else(|| {
        refused(ProgrammeRejection::StaleRevision { programme_id: snapshot.programme.id.clone() })
    })?;
    snapshot.programme.updated_at_ms = now_ms.max(snapshot.programme.updated_at_ms);
    let decision =
        snapshot.decisions.iter().find(|decision| decision.question_id == question_id).cloned();
    let (pr_content_hash, repository_state) = match question.pr_id.as_deref() {
        Some(pr_id) => {
            let pr = snapshot
                .prs
                .iter()
                .find(|pr| pr.id == pr_id)
                .ok_or_else(|| refused(ProgrammeRejection::PullRequestNotFound))?;
            (Some(pr.content_hash.clone()), Some(pr.repository_state.clone()))
        }
        None => (None, None),
    };
    let outcome = ProgrammeQuestionMutation {
        question,
        decision,
        revision: snapshot.programme.revision,
        pr_content_hash,
        repository_state,
        counts: question_counts(&snapshot),
    };
    save_programme_at_revision(store, snapshot, expected_revision)?;
    Ok(outcome)
}

fn add_question(
    store: &SqlStore,
    request: ProgrammeAskRequest,
    source: ProgrammeQuestionSource,
    state: ProgrammeQuestionState,
    rule_id: Option<String>,
    id_override: Option<String>,
    now_ms: i64,
) -> Result<ProgrammeQuestionMutation> {
    if !text_valid(&request.prompt, MAX_PROMPT_BYTES)
        || request.options.len() < MIN_OPTIONS
        || request.options.len() > MAX_OPTIONS
        || request.options.iter().any(|option| !text_valid(option, MAX_OPTION_BYTES))
        || request.options.iter().map(String::as_str).collect::<HashSet<_>>().len()
            != request.options.len()
        || !note_valid(&request.recommendation_note)
        || (request.recommendation_note.is_some() && request.recommended_option_index.is_none())
        || request
            .recommended_option_index
            .is_some_and(|index| index as usize >= request.options.len())
    {
        return Err(refused(ProgrammeRejection::InvalidQuestion));
    }
    let mut snapshot = load_required(store, &request.programme_id)?;
    check_revision(&snapshot, request.expected_revision)?;
    check_pr(&snapshot, request.pr_id.as_deref())?;
    if source == ProgrammeQuestionSource::Agent && !snapshot.programme.agent_questions_enabled {
        return Err(refused(ProgrammeRejection::AgentSuggestionsDisabled));
    }
    let id = match id_override {
        Some(id) => id,
        None => new_question_id()?,
    };
    if snapshot.questions.iter().any(|question| question.id == id) {
        return Err(refused(ProgrammeRejection::DuplicateQuestion));
    }
    let options: Vec<_> = request
        .options
        .into_iter()
        .enumerate()
        .map(|(index, label)| ProgrammeQuestionOption {
            id: format!("option-{}", index + 1),
            label,
        })
        .collect();
    let recommended_option_id = request
        .recommended_option_index
        .and_then(|index| options.get(index as usize).map(|option| option.id.clone()));
    let mut question = ProgrammeQuestion {
        id: id.clone(),
        programme_id: request.programme_id,
        pr_id: request.pr_id,
        prompt: request.prompt,
        options,
        recommended_option_id,
        recommendation_note: request.recommendation_note,
        required: request.required,
        content_hash: String::new(),
        source,
        rule_id,
        state,
    };
    question.content_hash = digest(&(
        &question.prompt,
        &question.options,
        &question.recommended_option_id,
        &question.recommendation_note,
        question.required,
        question.source,
        &question.rule_id,
    ))?;
    snapshot.questions.push(question);
    commit(
        store,
        snapshot,
        request.expected_revision,
        &id,
        now_ms,
        state != ProgrammeQuestionState::Suggested,
    )
}

pub fn ask_question(
    store: &SqlStore,
    request: ProgrammeAskRequest,
    now_ms: i64,
) -> Result<ProgrammeQuestionMutation> {
    add_question(
        store,
        request,
        ProgrammeQuestionSource::Manual,
        ProgrammeQuestionState::Open,
        None,
        None,
        now_ms,
    )
}

pub fn propose_agent_question(
    store: &SqlStore,
    request: ProgrammeAskRequest,
    now_ms: i64,
) -> Result<ProgrammeQuestionMutation> {
    add_question(
        store,
        request,
        ProgrammeQuestionSource::Agent,
        ProgrammeQuestionState::Suggested,
        None,
        None,
        now_ms,
    )
}

pub fn sync_rule_question(
    store: &SqlStore,
    observation: ProgrammeRuleObservation,
    now_ms: i64,
) -> Result<Option<ProgrammeQuestionMutation>> {
    if !text_valid(&observation.evidence_id, MAX_OPTION_BYTES) {
        return Err(refused(ProgrammeRejection::InvalidQuestion));
    }
    let rule_id = observation.rule.id().to_owned();
    let id = format!("rule-{}", digest(&(&rule_id, &observation.pr_id, &observation.evidence_id))?);
    let mut snapshot = load_required(store, &observation.programme_id)?;
    check_revision(&snapshot, observation.expected_revision)?;
    check_pr(&snapshot, Some(&observation.pr_id))?;
    if let Some(index) = snapshot.questions.iter().position(|question| question.id == id) {
        let state = snapshot.questions[index].state;
        let next = if observation.active {
            if state == ProgrammeQuestionState::Withdrawn {
                Some(ProgrammeQuestionState::Open)
            } else {
                None
            }
        } else if matches!(state, ProgrammeQuestionState::Open | ProgrammeQuestionState::Answered) {
            Some(ProgrammeQuestionState::Withdrawn)
        } else {
            None
        };
        if let Some(next) = next {
            snapshot.questions[index].state = next;
            snapshot.decisions.retain(|decision| decision.question_id != id);
            return commit(store, snapshot, observation.expected_revision, &id, now_ms, true)
                .map(Some);
        }
        return Ok(None);
    }
    if !observation.active {
        return Ok(None);
    }
    let request = ProgrammeAskRequest {
        programme_id: observation.programme_id,
        pr_id: Some(observation.pr_id),
        prompt: observation.rule.prompt().to_owned(),
        options: observation.rule.options().into_iter().map(str::to_owned).collect(),
        recommended_option_index: None,
        recommendation_note: None,
        required: true,
        expected_revision: observation.expected_revision,
    };
    add_question(
        store,
        request,
        ProgrammeQuestionSource::Rule,
        ProgrammeQuestionState::Open,
        Some(rule_id),
        Some(id),
        now_ms,
    )
    .map(Some)
}

pub fn answer_question(
    store: &SqlStore,
    request: ProgrammeAnswerRequest,
    answered_by: &str,
    now_ms: i64,
) -> Result<ProgrammeQuestionMutation> {
    if !text_valid(answered_by, MAX_OPTION_BYTES) || !note_valid(&request.note) || now_ms < 0 {
        return Err(refused(ProgrammeRejection::InvalidQuestion));
    }
    let mut snapshot = load_required(store, &request.programme_id)?;
    check_revision(&snapshot, request.expected_revision)?;
    let index = question_index(&snapshot, &request.question_id, request.pr_id.as_deref())?;
    let question = &snapshot.questions[index];
    check_hash(question, &request.expected_question_hash)?;
    if question.state != ProgrammeQuestionState::Open {
        return Err(refused(ProgrammeRejection::InvalidState));
    }
    if !question.options.iter().any(|option| option.id == request.option_id) {
        return Err(refused(ProgrammeRejection::InvalidOption));
    }
    snapshot.questions[index].state = ProgrammeQuestionState::Answered;
    snapshot.decisions.push(ProgrammeDecision {
        question_id: request.question_id.clone(),
        option_id: request.option_id,
        note: request.note,
        answered_by: answered_by.to_owned(),
        answered_at_ms: now_ms,
        question_content_hash: request.expected_question_hash,
    });
    commit(store, snapshot, request.expected_revision, &request.question_id, now_ms, true)
}

pub fn reopen_question(
    store: &SqlStore,
    request: ProgrammeQuestionTransitionRequest,
    now_ms: i64,
) -> Result<ProgrammeQuestionMutation> {
    let mut snapshot = load_required(store, &request.programme_id)?;
    check_revision(&snapshot, request.expected_revision)?;
    let index = question_index(&snapshot, &request.question_id, request.pr_id.as_deref())?;
    check_hash(&snapshot.questions[index], &request.expected_question_hash)?;
    if snapshot.questions[index].state != ProgrammeQuestionState::Answered {
        return Err(refused(ProgrammeRejection::InvalidState));
    }
    snapshot.questions[index].state = ProgrammeQuestionState::Open;
    snapshot.decisions.retain(|decision| decision.question_id != request.question_id);
    commit(store, snapshot, request.expected_revision, &request.question_id, now_ms, true)
}

pub fn resolve_suggestion(
    store: &SqlStore,
    request: ProgrammeSuggestionResolutionRequest,
    now_ms: i64,
) -> Result<ProgrammeQuestionMutation> {
    let transition = request.transition;
    let mut snapshot = load_required(store, &transition.programme_id)?;
    check_revision(&snapshot, transition.expected_revision)?;
    let index = question_index(&snapshot, &transition.question_id, transition.pr_id.as_deref())?;
    check_hash(&snapshot.questions[index], &transition.expected_question_hash)?;
    if snapshot.questions[index].source != ProgrammeQuestionSource::Agent
        || snapshot.questions[index].state != ProgrammeQuestionState::Suggested
    {
        return Err(refused(ProgrammeRejection::InvalidState));
    }
    let material_changed = request.resolution == ProgrammeSuggestionResolution::Accept;
    snapshot.questions[index].state = match request.resolution {
        ProgrammeSuggestionResolution::Accept => ProgrammeQuestionState::Open,
        ProgrammeSuggestionResolution::Dismiss => ProgrammeQuestionState::Withdrawn,
    };
    commit(
        store,
        snapshot,
        transition.expected_revision,
        &transition.question_id,
        now_ms,
        material_changed,
    )
}
