use diesel::prelude::*;
use diesel::sql_types::{BigInt, Nullable, Text};
use shared_errors::{Error, Result};
use shared_types::agent_runtime::AgentRunId;
use shared_types::local_agent_review::{
    LocalAgentReviewReport, LocalAgentSuggestion, LocalAgentSuggestionState,
};
use shared_types::{DiffSide, LocalPullRequestRevisionOid};

use crate::sql::error::{sql_err, sql_failure, write_transaction};
use crate::sql::worker::SqlStore;

const TABLE: &str = "local_agent_review_reports";
const SAVE: &str = "save_local_agent_review";
const LIST: &str = "list_local_agent_reviews";
const SETTLE: &str = "settle_local_agent_suggestion";
const CARRY: &str = "settle_and_carry_local_agent_suggestion";
const MAX_REPORTS: i64 = 32;
const MAX_SUGGESTIONS: usize = 64;
const SETTLED_ROW_COUNT: usize = 1;
const PENDING: &str = "pending";
const ACCEPTED: &str = "accepted";
const REJECTED: &str = "rejected";
const STALE: &str = "stale";

#[derive(QueryableByName)]
struct ReportRow {
    #[diesel(sql_type = Text)]
    run_id: String,
    #[diesel(sql_type = Text)]
    source_revision_oid: String,
    #[diesel(sql_type = Text)]
    dependency_audit: String,
    #[diesel(sql_type = Text)]
    api_audit: String,
}

#[derive(QueryableByName)]
struct SuggestionRow {
    #[diesel(sql_type = Text)]
    id: String,
    #[diesel(sql_type = Text)]
    file_path: String,
    #[diesel(sql_type = Text)]
    side: String,
    #[diesel(sql_type = BigInt)]
    line: i64,
    #[diesel(sql_type = Text)]
    body: String,
    #[diesel(sql_type = Nullable<Text>)]
    replacement: Option<String>,
    #[diesel(sql_type = Text)]
    state: String,
}

fn invalid(operation: &'static str) -> Error {
    sql_failure(operation, TABLE, "agent review record is invalid".to_owned())
}

fn side(value: DiffSide) -> &'static str {
    match value {
        DiffSide::Old => "old",
        DiffSide::New => "new",
    }
}

fn state(value: &LocalAgentSuggestionState) -> &'static str {
    match value {
        LocalAgentSuggestionState::Pending => PENDING,
        LocalAgentSuggestionState::Accepted => ACCEPTED,
        LocalAgentSuggestionState::Rejected => REJECTED,
        LocalAgentSuggestionState::Stale => STALE,
    }
}

fn suggestion(
    row: SuggestionRow,
    run_id: AgentRunId,
    revision: &str,
) -> Result<LocalAgentSuggestion> {
    let side = match row.side.as_str() {
        "old" => DiffSide::Old,
        "new" => DiffSide::New,
        _ => return Err(invalid(LIST)),
    };
    let state = match row.state.as_str() {
        PENDING => LocalAgentSuggestionState::Pending,
        ACCEPTED => LocalAgentSuggestionState::Accepted,
        REJECTED => LocalAgentSuggestionState::Rejected,
        STALE => LocalAgentSuggestionState::Stale,
        _ => return Err(invalid(LIST)),
    };
    let line = u32::try_from(row.line).map_err(|_| invalid(LIST))?;
    Ok(LocalAgentSuggestion {
        id: row.id,
        run_id,
        source_revision_oid: LocalPullRequestRevisionOid::new(revision),
        file_path: row.file_path,
        side,
        line,
        body: row.body,
        replacement: row.replacement,
        state,
    })
}

