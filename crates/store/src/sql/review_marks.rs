use diesel::prelude::*;
use diesel::sql_query;
use diesel::sql_types::{BigInt, Text};
use shared_errors::{Error, Result};
use shared_types::review_marks::{ReviewMark, ReviewMarkSet};
use shared_types::{ReviewAnalysisScope, ReviewNodeId};

use crate::sql::error::{sql_err, write_transaction};
use crate::sql::worker::SqlStore;

pub const MAX_REVIEW_MARK_NODE_ID_BYTES: usize = 256;
pub const MAX_REVIEW_MARKS_PER_PR: i64 = 4096;
pub const RETAINED_REVIEW_MARK_HEADS: usize = 2;

const MARK_TABLE: &str = "review_mark";
const HEAD_TABLE: &str = "review_mark_head";
const SET_OPERATION: &str = "set_review_mark";
const CLEAR_OPERATION: &str = "clear_review_mark";
const LIST_OPERATION: &str = "list_review_marks";
const PRUNE_OPERATION: &str = "prune_review_marks";
const INVALID_NODE: &str = "review mark node id is empty or too long";
const INVALID_ANCHOR: &str = "review mark content anchor is invalid";
const CONTENT_ANCHOR_HEX_BYTES: usize = 64;
const MARK_LIMIT: &str = "review mark limit reached for pull request";
const INVALID_SCOPE: &str = "review mark scope does not name an owned pull request";
const STALE_SCOPE: &str = "review mark scope is no longer current";
const FILE_KIND: &str = "file";
const SECTION_KIND: &str = "section";
const EMPTY_SECTION: &str = "";
const EXPECTED_SCOPE_OWNER_ROWS: i64 = 1;
const MARK_LIMIT_PROBE_ROWS: i64 = 1;

const SCOPE_OWNER_QUERY: &str = "SELECT COUNT(*) AS value FROM pull_request pr JOIN provider_repository repo ON pr.provider_repository_id = repo.id JOIN provider_account account ON repo.provider_account_id = account.id WHERE pr.id = ? AND repo.id = ? AND account.id = ?";
const CURRENT_SCOPE_QUERY: &str = "SELECT comparison.head_oid, comparison.effective_base_oid FROM pull_request pr JOIN pull_request_review_comparison comparison ON comparison.pull_request_id = pr.id JOIN provider_repository repo ON repo.id = pr.provider_repository_id JOIN provider_account account ON account.id = repo.provider_account_id WHERE pr.id = ? AND repo.id = ? AND account.id = ? AND pr.head_oid = comparison.head_oid";
const RECORD_HEAD: &str = "INSERT INTO review_mark_head (provider_account_id, provider_repository_id, pull_request_id, current_head_oid) VALUES (?, ?, ?, ?) ON CONFLICT(provider_account_id, provider_repository_id, pull_request_id) DO UPDATE SET previous_head_oid = review_mark_head.current_head_oid, current_head_oid = excluded.current_head_oid WHERE review_mark_head.current_head_oid <> excluded.current_head_oid";
const PRUNE_HEADS: &str = "DELETE FROM review_mark WHERE provider_account_id = ? AND provider_repository_id = ? AND pull_request_id = ? AND head_oid NOT IN (SELECT current_head_oid FROM review_mark_head WHERE provider_account_id = ? AND provider_repository_id = ? AND pull_request_id = ? UNION SELECT previous_head_oid FROM review_mark_head WHERE provider_account_id = ? AND provider_repository_id = ? AND pull_request_id = ? AND previous_head_oid IS NOT NULL)";
const INSERT_MARK: &str = "INSERT INTO review_mark (provider_account_id, provider_repository_id, pull_request_id, head_oid, node_kind, file_id, section_id, content_anchor) VALUES (?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT(provider_account_id, provider_repository_id, pull_request_id, head_oid, node_kind, file_id, section_id) DO UPDATE SET content_anchor = excluded.content_anchor";
const DELETE_MARK: &str = "DELETE FROM review_mark WHERE provider_account_id = ? AND provider_repository_id = ? AND pull_request_id = ? AND node_kind = ? AND section_id = ? AND file_id = ?";
const COUNT_MARKS: &str = "SELECT COUNT(*) AS value FROM review_mark WHERE provider_account_id = ? AND provider_repository_id = ? AND pull_request_id = ?";
const SELECT_MARKS: &str = "SELECT head_oid, node_kind, file_id, section_id, content_anchor FROM review_mark WHERE provider_account_id = ? AND provider_repository_id = ? AND pull_request_id = ? ORDER BY head_oid, node_kind, file_id, section_id LIMIT ?";

