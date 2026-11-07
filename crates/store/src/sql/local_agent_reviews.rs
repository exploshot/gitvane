use diesel::prelude::*;
use shared_errors::{Error, Result};
use shared_types::agent_runtime::AgentRunId;
use shared_types::local_agent_review::{
    LocalAgentReviewReport, LocalAgentSuggestion, LocalAgentSuggestionState,
};
use shared_types::{DiffSide, LocalPullRequestRevisionOid};

use crate::sql::error::{sql_err, sql_failure, write_transaction};
use crate::sql::schema::{
    local_agent_review_reports as reports, local_agent_review_suggestions as suggestions,
};
use crate::sql::worker::{SqlStore, payload_bytes_of};

const TABLE: &str = "local_agent_review_reports";
const SAVE: &str = "save_local_agent_review";
const LIST: &str = "list_local_agent_reviews";
const SETTLE: &str = "settle_local_agent_suggestion";
const CARRY: &str = "settle_and_carry_local_agent_suggestion";
const MAX_REPORTS: i64 = 32;
const MAX_SUGGESTIONS: usize = 64;
const SETTLED_ROW_COUNT: usize = 1;
const SINGLE_REPORT_LIMIT: i64 = 1;
const PENDING: &str = "pending";
const ACCEPTED: &str = "accepted";
const REJECTED: &str = "rejected";
const STALE: &str = "stale";

#[derive(Queryable, Selectable)]
#[diesel(table_name = reports)]
struct ReportRow {
    run_id: String,
    source_revision_oid: String,
    dependency_audit: String,
    api_audit: String,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = suggestions)]
struct SuggestionRow {
    id: String,
    file_path: String,
    side: String,
    line: i64,
    body: String,
    replacement: Option<String>,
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
    store
        .write(
            payload_bytes_of(&(
                &created_at_ms,
                &expires_at_ms,
                &local_pull_request_id,
                &report,
                &repository_identity,
            ))?,
            move |connection| {
                write_transaction(connection, SAVE, TABLE, |connection| {
                    diesel::delete(reports::table.filter(reports::expires_at_ms.le(created_at_ms)))
                        .execute(connection)
                        .map_err(sql_err(SAVE, TABLE))?;
                    diesel::insert_into(reports::table)
                        .values((
                            reports::run_id.eq(report.run_id.to_hex()),
                            reports::repository_identity.eq(repository_identity),
                            reports::local_pull_request_id.eq(local_pull_request_id),
                            reports::source_revision_oid.eq(report.source_revision_oid.as_str()),
                            reports::dependency_audit.eq(&report.dependency_audit),
                            reports::api_audit.eq(&report.api_audit),
                            reports::created_at_ms.eq(created_at_ms),
                            reports::expires_at_ms.eq(expires_at_ms),
                        ))
                        .execute(connection)
                        .map_err(sql_err(SAVE, TABLE))?;
                    for item in &report.suggestions {
                        if item.run_id != report.run_id
                            || item.source_revision_oid != report.source_revision_oid
                            || !matches!(&item.state, LocalAgentSuggestionState::Pending)
                        {
                            return Err(invalid(SAVE));
                        }
                        diesel::insert_into(suggestions::table)
                            .values((
                                suggestions::id.eq(&item.id),
                                suggestions::run_id.eq(report.run_id.to_hex()),
                                suggestions::file_path.eq(&item.file_path),
                                suggestions::side.eq(side(item.side)),
                                suggestions::line.eq(i64::from(item.line)),
                                suggestions::body.eq(&item.body),
                                suggestions::replacement.eq(item.replacement.as_deref()),
                                suggestions::state.eq(state(&item.state)),
                            ))
                            .execute(connection)
                            .map_err(sql_err(SAVE, TABLE))?;
                    }
                    Ok(())
                })
            },
        )
        .await
}

pub async fn list_local_agent_reviews(
    store: &SqlStore,
    repository_identity: String,
    local_pull_request_id: String,
    now_ms: i64,
) -> Result<Vec<LocalAgentReviewReport>> {
    store
        .write(
            payload_bytes_of(&(&local_pull_request_id, &now_ms, &repository_identity))?,
            move |connection| {
                diesel::delete(reports::table.filter(reports::expires_at_ms.le(now_ms)))
                    .execute(connection)
                    .map_err(sql_err(LIST, TABLE))?;
                let reports: Vec<ReportRow> = reports::table
                    .filter(reports::repository_identity.eq(repository_identity))
                    .filter(reports::local_pull_request_id.eq(local_pull_request_id))
                    .filter(reports::expires_at_ms.gt(now_ms))
                    .order(reports::created_at_ms.desc())
                    .limit(MAX_REPORTS)
                    .select(ReportRow::as_select())
                    .load(connection)
                    .map_err(sql_err(LIST, TABLE))?;
                reports
                    .into_iter()
                    .map(|row| {
                        let run_id =
                            AgentRunId::try_from(row.run_id.clone()).map_err(|_| invalid(LIST))?;
                        let suggestions: Vec<SuggestionRow> = suggestions::table
                            .filter(suggestions::run_id.eq(row.run_id))
                            .order(suggestions::id.asc())
                            .limit(i64::try_from(MAX_SUGGESTIONS).map_err(|_| invalid(LIST))?)
                            .select(SuggestionRow::as_select())
                            .load(connection)
                            .map_err(sql_err(LIST, TABLE))?;
                        let suggestions = suggestions
                            .into_iter()
                            .map(|item| suggestion(item, run_id, &row.source_revision_oid))
                            .collect::<Result<Vec<_>>>()?;
                        Ok(LocalAgentReviewReport {
                            run_id,
                            source_revision_oid: LocalPullRequestRevisionOid::new(
                                row.source_revision_oid,
                            ),
                            dependency_audit: row.dependency_audit,
                            api_audit: row.api_audit,
                            suggestions,
                        })
                    })
                    .collect()
            },
        )
        .await
}

