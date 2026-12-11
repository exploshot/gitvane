use shared_errors::{Error, Result};
use shared_types::outbox::{
    OutboxAnchorResolution, OutboxConflictReason, OutboxEnqueue, OutboxEntry, OutboxOperation,
    OutboxState,
};

use crate::SqlStore;
use crate::engine::{
    OUTBOX_OPERATIONS, OUTBOX_SEQUENCES_BY_IDEMPOTENCY_KEY, RecordKey, RecordVersion, Snapshot,
    WriteSet,
};
use crate::sql::{
    RecordId, ReviewDraftRecord,
    store::{
        find_review_draft, list_pull_requests, list_review_drafts_for_pull_request,
        stage_review_draft_transition,
    },
};

pub const OUTBOX_TABLE: &str = "outbox_operations";
pub const OUTBOX_PER_PULL_REQUEST_LIMIT: usize = 1_000;
const EMPTY_FIELD: &str = "outbox pull request id, idempotency key and expected head must be set";
const LEGACY_KIND_ENQUEUE: &str = "review drafts enter the outbox through the draft store";
const LEGACY_SUBMISSION_START: &str =
    "review draft submission starts through the draft store, which reads the provider clock";
const LIMIT_REACHED: &str = "outbox holds too many operations for this pull request";
const UNKNOWN_OPERATION: &str = "no outbox operation carries this idempotency key";
const HEAD_DISAGREES: &str = "outbox expected head disagrees with the operation's expected head";
const CODEC_ENCODE: &str = "encode";
const CODEC_DECODE: &str = "decode";

fn pull_request_prefix(pull_request_id: &str) -> RecordKey {
    RecordKey::new().text(pull_request_id)
}

fn operation_key(pull_request_id: &str, sequence: u64) -> RecordKey {
    pull_request_prefix(pull_request_id).u64(sequence)
}

fn counter_key(pull_request_id: &str) -> RecordKey {
    pull_request_prefix(pull_request_id)
}

fn sequence_key(pull_request_id: &str, idempotency_key: &str) -> RecordKey {
    pull_request_prefix(pull_request_id).text(idempotency_key)
}

fn require_set(fields: &[&str]) -> Result<()> {
    if fields.iter().any(|field| field.is_empty()) {
        return Err(Error::Validation { reason: EMPTY_FIELD.to_owned() });
    }
    Ok(())
}

fn codec_error(operation: &'static str, source: serde_json::Error) -> Error {
    Error::Store { operation, table: OUTBOX_TABLE.to_owned(), detail: source.to_string() }
}

fn encode_entry(entry: &OutboxEntry) -> Result<String> {
    serde_json::to_string(entry).map_err(|source| codec_error(CODEC_ENCODE, source))
}

fn decode_entry(encoded: &str) -> Result<OutboxEntry> {
    serde_json::from_str(encoded).map_err(|source| codec_error(CODEC_DECODE, source))
}

fn stored_entries(snapshot: &Snapshot, pull_request_id: &str) -> Result<Vec<OutboxEntry>> {
    snapshot
        .scan_prefix(&OUTBOX_OPERATIONS, &pull_request_prefix(pull_request_id))?
        .into_iter()
        .map(|(_, record)| decode_entry(&record.value))
        .collect()
}

fn pull_request_entries(snapshot: &Snapshot, pull_request_id: &str) -> Result<Vec<OutboxEntry>> {
    let mut entries = legacy_entries(snapshot, pull_request_id)?;
    entries.extend(stored_entries(snapshot, pull_request_id)?);
    Ok(entries)
}

fn live_count(snapshot: &Snapshot, pull_request_id: &str) -> Result<usize> {
    Ok(snapshot.scan_prefix(&OUTBOX_OPERATIONS, &pull_request_prefix(pull_request_id))?.len())
}

fn finished_operation(idempotency_key: &str) -> Error {
    Error::OutboxAlreadyFinished { idempotency_key: idempotency_key.to_owned() }
}

fn unknown_operation() -> Error {
    Error::RecordNotFound { table: OUTBOX_TABLE, detail: UNKNOWN_OPERATION.to_owned() }
}

const CONFLICT_STATE_LABEL: &str = "Conflict";

fn require_transition(
    idempotency_key: &str,
    found: OutboxState,
    expected: OutboxState,
    next: OutboxState,
) -> Result<()> {
    if found != expected {
        return Err(Error::OutboxStateMismatch {
            idempotency_key: idempotency_key.to_owned(),
            expected: format!("{expected:?}"),
            found: format!("{found:?}"),
        });
    }
    require_allowed_transition(expected, next)
}

fn require_allowed_transition(from: OutboxState, to: OutboxState) -> Result<()> {
    if !from.can_transition_to(to) {
        return Err(Error::OutboxTransitionRefused {
            from: format!("{from:?}"),
            to: format!("{to:?}"),
        });
    }
    Ok(())
}

fn require_consistent_head(enqueue: &OutboxEnqueue) -> Result<()> {
    match enqueue.operation.embedded_expected_head() {
        Some(embedded) if embedded != enqueue.expected_head => {
            Err(Error::Validation { reason: HEAD_DISAGREES.to_owned() })
        }
        Some(_) | None => Ok(()),
    }
}

