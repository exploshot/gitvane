use serde::{Deserialize, Serialize};
use shared_errors::{ConflictAgentRefusal, Error, Result};
use shared_types::agent_runtime::AgentRunId;
use shared_types::{ConflictAgentBundle, ConflictAgentProposal};

use crate::engine::{
    CONFLICT_AGENT_DRAFT_BY_OPERATION, CONFLICT_AGENT_DRAFTS, RecordKey, RecordVersion, Snapshot,
    WriteSet,
};
use crate::error::store_failure;
use crate::sql::{SqlStore, payload_bytes_of};

const TABLE: &str = "conflict_agent_drafts";
const RECORD: &str = "record_conflict_agent_run";
const SAVE: &str = "save_conflict_agent_draft";
const GET: &str = "get_conflict_agent_draft";
const LATEST: &str = "latest_conflict_agent_draft";
const INVALID_DRAFT: &str = "conflict agent draft is invalid";

#[derive(Debug)]
pub struct StoredConflictAgentDraft {
    pub run_id: AgentRunId,
    pub bundle: ConflictAgentBundle,
    pub proposal: Option<ConflictAgentProposal>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredDraftRow {
    repository_identity: String,
    operation_id: String,
    branch_name: String,
    bundle_json: String,
    proposal_json: Option<String>,
    recorded_at_commit: u64,
}

fn invalid(operation: &'static str) -> Error {
    store_failure(operation, TABLE, INVALID_DRAFT)
}

fn unavailable() -> Error {
    Error::ConflictAgentRefused { reason: ConflictAgentRefusal::Unavailable }
}

fn draft_key(run_id: AgentRunId) -> RecordKey {
    RecordKey::new().text(&run_id.to_hex())
}

fn operation_prefix(repository_identity: &str, operation_id: &str, branch_name: &str) -> RecordKey {
    RecordKey::new().text(repository_identity).text(operation_id).text(branch_name)
}

fn operation_key(row: &StoredDraftRow, run_id: AgentRunId) -> RecordKey {
    operation_prefix(&row.repository_identity, &row.operation_id, &row.branch_name)
        .u64(row.recorded_at_commit)
        .text(&run_id.to_hex())
}

fn decode(
    run_id: AgentRunId,
    row: &StoredDraftRow,
    operation: &'static str,
) -> Result<StoredConflictAgentDraft> {
    Ok(StoredConflictAgentDraft {
        run_id,
        bundle: serde_json::from_str(&row.bundle_json).map_err(|_| invalid(operation))?,
        proposal: row
            .proposal_json
            .as_deref()
            .map(|json| serde_json::from_str(json).map_err(|_| invalid(operation)))
            .transpose()?,
    })
}

fn stage_record(
    snapshot: &Snapshot,
    repository_identity: &str,
    run_id: AgentRunId,
    bundle_json: &str,
    operation_id: &str,
    branch_name: &str,
) -> Result<WriteSet> {
    let row = StoredDraftRow {
        repository_identity: repository_identity.to_owned(),
        operation_id: operation_id.to_owned(),
        branch_name: branch_name.to_owned(),
        bundle_json: bundle_json.to_owned(),
        proposal_json: None,
        recorded_at_commit: snapshot.commit_counter()?.get(),
    };
    let mut writes = WriteSet::new();
    writes.put_if(&CONFLICT_AGENT_DRAFTS, &draft_key(run_id), RecordVersion::ABSENT, &row)?;
    writes.put(
        &CONFLICT_AGENT_DRAFT_BY_OPERATION,
        &operation_key(&row, run_id),
        &run_id.to_hex(),
    )?;
    Ok(writes)
}

fn stage_save(
    snapshot: &Snapshot,
    repository_identity: &str,
    run_id: AgentRunId,
    bundle_json: &str,
    proposal_json: &str,
) -> Result<WriteSet> {
    let key = draft_key(run_id);
    let record = snapshot
        .get(&CONFLICT_AGENT_DRAFTS, &key)?
        .filter(|record| record.value.repository_identity == repository_identity)
        .ok_or_else(unavailable)?;
    let mut row = record.value;
    if row.bundle_json != bundle_json
        || row.proposal_json.as_deref().is_some_and(|saved| saved != proposal_json)
    {
        return Err(invalid(SAVE));
    }
    let mut writes = WriteSet::new();
    if row.proposal_json.is_none() {
        row.proposal_json = Some(proposal_json.to_owned());
        writes.put_if(&CONFLICT_AGENT_DRAFTS, &key, record.version, &row)?;
    }
    Ok(writes)
}

fn stage_settle(snapshot: &Snapshot, run_id: AgentRunId) -> Result<(WriteSet, bool)> {
    let key = draft_key(run_id);
    let mut writes = WriteSet::new();
    let Some(record) = snapshot.get(&CONFLICT_AGENT_DRAFTS, &key)? else {
        return Ok((writes, false));
    };
    writes.delete_if(&CONFLICT_AGENT_DRAFTS, &key, record.version)?;
    writes.delete(&CONFLICT_AGENT_DRAFT_BY_OPERATION, &operation_key(&record.value, run_id))?;
    Ok((writes, true))
}

pub async fn record_conflict_agent_run(
    store: &SqlStore,
    repository_identity: String,
    run_id: AgentRunId,
    bundle: ConflictAgentBundle,
) -> Result<()> {
    let bundle_json = serde_json::to_string(&bundle).map_err(|_| invalid(RECORD))?;
    let operation_id = bundle.node().operation_id.as_str().to_owned();
    let branch_name = bundle.node().branch_name.clone();
    let durable = store.durable_handle();
    store
        .write(
            payload_bytes_of(&(
                &branch_name,
                &bundle_json,
                &operation_id,
                &repository_identity,
                &run_id,
            ))?,
            move |_| {
                durable.commit_optimistic(|snapshot| {
                    Ok((
                        stage_record(
                            snapshot,
                            &repository_identity,
                            run_id,
                            &bundle_json,
                            &operation_id,
                            &branch_name,
                        )?,
                        (),
                    ))
                })
            },
        )
        .await
}

pub async fn save_conflict_agent_draft(
    store: &SqlStore,
    repository_identity: String,
    run_id: AgentRunId,
    bundle: ConflictAgentBundle,
    proposal: ConflictAgentProposal,
) -> Result<()> {
    let bundle_json = serde_json::to_string(&bundle).map_err(|_| invalid(SAVE))?;
    let proposal_json = serde_json::to_string(&proposal).map_err(|_| invalid(SAVE))?;
    let durable = store.durable_handle();
    store
        .write(
            payload_bytes_of(&(&bundle_json, &proposal_json, &repository_identity, &run_id))?,
            move |_| {
                durable.commit_optimistic(|snapshot| {
                    Ok((
                        stage_save(
                            snapshot,
                            &repository_identity,
                            run_id,
                            &bundle_json,
                            &proposal_json,
                        )?,
                        (),
                    ))
                })
            },
        )
        .await
}

pub async fn get_conflict_agent_draft(
    store: &SqlStore,
    run_id: AgentRunId,
) -> Result<Option<StoredConflictAgentDraft>> {
    let durable = store.durable_handle();
    store
        .read(move |_| {
            durable
                .snapshot()?
                .get(&CONFLICT_AGENT_DRAFTS, &draft_key(run_id))?
                .map(|record| decode(run_id, &record.value, GET))
                .transpose()
        })
        .await
}

pub async fn latest_conflict_agent_draft(
    store: &SqlStore,
    repository_identity: String,
    operation_id: String,
    branch_name: String,
) -> Result<Option<StoredConflictAgentDraft>> {
    let durable = store.durable_handle();
    store
        .read(move |_| {
            let snapshot = durable.snapshot()?;
            let prefix = operation_prefix(&repository_identity, &operation_id, &branch_name);
            let indexed = snapshot.scan_prefix(&CONFLICT_AGENT_DRAFT_BY_OPERATION, &prefix)?;
            let Some((_, latest)) = indexed.last() else {
                return Ok(None);
            };
            let run_id = AgentRunId::try_from(latest.value.clone()).map_err(|_| invalid(LATEST))?;
            snapshot
                .get(&CONFLICT_AGENT_DRAFTS, &draft_key(run_id))?
                .map(|record| decode(run_id, &record.value, LATEST))
                .transpose()
        })
        .await
}

pub async fn settle_conflict_agent_draft(
    store: &SqlStore,
    run_id: AgentRunId,
    accepted: bool,
) -> Result<bool> {
    let durable = store.durable_handle();
    store
        .write(payload_bytes_of(&(&accepted, &run_id))?, move |_| {
            durable.commit_optimistic(|snapshot| stage_settle(snapshot, run_id))
        })
        .await
}
