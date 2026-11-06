use diesel::dsl::count_star;
use diesel::prelude::*;
use diesel::upsert::excluded;
use shared_errors::{Error, Result};
use shared_types::review_marks::{ReviewMark, ReviewMarkSet};
use shared_types::{ReviewAnalysisScope, ReviewNodeId};

use crate::sql::error::{sql_err, write_transaction};
use crate::sql::schema::{
    provider_account, provider_repository, pull_request, pull_request_review_comparison,
    review_mark, review_mark_head,
};
use crate::sql::worker::{SqlStore, payload_bytes_of};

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

const _: () = assert!(RETAINED_REVIEW_MARK_HEADS == 2);
const _: () = assert!(MAX_REVIEW_MARKS_PER_PR > 0);
const _: () = assert!(MARK_LIMIT_PROBE_ROWS > 0);
const _: () = assert!(MAX_REVIEW_MARKS_PER_PR < i64::MAX - MARK_LIMIT_PROBE_ROWS);

#[derive(Queryable, Selectable)]
#[diesel(table_name = review_mark)]
struct MarkRow {
    head_oid: String,
    node_kind: String,
    file_id: String,
    section_id: String,
    content_anchor: Option<String>,
}

#[derive(Insertable)]
#[diesel(table_name = review_mark_head)]
struct NewHead<'a> {
    provider_account_id: &'a str,
    provider_repository_id: &'a str,
    pull_request_id: &'a str,
    current_head_oid: &'a str,
}

#[derive(Insertable)]
#[diesel(table_name = review_mark)]
struct NewMark<'a> {
    provider_account_id: &'a str,
    provider_repository_id: &'a str,
    pull_request_id: &'a str,
    head_oid: &'a str,
    node_kind: &'a str,
    file_id: &'a str,
    section_id: &'a str,
    content_anchor: Option<&'a str>,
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
    let owner: i64 = pull_request::table
        .inner_join(
            provider_repository::table
                .on(pull_request::provider_repository_id.eq(provider_repository::id)),
        )
        .inner_join(
            provider_account::table
                .on(provider_repository::provider_account_id.eq(provider_account::id)),
        )
        .filter(pull_request::id.eq(&scope.pull_request_id))
        .filter(provider_repository::id.eq(&scope.provider_repository_id))
        .filter(provider_account::id.eq(&scope.provider_account_id))
        .select(count_star())
        .get_result(connection)
        .map_err(sql_err(PRUNE_OPERATION, HEAD_TABLE))?;
    if owner != EXPECTED_SCOPE_OWNER_ROWS {
        return Err(Error::Validation { reason: INVALID_SCOPE.to_owned() });
    }
    diesel::query_dsl::methods::FilterDsl::filter(
        diesel::insert_into(review_mark_head::table)
            .values(NewHead {
                provider_account_id: &scope.provider_account_id,
                provider_repository_id: &scope.provider_repository_id,
                pull_request_id: &scope.pull_request_id,
                current_head_oid: &scope.head_oid,
            })
            .on_conflict((
                review_mark_head::provider_account_id,
                review_mark_head::provider_repository_id,
                review_mark_head::pull_request_id,
            ))
            .do_update()
            .set((
                review_mark_head::previous_head_oid
                    .eq(review_mark_head::current_head_oid.nullable()),
                review_mark_head::current_head_oid.eq(excluded(review_mark_head::current_head_oid)),
            )),
        review_mark_head::current_head_oid.ne(excluded(review_mark_head::current_head_oid)),
    )
    .execute(connection)
    .map_err(sql_err(PRUNE_OPERATION, HEAD_TABLE))?;
    Ok(())
}

fn prune_rows(connection: &mut SqliteConnection, scope: &ReviewAnalysisScope) -> Result<usize> {
    let retained: (String, Option<String>) = review_mark_head::table
        .filter(review_mark_head::provider_account_id.eq(&scope.provider_account_id))
        .filter(review_mark_head::provider_repository_id.eq(&scope.provider_repository_id))
        .filter(review_mark_head::pull_request_id.eq(&scope.pull_request_id))
        .select((review_mark_head::current_head_oid, review_mark_head::previous_head_oid))
        .get_result(connection)
        .map_err(sql_err(PRUNE_OPERATION, HEAD_TABLE))?;
    let previous = match &retained.1 {
        Some(previous) => previous.as_str(),
        None => retained.0.as_str(),
    };
    diesel::delete(review_mark::table)
        .filter(review_mark::provider_account_id.eq(&scope.provider_account_id))
        .filter(review_mark::provider_repository_id.eq(&scope.provider_repository_id))
        .filter(review_mark::pull_request_id.eq(&scope.pull_request_id))
        .filter(review_mark::head_oid.ne(&retained.0).and(review_mark::head_oid.ne(previous)))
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
    review_mark::table
        .filter(review_mark::provider_account_id.eq(&scope.provider_account_id))
        .filter(review_mark::provider_repository_id.eq(&scope.provider_repository_id))
        .filter(review_mark::pull_request_id.eq(&scope.pull_request_id))
        .select(count_star())
        .get_result(connection)
        .map_err(sql_err(SET_OPERATION, MARK_TABLE))
}