const _: () = assert!(RETAINED_REVIEW_MARK_HEADS == 2);
const _: () = assert!(MAX_REVIEW_MARKS_PER_PR > 0);
const _: () = assert!(MARK_LIMIT_PROBE_ROWS > 0);
const _: () = assert!(MAX_REVIEW_MARKS_PER_PR < i64::MAX - MARK_LIMIT_PROBE_ROWS);

#[derive(QueryableByName)]
struct CountRow {
    #[diesel(sql_type = BigInt)]
    value: i64,
}

#[derive(QueryableByName)]
struct HeadRow {
    #[diesel(sql_type = Text)]
    head_oid: String,
    #[diesel(sql_type = Text)]
    effective_base_oid: String,
}

#[derive(QueryableByName)]
struct MarkRow {
    #[diesel(sql_type = Text)]
    head_oid: String,
    #[diesel(sql_type = Text)]
    node_kind: String,
    #[diesel(sql_type = Text)]
    file_id: String,
    #[diesel(sql_type = Text)]
    section_id: String,
    #[diesel(sql_type = diesel::sql_types::Nullable<Text>)]
    content_anchor: Option<String>,
}

fn node_parts(node: &ReviewNodeId) -> Result<(&'static str, &str, &str)> {
    let (kind, file_id, section_id) = match node {
        ReviewNodeId::File { file_id } => (FILE_KIND, file_id.as_str(), EMPTY_SECTION),
        ReviewNodeId::Section { file_id, section_id } => {
            (SECTION_KIND, file_id.as_str(), section_id.as_str())
        }
    };
    if file_id.is_empty()
        || file_id.len() > MAX_REVIEW_MARK_NODE_ID_BYTES
        || section_id.len() > MAX_REVIEW_MARK_NODE_ID_BYTES
        || (kind == SECTION_KIND && section_id.is_empty())
    {
        return Err(Error::Validation { reason: INVALID_NODE.to_owned() });
    }
    Ok((kind, file_id, section_id))
}

fn record_head(connection: &mut SqliteConnection, scope: &ReviewAnalysisScope) -> Result<()> {
    let owner: CountRow = sql_query(SCOPE_OWNER_QUERY)
        .bind::<Text, _>(&scope.pull_request_id)
        .bind::<Text, _>(&scope.provider_repository_id)
        .bind::<Text, _>(&scope.provider_account_id)
        .get_result(connection)
        .map_err(sql_err(PRUNE_OPERATION, HEAD_TABLE))?;
    if owner.value != EXPECTED_SCOPE_OWNER_ROWS {
        return Err(Error::Validation { reason: INVALID_SCOPE.to_owned() });
    }
    sql_query(RECORD_HEAD)
        .bind::<Text, _>(&scope.provider_account_id)
        .bind::<Text, _>(&scope.provider_repository_id)
        .bind::<Text, _>(&scope.pull_request_id)
        .bind::<Text, _>(&scope.head_oid)
        .execute(connection)
        .map_err(sql_err(PRUNE_OPERATION, HEAD_TABLE))?;
    Ok(())
}

fn prune_rows(connection: &mut SqliteConnection, scope: &ReviewAnalysisScope) -> Result<usize> {
    sql_query(PRUNE_HEADS)
        .bind::<Text, _>(&scope.provider_account_id)
        .bind::<Text, _>(&scope.provider_repository_id)
        .bind::<Text, _>(&scope.pull_request_id)
        .bind::<Text, _>(&scope.provider_account_id)
        .bind::<Text, _>(&scope.provider_repository_id)
        .bind::<Text, _>(&scope.pull_request_id)
        .bind::<Text, _>(&scope.provider_account_id)
        .bind::<Text, _>(&scope.provider_repository_id)
        .bind::<Text, _>(&scope.pull_request_id)
        .execute(connection)
        .map_err(sql_err(PRUNE_OPERATION, MARK_TABLE))
}

fn record_and_prune(
    connection: &mut SqliteConnection,
    scope: &ReviewAnalysisScope,
) -> Result<usize> {
    record_head(connection, scope)?;
    prune_rows(connection, scope)
}

