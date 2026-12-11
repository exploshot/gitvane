use std::collections::HashSet;

use providers::contract::time::Clock;
use shared_errors::Error;
use shared_types::outbox::{
    OutboxAnchorResolution, OutboxConflictReason, OutboxEntry, OutboxOperation, OutboxState,
};
use store::{PULL_REQUEST_TABLE, PullRequestRecord, PullRequestState, RecordId};

use crate::review_drafts::ReviewProviderFuture;

pub enum SendOutcome {
    Confirmed,
    Unconfirmed,
    Rejected,
}

pub enum DeliveryPresence {
    Delivered,
    NotDelivered,
    Undetermined,
}

pub enum AnchorFate {
    Resolvable,
    Unresolvable,
}

pub trait OutboxProvider {
    fn send<'a>(&'a self, entry: &'a OutboxEntry) -> ReviewProviderFuture<'a, SendOutcome>;

    fn delivery<'a>(&'a self, entry: &'a OutboxEntry)
    -> ReviewProviderFuture<'a, DeliveryPresence>;

    fn anchor<'a>(
        &'a self,
        entry: &'a OutboxEntry,
        current_head: &'a str,
    ) -> ReviewProviderFuture<'a, AnchorFate>;
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct ReplayReport {
    pub sent: Vec<String>,
    pub conflicts: Vec<(String, OutboxConflictReason)>,
    pub uncertain: Vec<String>,
}

impl ReplayReport {
    pub fn absorb(&mut self, other: Self) {
        self.sent.extend(other.sent);
        self.conflicts.extend(other.conflicts);
        self.uncertain.extend(other.uncertain);
    }
}

const PULL_REQUEST_ABSENT: &str = "outbox replay found no synced pull request";

fn conflict_reason(
    entry: &OutboxEntry,
    record: &PullRequestRecord,
) -> Option<OutboxConflictReason> {
    if !entry.operation.is_approval() {
        return None;
    }
    if matches!(record.state, PullRequestState::Merged | PullRequestState::Closed) {
        return Some(OutboxConflictReason::Closed);
    }
    (entry.expected_head != record.head_oid.as_str()).then_some(OutboxConflictReason::ForcePushed)
}

async fn move_entry(
    store: &store::SqlStore,
    clock: &dyn Clock,
    entry: &OutboxEntry,
    next: OutboxState,
) -> Result<(), Error> {
    store
        .transition_outbox(
            entry.pull_request_id.clone(),
            entry.idempotency_key.clone(),
            entry.state,
            next,
            clock.unix_seconds()?,
        )
        .await?;
    Ok(())
}

async fn advance(
    store: &store::SqlStore,
    clock: &dyn Clock,
    entry: &OutboxEntry,
    next: OutboxState,
) -> Result<(), Error> {
    if matches!(entry.operation, OutboxOperation::ReviewDraft { .. }) {
        return Ok(());
    }
    move_entry(store, clock, entry, next).await
}

fn at(entry: &OutboxEntry, state: OutboxState) -> OutboxEntry {
    OutboxEntry { state, ..entry.clone() }
}

fn hold_thread(held_threads: &mut HashSet<String>, entry: &OutboxEntry) {
    if let Some(thread) = entry.operation.thread_id() {
        held_threads.insert(thread.to_owned());
    }
}

pub async fn resolve_outbox_anchor(
    store: &store::SqlStore,
    pull_request_id: &str,
    idempotency_key: &str,
    resolution: OutboxAnchorResolution,
) -> Result<OutboxEntry, Error> {
    let record =
        store.find_pull_request(RecordId::parse(pull_request_id)?).await?.ok_or_else(|| {
            Error::RecordNotFound {
                table: PULL_REQUEST_TABLE,
                detail: format!("{PULL_REQUEST_ABSENT}: {pull_request_id}"),
            }
        })?;
    store
        .resolve_outbox_anchor(
            pull_request_id.to_owned(),
            idempotency_key.to_owned(),
            resolution,
            record.head_oid.as_str().to_owned(),
        )
        .await
}