fn insert_mark(
    connection: &mut SqliteConnection,
    scope: &ReviewAnalysisScope,
    kind: &str,
    file_id: &str,
    section_id: &str,
    content_anchor: Option<&str>,
) -> Result<()> {
    diesel::insert_into(review_mark::table)
        .values(NewMark {
            provider_account_id: &scope.provider_account_id,
            provider_repository_id: &scope.provider_repository_id,
            pull_request_id: &scope.pull_request_id,
            head_oid: &scope.head_oid,
            node_kind: kind,
            file_id,
            section_id,
            content_anchor,
        })
        .on_conflict((
            review_mark::provider_account_id,
            review_mark::provider_repository_id,
            review_mark::pull_request_id,
            review_mark::head_oid,
            review_mark::node_kind,
            review_mark::file_id,
            review_mark::section_id,
        ))
        .do_update()
        .set(review_mark::content_anchor.eq(excluded(review_mark::content_anchor)))
        .execute(connection)
        .map_err(sql_err(SET_OPERATION, MARK_TABLE))?;
    Ok(())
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
        insert_mark(connection, scope, kind, file_id, section_id, content_anchor)?;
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
        let current: Option<(String, String)> = pull_request::table
            .inner_join(
                provider_repository::table
                    .on(pull_request::provider_repository_id.eq(provider_repository::id)),
            )
            .inner_join(
                provider_account::table
                    .on(provider_repository::provider_account_id.eq(provider_account::id)),
            )
            .inner_join(
                pull_request_review_comparison::table
                    .on(pull_request_review_comparison::pull_request_id.eq(pull_request::id)),
            )
            .filter(pull_request::id.eq(&scope.pull_request_id))
            .filter(provider_repository::id.eq(&scope.provider_repository_id))
            .filter(provider_account::id.eq(&scope.provider_account_id))
            .filter(pull_request::head_oid.eq(pull_request_review_comparison::head_oid))
            .select((
                pull_request_review_comparison::head_oid,
                pull_request_review_comparison::effective_base_oid,
            ))
            .first(connection)
            .optional()
            .map_err(sql_err(SET_OPERATION, MARK_TABLE))?;
        let Some(current) = current else {
            return Err(Error::Validation { reason: STALE_SCOPE.to_owned() });
        };
        if current.0 != scope.head_oid || current.1 != scope.base_oid {
            return Err(Error::Validation { reason: STALE_SCOPE.to_owned() });
        }
        record_and_prune(connection, scope)?;
        insert_mark(connection, scope, kind, file_id, section_id, content_anchor)?;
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
        diesel::delete(review_mark::table)
            .filter(review_mark::provider_account_id.eq(&scope.provider_account_id))
            .filter(review_mark::provider_repository_id.eq(&scope.provider_repository_id))
            .filter(review_mark::pull_request_id.eq(&scope.pull_request_id))
            .filter(review_mark::node_kind.eq(kind))
            .filter(review_mark::section_id.eq(section_id))
            .filter(review_mark::file_id.eq(file_id))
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
        let rows: Vec<MarkRow> = review_mark::table
            .filter(review_mark::provider_account_id.eq(&scope.provider_account_id))
            .filter(review_mark::provider_repository_id.eq(&scope.provider_repository_id))
            .filter(review_mark::pull_request_id.eq(&scope.pull_request_id))
            .order((
                review_mark::head_oid,
                review_mark::node_kind,
                review_mark::file_id,
                review_mark::section_id,
            ))
            .limit(MAX_REVIEW_MARKS_PER_PR + MARK_LIMIT_PROBE_ROWS)
            .select(MarkRow::as_select())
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
        self.write(payload_bytes_of(&(&content_anchor, &node_id, &scope))?, move |connection| {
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
        self.write(payload_bytes_of(&(&content_anchor, &node_id, &scope))?, move |connection| {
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
        self.write(payload_bytes_of(&(&node_id, &scope))?, move |connection| {
            clear_review_mark(connection, &scope, &node_id)
        })
        .await
    }

    pub async fn list_review_marks(&self, scope: ReviewAnalysisScope) -> Result<ReviewMarkSet> {
        self.write(payload_bytes_of(&scope)?, move |connection| {
            list_review_marks(connection, &scope)
        })
        .await
    }

    pub async fn prune_review_marks(&self, scope: ReviewAnalysisScope) -> Result<usize> {
        self.maintenance(payload_bytes_of(&scope)?, move |connection| {
            prune_review_marks(connection, &scope)
        })
        .await
    }
}
