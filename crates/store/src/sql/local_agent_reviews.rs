use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use shared_types::LocalPullRequestRevisionOid;
use shared_types::agent_runtime::AgentRunId;
use shared_types::local_agent_review::{
    LocalAgentReviewReport, LocalAgentSuggestion, LocalAgentSuggestionState,
};

use crate::engine::{
    LOCAL_AGENT_REPORTS_BY_SCOPE, LOCAL_AGENT_REVIEW_REPORTS, LOCAL_AGENT_SUGGESTION_RUNS,
    RecordKey, RecordVersion, Snapshot, WriteSet,
};
use crate::sql::error::sql_failure;
use crate::sql::worker::{SqlStore, payload_bytes_of};

const TABLE: &str = "local_agent_review_reports";
const SAVE: &str = "save_local_agent_review";
const LIST: &str = "list_local_agent_reviews";
const CARRY: &str = "settle_and_carry_local_agent_suggestion";
const MAX_REPORTS: usize = 32;
const MAX_SUGGESTIONS: usize = 64;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredLocalAgentReport {
    repository_identity: String,
    local_pull_request_id: String,
    created_at_ms: i64,
    expires_at_ms: i64,
    report: LocalAgentReviewReport,
}

struct LoadedReport {
    stored: StoredLocalAgentReport,
    version: RecordVersion,
}

fn invalid(operation: &'static str) -> Error {
    sql_failure(operation, TABLE, "agent review record is invalid".to_owned())
}

fn report_key(run_id: AgentRunId) -> RecordKey {
    RecordKey::new().text(&run_id.to_hex())
}

fn scope_prefix(repository_identity: &str, local_pull_request_id: &str) -> RecordKey {
    RecordKey::new().text(repository_identity).text(local_pull_request_id)
}

fn scope_key(stored: &StoredLocalAgentReport) -> RecordKey {
    scope_prefix(&stored.repository_identity, &stored.local_pull_request_id)
        .text(&stored.report.run_id.to_hex())
}

fn suggestion_key(id: &str) -> RecordKey {
    RecordKey::new().text(id)
}

fn load_report(snapshot: &Snapshot, run_id: AgentRunId) -> Result<Option<LoadedReport>> {
    Ok(snapshot
        .get(&LOCAL_AGENT_REVIEW_REPORTS, &report_key(run_id))?
        .map(|record| LoadedReport { stored: record.value, version: record.version }))
}

fn stage_expired_removal(snapshot: &Snapshot, writes: &mut WriteSet, now_ms: i64) -> Result<()> {
    for (_, record) in snapshot.scan_prefix(&LOCAL_AGENT_REVIEW_REPORTS, &RecordKey::new())? {
        if record.value.expires_at_ms > now_ms {
            continue;
        }
        writes.delete_if(
            &LOCAL_AGENT_REVIEW_REPORTS,
            &report_key(record.value.report.run_id),
            record.version,
        )?;
        writes.delete(&LOCAL_AGENT_REPORTS_BY_SCOPE, &scope_key(&record.value))?;
        for item in &record.value.report.suggestions {
            writes.delete(&LOCAL_AGENT_SUGGESTION_RUNS, &suggestion_key(&item.id))?;
        }
    }
    Ok(())
}

fn locate_pending(
    snapshot: &Snapshot,
    run_id: AgentRunId,
    suggestion_id: &str,
) -> Result<Option<(LoadedReport, usize)>> {
    let Some(loaded) = load_report(snapshot, run_id)? else { return Ok(None) };
    let Some(index) = loaded.stored.report.suggestions.iter().position(|item| {
        item.id == suggestion_id && matches!(item.state, LocalAgentSuggestionState::Pending)
    }) else {
        return Ok(None);
    };
    Ok(Some((loaded, index)))
}

fn indexed_run(snapshot: &Snapshot, suggestion_id: &str) -> Result<Option<AgentRunId>> {
    snapshot
        .get(&LOCAL_AGENT_SUGGESTION_RUNS, &suggestion_key(suggestion_id))?
        .map(|record| AgentRunId::try_from(record.value).map_err(|_| invalid(LIST)))
        .transpose()
}

