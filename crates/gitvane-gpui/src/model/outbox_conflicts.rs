use shared_types::outbox::{
    OutboxAnchorResolution, OutboxConflictReason, OutboxEntry, OutboxOperation, OutboxState,
};
use workspace_runtime::pull_request_snapshot_remote::PullRequestSnapshotOperation;

use crate::copy;
use crate::model::PullRequestRowView;

#[derive(Debug, Clone)]
pub struct OutboxConflictView {
    pub idempotency_key: String,
    pub summary: String,
    pub reason: &'static str,
    pub actions: Vec<(PullRequestSnapshotOperation, &'static str)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxKey {
    pub connection_id: String,
    pub repository_remote_id: String,
    pub number: u64,
}

impl OutboxKey {
    pub fn of(row: &PullRequestRowView) -> Self {
        Self {
            connection_id: row.connection_id.clone(),
            repository_remote_id: row.repository_remote_id.clone(),
            number: row.number,
        }
    }
}

#[derive(Debug, Default)]
pub struct OutboxList {
    key: Option<OutboxKey>,
    views: Vec<OutboxConflictView>,
    generation: u64,
}

impl OutboxList {
    pub fn begin(&mut self, key: OutboxKey) -> u64 {
        if self.key.as_ref() != Some(&key) {
            self.views.clear();
        }
        self.key = Some(key);
        self.generation += 1;
        self.generation
    }

    pub fn clear(&mut self) {
        self.key = None;
        self.views.clear();
    }

    pub fn holds(&self, key: &OutboxKey) -> bool {
        self.key.as_ref() == Some(key)
    }

    pub fn admits(&self, generation: u64) -> bool {
        generation == self.generation
    }

    pub fn set(&mut self, entries: &[OutboxEntry]) {
        self.views = outbox_conflict_views(entries);
    }

    pub fn views(&self) -> &[OutboxConflictView] {
        &self.views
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

fn actions(entry: &OutboxEntry) -> Vec<(PullRequestSnapshotOperation, &'static str)> {
    let pull_request_id = &entry.pull_request_id;
    let idempotency_key = &entry.idempotency_key;
    let resolve = |resolution, label| {
        (
            PullRequestSnapshotOperation::OutboxResolve {
                pull_request_id: pull_request_id.clone(),
                idempotency_key: idempotency_key.clone(),
                resolution,
            },
            label,
        )
    };
    let anchored = entry.operation.is_anchored().then(|| {
        [
            resolve(OutboxAnchorResolution::ReAnchor, copy::OUTBOX_RE_ANCHOR),
            resolve(OutboxAnchorResolution::SendAsGeneral, copy::OUTBOX_SEND_AS_GENERAL),
        ]
    });
    anchored
        .into_iter()
        .flatten()
        .chain([
            (
                PullRequestSnapshotOperation::OutboxRetry {
                    pull_request_id: pull_request_id.clone(),
                    idempotency_key: idempotency_key.clone(),
                },
                copy::OUTBOX_RETRY,
            ),
            (
                PullRequestSnapshotOperation::OutboxDiscard {
                    pull_request_id: pull_request_id.clone(),
                    idempotency_key: idempotency_key.clone(),
                },
                copy::OUTBOX_DISCARD,
            ),
        ])
        .collect()
}

fn outbox_conflict_views(entries: &[OutboxEntry]) -> Vec<OutboxConflictView> {
    entries
        .iter()
        .filter_map(|entry| match entry.state {
            OutboxState::Conflict(reason) if reason != OutboxConflictReason::Discarded => {
                Some(OutboxConflictView {
                    idempotency_key: entry.idempotency_key.clone(),
                    summary: summary(&entry.operation),
                    reason: reason_label(reason),
                    actions: actions(entry),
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
