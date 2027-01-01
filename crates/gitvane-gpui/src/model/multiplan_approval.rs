use gitvane_core::cli_provider::CreatedPullRequest;
use shared_errors::Result;
use shared_types::flow::{FlowExecution, FlowExecutionState};
use shared_types::multiplan::{
    MultiplanApprovalState, MultiplanPr, MultiplanPrSource, MultiplanPrStatus,
    MultiplanQuestionState, MultiplanRepositoryState, MultiplanSnapshot,
};
use workspace_runtime::multiplan::approval_states;
use workspace_runtime::multiplan_actions::open_blocker;

use super::{
    PillView, invalid,
    multiplan::missing_pr_for,
    multiplan_panel::{pr_questions, recorded_answer},
};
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
    pub pill: PillView,
    pub revision: String,
    pub content_hash: String,
    pub decisions: Vec<MultiplanDecisionLine>,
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
    pub target: Option<MultiplanBuildTarget>,
    pub summary: Option<MultiplanSummaryView>,
    pub show_confirm: bool,
    pub can_confirm: bool,
    pub confirmed: bool,
    pub reason: Option<String>,
    pub can_approve: bool,
    pub can_start: bool,
    pub can_open_pr: bool,
    pub open_pr_armed: bool,
    pub can_refresh: bool,
}

fn state_pill(state: MultiplanApprovalState) -> PillView {
    let (label, tone) = match state {
        MultiplanApprovalState::Pending => (copy::MULTIPLAN_APPROVAL_PENDING, BadgeTone::Neutral),
        MultiplanApprovalState::Changed => (copy::MULTIPLAN_APPROVAL_CHANGED, BadgeTone::Warning),
        MultiplanApprovalState::Approved => (copy::COMMON_APPROVED, BadgeTone::Success),
    };
    PillView::new(label, tone)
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
    let decisions = pr_questions(snapshot, pr)
        .filter(|question| {
            !matches!(
                question.state,
                MultiplanQuestionState::Suggested | MultiplanQuestionState::Withdrawn
            )
        })
        .map(|question| {
            let (answer, note) = recorded_answer(snapshot, question);
            MultiplanDecisionLine { prompt: question.prompt.clone(), answer, note }
        })
        .collect();
    MultiplanSummaryView {
        pill: state_pill(state),
        revision: snapshot.multiplan.revision.to_string(),
        content_hash: pr.content_hash.clone(),
        decisions,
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
    let fixed = match selection {
        _ if busy => copy::MULTIPLAN_APPROVE_BUSY,
        None => copy::MULTIPLAN_APPROVE_NEEDS_PR,
        Some((pr, _)) if matches!(pr.status, MultiplanPrStatus::Merged) => {
            copy::MULTIPLAN_APPROVE_MERGED
        }
        Some((pr, _)) if matches!(pr.status, MultiplanPrStatus::Closed) => {
            copy::MULTIPLAN_APPROVE_CLOSED
        }
        Some((_, MultiplanApprovalState::Approved)) => copy::MULTIPLAN_APPROVE_ALREADY,
        Some((pr, _)) if !available(pr) => copy::MULTIPLAN_APPROVE_UNAVAILABLE,
        Some(_) if !has_target => {
            return Some(copy::multiplan_approve_branch(copy::GIT_LOCAL_BRANCH_PREFIX));
        }
        Some(_) if !confirmed => copy::MULTIPLAN_APPROVE_NEEDS_CONFIRMATION,
        Some(_) => return None,
    };
    Some(fixed.to_owned())
}

impl MultiplanApprovalView {
    pub fn build(
        snapshot: &MultiplanSnapshot,
        selected: Option<&str>,
        confirmed: bool,
        open_pr_armed: bool,
        busy: bool,
        derived: Option<&(String, String)>,
    ) -> Result<Self> {
        let states = approval_states(snapshot)?;
        let selection = selected
            .and_then(|id| snapshot.prs.iter().find(|pr| pr.id == id))
            .map(|pr| {
                states
                    .iter()
                    .find(|entry| entry.pr_id == pr.id)
                    .map(|entry| (pr, entry.state))
                    .ok_or_else(|| missing_pr_for(&pr.id))
            })
            .transpose()?;
        let branch = selection.and_then(|(pr, _)| {
            local_target_branch(pr).or_else(|| {
                derived.filter(|(key, _)| *key == pr.key).map(|(_, branch)| branch.clone())
            })
        });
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
                                | MultiplanPrStatus::Closed
                                | MultiplanPrStatus::ReadyMerge
                        )
                }),
            can_open_pr: can_build
                && selection.is_some_and(|(pr, _)| open_blocker(snapshot, pr).is_none()),
            open_pr_armed,
            can_refresh: !busy,
            reason,
            target,
        })
    }
}

pub fn ensure_pull_request_created(created: &CreatedPullRequest) -> Result<()> {
    match (created.confirmed, created.detail.as_deref()) {
        (true, _) => Ok(()),
        (false, Some(detail)) => Err(invalid(detail)),
        (false, None) => Err(invalid(copy::COMMON_COULD_NOT_OPEN_THE_PULL_REQUEST.as_str())),
    }
}

pub fn ensure_build_started(execution: &FlowExecution) -> Result<()> {
    match execution.state {
        FlowExecutionState::Rejected
        | FlowExecutionState::NeedsAttention
        | FlowExecutionState::Unavailable
        | FlowExecutionState::Interrupted
        | FlowExecutionState::WaitingGateRetry => {
            Err(invalid(copy::MULTIPLAN_BUILD_FAILED.as_str()))
        }
        FlowExecutionState::Running
        | FlowExecutionState::WaitingReview
        | FlowExecutionState::WaitingDelivery
        | FlowExecutionState::Completed
        | FlowExecutionState::Stopped => Ok(()),
    }
}
