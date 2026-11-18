use shared_errors::{Error, Result};
use shared_types::flow::{FlowExecution, FlowExecutionState};
use shared_types::multiplan::{
    MultiplanApprovalState, MultiplanPr, MultiplanPrSource, MultiplanPrStatus,
    MultiplanQuestionState, MultiplanRepositoryState, MultiplanSnapshot, MultiplanVerifyLocation,
};
use workspace_runtime::multiplan::approval_states;

use super::{MultiplanChoice, PillView};
use crate::atoms::BadgeTone;
use crate::copy;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanDecisionLine {
    pub prompt: String,
    pub answer: Option<String>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanSummaryView {
    pub heading: String,
    pub pill: PillView,
    pub revision: String,
    pub content_hash: String,
    pub decisions: Vec<MultiplanDecisionLine>,
    pub steps: Vec<String>,
    pub checks: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanBuildTarget {
    pub multiplan_id: String,
    pub pr_key: String,
    pub repository_id: String,
    pub target_branch: String,
    pub revision: i64,
    pub content_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiplanApprovalView {
    pub counts: String,
    pub choices: Vec<MultiplanChoice>,
    pub target: Option<MultiplanBuildTarget>,
    pub summary: Option<MultiplanSummaryView>,
    pub show_confirm: bool,
    pub can_confirm: bool,
    pub confirmed: bool,
    pub reason: Option<String>,
    pub can_approve: bool,
    pub can_start: bool,
    pub can_refresh: bool,
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn state_pill(state: MultiplanApprovalState) -> PillView {
    let (label, tone) = match state {
        MultiplanApprovalState::Pending => (copy::MULTIPLAN_APPROVAL_PENDING, BadgeTone::Neutral),
        MultiplanApprovalState::Changed => (copy::MULTIPLAN_APPROVAL_CHANGED, BadgeTone::Warning),
        MultiplanApprovalState::Approved => (copy::MULTIPLAN_APPROVAL_APPROVED, BadgeTone::Success),
    };
    PillView { label: label.to_owned(), tone }
}

fn location_label(location: MultiplanVerifyLocation) -> &'static str {
    match location {
        MultiplanVerifyLocation::Unit => copy::MULTIPLAN_VERIFY_UNIT,
        MultiplanVerifyLocation::Sandbox => copy::MULTIPLAN_VERIFY_SANDBOX,
        MultiplanVerifyLocation::PrCi => copy::MULTIPLAN_VERIFY_PR_CI,
        MultiplanVerifyLocation::ReviewEnv => copy::MULTIPLAN_VERIFY_REVIEW_ENV,
        MultiplanVerifyLocation::Hardware => copy::MULTIPLAN_VERIFY_HARDWARE,
        MultiplanVerifyLocation::UpstreamCi => copy::MULTIPLAN_VERIFY_UPSTREAM_CI,
    }
}

fn local_target_branch(pr: &MultiplanPr) -> Option<String> {
    match &pr.source {
        MultiplanPrSource::Local { branch_ref }
            if branch_ref.starts_with(copy::GIT_LOCAL_BRANCH_PREFIX) =>
        {
            Some(branch_ref.clone())
        }
        MultiplanPrSource::Local { .. } | MultiplanPrSource::Provider { .. } => None,
    }
}

fn summary(
    snapshot: &MultiplanSnapshot,
    pr: &MultiplanPr,
    state: MultiplanApprovalState,
) -> MultiplanSummaryView {
    let decisions = snapshot
        .questions
        .iter()
        .filter(|question| {
            question.pr_id.as_deref() == Some(pr.id.as_str())
                && !matches!(
                    question.state,
                    MultiplanQuestionState::Suggested | MultiplanQuestionState::Withdrawn
                )
        })
        .map(|question| {
            let decision = snapshot.decisions.iter().find(|decision| {
                decision.question_id == question.id
                    && decision.question_content_hash == question.content_hash
            });
            let option = decision.and_then(|decision| {
                question.options.iter().find(|option| option.id == decision.option_id)
            });
            MultiplanDecisionLine {
                prompt: question.prompt.clone(),
                answer: option.map(|option| option.label.clone()),
                note: decision.and_then(|decision| decision.note.clone()),
            }
        })
        .collect();
    MultiplanSummaryView {
        heading: copy::multiplan_pr_choice(&pr.key, &pr.title),
        pill: state_pill(state),
        revision: snapshot.multiplan.revision.to_string(),
        content_hash: pr.content_hash.clone(),
        decisions,
        steps: pr.steps.iter().map(|step| step.label.clone()).collect(),
        checks: pr
            .verify_checks
            .iter()
            .map(|check| {
                copy::multiplan_check_line(&check.label, location_label(check.where_to_run))
            })
            .collect(),
    }
}

fn available(pr: &MultiplanPr) -> bool {
    matches!(pr.repository_state, MultiplanRepositoryState::Available)
}

fn approve_reason(
    busy: bool,
    selection: Option<(&MultiplanPr, MultiplanApprovalState)>,
    has_target: bool,
    confirmed: bool,
) -> Option<String> {
    if busy {
        return Some(copy::MULTIPLAN_APPROVE_BUSY.to_owned());
    }
    let Some((pr, state)) = selection else {
        return Some(copy::MULTIPLAN_APPROVE_NEEDS_PR.to_owned());
    };
    if matches!(pr.status, MultiplanPrStatus::Merged) {
        return Some(copy::MULTIPLAN_APPROVE_MERGED.to_owned());
    }
    if matches!(state, MultiplanApprovalState::Approved) {
        return Some(copy::MULTIPLAN_APPROVE_ALREADY.to_owned());
    }
    if !available(pr) {
        return Some(copy::MULTIPLAN_APPROVE_UNAVAILABLE.to_owned());
    }
    if !has_target {
        return Some(copy::multiplan_approve_branch(copy::GIT_LOCAL_BRANCH_PREFIX));
    }
    (!confirmed).then(|| copy::MULTIPLAN_APPROVE_NEEDS_CONFIRMATION.to_owned())
}

impl MultiplanApprovalView {
    pub fn build(
        snapshot: &MultiplanSnapshot,
        selected: Option<&str>,
        confirmed: bool,
        busy: bool,
    ) -> Result<Self> {
        let states = approval_states(snapshot)?;
        let count = |wanted| states.iter().filter(|entry| entry.state == wanted).count();
        let selection = selected
            .and_then(|id| snapshot.prs.iter().find(|pr| pr.id == id))
            .map(|pr| {
                states
                    .iter()
                    .find(|entry| entry.pr_id == pr.id)
                    .map(|entry| (pr, entry.state))
                    .ok_or_else(|| invalid(copy::MULTIPLAN_MISSING_PR))
            })
            .transpose()?;
        let branch = selection.and_then(|(pr, _)| local_target_branch(pr));
        let target = selection.zip(branch).map(|((pr, _), target_branch)| MultiplanBuildTarget {
            multiplan_id: snapshot.multiplan.id.clone(),
            pr_key: pr.key.clone(),
            repository_id: pr.repository_id.clone(),
            target_branch,
            revision: snapshot.multiplan.revision,
            content_hash: pr.content_hash.clone(),
        });
        let can_build = !busy && target.is_some() && selection.is_some_and(|(pr, _)| available(pr));
        let reason = approve_reason(busy, selection, target.is_some(), confirmed);
        Ok(Self {
            counts: copy::multiplan_approval_counts(
                count(MultiplanApprovalState::Pending),
                count(MultiplanApprovalState::Changed),
                count(MultiplanApprovalState::Approved),
            ),
            choices: snapshot
                .prs
                .iter()
                .map(|pr| MultiplanChoice {
                    id: pr.id.clone(),
                    title: copy::multiplan_pr_choice(&pr.key, &pr.title),
                    active: selected == Some(pr.id.as_str()),
                })
                .collect(),
            summary: selection.map(|(pr, state)| summary(snapshot, pr, state)),
            show_confirm: selection
                .is_some_and(|(_, state)| state != MultiplanApprovalState::Approved),
            can_confirm: can_build,
            confirmed,
            can_approve: reason.is_none(),
            can_start: can_build
                && selection.is_some_and(|(pr, state)| {
                    matches!(state, MultiplanApprovalState::Approved)
                        && !matches!(
                            pr.status,
                            MultiplanPrStatus::InProgress
                                | MultiplanPrStatus::Merged
                                | MultiplanPrStatus::ReadyMerge
                        )
                }),
            can_refresh: !busy,
            reason,
            target,
        })
    }
}

pub fn ensure_build_started(execution: &FlowExecution) -> Result<()> {
    match execution.state {
        FlowExecutionState::Rejected
        | FlowExecutionState::NeedsAttention
        | FlowExecutionState::Unavailable
        | FlowExecutionState::Interrupted
        | FlowExecutionState::WaitingGateRetry => Err(invalid(copy::MULTIPLAN_BUILD_FAILED)),
        FlowExecutionState::Running
        | FlowExecutionState::WaitingReview
        | FlowExecutionState::WaitingDelivery
        | FlowExecutionState::Completed
        | FlowExecutionState::Stopped => Ok(()),
    }
}
