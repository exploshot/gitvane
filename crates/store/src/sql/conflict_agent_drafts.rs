use diesel::prelude::*;
use shared_errors::{ConflictAgentRefusal, Error, Result};
use shared_types::agent_runtime::AgentRunId;
use shared_types::{ConflictAgentBundle, ConflictAgentProposal};

use crate::sql::error::{sql_err, sql_failure};
use crate::sql::schema::conflict_agent_drafts;
use crate::sql::worker::{SqlStore, payload_bytes_of};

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

#[derive(Queryable, Selectable)]
#[diesel(table_name = conflict_agent_drafts)]
struct DraftRow {
    run_id: String,
    bundle_json: String,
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
    store
        .write(
            payload_bytes_of(&(
                &branch_name,
                &bundle_json,
                &operation_id,
                &repository_identity,
                &run_id,
            ))?,
            move |connection| {
                diesel::insert_into(conflict_agent_drafts::table)
                    .values((
                        conflict_agent_drafts::run_id.eq(run_id.to_hex()),
                        conflict_agent_drafts::repository_identity.eq(repository_identity),
                        conflict_agent_drafts::operation_id.eq(operation_id),
                        conflict_agent_drafts::branch_name.eq(branch_name),
                        conflict_agent_drafts::bundle_json.eq(bundle_json),
                        conflict_agent_drafts::state.eq(PENDING),
                    ))
                    .execute(connection)
                    .map_err(sql_err(RECORD, TABLE))?;
                Ok(())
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
    store
        .write(
            payload_bytes_of(&(&bundle_json, &proposal_json, &repository_identity, &run_id))?,
            move |connection| {
                let row: DraftRow = conflict_agent_drafts::table
                    .filter(conflict_agent_drafts::run_id.eq(run_id.to_hex()))
                    .filter(conflict_agent_drafts::repository_identity.eq(repository_identity))
                    .filter(conflict_agent_drafts::state.eq(PENDING))
                    .select(DraftRow::as_select())
                    .first(connection)
                    .optional()
                    .map_err(sql_err(SAVE, TABLE))?
                    .ok_or(Error::ConflictAgentRefused {
                        reason: ConflictAgentRefusal::Unavailable,
                    })?;
                if row.bundle_json != bundle_json
                    || row
                        .proposal_json
                        .as_deref()
                        .is_some_and(|saved| saved != proposal_json.as_str())
                {
                    return Err(invalid(SAVE));
                }
                diesel::update(
                    conflict_agent_drafts::table
                        .filter(conflict_agent_drafts::run_id.eq(run_id.to_hex()))
                        .filter(conflict_agent_drafts::state.eq(PENDING))
                        .filter(conflict_agent_drafts::proposal_json.is_null()),
                )
                .set(conflict_agent_drafts::proposal_json.eq(proposal_json))
                .execute(connection)
                .map_err(sql_err(SAVE, TABLE))?;
                Ok(())
            },
        )
        .await
}

pub async fn get_conflict_agent_draft(
    store: &SqlStore,
    run_id: AgentRunId,
) -> Result<Option<StoredConflictAgentDraft>> {
    store
        .read(move |connection| {
            conflict_agent_drafts::table
                .filter(conflict_agent_drafts::run_id.eq(run_id.to_hex()))
                .filter(conflict_agent_drafts::state.eq(PENDING))
                .select(DraftRow::as_select())
                .first::<DraftRow>(connection)
                .optional()
                .map_err(sql_err(GET, TABLE))?
                .map(|row| decode(row, GET))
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
    store
        .read(move |connection| {
            // see NGG-1951
            conflict_agent_drafts::table
                .filter(conflict_agent_drafts::repository_identity.eq(repository_identity))
                .filter(conflict_agent_drafts::operation_id.eq(operation_id))
                .filter(conflict_agent_drafts::branch_name.eq(branch_name))
                .filter(conflict_agent_drafts::state.eq(PENDING))
                .order(conflict_agent_drafts::rowid.desc())
                .select(DraftRow::as_select())
                .first::<DraftRow>(connection)
                .optional()
                .map_err(sql_err(LATEST, TABLE))?
                .map(|row| decode(row, LATEST))
                .transpose()
        })
        .await
}

pub async fn settle_conflict_agent_draft(
    store: &SqlStore,
    run_id: AgentRunId,
    accepted: bool,
) -> Result<bool> {
    store
        .write(payload_bytes_of(&(&accepted, &run_id))?, move |connection| {
            let state = if accepted { ACCEPTED } else { DISCARDED };
            diesel::update(
                conflict_agent_drafts::table
                    .filter(conflict_agent_drafts::run_id.eq(run_id.to_hex()))
                    .filter(conflict_agent_drafts::state.eq(PENDING)),
            )
            .set(conflict_agent_drafts::state.eq(state))
            .execute(connection)
            .map(|changed| changed == 1)
            .map_err(sql_err(SETTLE, TABLE))
        })
        .await
}