pub async fn save_local_agent_review(
    store: &SqlStore,
    repository_identity: String,
    local_pull_request_id: String,
    report: LocalAgentReviewReport,
    created_at_ms: i64,
    expires_at_ms: i64,
) -> Result<()> {
    if report.suggestions.len() > MAX_SUGGESTIONS || created_at_ms >= expires_at_ms {
        return Err(invalid(SAVE));
    }
    store.call(move |connection| {
        write_transaction(connection, SAVE, TABLE, |connection| {
            diesel::sql_query("DELETE FROM local_agent_review_reports WHERE expires_at_ms <= ?")
                .bind::<BigInt, _>(created_at_ms)
                .execute(connection)
                .map_err(sql_err(SAVE, TABLE))?;
            diesel::sql_query("INSERT INTO local_agent_review_reports (run_id, repository_identity, local_pull_request_id, source_revision_oid, dependency_audit, api_audit, created_at_ms, expires_at_ms) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")
                .bind::<Text, _>(report.run_id.to_hex())
                .bind::<Text, _>(repository_identity)
                .bind::<Text, _>(local_pull_request_id)
                .bind::<Text, _>(report.source_revision_oid.as_str())
                .bind::<Text, _>(&report.dependency_audit)
                .bind::<Text, _>(&report.api_audit)
                .bind::<BigInt, _>(created_at_ms)
                .bind::<BigInt, _>(expires_at_ms)
                .execute(connection)
                .map_err(sql_err(SAVE, TABLE))?;
            for item in &report.suggestions {
                if item.run_id != report.run_id
                    || item.source_revision_oid != report.source_revision_oid
                    || !matches!(&item.state, LocalAgentSuggestionState::Pending)
                {
                    return Err(invalid(SAVE));
                }
                diesel::sql_query("INSERT INTO local_agent_review_suggestions (id, run_id, file_path, side, line, body, replacement, state) VALUES (?, ?, ?, ?, ?, ?, ?, ?)")
                    .bind::<Text, _>(&item.id)
                    .bind::<Text, _>(report.run_id.to_hex())
                    .bind::<Text, _>(&item.file_path)
                    .bind::<Text, _>(side(item.side))
                    .bind::<BigInt, _>(i64::from(item.line))
                    .bind::<Text, _>(&item.body)
                    .bind::<Nullable<Text>, _>(item.replacement.clone())
                    .bind::<Text, _>(state(&item.state))
                    .execute(connection)
                    .map_err(sql_err(SAVE, TABLE))?;
            }
            Ok(())
        })
    }).await
}

pub async fn list_local_agent_reviews(
    store: &SqlStore,
    repository_identity: String,
    local_pull_request_id: String,
    now_ms: i64,
) -> Result<Vec<LocalAgentReviewReport>> {
    store.call(move |connection| {
        diesel::sql_query("DELETE FROM local_agent_review_reports WHERE expires_at_ms <= ?")
            .bind::<BigInt, _>(now_ms)
            .execute(connection)
            .map_err(sql_err(LIST, TABLE))?;
        let reports: Vec<ReportRow> = diesel::sql_query("SELECT run_id, source_revision_oid, dependency_audit, api_audit FROM local_agent_review_reports WHERE repository_identity = ? AND local_pull_request_id = ? AND expires_at_ms > ? ORDER BY created_at_ms DESC LIMIT ?")
            .bind::<Text, _>(repository_identity)
            .bind::<Text, _>(local_pull_request_id)
            .bind::<BigInt, _>(now_ms)
            .bind::<BigInt, _>(MAX_REPORTS)
            .load(connection)
            .map_err(sql_err(LIST, TABLE))?;
        reports.into_iter().map(|row| {
            let run_id = AgentRunId::try_from(row.run_id.clone()).map_err(|_| invalid(LIST))?;
            let suggestions: Vec<SuggestionRow> = diesel::sql_query("SELECT id, file_path, side, line, body, replacement, state FROM local_agent_review_suggestions WHERE run_id = ? ORDER BY id LIMIT ?")
                .bind::<Text, _>(row.run_id)
                .bind::<BigInt, _>(i64::try_from(MAX_SUGGESTIONS).map_err(|_| invalid(LIST))?)
                .load(connection)
                .map_err(sql_err(LIST, TABLE))?;
            let suggestions = suggestions.into_iter().map(|item| suggestion(item, run_id, &row.source_revision_oid)).collect::<Result<Vec<_>>>()?;
            Ok(LocalAgentReviewReport {
                run_id,
                source_revision_oid: LocalPullRequestRevisionOid::new(row.source_revision_oid),
                dependency_audit: row.dependency_audit,
                api_audit: row.api_audit,
                suggestions,
            })
        }).collect()
    }).await
}