fn collides_with_draft(
    snapshot: &Snapshot,
    pull_request_id: &str,
    idempotency_key: &str,
) -> Result<bool> {
    let drafts = list_review_drafts_for_pull_request(snapshot, &RecordId::parse(pull_request_id)?)?;
    Ok(drafts.iter().any(|draft| draft.id.as_str() == idempotency_key))
}

fn legacy_entry(pull_request_id: &str, draft: ReviewDraftRecord) -> OutboxEntry {
    OutboxEntry {
        pull_request_id: pull_request_id.to_owned(),
        idempotency_key: draft.id.as_str().to_owned(),
        expected_head: draft.head_oid.as_str().to_owned(),
        operation: OutboxOperation::ReviewDraft { review_draft_id: draft.id.as_str().to_owned() },
        state: draft.state,
        enqueued_at: draft.updated_at,
    }
}

fn legacy_entries(snapshot: &Snapshot, pull_request_id: &str) -> Result<Vec<OutboxEntry>> {
    let mut drafts =
        list_review_drafts_for_pull_request(snapshot, &RecordId::parse(pull_request_id)?)?;
    drafts.reverse();
    Ok(drafts
        .into_iter()
        .filter(|draft| !draft.state.is_finished())
        .map(|draft| legacy_entry(pull_request_id, draft))
        .collect())
}

fn transition_legacy_draft(
    snapshot: &Snapshot,
    pull_request_id: &str,
    idempotency_key: &str,
    expected: OutboxState,
    next: OutboxState,
    transitioned_at: i64,
) -> Result<(WriteSet, OutboxEntry)> {
    let id = RecordId::parse(idempotency_key).map_err(|_| unknown_operation())?;
    let draft = find_review_draft(snapshot, &id)?
        .filter(|draft| draft.pull_request_id.as_str() == pull_request_id)
        .ok_or_else(unknown_operation)?;
    if draft.state.is_finished() {
        return Err(finished_operation(idempotency_key));
    }
    require_transition(idempotency_key, draft.state, expected, next)?;
    if (expected, next) == (OutboxState::Queued, OutboxState::Sending) {
        return Err(Error::Validation { reason: LEGACY_SUBMISSION_START.to_owned() });
    }
    let mut writes = WriteSet::new();
    stage_review_draft_transition(snapshot, &mut writes, &id, expected, next, transitioned_at)?;
    let transitioned = ReviewDraftRecord { state: next, updated_at: transitioned_at, ..draft };
    Ok((writes, legacy_entry(pull_request_id, transitioned)))
}

impl SqlStore {
    pub async fn enqueue_outbox(
        &self,
        pull_request_id: String,
        enqueue: OutboxEnqueue,
        enqueued_at: i64,
    ) -> Result<OutboxEntry> {
        require_set(&[&pull_request_id, &enqueue.idempotency_key, &enqueue.expected_head])?;
        if matches!(enqueue.operation, OutboxOperation::ReviewDraft { .. }) {
            return Err(Error::Validation { reason: LEGACY_KIND_ENQUEUE.to_owned() });
        }
        require_consistent_head(&enqueue)?;
        self.durable().commit_optimistic(|snapshot| {
            let index_key = sequence_key(&pull_request_id, &enqueue.idempotency_key);
            if let Some(index) = snapshot.get(&OUTBOX_SEQUENCES_BY_IDEMPOTENCY_KEY, &index_key)? {
                let live = snapshot
                    .get(&OUTBOX_OPERATIONS, &operation_key(&pull_request_id, index.value))?
                    .is_some();
                return Err(if live {
                    Error::OutboxDuplicateIdempotencyKey {
                        idempotency_key: enqueue.idempotency_key.clone(),
                    }
                } else {
                    Error::OutboxIdempotencyKeyAlreadySent {
                        idempotency_key: enqueue.idempotency_key.clone(),
                    }
                });
            }
            if collides_with_draft(snapshot, &pull_request_id, &enqueue.idempotency_key)? {
                return Err(Error::OutboxDuplicateIdempotencyKey {
                    idempotency_key: enqueue.idempotency_key.clone(),
                });
            }
            if live_count(snapshot, &pull_request_id)? >= OUTBOX_PER_PULL_REQUEST_LIMIT {
                return Err(Error::Validation { reason: LIMIT_REACHED.to_owned() });
            }
            let counter = snapshot
                .get(&OUTBOX_SEQUENCES_BY_IDEMPOTENCY_KEY, &counter_key(&pull_request_id))?;
            let (sequence, counter_version) = match counter {
                Some(record) => (record.value, record.version),
                None => (0, RecordVersion::ABSENT),
            };
            let following = sequence
                .checked_add(1)
                .ok_or_else(|| Error::Validation { reason: LIMIT_REACHED.to_owned() })?;
            let entry = OutboxEntry {
                pull_request_id: pull_request_id.clone(),
                idempotency_key: enqueue.idempotency_key.clone(),
                expected_head: enqueue.expected_head.clone(),
                operation: enqueue.operation.clone(),
                state: OutboxState::Queued,
                enqueued_at,
            };
            let mut writes = WriteSet::new();
            writes.put_if(
                &OUTBOX_OPERATIONS,
                &operation_key(&pull_request_id, sequence),
                RecordVersion::ABSENT,
                &encode_entry(&entry)?,
            )?;
            writes.put_if(
                &OUTBOX_SEQUENCES_BY_IDEMPOTENCY_KEY,
                &counter_key(&pull_request_id),
                counter_version,
                &following,
            )?;
            writes.put_if(
                &OUTBOX_SEQUENCES_BY_IDEMPOTENCY_KEY,
                &index_key,
                RecordVersion::ABSENT,
                &sequence,
            )?;
            Ok((writes, entry))
        })
    }

