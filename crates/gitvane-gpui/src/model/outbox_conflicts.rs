use shared_types::outbox::{OutboxConflictReason, OutboxEntry, OutboxOperation, OutboxState};

use crate::copy;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutboxResolution {
    ReAnchor,
    SendAsGeneral,
    Retry,
    Discard,
}

impl OutboxResolution {
    pub fn label(self) -> &'static str {
        match self {
            Self::ReAnchor => copy::OUTBOX_RE_ANCHOR,
            Self::SendAsGeneral => copy::OUTBOX_SEND_AS_GENERAL,
            Self::Retry => copy::OUTBOX_RETRY,
            Self::Discard => copy::OUTBOX_DISCARD,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxAction {
    pub pull_request_id: String,
    pub idempotency_key: String,
    pub resolution: OutboxResolution,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxConflictView {
    pub pull_request_id: String,
    pub idempotency_key: String,
    pub summary: String,
    pub reason: &'static str,
    pub resolutions: Vec<OutboxResolution>,
}

impl OutboxConflictView {
    pub fn actions(&self) -> Vec<(OutboxAction, &'static str)> {
        self.resolutions
            .iter()
            .map(|resolution| {
                (
                    OutboxAction {
                        pull_request_id: self.pull_request_id.clone(),
                        idempotency_key: self.idempotency_key.clone(),
                        resolution: *resolution,
                    },
                    resolution.label(),
                )
            })
            .collect()
    }
}

fn reason_label(reason: OutboxConflictReason) -> &'static str {
    match reason {
        OutboxConflictReason::HeadMoved => copy::OUTBOX_REASON_HEAD_MOVED,
        OutboxConflictReason::OutdatedAnchor => copy::OUTBOX_REASON_OUTDATED_ANCHOR,
        OutboxConflictReason::ForcePushed => copy::OUTBOX_REASON_FORCE_PUSHED,
        OutboxConflictReason::Closed => copy::OUTBOX_REASON_CLOSED,
        OutboxConflictReason::Discarded => copy::OUTBOX_REASON_DISCARDED,
        OutboxConflictReason::Rejected => copy::OUTBOX_REASON_REJECTED,
        OutboxConflictReason::Validation => copy::OUTBOX_REASON_VALIDATION,
    }
}

fn summary(operation: &OutboxOperation) -> String {
    match operation {
        OutboxOperation::Comment(request) => request.body.clone(),
        OutboxOperation::Reply(request) => request.body.clone(),
        OutboxOperation::ResolveThread(_) => copy::OUTBOX_KIND_RESOLVE_THREAD.to_owned(),
        OutboxOperation::Review(_) => copy::OUTBOX_KIND_REVIEW.to_owned(),
        OutboxOperation::PullRequestAction(_) => copy::OUTBOX_KIND_PULL_REQUEST_ACTION.to_owned(),
        OutboxOperation::ReviewDraft { .. } => copy::OUTBOX_KIND_REVIEW_DRAFT.to_owned(),
    }
}

fn resolutions(operation: &OutboxOperation) -> Vec<OutboxResolution> {
    let anchored = operation
        .is_anchored()
        .then_some([OutboxResolution::ReAnchor, OutboxResolution::SendAsGeneral]);
    anchored
        .into_iter()
        .flatten()
        .chain([OutboxResolution::Retry, OutboxResolution::Discard])
        .collect()
}

pub fn outbox_conflict_views(entries: &[OutboxEntry]) -> Vec<OutboxConflictView> {
    entries
        .iter()
        .filter_map(|entry| match entry.state {
            OutboxState::Conflict(reason) if reason != OutboxConflictReason::Discarded => {
                Some(OutboxConflictView {
                    pull_request_id: entry.pull_request_id.clone(),
                    idempotency_key: entry.idempotency_key.clone(),
                    summary: summary(&entry.operation),
                    reason: reason_label(reason),
                    resolutions: resolutions(&entry.operation),
                })
            }
            OutboxState::Queued
            | OutboxState::Sending
            | OutboxState::Uncertain
            | OutboxState::Conflict(_)
            | OutboxState::Sent => None,
        })
        .collect()
}
