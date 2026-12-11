use std::collections::HashSet;

use serde::Serialize;
use sha2::{Digest, Sha256};
use shared_errors::{Error, MultiplanRejection, Result};
use shared_types::multiplan::{
    MultiplanAgentQuestionsRequest, MultiplanAnswerRequest, MultiplanAskRequest, MultiplanDecision,
    MultiplanPrStatus, MultiplanQuestion, MultiplanQuestionCount, MultiplanQuestionList,
    MultiplanQuestionMutation, MultiplanQuestionOption, MultiplanQuestionSource,
    MultiplanQuestionState, MultiplanQuestionTransitionRequest, MultiplanSnapshot,
    MultiplanSuggestionResolution, MultiplanSuggestionResolutionRequest,
};
use store::{
    SqlStore, load_multiplan, refresh_multiplan_content_hashes, save_multiplan_at_revision,
};

const MAX_PROMPT_BYTES: usize = 4_096;
pub(crate) const MAX_OPTION_BYTES: usize = 1_024;
const MAX_NOTE_BYTES: usize = 4_096;
const MAX_OPTIONS: usize = 16;
pub(crate) const MAX_PROPOSAL_CANDIDATES: usize = MAX_OPTIONS - 1;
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
const RULE_SCOPE_PROMPT: &str = "Is this pull request in scope for the multiplan?";
const RULE_REVIEW_THREAD_PROMPT: &str = "How should the unresolved review thread be handled?";
const RULE_FAILED_CHECK_PROMPT: &str = "How should the failed prerequisite check be handled?";
const RULE_MERGE_CONFLICT_PROMPT: &str = "How should the upstream merge conflict be handled?";
const RULE_TRACKER_PROMPT: &str = "Which tracker issue should this pull request use?";
const CLOSED_PR_RULE_ID: &str = "closed-pull-request";
const CLOSED_PR_PROMPT: &str = "This pull request was closed. How should its dependants proceed?";
const CLOSED_PR_OPTIONS: [&str; 2] = ["Proceed without it", "Keep blocked"];
const CLOSED_PR_PROCEED_POSITION: usize = 0;
const SELECTOR_RULE_ID: &str = "selector-match";
const SELECTOR_PROMPT: &str = "Which pull request matches this plan step?";
const SELECTOR_DECLINE_OPTION: &str = "None of these";
const SELECTOR_EVIDENCE_SEPARATOR: &str = "\n";
const RULE_REVIEWER_PROMPT: &str = "Who should review this pull request?";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanRuleObservation {
    pub multiplan_id: String,
    pub pr_id: String,
    pub rule: MultiplanQuestionRule,
    pub evidence_id: String,
    pub active: bool,
    pub expected_revision: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MultiplanQuestionRule {
    ScopeOnAdd,
    UnresolvedReviewThread,
    FailedBlockingCheck,
    UpstreamMergeConflict,
    MissingTrackerIssue,
    MissingReviewer,
}

impl MultiplanQuestionRule {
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

fn refused(reason: MultiplanRejection) -> Error {
    Error::Multiplan { reason }
}

pub(crate) fn text_valid(value: &str, maximum: usize) -> bool {
    !value.trim().is_empty() && value.len() <= maximum && !value.chars().any(char::is_control)
}

fn note_valid(value: &Option<String>) -> bool {
    value.as_ref().is_none_or(|note| note.len() <= MAX_NOTE_BYTES)
}

fn digest<T: Serialize>(value: &T) -> Result<String> {
    let bytes =
        serde_json::to_vec(value).map_err(|_| refused(MultiplanRejection::InvalidQuestion))?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn new_question_id() -> Result<String> {
    let mut bytes = [0_u8; QUESTION_ID_RANDOM_BYTES];
    getrandom::fill(&mut bytes).map_err(|_| refused(MultiplanRejection::RandomUnavailable))?;
    Ok(format!("question-{:x}", Sha256::digest(bytes)))
}

fn load_required(store: &SqlStore, multiplan_id: &str) -> Result<MultiplanSnapshot> {
    load_multiplan(store, multiplan_id)?.ok_or_else(|| refused(MultiplanRejection::NotFound))
}

fn check_revision(snapshot: &MultiplanSnapshot, expected_revision: i64) -> Result<()> {
    if snapshot.multiplan.revision != expected_revision {
        return Err(Error::MultiplanRevisionStale {
            multiplan_id: snapshot.multiplan.id.clone(),
            expected_revision: Some(expected_revision),
            actual_revision: Some(snapshot.multiplan.revision),
        });
    }
    Ok(())
}

fn check_pr(snapshot: &MultiplanSnapshot, pr_id: Option<&str>) -> Result<()> {
    if let Some(pr_id) = pr_id
        && !snapshot.prs.iter().any(|pr| pr.id == pr_id)
    {
        return Err(refused(MultiplanRejection::PullRequestNotFound));
    }
    Ok(())
}

pub fn resolve_pr_key(store: &SqlStore, multiplan_id: &str, key: &str) -> Result<String> {
    let snapshot = load_required(store, multiplan_id)?;
    let mut matches = snapshot.prs.iter().filter(|pr| pr.key == key);
    let first = matches.next().ok_or_else(|| refused(MultiplanRejection::PullRequestNotFound))?;
    if matches.next().is_some() {
        return Err(refused(MultiplanRejection::AmbiguousPullRequestKey));
    }
    Ok(first.id.clone())
}

fn question_index(
    snapshot: &MultiplanSnapshot,
    question_id: &str,
    pr_id: Option<&str>,
) -> Result<usize> {
    snapshot
        .questions
        .iter()
        .position(|question| question.id == question_id && question.pr_id.as_deref() == pr_id)
        .ok_or_else(|| refused(MultiplanRejection::QuestionNotFound))
}

fn check_hash(question: &MultiplanQuestion, expected_hash: &str) -> Result<()> {
    if question.content_hash != expected_hash {
        return Err(refused(MultiplanRejection::StaleQuestionHash));
    }
    Ok(())
}

pub fn question_counts(snapshot: &MultiplanSnapshot) -> Vec<MultiplanQuestionCount> {
    let mut counts = Vec::with_capacity(snapshot.prs.len() + 1);
    counts.push(MultiplanQuestionCount {
        pr_id: None,
        open_count: snapshot
            .questions
            .iter()
            .filter(|question| question.state == MultiplanQuestionState::Open)
            .count() as u32,
    });
    for pr in &snapshot.prs {
        counts.push(MultiplanQuestionCount {
            pr_id: Some(pr.id.clone()),
            open_count: snapshot
                .questions
                .iter()
                .filter(|question| {
                    question.pr_id.as_deref() == Some(pr.id.as_str())
                        && question.state == MultiplanQuestionState::Open
                })
                .count() as u32,
        });
    }
    counts
}

pub fn list_questions(
    store: &SqlStore,
    multiplan_id: &str,
    pr_id: Option<&str>,
) -> Result<MultiplanQuestionList> {
    let snapshot = load_required(store, multiplan_id)?;
    check_pr(&snapshot, pr_id)?;
    let questions = snapshot
        .questions
        .iter()
        .filter(|question| pr_id.is_none_or(|id| question.pr_id.as_deref() == Some(id)))
        .cloned()
        .collect();
    Ok(MultiplanQuestionList {
        questions,
        counts: question_counts(&snapshot),
        revision: snapshot.multiplan.revision,
    })
}

pub fn set_agent_questions_enabled(
    store: &SqlStore,
    request: MultiplanAgentQuestionsRequest,
    now_ms: i64,
) -> Result<MultiplanQuestionList> {
    if now_ms < 0 {
        return Err(refused(MultiplanRejection::InvalidClock));
    }
    let mut snapshot = load_required(store, &request.multiplan_id)?;
    check_revision(&snapshot, request.expected_revision)?;
    snapshot.multiplan.agent_questions_enabled = request.enabled;
    if !request.enabled {
        for question in &mut snapshot.questions {
            if question.source == MultiplanQuestionSource::Agent
                && question.state == MultiplanQuestionState::Suggested
            {
                question.state = MultiplanQuestionState::Withdrawn;
            }
        }
    }
    snapshot.multiplan.revision =
        request.expected_revision.checked_add(1).ok_or_else(|| Error::MultiplanRevisionStale {
            multiplan_id: snapshot.multiplan.id.clone(),
            expected_revision: Some(request.expected_revision),
            actual_revision: Some(snapshot.multiplan.revision),
        })?;
    snapshot.multiplan.updated_at_ms = now_ms.max(snapshot.multiplan.updated_at_ms);
    refresh_multiplan_content_hashes(&mut snapshot)?;
    let listed = MultiplanQuestionList {
        questions: snapshot.questions.clone(),
        counts: question_counts(&snapshot),
        revision: snapshot.multiplan.revision,
    };
    save_multiplan_at_revision(store, snapshot, request.expected_revision)?;
    Ok(listed)
}

fn refresh_status(snapshot: &mut MultiplanSnapshot, pr_id: Option<&str>, changed_build: bool) {
    if let Some(pr_id) = pr_id {
        let has_open = snapshot.questions.iter().any(|question| {
            question.pr_id.as_deref() == Some(pr_id)
                && question.required
                && question.state == MultiplanQuestionState::Open
        });
        if let Some(pr) = snapshot.prs.iter_mut().find(|pr| pr.id == pr_id) {
            match (pr.status, has_open) {
                (MultiplanPrStatus::ReadyMerge, _) if changed_build => {
                    pr.status = if has_open {
                        MultiplanPrStatus::WaitsYou
                    } else {
                        MultiplanPrStatus::NotStarted
                    };
                }
                (MultiplanPrStatus::WaitsYou, false) => pr.status = MultiplanPrStatus::NotStarted,
                (MultiplanPrStatus::NotStarted, true) => pr.status = MultiplanPrStatus::WaitsYou,
                _ => {}
            }
        }
    }
}

fn commit(
    store: &SqlStore,
    mut snapshot: MultiplanSnapshot,
    expected_revision: i64,
    question_id: &str,
    now_ms: i64,
    material_changed: bool,
) -> Result<MultiplanQuestionMutation> {
    if now_ms < 0 {
        return Err(refused(MultiplanRejection::InvalidClock));
    }
    let question = snapshot
        .questions
        .iter()
        .find(|question| question.id == question_id)
        .ok_or_else(|| refused(MultiplanRejection::QuestionNotFound))?;
    let pr_id = question.pr_id.clone();
    let changed_build = match pr_id.as_deref() {
        Some(pr_id) => {
            let pr = snapshot
                .prs
                .iter()
                .find(|pr| pr.id == pr_id)
                .ok_or_else(|| refused(MultiplanRejection::PullRequestNotFound))?;
            pr.content_hash != store::pr_content_hash(&snapshot, pr_id)?
        }
        None => false,
    };
    if material_changed {
        refresh_status(&mut snapshot, pr_id.as_deref(), changed_build);
    }
    refresh_multiplan_content_hashes(&mut snapshot)?;
    snapshot.multiplan.revision =
        expected_revision.checked_add(1).ok_or_else(|| Error::MultiplanRevisionStale {
            multiplan_id: snapshot.multiplan.id.clone(),
            expected_revision: Some(expected_revision),
            actual_revision: Some(snapshot.multiplan.revision),
        })?;
    snapshot.multiplan.updated_at_ms = now_ms.max(snapshot.multiplan.updated_at_ms);
    let question = snapshot
        .questions
        .iter()
        .find(|question| question.id == question_id)
        .ok_or_else(|| refused(MultiplanRejection::QuestionNotFound))?
        .clone();
    let decision =
        snapshot.decisions.iter().find(|decision| decision.question_id == question_id).cloned();
    let (pr_content_hash, repository_state) = match question.pr_id.as_deref() {
        Some(pr_id) => {
            let pr = snapshot
                .prs
                .iter()
                .find(|pr| pr.id == pr_id)
                .ok_or_else(|| refused(MultiplanRejection::PullRequestNotFound))?;
            (Some(pr.content_hash.clone()), Some(pr.repository_state.clone()))
        }
        None => (None, None),
    };
    let outcome = MultiplanQuestionMutation {
        question,
        decision,
        revision: snapshot.multiplan.revision,
        pr_content_hash,
        repository_state,
        counts: question_counts(&snapshot),
    };
    save_multiplan_at_revision(store, snapshot, expected_revision)?;
    Ok(outcome)
}

fn add_question(
    store: &SqlStore,
    request: MultiplanAskRequest,
    source: MultiplanQuestionSource,
    state: MultiplanQuestionState,
    rule_id: Option<String>,
    id_override: Option<String>,
    now_ms: i64,
) -> Result<MultiplanQuestionMutation> {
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
        return Err(refused(MultiplanRejection::InvalidQuestion));
    }
    let mut snapshot = load_required(store, &request.multiplan_id)?;
    check_revision(&snapshot, request.expected_revision)?;
    check_pr(&snapshot, request.pr_id.as_deref())?;
    if source == MultiplanQuestionSource::Agent && !snapshot.multiplan.agent_questions_enabled {
        return Err(refused(MultiplanRejection::AgentSuggestionsDisabled));
    }
    let id = match id_override {
        Some(id) => id,
        None => new_question_id()?,
    };
    if snapshot.questions.iter().any(|question| question.id == id) {
        return Err(refused(MultiplanRejection::DuplicateQuestion));
    }
    let options: Vec<_> = request
        .options
        .into_iter()
        .enumerate()
        .map(|(index, label)| MultiplanQuestionOption { id: option_id(index), label })
        .collect();
    let recommended_option_id = request
        .recommended_option_index
        .and_then(|index| options.get(index as usize).map(|option| option.id.clone()));
    let mut question = MultiplanQuestion {
        id: id.clone(),
        multiplan_id: request.multiplan_id,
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
    question.content_hash = store::question_content_hash(&question)?;
    snapshot.questions.push(question);
    commit(
        store,
        snapshot,
        request.expected_revision,
        &id,
        now_ms,
        state != MultiplanQuestionState::Suggested,
    )
}

pub fn ask_question(
    store: &SqlStore,
    request: MultiplanAskRequest,
    now_ms: i64,
) -> Result<MultiplanQuestionMutation> {
    add_question(
        store,
        request,
        MultiplanQuestionSource::Manual,
        MultiplanQuestionState::Open,
        None,
        None,
        now_ms,
    )
}

fn option_id(position: usize) -> String {
    format!("option-{}", position + 1)
}

fn rule_question_id(rule_id: &str, pr_id: &str, evidence_id: &str) -> Result<String> {
    Ok(format!("rule-{}", digest(&(rule_id, pr_id, evidence_id))?))
}

fn rule_question(
    snapshot: &mut MultiplanSnapshot,
    rule_id: &str,
    evidence_id: &str,
    pr_id: &str,
    prompt: &str,
    labels: &[&str],
) -> Result<String> {
    if labels.len() > MAX_OPTIONS {
        return Err(refused(MultiplanRejection::InvalidQuestion));
    }
    let id = rule_question_id(rule_id, pr_id, evidence_id)?;
    if snapshot.questions.iter().any(|question| question.id == id) {
        return Err(refused(MultiplanRejection::DuplicateQuestion));
    }
    snapshot.questions.push(MultiplanQuestion {
        id: id.clone(),
        multiplan_id: snapshot.multiplan.id.clone(),
        pr_id: Some(pr_id.to_owned()),
        prompt: prompt.to_owned(),
        options: labels
            .iter()
            .enumerate()
            .map(|(index, label)| MultiplanQuestionOption {
                id: option_id(index),
                label: (*label).to_owned(),
            })
            .collect(),
        recommended_option_id: None,
        recommendation_note: None,
        required: true,
        content_hash: String::new(),
        source: MultiplanQuestionSource::Rule,
        rule_id: Some(rule_id.to_owned()),
        state: MultiplanQuestionState::Open,
    });
    Ok(id)
}

fn closed_question_id(pr_id: &str) -> Result<String> {
    rule_question_id(CLOSED_PR_RULE_ID, pr_id, pr_id)
}

pub(crate) fn sync_closed_question(
    snapshot: &mut MultiplanSnapshot,
    pr_id: &str,
    closed: bool,
) -> Result<()> {
    let id = closed_question_id(pr_id)?;
    let Some(index) = snapshot.questions.iter().position(|question| question.id == id) else {
        if closed {
            rule_question(
                snapshot,
                CLOSED_PR_RULE_ID,
                pr_id,
                pr_id,
                CLOSED_PR_PROMPT,
                &CLOSED_PR_OPTIONS,
            )?;
        }
        return Ok(());
    };
    let state = snapshot.questions[index].state;
    if closed && state == MultiplanQuestionState::Withdrawn {
        snapshot.questions[index].state = MultiplanQuestionState::Open;
    } else if !closed
        && matches!(state, MultiplanQuestionState::Open | MultiplanQuestionState::Answered)
    {
        snapshot.questions[index].state = MultiplanQuestionState::Withdrawn;
        snapshot.decisions.retain(|decision| decision.question_id != id);
    }
    Ok(())
}

pub(crate) fn closed_pr_proceeds(snapshot: &MultiplanSnapshot, pr_id: &str) -> Result<bool> {
    let id = closed_question_id(pr_id)?;
    let answered = snapshot
        .questions
        .iter()
        .any(|question| question.id == id && question.state == MultiplanQuestionState::Answered);
    Ok(answered
        && snapshot.decisions.iter().any(|decision| {
            decision.question_id == id
                && decision.option_id == option_id(CLOSED_PR_PROCEED_POSITION)
        }))
}

pub(crate) fn add_scope_question(snapshot: &mut MultiplanSnapshot, pr_id: &str) -> Result<()> {
    let rule = MultiplanQuestionRule::ScopeOnAdd;
    rule_question(snapshot, rule.id(), pr_id, pr_id, rule.prompt(), &rule.options())?;
    Ok(())
}

fn selector_evidence(candidate_keys: &[String]) -> String {
    candidate_keys.join(SELECTOR_EVIDENCE_SEPARATOR)
}

fn selector_proposal_id(pr_id: &str, candidate_keys: &[String]) -> Result<String> {
    Ok(format!("rule-{}", digest(&(SELECTOR_RULE_ID, pr_id, selector_evidence(candidate_keys)))?))
}

pub(crate) fn add_selector_proposal(
    snapshot: &mut MultiplanSnapshot,
    pr_id: &str,
    candidate_keys: &[String],
    candidate_labels: &[String],
) -> Result<()> {
    let id = selector_proposal_id(pr_id, candidate_keys)?;
    withdraw_other_selector_proposals(snapshot, pr_id, Some(&id));
    if let Some(existing) = snapshot.questions.iter_mut().find(|question| question.id == id) {
        if existing.state == MultiplanQuestionState::Withdrawn {
            existing.state = MultiplanQuestionState::Open;
        }
        return Ok(());
    }
    let mut labels: Vec<&str> = candidate_labels.iter().map(String::as_str).collect();
    labels.push(SELECTOR_DECLINE_OPTION);
    rule_question(
        snapshot,
        SELECTOR_RULE_ID,
        &selector_evidence(candidate_keys),
        pr_id,
        SELECTOR_PROMPT,
        &labels,
    )?;
    Ok(())
}

pub(crate) fn withdraw_selector_proposals(snapshot: &mut MultiplanSnapshot, pr_id: &str) {
    withdraw_other_selector_proposals(snapshot, pr_id, None);
}

fn withdraw_other_selector_proposals(
    snapshot: &mut MultiplanSnapshot,
    pr_id: &str,
    keep_id: Option<&str>,
) {
    let mut withdrawn = Vec::new();
    for question in &mut snapshot.questions {
        if question.rule_id.as_deref() == Some(SELECTOR_RULE_ID)
            && question.pr_id.as_deref() == Some(pr_id)
            && Some(question.id.as_str()) != keep_id
            && matches!(
                question.state,
                MultiplanQuestionState::Open | MultiplanQuestionState::Answered
            )
        {
            question.state = MultiplanQuestionState::Withdrawn;
            withdrawn.push(question.id.clone());
        }
    }
    snapshot.decisions.retain(|decision| !withdrawn.contains(&decision.question_id));
}

pub(crate) fn answered_selector_choice(
    snapshot: &MultiplanSnapshot,
    pr_id: &str,
    candidate_keys: &[String],
) -> Result<Option<usize>> {
    let id = selector_proposal_id(pr_id, candidate_keys)?;
    let Some(question) = snapshot
        .questions
        .iter()
        .find(|question| question.id == id && question.state == MultiplanQuestionState::Answered)
    else {
        return Ok(None);
    };
    let Some(decision) = snapshot.decisions.iter().find(|decision| decision.question_id == id)
    else {
        return Ok(None);
    };
    Ok(question.options.iter().position(|option| option.id == decision.option_id))
}

pub fn propose_agent_question(
    store: &SqlStore,
    request: MultiplanAskRequest,
    now_ms: i64,
) -> Result<MultiplanQuestionMutation> {
    add_question(
        store,
        request,
        MultiplanQuestionSource::Agent,
        MultiplanQuestionState::Suggested,
        None,
        None,
        now_ms,
    )
}

pub fn sync_rule_question(
    store: &SqlStore,
    observation: MultiplanRuleObservation,
    now_ms: i64,
) -> Result<Option<MultiplanQuestionMutation>> {
    if !text_valid(&observation.evidence_id, MAX_OPTION_BYTES) {
        return Err(refused(MultiplanRejection::InvalidQuestion));
    }
    let rule_id = observation.rule.id().to_owned();
    let id = rule_question_id(&rule_id, &observation.pr_id, &observation.evidence_id)?;
    let mut snapshot = load_required(store, &observation.multiplan_id)?;
    check_revision(&snapshot, observation.expected_revision)?;
    check_pr(&snapshot, Some(&observation.pr_id))?;
    if let Some(index) = snapshot.questions.iter().position(|question| question.id == id) {
        let state = snapshot.questions[index].state;
        let next = if observation.active {
            if state == MultiplanQuestionState::Withdrawn {
                Some(MultiplanQuestionState::Open)
            } else {
                None
            }
        } else if matches!(state, MultiplanQuestionState::Open | MultiplanQuestionState::Answered) {
            Some(MultiplanQuestionState::Withdrawn)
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
    let request = MultiplanAskRequest {
        multiplan_id: observation.multiplan_id,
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
        MultiplanQuestionSource::Rule,
        MultiplanQuestionState::Open,
        Some(rule_id),
        Some(id),
        now_ms,
    )
    .map(Some)
}

pub fn answer_question(
    store: &SqlStore,
    request: MultiplanAnswerRequest,
    answered_by: &str,
    now_ms: i64,
) -> Result<MultiplanQuestionMutation> {
    if !text_valid(answered_by, MAX_OPTION_BYTES) || !note_valid(&request.note) || now_ms < 0 {
        return Err(refused(MultiplanRejection::InvalidQuestion));
    }
    let mut snapshot = load_required(store, &request.multiplan_id)?;
    check_revision(&snapshot, request.expected_revision)?;
    let index = question_index(&snapshot, &request.question_id, request.pr_id.as_deref())?;
    let question = &snapshot.questions[index];
    check_hash(question, &request.expected_question_hash)?;
    if question.state != MultiplanQuestionState::Open {
        return Err(refused(MultiplanRejection::InvalidState));
    }
    if !question.options.iter().any(|option| option.id == request.option_id) {
        return Err(refused(MultiplanRejection::InvalidOption));
    }
    snapshot.questions[index].state = MultiplanQuestionState::Answered;
    snapshot.decisions.push(MultiplanDecision {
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
    request: MultiplanQuestionTransitionRequest,
    now_ms: i64,
) -> Result<MultiplanQuestionMutation> {
    let mut snapshot = load_required(store, &request.multiplan_id)?;
    check_revision(&snapshot, request.expected_revision)?;
    let index = question_index(&snapshot, &request.question_id, request.pr_id.as_deref())?;
    check_hash(&snapshot.questions[index], &request.expected_question_hash)?;
    if snapshot.questions[index].state != MultiplanQuestionState::Answered {
        return Err(refused(MultiplanRejection::InvalidState));
    }
    snapshot.questions[index].state = MultiplanQuestionState::Open;
    snapshot.decisions.retain(|decision| decision.question_id != request.question_id);
    commit(store, snapshot, request.expected_revision, &request.question_id, now_ms, true)
}

pub fn resolve_suggestion(
    store: &SqlStore,
    request: MultiplanSuggestionResolutionRequest,
    now_ms: i64,
) -> Result<MultiplanQuestionMutation> {
    let transition = request.transition;
    let mut snapshot = load_required(store, &transition.multiplan_id)?;
    check_revision(&snapshot, transition.expected_revision)?;
    let index = question_index(&snapshot, &transition.question_id, transition.pr_id.as_deref())?;
    check_hash(&snapshot.questions[index], &transition.expected_question_hash)?;
    if snapshot.questions[index].source != MultiplanQuestionSource::Agent
        || snapshot.questions[index].state != MultiplanQuestionState::Suggested
    {
        return Err(refused(MultiplanRejection::InvalidState));
    }
    let material_changed = request.resolution == MultiplanSuggestionResolution::Accept;
    snapshot.questions[index].state = match request.resolution {
        MultiplanSuggestionResolution::Accept => MultiplanQuestionState::Open,
        MultiplanSuggestionResolution::Dismiss => MultiplanQuestionState::Withdrawn,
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
