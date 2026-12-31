use gpui::App;
use shared_types::outbox::{
    OutboxAnchorResolution, OutboxConflictReason, OutboxEntry, OutboxOperation, OutboxState,
};
use shared_types::provider::ProviderReviewAction;
use workspace_runtime::pull_request_snapshot_remote::PullRequestSnapshotOperation;

use crate::clipboard::copy_to_clipboard;
use crate::copy;
use crate::model::PullRequestRowView;

#[derive(Debug, Clone)]
pub struct OutboxConflictView {
    pub idempotency_key: String,
    pub summary: String,
    pub reason: &'static str,
    pub review: bool,
    pub actions: Vec<(OutboxIntent, &'static str)>,
}

#[derive(Debug, Clone)]
pub enum OutboxIntent {
    Run(PullRequestSnapshotOperation),
    Copy(String),
    AskDiscard(String),
    KeepEntry,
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
    entries: Vec<OutboxEntry>,
    asking: Option<String>,
    views: Vec<OutboxConflictView>,
    generation: u64,
}

impl OutboxList {
    pub fn begin(&mut self, key: OutboxKey) -> u64 {
        if self.key.as_ref() != Some(&key) {
            self.clear();
        }
        self.key = Some(key);
        self.generation += 1;
        self.generation
    }

    pub fn clear(&mut self) {
        self.key = None;
        self.entries.clear();
        self.asking = None;
        self.views.clear();
    }

    pub fn holds(&self, key: &OutboxKey) -> bool {
        self.key.as_ref() == Some(key)
    }

    pub fn admits(&self, generation: u64) -> bool {
        generation == self.generation
    }

    pub fn set(&mut self, entries: &[OutboxEntry]) {
        self.entries = entries.to_vec();
        self.show();
    }

    pub fn apply(
        &mut self,
        intent: OutboxIntent,
        cx: &mut App,
    ) -> Option<PullRequestSnapshotOperation> {
        let (asking, operation) = match intent {
            OutboxIntent::Copy(text) => {
                copy_to_clipboard(text, copy::COPIED_TEXT.as_str(), cx);
                return None;
            }
            OutboxIntent::Run(operation) => (None, Some(operation)),
            OutboxIntent::AskDiscard(key) => (Some(key), None),
            OutboxIntent::KeepEntry => (None, None),
        };
        self.asking = asking;
        self.show();
        operation
    }

    fn show(&mut self) {
        let asking = self.asking.as_deref();
        self.views = self.entries.iter().filter_map(|entry| entry_view(entry, asking)).collect();
    }

    pub fn views(&self) -> &[OutboxConflictView] {
        &self.views
    }
}

fn reason_label(reason: OutboxConflictReason) -> ::texts::Text {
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

pub fn review_waits(entries: &[OutboxEntry]) -> bool {
    entries.iter().any(|entry| matches!(entry.operation, OutboxOperation::Review(_)))
}

fn text(operation: &OutboxOperation) -> Option<&str> {
    let body = match operation {
        OutboxOperation::Comment(request) => &request.body,
        OutboxOperation::Reply(request) => &request.body,
        OutboxOperation::Review(request) => &request.body,
        OutboxOperation::ResolveThread(_)
        | OutboxOperation::PullRequestAction(_)
        | OutboxOperation::ReviewDraft { .. } => return None,
    };
    (!body.is_empty()).then_some(body.as_str())
}

fn summary(operation: &OutboxOperation) -> String {
    let kind = match operation {
        OutboxOperation::Comment(_) | OutboxOperation::Reply(_) => None,
        OutboxOperation::ResolveThread(_) => Some(copy::OUTBOX_KIND_RESOLVE_THREAD),
        OutboxOperation::Review(request) => Some(match request.action {
            ProviderReviewAction::Comment => copy::OUTBOX_KIND_REVIEW,
            ProviderReviewAction::Approve => copy::OUTBOX_KIND_APPROVAL,
            ProviderReviewAction::RequestChanges => copy::OUTBOX_KIND_CHANGE_REQUEST,
        }),
        OutboxOperation::PullRequestAction(_) => Some(copy::OUTBOX_KIND_PULL_REQUEST_ACTION),
        OutboxOperation::ReviewDraft { .. } => Some(copy::OUTBOX_KIND_REVIEW_DRAFT),
    };
    kind.map(|text| text.as_str()).into_iter().chain(text(operation)).collect::<Vec<_>>().join("\n")
}

fn actions(entry: &OutboxEntry, asking: bool) -> Vec<(OutboxIntent, &'static str)> {
    let pull_request_id = &entry.pull_request_id;
    let idempotency_key = &entry.idempotency_key;
    let discard = PullRequestSnapshotOperation::OutboxDiscard {
        pull_request_id: pull_request_id.clone(),
        idempotency_key: idempotency_key.clone(),
    };
    if asking {
        return vec![
            (OutboxIntent::Run(discard), copy::OUTBOX_DISCARD.as_str()),
            (OutboxIntent::KeepEntry, copy::OUTBOX_KEEP.as_str()),
        ];
    }
    let copied = text(&entry.operation)
        .map(|body| (OutboxIntent::Copy(body.to_owned()), copy::OUTBOX_COPY_TEXT.as_str()));
    let mut actions: Vec<_> = copied.into_iter().collect();
    if matches!(entry.state, OutboxState::Conflict(_)) {
        if entry.operation.is_anchored() {
            for (resolution, label) in [
                (OutboxAnchorResolution::ReAnchor, copy::OUTBOX_RE_ANCHOR.as_str()),
                (OutboxAnchorResolution::SendAsGeneral, copy::OUTBOX_SEND_AS_GENERAL.as_str()),
            ] {
                let resolve = PullRequestSnapshotOperation::OutboxResolve {
                    pull_request_id: pull_request_id.clone(),
                    idempotency_key: idempotency_key.clone(),
                    resolution,
                };
                actions.push((OutboxIntent::Run(resolve), label));
            }
        }
        let retry = PullRequestSnapshotOperation::OutboxRetry {
            pull_request_id: pull_request_id.clone(),
            idempotency_key: idempotency_key.clone(),
        };
        actions.push((OutboxIntent::Run(retry), copy::OUTBOX_RETRY.as_str()));
    }
    actions
        .push((OutboxIntent::AskDiscard(idempotency_key.clone()), copy::OUTBOX_DISCARD.as_str()));
    actions
}

fn entry_view(entry: &OutboxEntry, asking: Option<&str>) -> Option<OutboxConflictView> {
    let reason = match entry.state {
        OutboxState::Sent | OutboxState::Conflict(OutboxConflictReason::Discarded) => return None,
        OutboxState::Queued | OutboxState::Sending
            if matches!(entry.operation, OutboxOperation::ReviewDraft { .. }) =>
        {
            return None;
        }
        OutboxState::Queued => copy::OUTBOX_WAITING,
        OutboxState::Sending | OutboxState::Uncertain => copy::OUTBOX_UNKNOWN,
        OutboxState::Conflict(reason) => reason_label(reason),
    };
    let asking = asking == Some(entry.idempotency_key.as_str());
    let question = match entry.state {
        OutboxState::Sending | OutboxState::Uncertain => copy::OUTBOX_DISCARD_UNKNOWN_QUESTION,
        _ => copy::OUTBOX_DISCARD_QUESTION,
    };
    Some(OutboxConflictView {
        idempotency_key: entry.idempotency_key.clone(),
        summary: summary(&entry.operation),
        reason: if asking { question.as_str() } else { reason.as_str() },
        review: matches!(entry.operation, OutboxOperation::Review(_)),
        actions: actions(entry, asking),
    })
}