pub async fn replay_outbox(
    store: &store::SqlStore,
    provider: &impl OutboxProvider,
    clock: &dyn Clock,
    pull_request_id: &str,
) -> Result<ReplayReport, Error> {
    let record =
        store.find_pull_request(RecordId::parse(pull_request_id)?).await?.ok_or_else(|| {
            Error::RecordNotFound {
                table: PULL_REQUEST_TABLE,
                detail: format!("{PULL_REQUEST_ABSENT}: {pull_request_id}"),
            }
        })?;
    let entries = store.list_outbox(pull_request_id.to_owned()).await?;
    let mut report = ReplayReport::default();
    let mut held_threads: HashSet<String> = HashSet::new();
    for entry in entries {
        let mut entry = entry;
        if let Some(thread) = entry.operation.thread_id() {
            if held_threads.contains(thread) {
                continue;
            }
            if matches!(entry.state, OutboxState::Conflict(_)) {
                held_threads.insert(thread.to_owned());
                continue;
            }
        }
        let is_draft = matches!(entry.operation, OutboxOperation::ReviewDraft { .. });
        if is_draft && matches!(entry.state, OutboxState::Queued | OutboxState::Sending) {
            continue;
        }
        if entry.state == OutboxState::Sending {
            move_entry(store, clock, &entry, OutboxState::Uncertain).await?;
            entry = at(&entry, OutboxState::Uncertain);
        }
        if entry.state == OutboxState::Uncertain {
            match provider.delivery(&entry).await? {
                DeliveryPresence::Delivered => {
                    advance(store, clock, &entry, OutboxState::Sent).await?;
                    report.sent.push(entry.idempotency_key);
                    continue;
                }
                DeliveryPresence::NotDelivered => {
                    advance(store, clock, &entry, OutboxState::Queued).await?;
                    entry = at(&entry, OutboxState::Queued);
                }
                DeliveryPresence::Undetermined => {
                    if is_draft {
                        continue;
                    }
                    report.uncertain.push(entry.idempotency_key);
                    break;
                }
            }
        }
        if is_draft || entry.state != OutboxState::Queued {
            continue;
        }
        let mut reason = conflict_reason(&entry, &record);
        let head_moved = entry.expected_head != record.head_oid.as_str();
        if reason.is_none() && head_moved && entry.operation.is_anchored() {
            let fate = provider.anchor(&entry, record.head_oid.as_str()).await?;
            if matches!(fate, AnchorFate::Unresolvable) {
                reason = Some(OutboxConflictReason::OutdatedAnchor);
            }
        }
        if let Some(reason) = reason {
            move_entry(store, clock, &entry, OutboxState::Conflict(reason)).await?;
            hold_thread(&mut held_threads, &entry);
            report.conflicts.push((entry.idempotency_key, reason));
            continue;
        }
        advance(store, clock, &entry, OutboxState::Sending).await?;
        let sending = at(&entry, OutboxState::Sending);
        match provider.send(&sending).await {
            Ok(SendOutcome::Confirmed) => {
                advance(store, clock, &sending, OutboxState::Sent).await?;
                report.sent.push(entry.idempotency_key);
            }
            Ok(SendOutcome::Rejected) => {
                let rejected = OutboxState::Conflict(OutboxConflictReason::Rejected);
                advance(store, clock, &sending, rejected).await?;
                hold_thread(&mut held_threads, &entry);
                report.conflicts.push((entry.idempotency_key, OutboxConflictReason::Rejected));
            }
            Ok(SendOutcome::Unconfirmed) => {
                advance(store, clock, &sending, OutboxState::Uncertain).await?;
                report.uncertain.push(entry.idempotency_key);
                break;
            }
            Err(failure) => {
                advance(store, clock, &sending, OutboxState::Uncertain).await?;
                return Err(failure);
            }
        }
    }
    Ok(report)
}