fn stage_report(writes: &mut WriteSet, loaded: LoadedReport) -> Result<()> {
    writes.put_if(
        &LOCAL_AGENT_REVIEW_REPORTS,
        &report_key(loaded.stored.report.run_id),
        loaded.version,
        &loaded.stored,
    )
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
    if report.suggestions.iter().any(|item| {
        item.run_id != report.run_id
            || item.source_revision_oid != report.source_revision_oid
            || !matches!(&item.state, LocalAgentSuggestionState::Pending)
    }) {
        return Err(invalid(SAVE));
    }
    let durable = store.durable_handle();
    store
        .write(
            payload_bytes_of(&(
                &created_at_ms,
                &expires_at_ms,
                &local_pull_request_id,
                &report,
                &repository_identity,
            ))?,
            move |_| {
                durable.commit_optimistic(|snapshot| {
                    let mut writes = WriteSet::new();
                    stage_expired_removal(snapshot, &mut writes, created_at_ms)?;
                    if snapshot.version(&LOCAL_AGENT_REVIEW_REPORTS, &report_key(report.run_id))?
                        != RecordVersion::ABSENT
                    {
                        return Err(invalid(SAVE));
                    }
                    let stored = StoredLocalAgentReport {
                        repository_identity: repository_identity.clone(),
                        local_pull_request_id: local_pull_request_id.clone(),
                        created_at_ms,
                        expires_at_ms,
                        report: report.clone(),
                    };
                    writes.put_if(
                        &LOCAL_AGENT_REVIEW_REPORTS,
                        &report_key(report.run_id),
                        RecordVersion::ABSENT,
                        &stored,
                    )?;
                    writes.put(
                        &LOCAL_AGENT_REPORTS_BY_SCOPE,
                        &scope_key(&stored),
                        &report.run_id.to_hex(),
                    )?;
                    for item in &report.suggestions {
                        if snapshot
                            .version(&LOCAL_AGENT_SUGGESTION_RUNS, &suggestion_key(&item.id))?
                            != RecordVersion::ABSENT
                        {
                            return Err(invalid(SAVE));
                        }
                        writes.put_if(
                            &LOCAL_AGENT_SUGGESTION_RUNS,
                            &suggestion_key(&item.id),
                            RecordVersion::ABSENT,
                            &report.run_id.to_hex(),
                        )?;
                    }
                    Ok((writes, ()))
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
    let durable = store.durable_handle();
    store
        .write(
            payload_bytes_of(&(&local_pull_request_id, &now_ms, &repository_identity))?,
            move |_| {
                durable.commit_optimistic(|snapshot| {
                    let mut writes = WriteSet::new();
                    stage_expired_removal(snapshot, &mut writes, now_ms)?;
                    let prefix = scope_prefix(&repository_identity, &local_pull_request_id);
                    let mut stored = Vec::new();
                    for (_, entry) in
                        snapshot.scan_prefix(&LOCAL_AGENT_REPORTS_BY_SCOPE, &prefix)?
                    {
                        let run_id =
                            AgentRunId::try_from(entry.value).map_err(|_| invalid(LIST))?;
                        let Some(loaded) = load_report(snapshot, run_id)? else {
                            return Err(invalid(LIST));
                        };
                        if loaded.stored.expires_at_ms > now_ms {
                            stored.push(loaded.stored);
                        }
                    }
                    stored.sort_by_key(|item| std::cmp::Reverse(item.created_at_ms));
                    stored.truncate(MAX_REPORTS);
                    Ok((writes, stored.into_iter().map(|item| item.report).collect()))
                })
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
    let durable = store.durable_handle();
    store
        .read(move |_| {
            let snapshot = durable.snapshot()?;
            let Some(run_id) = indexed_run(&snapshot, &suggestion_id)? else { return Ok(None) };
            let Some(loaded) = load_report(&snapshot, run_id)? else { return Ok(None) };
            let stored = loaded.stored;
            if stored.repository_identity != repository_identity
                || stored.local_pull_request_id != local_pull_request_id
                || stored.expires_at_ms <= now_ms
            {
                return Ok(None);
            }
            Ok(stored.report.suggestions.into_iter().find(|item| item.id == suggestion_id))
        })
        .await
}

pub async fn settle_local_agent_suggestion(
    store: &SqlStore,
    suggestion_id: String,
    accepted: bool,
) -> Result<bool> {
    let durable = store.durable_handle();
    store
        .write(payload_bytes_of(&(&accepted, &suggestion_id))?, move |_| {
            durable.commit_optimistic(|snapshot| {
                let Some(run_id) = indexed_run(snapshot, &suggestion_id)? else {
                    return Ok((WriteSet::new(), false));
                };
                let Some((mut loaded, index)) = locate_pending(snapshot, run_id, &suggestion_id)?
                else {
                    return Ok((WriteSet::new(), false));
                };
                loaded.stored.report.suggestions[index].state = if accepted {
                    LocalAgentSuggestionState::Accepted
                } else {
                    LocalAgentSuggestionState::Rejected
                };
                let mut writes = WriteSet::new();
                stage_report(&mut writes, loaded)?;
                Ok((writes, true))
            })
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
    let durable = store.durable_handle();
    store
        .write(
            payload_bytes_of(&(
                &next_revision_oid,
                &previous_revision_oid,
                &stale_suggestion_ids,
                &suggestion_id,
            ))?,
            move |_| {
                durable.commit_optimistic(|snapshot| {
                    let Some((mut loaded, index)) =
                        locate_pending(snapshot, run_id, &suggestion_id)?
                    else {
                        return Ok((WriteSet::new(), false));
                    };
                    loaded.stored.report.suggestions[index].state =
                        LocalAgentSuggestionState::Accepted;
                    for stale_id in &stale_suggestion_ids {
                        let item = loaded
                            .stored
                            .report
                            .suggestions
                            .iter_mut()
                            .find(|item| &item.id == stale_id)
                            .ok_or_else(|| invalid(CARRY))?;
                        if !matches!(item.state, LocalAgentSuggestionState::Pending) {
                            return Ok((WriteSet::new(), false));
                        }
                        item.state = LocalAgentSuggestionState::Stale;
                    }
                    if loaded.stored.report.source_revision_oid.as_str() != previous_revision_oid {
                        return Err(invalid(CARRY));
                    }
                    let next = LocalPullRequestRevisionOid::new(next_revision_oid.clone());
                    loaded.stored.report.source_revision_oid = next.clone();
                    for item in &mut loaded.stored.report.suggestions {
                        item.source_revision_oid = next.clone();
                    }
                    let mut writes = WriteSet::new();
                    stage_report(&mut writes, loaded)?;
                    Ok((writes, true))
                })
            },
        )
        .await
}