pub async fn get_local_agent_suggestion(
    store: &SqlStore,
    repository_identity: String,
    local_pull_request_id: String,
    suggestion_id: String,
    now_ms: i64,
) -> Result<Option<LocalAgentSuggestion>> {
    store
        .read(move |connection| {
            let rows: Vec<ReportRow> = reports::table
                .inner_join(suggestions::table)
                .filter(reports::repository_identity.eq(repository_identity))
                .filter(reports::local_pull_request_id.eq(local_pull_request_id))
                .filter(suggestions::id.eq(&suggestion_id))
                .filter(reports::expires_at_ms.gt(now_ms))
                .select(ReportRow::as_select())
                .limit(SINGLE_REPORT_LIMIT)
                .load(connection)
                .map_err(sql_err(LIST, TABLE))?;
            let Some(report) = rows.into_iter().next() else { return Ok(None) };
            let rows: Vec<SuggestionRow> = suggestions::table
                .filter(suggestions::id.eq(suggestion_id))
                .select(SuggestionRow::as_select())
                .limit(SINGLE_REPORT_LIMIT)
                .load(connection)
                .map_err(sql_err(LIST, TABLE))?;
            let row = rows.into_iter().next().ok_or_else(|| invalid(LIST))?;
            Ok(Some(suggestion(
                row,
                AgentRunId::try_from(report.run_id).map_err(|_| invalid(LIST))?,
                &report.source_revision_oid,
            )?))
        })
        .await
}

pub async fn settle_local_agent_suggestion(
    store: &SqlStore,
    suggestion_id: String,
    accepted: bool,
) -> Result<bool> {
    store
        .write(payload_bytes_of(&(&accepted, &suggestion_id))?, move |connection| {
            let next = if accepted { ACCEPTED } else { REJECTED };
            let changed = diesel::update(
                suggestions::table
                    .filter(suggestions::id.eq(suggestion_id))
                    .filter(suggestions::state.eq(PENDING)),
            )
            .set(suggestions::state.eq(next))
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
    store
        .write(
            payload_bytes_of(&(
                &next_revision_oid,
                &previous_revision_oid,
                &stale_suggestion_ids,
                &suggestion_id,
            ))?,
            move |connection| {
                write_transaction(connection, CARRY, TABLE, |connection| {
                    let run_id = run_id.to_hex();
                    let accepted = diesel::update(
                        suggestions::table
                            .filter(suggestions::id.eq(suggestion_id))
                            .filter(suggestions::run_id.eq(&run_id))
                            .filter(suggestions::state.eq(PENDING)),
                    )
                    .set(suggestions::state.eq(ACCEPTED))
                    .execute(connection)
                    .map_err(sql_err(CARRY, TABLE))?;
                    if accepted != SETTLED_ROW_COUNT {
                        return Ok(false);
                    }
                    for stale_id in stale_suggestion_ids {
                        let changed = diesel::update(
                            suggestions::table
                                .filter(suggestions::id.eq(stale_id))
                                .filter(suggestions::run_id.eq(&run_id))
                                .filter(suggestions::state.eq(PENDING)),
                        )
                        .set(suggestions::state.eq(STALE))
                        .execute(connection)
                        .map_err(sql_err(CARRY, TABLE))?;
                        if changed != SETTLED_ROW_COUNT {
                            return Err(invalid(CARRY));
                        }
                    }
                    let changed = diesel::update(
                        reports::table
                            .filter(reports::run_id.eq(run_id))
                            .filter(reports::source_revision_oid.eq(previous_revision_oid)),
                    )
                    .set(reports::source_revision_oid.eq(next_revision_oid))
                    .execute(connection)
                    .map_err(sql_err(CARRY, TABLE))?;
                    if changed != SETTLED_ROW_COUNT {
                        return Err(invalid(CARRY));
                    }
                    Ok(true)
                })
            },
        )
        .await
}