fn count(connection: &mut SqliteConnection, scope: &ReviewAnalysisScope) -> Result<i64> {
    let row: CountRow = sql_query(COUNT_MARKS)
        .bind::<Text, _>(&scope.provider_account_id)
        .bind::<Text, _>(&scope.provider_repository_id)
        .bind::<Text, _>(&scope.pull_request_id)
        .get_result(connection)
        .map_err(sql_err(SET_OPERATION, MARK_TABLE))?;
    Ok(row.value)
}

pub fn set_review_mark(
    connection: &mut SqliteConnection,
    scope: &ReviewAnalysisScope,
    node_id: &ReviewNodeId,
    content_anchor: Option<&str>,
) -> Result<()> {
    let (kind, file_id, section_id) = node_parts(node_id)?;
    if content_anchor.is_some_and(|anchor| {
        anchor.len() != CONTENT_ANCHOR_HEX_BYTES
            || !anchor.bytes().all(|byte| byte.is_ascii_hexdigit())
    }) || (kind == SECTION_KIND && content_anchor.is_none())
        || (kind == FILE_KIND && content_anchor.is_some())
    {
        return Err(Error::Validation { reason: INVALID_ANCHOR.to_owned() });
    }
    write_transaction(connection, SET_OPERATION, MARK_TABLE, |connection| {
        record_and_prune(connection, scope)?;
        sql_query(INSERT_MARK)
            .bind::<Text, _>(&scope.provider_account_id)
            .bind::<Text, _>(&scope.provider_repository_id)
            .bind::<Text, _>(&scope.pull_request_id)
            .bind::<Text, _>(&scope.head_oid)
            .bind::<Text, _>(kind)
            .bind::<Text, _>(file_id)
            .bind::<Text, _>(section_id)
            .bind::<diesel::sql_types::Nullable<Text>, _>(content_anchor)
            .execute(connection)
            .map_err(sql_err(SET_OPERATION, MARK_TABLE))?;
        if count(connection, scope)? > MAX_REVIEW_MARKS_PER_PR {
            return Err(Error::Validation { reason: MARK_LIMIT.to_owned() });
        }
        Ok(())
    })
}

pub fn set_review_mark_for_current_scope(
    connection: &mut SqliteConnection,
    scope: &ReviewAnalysisScope,
    node_id: &ReviewNodeId,
    content_anchor: Option<&str>,
) -> Result<()> {
    let (kind, file_id, section_id) = node_parts(node_id)?;
    if content_anchor.is_some_and(|anchor| {
        anchor.len() != CONTENT_ANCHOR_HEX_BYTES
            || !anchor.bytes().all(|byte| byte.is_ascii_hexdigit())
    }) || (kind == SECTION_KIND && content_anchor.is_none())
        || (kind == FILE_KIND && content_anchor.is_some())
    {
        return Err(Error::Validation { reason: INVALID_ANCHOR.to_owned() });
    }
    write_transaction(connection, SET_OPERATION, MARK_TABLE, |connection| {
        let current: Option<HeadRow> = sql_query(CURRENT_SCOPE_QUERY)
            .bind::<Text, _>(&scope.pull_request_id)
            .bind::<Text, _>(&scope.provider_repository_id)
            .bind::<Text, _>(&scope.provider_account_id)
            .get_result(connection)
            .optional()
            .map_err(sql_err(SET_OPERATION, MARK_TABLE))?;
        let Some(current) = current else {
            return Err(Error::Validation { reason: STALE_SCOPE.to_owned() });
        };
        if current.head_oid != scope.head_oid || current.effective_base_oid != scope.base_oid {
            return Err(Error::Validation { reason: STALE_SCOPE.to_owned() });
        }
        record_and_prune(connection, scope)?;
        sql_query(INSERT_MARK)
            .bind::<Text, _>(&scope.provider_account_id)
            .bind::<Text, _>(&scope.provider_repository_id)
            .bind::<Text, _>(&scope.pull_request_id)
            .bind::<Text, _>(&scope.head_oid)
            .bind::<Text, _>(kind)
            .bind::<Text, _>(file_id)
            .bind::<Text, _>(section_id)
            .bind::<diesel::sql_types::Nullable<Text>, _>(content_anchor)
            .execute(connection)
            .map_err(sql_err(SET_OPERATION, MARK_TABLE))?;
        if count(connection, scope)? > MAX_REVIEW_MARKS_PER_PR {
            return Err(Error::Validation { reason: MARK_LIMIT.to_owned() });
        }
        Ok(())
    })
}