pub async fn get_local_agent_suggestion(
    store: &SqlStore,
    repository_identity: String,
    local_pull_request_id: String,
    suggestion_id: String,
    now_ms: i64,
) -> Result<Option<LocalAgentSuggestion>> {
    store.call(move |connection| {
        let rows: Vec<ReportRow> = diesel::sql_query("SELECT r.run_id, r.source_revision_oid, r.dependency_audit, r.api_audit FROM local_agent_review_reports r JOIN local_agent_review_suggestions s ON s.run_id = r.run_id WHERE r.repository_identity = ? AND r.local_pull_request_id = ? AND s.id = ? AND r.expires_at_ms > ? LIMIT 1")
            .bind::<Text, _>(repository_identity)
            .bind::<Text, _>(local_pull_request_id)
            .bind::<Text, _>(&suggestion_id)
            .bind::<BigInt, _>(now_ms)
            .load(connection)
            .map_err(sql_err(LIST, TABLE))?;
        let Some(report) = rows.into_iter().next() else { return Ok(None) };
        let rows: Vec<SuggestionRow> = diesel::sql_query("SELECT id, file_path, side, line, body, replacement, state FROM local_agent_review_suggestions WHERE id = ? LIMIT 1")
            .bind::<Text, _>(suggestion_id)
            .load(connection)
            .map_err(sql_err(LIST, TABLE))?;
        let row = rows.into_iter().next().ok_or_else(|| invalid(LIST))?;
        Ok(Some(suggestion(row, AgentRunId::try_from(report.run_id).map_err(|_| invalid(LIST))?, &report.source_revision_oid)?))
    }).await
}

pub async fn settle_local_agent_suggestion(
    store: &SqlStore,
    suggestion_id: String,
    accepted: bool,
) -> Result<bool> {
    store
        .call(move |connection| {
            let next = if accepted { ACCEPTED } else { REJECTED };
            let changed = diesel::sql_query(
                "UPDATE local_agent_review_suggestions SET state = ? WHERE id = ? AND state = ?",
            )
            .bind::<Text, _>(next)
            .bind::<Text, _>(suggestion_id)
            .bind::<Text, _>(PENDING)
            .execute(connection)
            .map_err(sql_err(SETTLE, TABLE))?;
            Ok(changed == 1)
        })
        .await
}

pub async fn settle_and_carry_local_agent_suggestion(
    store: &SqlStore,
    run_id: AgentRunId,
    suggestion_id: String,
    previous_revision_oid: String,
    next_revision_oid: String,
    stale_suggestion_ids: Vec<String>,
) -> Result<bool> {
    store.call(move |connection| {
        write_transaction(connection, CARRY, TABLE, |connection| {
            let run_id = run_id.to_hex();
            let accepted = diesel::sql_query("UPDATE local_agent_review_suggestions SET state = ? WHERE id = ? AND run_id = ? AND state = ?")
                .bind::<Text, _>(ACCEPTED)
                .bind::<Text, _>(suggestion_id)
                .bind::<Text, _>(&run_id)
                .bind::<Text, _>(PENDING)
                .execute(connection)
                .map_err(sql_err(CARRY, TABLE))?;
            if accepted != SETTLED_ROW_COUNT { return Ok(false) }
            for stale_id in stale_suggestion_ids {
                let changed = diesel::sql_query("UPDATE local_agent_review_suggestions SET state = ? WHERE id = ? AND run_id = ? AND state = ?")
                    .bind::<Text, _>(STALE)
                    .bind::<Text, _>(stale_id)
                    .bind::<Text, _>(&run_id)
                    .bind::<Text, _>(PENDING)
                    .execute(connection)
                    .map_err(sql_err(CARRY, TABLE))?;
                if changed != SETTLED_ROW_COUNT { return Err(invalid(CARRY)) }
            }
            let changed = diesel::sql_query(
                "UPDATE local_agent_review_reports SET source_revision_oid = ? WHERE run_id = ? AND source_revision_oid = ?",
            )
            .bind::<Text, _>(next_revision_oid)
            .bind::<Text, _>(run_id)
            .bind::<Text, _>(previous_revision_oid)
            .execute(connection)
            .map_err(sql_err(CARRY, TABLE))?;
            if changed != SETTLED_ROW_COUNT { return Err(invalid(CARRY)) }
            Ok(true)
        })
    }).await
}
