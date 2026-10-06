use diesel::prelude::*;
use diesel::sql_types::{Nullable, Text};
use shared_errors::{ConflictAgentRefusal, Error, Result};
use shared_types::agent_runtime::AgentRunId;
use shared_types::{ConflictAgentBundle, ConflictAgentProposal};

use crate::sql::error::{sql_err, sql_failure};
use crate::sql::worker::SqlStore;

const TABLE: &str = "conflict_agent_drafts";
const RECORD: &str = "record_conflict_agent_run";
const SAVE: &str = "save_conflict_agent_draft";
const GET: &str = "get_conflict_agent_draft";
const LATEST: &str = "latest_conflict_agent_draft";
const SETTLE: &str = "settle_conflict_agent_draft";
const PENDING: &str = "pending";
const ACCEPTED: &str = "accepted";
const DISCARDED: &str = "discarded";

#[derive(Debug)]
pub struct StoredConflictAgentDraft {
    pub run_id: AgentRunId,
    pub bundle: ConflictAgentBundle,
    pub proposal: Option<ConflictAgentProposal>,
}

#[derive(QueryableByName)]
struct DraftRow {
    #[diesel(sql_type = Text)]
    run_id: String,
    #[diesel(sql_type = Text)]
    bundle_json: String,
    #[diesel(sql_type = Nullable<Text>)]
    proposal_json: Option<String>,
}

fn invalid(operation: &'static str) -> Error {
    sql_failure(operation, TABLE, "conflict agent draft is invalid".to_owned())
}

fn decode(row: DraftRow, operation: &'static str) -> Result<StoredConflictAgentDraft> {
    Ok(StoredConflictAgentDraft {
        run_id: AgentRunId::try_from(row.run_id).map_err(|_| invalid(operation))?,
        bundle: serde_json::from_str(&row.bundle_json).map_err(|_| invalid(operation))?,
        proposal: row
            .proposal_json
            .map(|json| serde_json::from_str(&json).map_err(|_| invalid(operation)))
            .transpose()?,
    })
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
    store.call(move |connection| {
        diesel::sql_query("INSERT INTO conflict_agent_drafts (run_id, repository_identity, operation_id, branch_name, bundle_json, state) VALUES (?, ?, ?, ?, ?, ?)")
            .bind::<Text, _>(run_id.to_hex())
            .bind::<Text, _>(repository_identity)
            .bind::<Text, _>(operation_id)
            .bind::<Text, _>(branch_name)
            .bind::<Text, _>(bundle_json)
            .bind::<Text, _>(PENDING)
            .execute(connection)
            .map_err(sql_err(RECORD, TABLE))?;
        Ok(())
    }).await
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
    store.call(move |connection| {
        let row: DraftRow = diesel::sql_query("SELECT run_id, bundle_json, proposal_json FROM conflict_agent_drafts WHERE run_id = ? AND repository_identity = ? AND state = ?")
            .bind::<Text, _>(run_id.to_hex())
            .bind::<Text, _>(repository_identity)
            .bind::<Text, _>(PENDING)
            .get_result(connection)
            .optional()
            .map_err(sql_err(SAVE, TABLE))?
            .ok_or(Error::ConflictAgentRefused {
                reason: ConflictAgentRefusal::Unavailable,
            })?;
        if row.bundle_json != bundle_json
            || row.proposal_json.as_deref().is_some_and(|saved| saved != proposal_json.as_str())
        {
            return Err(invalid(SAVE));
        }
        diesel::sql_query("UPDATE conflict_agent_drafts SET proposal_json = ? WHERE run_id = ? AND state = ? AND proposal_json IS NULL")
            .bind::<Text, _>(proposal_json)
            .bind::<Text, _>(run_id.to_hex())
            .bind::<Text, _>(PENDING)
            .execute(connection)
            .map_err(sql_err(SAVE, TABLE))?;
        Ok(())
    }).await
}

pub async fn get_conflict_agent_draft(
    store: &SqlStore,
    run_id: AgentRunId,
) -> Result<Option<StoredConflictAgentDraft>> {
    store.call(move |connection| {
        diesel::sql_query("SELECT run_id, bundle_json, proposal_json FROM conflict_agent_drafts WHERE run_id = ? AND state = ?")
            .bind::<Text, _>(run_id.to_hex())
            .bind::<Text, _>(PENDING)
            .get_result::<DraftRow>(connection)
            .optional()
            .map_err(sql_err(GET, TABLE))?
            .map(|row| decode(row, GET))
            .transpose()
    }).await
}

pub async fn latest_conflict_agent_draft(
    store: &SqlStore,
    repository_identity: String,
    operation_id: String,
    branch_name: String,
) -> Result<Option<StoredConflictAgentDraft>> {
    store.call(move |connection| {
        diesel::sql_query("SELECT run_id, bundle_json, proposal_json FROM conflict_agent_drafts WHERE repository_identity = ? AND operation_id = ? AND branch_name = ? AND state = ? ORDER BY rowid DESC LIMIT 1")
            .bind::<Text, _>(repository_identity)
            .bind::<Text, _>(operation_id)
            .bind::<Text, _>(branch_name)
            .bind::<Text, _>(PENDING)
            .get_result::<DraftRow>(connection)
            .optional()
            .map_err(sql_err(LATEST, TABLE))?
            .map(|row| decode(row, LATEST))
            .transpose()
    }).await
}

pub async fn settle_conflict_agent_draft(
    store: &SqlStore,
    run_id: AgentRunId,
    accepted: bool,
) -> Result<bool> {
    store
        .call(move |connection| {
            let state = if accepted { ACCEPTED } else { DISCARDED };
            diesel::sql_query(
                "UPDATE conflict_agent_drafts SET state = ? WHERE run_id = ? AND state = ?",
            )
            .bind::<Text, _>(state)
            .bind::<Text, _>(run_id.to_hex())
            .bind::<Text, _>(PENDING)
            .execute(connection)
            .map(|changed| changed == 1)
            .map_err(sql_err(SETTLE, TABLE))
        })
        .await
}