pub fn clear_review_mark(
    connection: &mut SqliteConnection,
    scope: &ReviewAnalysisScope,
    node_id: &ReviewNodeId,
) -> Result<()> {
    let (kind, file_id, section_id) = node_parts(node_id)?;
    write_transaction(connection, CLEAR_OPERATION, MARK_TABLE, |connection| {
        record_and_prune(connection, scope)?;
        sql_query(DELETE_MARK)
            .bind::<Text, _>(&scope.provider_account_id)
            .bind::<Text, _>(&scope.provider_repository_id)
            .bind::<Text, _>(&scope.pull_request_id)
            .bind::<Text, _>(kind)
            .bind::<Text, _>(section_id)
            .bind::<Text, _>(file_id)
            .execute(connection)
            .map_err(sql_err(CLEAR_OPERATION, MARK_TABLE))?;
        Ok(())
    })
}

pub fn prune_review_marks(
    connection: &mut SqliteConnection,
    scope: &ReviewAnalysisScope,
) -> Result<usize> {
    write_transaction(connection, PRUNE_OPERATION, MARK_TABLE, |connection| {
        record_and_prune(connection, scope)
    })
}

pub fn list_review_marks(
    connection: &mut SqliteConnection,
    scope: &ReviewAnalysisScope,
) -> Result<ReviewMarkSet> {
    write_transaction(connection, LIST_OPERATION, MARK_TABLE, |connection| {
        record_and_prune(connection, scope)?;
        let rows: Vec<MarkRow> = sql_query(SELECT_MARKS)
            .bind::<Text, _>(&scope.provider_account_id)
            .bind::<Text, _>(&scope.provider_repository_id)
            .bind::<Text, _>(&scope.pull_request_id)
            .bind::<BigInt, _>(MAX_REVIEW_MARKS_PER_PR + MARK_LIMIT_PROBE_ROWS)
            .load(connection)
            .map_err(sql_err(LIST_OPERATION, MARK_TABLE))?;
        if rows.len() > MAX_REVIEW_MARKS_PER_PR as usize {
            return Err(Error::Validation { reason: MARK_LIMIT.to_owned() });
        }
        let mut result = ReviewMarkSet { current: Vec::new(), older_head: Vec::new() };
        for row in rows {
            let node_id = match row.node_kind.as_str() {
                FILE_KIND if row.section_id.is_empty() => {
                    ReviewNodeId::File { file_id: row.file_id }
                }
                SECTION_KIND if !row.section_id.is_empty() => {
                    ReviewNodeId::Section { file_id: row.file_id, section_id: row.section_id }
                }
                _ => return Err(Error::Validation { reason: INVALID_NODE.to_owned() }),
            };
            let mark =
                ReviewMark { head_oid: row.head_oid, node_id, content_anchor: row.content_anchor };
            if mark.head_oid == scope.head_oid {
                result.current.push(mark);
            } else {
                result.older_head.push(mark);
            }
        }
        Ok(result)
    })
}

impl SqlStore {
    pub async fn set_review_mark(
        &self,
        scope: ReviewAnalysisScope,
        node_id: ReviewNodeId,
        content_anchor: Option<String>,
    ) -> Result<()> {
        self.call(move |connection| {
            set_review_mark(connection, &scope, &node_id, content_anchor.as_deref())
        })
        .await
    }

    pub async fn set_review_mark_for_current_scope(
        &self,
        scope: ReviewAnalysisScope,
        node_id: ReviewNodeId,
        content_anchor: Option<String>,
    ) -> Result<()> {
        self.call(move |connection| {
            set_review_mark_for_current_scope(
                connection,
                &scope,
                &node_id,
                content_anchor.as_deref(),
            )
        })
        .await
    }

    pub async fn clear_review_mark(
        &self,
        scope: ReviewAnalysisScope,
        node_id: ReviewNodeId,
    ) -> Result<()> {
        self.call(move |connection| clear_review_mark(connection, &scope, &node_id)).await
    }

    pub async fn list_review_marks(&self, scope: ReviewAnalysisScope) -> Result<ReviewMarkSet> {
        self.call(move |connection| list_review_marks(connection, &scope)).await
    }

    pub async fn prune_review_marks(&self, scope: ReviewAnalysisScope) -> Result<usize> {
        self.call(move |connection| prune_review_marks(connection, &scope)).await
    }
}