    pub async fn transition_outbox(
        &self,
        pull_request_id: String,
        idempotency_key: String,
        expected: OutboxState,
        next: OutboxState,
        transitioned_at: i64,
    ) -> Result<OutboxEntry> {
        require_set(&[&pull_request_id, &idempotency_key])?;
        self.durable().commit_optimistic(|snapshot| {
            let index = snapshot.get(
                &OUTBOX_SEQUENCES_BY_IDEMPOTENCY_KEY,
                &sequence_key(&pull_request_id, &idempotency_key),
            )?;
            let Some(index) = index else {
                return transition_legacy_draft(
                    snapshot,
                    &pull_request_id,
                    &idempotency_key,
                    expected,
                    next,
                    transitioned_at,
                );
            };
            let key = operation_key(&pull_request_id, index.value);
            let stored = snapshot
                .get(&OUTBOX_OPERATIONS, &key)?
                .ok_or_else(|| finished_operation(&idempotency_key))?;
            let current = decode_entry(&stored.value)?;
            require_transition(&idempotency_key, current.state, expected, next)?;
            let entry = OutboxEntry { state: next, ..current };
            let mut writes = WriteSet::new();
            if next.is_finished() {
                writes.delete_if(&OUTBOX_OPERATIONS, &key, stored.version)?;
                if next == OutboxState::Conflict(OutboxConflictReason::Discarded) {
                    writes.delete_if(
                        &OUTBOX_SEQUENCES_BY_IDEMPOTENCY_KEY,
                        &sequence_key(&pull_request_id, &idempotency_key),
                        index.version,
                    )?;
                }
            } else {
                writes.put_if(&OUTBOX_OPERATIONS, &key, stored.version, &encode_entry(&entry)?)?;
            }
            Ok((writes, entry))
        })
    }

    pub async fn resolve_outbox_anchor(
        &self,
        pull_request_id: String,
        idempotency_key: String,
        resolution: OutboxAnchorResolution,
        current_head: String,
    ) -> Result<OutboxEntry> {
        require_set(&[&pull_request_id, &idempotency_key, &current_head])?;
        self.durable().commit_optimistic(|snapshot| {
            let index = snapshot
                .get(
                    &OUTBOX_SEQUENCES_BY_IDEMPOTENCY_KEY,
                    &sequence_key(&pull_request_id, &idempotency_key),
                )?
                .ok_or_else(unknown_operation)?;
            let key = operation_key(&pull_request_id, index.value);
            let stored = snapshot.get(&OUTBOX_OPERATIONS, &key)?.ok_or_else(unknown_operation)?;
            let current = decode_entry(&stored.value)?;
            if !matches!(current.state, OutboxState::Conflict(_)) {
                return Err(Error::OutboxStateMismatch {
                    idempotency_key: idempotency_key.clone(),
                    expected: CONFLICT_STATE_LABEL.to_owned(),
                    found: format!("{:?}", current.state),
                });
            }
            require_allowed_transition(current.state, OutboxState::Queued)?;
            let entry = OutboxEntry {
                expected_head: current_head.clone(),
                operation: current.operation.resolve_anchor(resolution, &current_head)?,
                state: OutboxState::Queued,
                ..current
            };
            let mut writes = WriteSet::new();
            writes.put_if(&OUTBOX_OPERATIONS, &key, stored.version, &encode_entry(&entry)?)?;
            Ok((writes, entry))
        })
    }

    pub async fn list_outbox(&self, pull_request_id: String) -> Result<Vec<OutboxEntry>> {
        require_set(&[&pull_request_id])?;
        let durable = self.durable_handle();
        self.read(move || pull_request_entries(&durable.snapshot()?, &pull_request_id)).await
    }

    pub async fn list_repository_outbox(
        &self,
        provider_repository_id: RecordId,
    ) -> Result<Vec<(i32, OutboxEntry)>> {
        let durable = self.durable_handle();
        self.read(move || {
            let snapshot = durable.snapshot()?;
            let mut entries = Vec::new();
            for pull_request in list_pull_requests(&snapshot, &provider_repository_id)? {
                for entry in pull_request_entries(&snapshot, pull_request.id.as_str())? {
                    entries.push((pull_request.number, entry));
                }
            }
            Ok(entries)
        })
        .await
    }
}
