// see NGG-2350
use std::collections::BTreeSet;

use diesel::dsl::count_star;
use diesel::prelude::*;
use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use shared_types::review_marks::{ReviewMark, ReviewMarkSet};
use shared_types::{ReviewAnalysisScope, ReviewNodeId};

use crate::SqlStore;
use crate::engine::{
    REVIEW_MARK_HEADS, REVIEW_MARKS, RecordKey, RecordVersion, Snapshot, WriteSet,
};
use crate::sql::error::sql_err;
use crate::sql::schema::{
    provider_account, provider_repository, pull_request, pull_request_review_comparison,
};

pub const MAX_REVIEW_MARK_NODE_ID_BYTES: usize = 256;
pub const MAX_REVIEW_MARKS_PER_PR: usize = 4096;
pub const RETAINED_REVIEW_MARK_HEADS: usize = 2;

const MAX_HEAD_OID_BYTES: usize = 64;
const CONTENT_ANCHOR_HEX_BYTES: usize = 64;
const OWNER_SUBJECT: &str = "pull_request";
const SET_OPERATION: &str = "set_review_mark";
const CLEAR_OPERATION: &str = "clear_review_mark";
const LIST_OPERATION: &str = "list_review_marks";
const PRUNE_OPERATION: &str = "prune_review_marks";
const INVALID_NODE: &str = "review mark node id is empty or too long";
const INVALID_HEAD: &str = "review mark head oid is empty or too long";
const INVALID_ANCHOR: &str = "review mark content anchor is invalid";
const MARK_LIMIT: &str = "review mark limit reached for pull request";
const INVALID_SCOPE: &str = "review mark scope does not name an owned pull request";
const STALE_SCOPE: &str = "review mark scope is no longer current";
const FILE_KIND: &str = "file";
const SECTION_KIND: &str = "section";
const EMPTY_SECTION: &str = "";
const EXPECTED_SCOPE_OWNER_ROWS: i64 = 1;

const _: () = assert!(RETAINED_REVIEW_MARK_HEADS == 2);
const _: () = assert!(MAX_REVIEW_MARKS_PER_PR > 0);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredReviewMarkHead {
    pub current_head_oid: String,
    pub previous_head_oid: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredReviewMark {
    pub head_oid: String,
    pub node_kind: String,
    pub file_id: String,
    pub section_id: String,
    pub content_anchor: Option<String>,
}

struct NodeParts {
    kind: &'static str,
    file_id: String,
    section_id: String,
}

struct Retained {
    writes: WriteSet,
    marks: Vec<(RecordKey, StoredReviewMark)>,
    pruned: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HeadWrite {
    Always,
    WhenChanged,
}

fn node_parts(node: &ReviewNodeId) -> Result<NodeParts> {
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
    Ok(NodeParts { kind, file_id: file_id.to_owned(), section_id: section_id.to_owned() })
}

fn validate_anchor(parts: &NodeParts, content_anchor: Option<&str>) -> Result<()> {
    let malformed = content_anchor.is_some_and(|anchor| {
        anchor.len() != CONTENT_ANCHOR_HEX_BYTES
            || !anchor.bytes().all(|byte| byte.is_ascii_hexdigit())
    });
    if malformed
        || (parts.kind == SECTION_KIND && content_anchor.is_none())
        || (parts.kind == FILE_KIND && content_anchor.is_some())
    {
        return Err(Error::Validation { reason: INVALID_ANCHOR.to_owned() });
    }
    Ok(())
}

fn validate_head(scope: &ReviewAnalysisScope) -> Result<()> {
    if scope.head_oid.is_empty() || scope.head_oid.len() > MAX_HEAD_OID_BYTES {
        return Err(Error::Validation { reason: INVALID_HEAD.to_owned() });
    }
    Ok(())
}

fn node_id(mark: &StoredReviewMark) -> Result<ReviewNodeId> {
    match mark.node_kind.as_str() {
        FILE_KIND if mark.section_id.is_empty() => {
            Ok(ReviewNodeId::File { file_id: mark.file_id.clone() })
        }
        SECTION_KIND if !mark.section_id.is_empty() => Ok(ReviewNodeId::Section {
            file_id: mark.file_id.clone(),
            section_id: mark.section_id.clone(),
        }),
        _ => Err(Error::Validation { reason: INVALID_NODE.to_owned() }),
    }
}

fn pull_request_key(scope: &ReviewAnalysisScope) -> RecordKey {
    RecordKey::new()
        .text(&scope.provider_account_id)
        .text(&scope.provider_repository_id)
        .text(&scope.pull_request_id)
}

fn mark_key(scope: &ReviewAnalysisScope, parts: &NodeParts) -> RecordKey {
    pull_request_key(scope)
        .text(&scope.head_oid)
        .text(parts.kind)
        .text(&parts.file_id)
        .text(&parts.section_id)
}

fn retain(
    snapshot: &Snapshot,
    scope: &ReviewAnalysisScope,
    head_write: HeadWrite,
) -> Result<Retained> {
    let pull_request = pull_request_key(scope);
    let (version, head, head_changed) = match snapshot.get(&REVIEW_MARK_HEADS, &pull_request)? {
        Some(record) if record.value.current_head_oid == scope.head_oid => {
            (record.version, record.value, false)
        }
        Some(record) => (
            record.version,
            StoredReviewMarkHead {
                current_head_oid: scope.head_oid.clone(),
                previous_head_oid: Some(record.value.current_head_oid),
            },
            true,
        ),
        None => (
            RecordVersion::ABSENT,
            StoredReviewMarkHead {
                current_head_oid: scope.head_oid.clone(),
                previous_head_oid: None,
            },
            true,
        ),
    };
    let mut marks = Vec::new();
    let mut stale_heads = BTreeSet::new();
    let mut pruned = 0;
    for (key, record) in snapshot.scan_prefix(&REVIEW_MARKS, &pull_request)? {
        let retained = record.value.head_oid == head.current_head_oid
            || head.previous_head_oid.as_deref() == Some(record.value.head_oid.as_str());
        if retained {
            marks.push((key, record.value));
        } else {
            pruned += 1;
            stale_heads.insert(record.value.head_oid);
        }
    }
    let mut writes = WriteSet::new();
    for stale_head in &stale_heads {
        writes.delete_prefix(&REVIEW_MARKS, &pull_request.clone().text(stale_head))?;
    }
    if head_write == HeadWrite::Always || head_changed || pruned > 0 {
        writes.put_if(&REVIEW_MARK_HEADS, &pull_request, version, &head)?;
    }
    Ok(Retained { writes, marks, pruned })
}

fn owner_count(
    connection: &mut SqliteConnection,
    scope: &ReviewAnalysisScope,
    operation: &'static str,
) -> Result<i64> {
    pull_request::table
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
        .map_err(sql_err(operation, OWNER_SUBJECT))
}

fn current_comparison(
    connection: &mut SqliteConnection,
    scope: &ReviewAnalysisScope,
) -> Result<Option<(String, String)>> {
    pull_request::table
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
        .map_err(sql_err(SET_OPERATION, OWNER_SUBJECT))
}

impl SqlStore {
    async fn require_owned_scope(
        &self,
        scope: &ReviewAnalysisScope,
        operation: &'static str,
    ) -> Result<()> {
        validate_head(scope)?;
        let owned = scope.clone();
        let owners =
            self.read(move |connection| owner_count(connection, &owned, operation)).await?;
        if owners != EXPECTED_SCOPE_OWNER_ROWS {
            return Err(Error::Validation { reason: INVALID_SCOPE.to_owned() });
        }
        Ok(())
    }

    async fn require_current_scope(&self, scope: &ReviewAnalysisScope) -> Result<()> {
        validate_head(scope)?;
        let owned = scope.clone();
        let current = self.read(move |connection| current_comparison(connection, &owned)).await?;
        match current {
            Some((head_oid, base_oid))
                if head_oid == scope.head_oid && base_oid == scope.base_oid =>
            {
                Ok(())
            }
            Some(_) | None => Err(Error::Validation { reason: STALE_SCOPE.to_owned() }),
        }
    }

    fn put_mark(
        &self,
        scope: &ReviewAnalysisScope,
        parts: &NodeParts,
        content_anchor: Option<String>,
    ) -> Result<()> {
        let key = mark_key(scope, parts);
        let mark = StoredReviewMark {
            head_oid: scope.head_oid.clone(),
            node_kind: parts.kind.to_owned(),
            file_id: parts.file_id.clone(),
            section_id: parts.section_id.clone(),
            content_anchor,
        };
        self.durable().commit_optimistic(|snapshot| {
            let mut retained = retain(snapshot, scope, HeadWrite::Always)?;
            let others = retained.marks.iter().filter(|(existing, _)| *existing != key).count();
            if others >= MAX_REVIEW_MARKS_PER_PR {
                return Err(Error::Validation { reason: MARK_LIMIT.to_owned() });
            }
            retained.writes.put(&REVIEW_MARKS, &key, &mark)?;
            Ok((retained.writes, ()))
        })
    }

    pub async fn set_review_mark(
        &self,
        scope: ReviewAnalysisScope,
        node_id: ReviewNodeId,
        content_anchor: Option<String>,
    ) -> Result<()> {
        let parts = node_parts(&node_id)?;
        validate_anchor(&parts, content_anchor.as_deref())?;
        self.require_owned_scope(&scope, SET_OPERATION).await?;
        self.put_mark(&scope, &parts, content_anchor)
    }

    pub async fn set_review_mark_for_current_scope(
        &self,
        scope: ReviewAnalysisScope,
        node_id: ReviewNodeId,
        content_anchor: Option<String>,
    ) -> Result<()> {
        let parts = node_parts(&node_id)?;
        validate_anchor(&parts, content_anchor.as_deref())?;
        self.require_current_scope(&scope).await?;
        self.put_mark(&scope, &parts, content_anchor)
    }

    pub async fn clear_review_mark(
        &self,
        scope: ReviewAnalysisScope,
        node_id: ReviewNodeId,
    ) -> Result<()> {
        let parts = node_parts(&node_id)?;
        self.require_owned_scope(&scope, CLEAR_OPERATION).await?;
        self.durable().commit_optimistic(|snapshot| {
            let mut retained = retain(snapshot, &scope, HeadWrite::Always)?;
            for (key, mark) in &retained.marks {
                if mark.node_kind == parts.kind
                    && mark.file_id == parts.file_id
                    && mark.section_id == parts.section_id
                {
                    retained.writes.delete(&REVIEW_MARKS, key)?;
                }
            }
            Ok((retained.writes, ()))
        })
    }

    pub async fn list_review_marks(&self, scope: ReviewAnalysisScope) -> Result<ReviewMarkSet> {
        self.require_owned_scope(&scope, LIST_OPERATION).await?;
        let marks = self.durable().commit_optimistic(|snapshot| {
            let retained = retain(snapshot, &scope, HeadWrite::WhenChanged)?;
            Ok((retained.writes, retained.marks))
        })?;
        if marks.len() > MAX_REVIEW_MARKS_PER_PR {
            return Err(Error::Validation { reason: MARK_LIMIT.to_owned() });
        }
        let mut result = ReviewMarkSet { current: Vec::new(), older_head: Vec::new() };
        for (_, stored) in marks {
            let mark = ReviewMark {
                node_id: node_id(&stored)?,
                head_oid: stored.head_oid,
                content_anchor: stored.content_anchor,
            };
            if mark.head_oid == scope.head_oid {
                result.current.push(mark);
            } else {
                result.older_head.push(mark);
            }
        }
        Ok(result)
    }

    pub async fn prune_review_marks(&self, scope: ReviewAnalysisScope) -> Result<usize> {
        self.require_owned_scope(&scope, PRUNE_OPERATION).await?;
        self.durable().commit_optimistic(|snapshot| {
            let retained = retain(snapshot, &scope, HeadWrite::WhenChanged)?;
            Ok((retained.writes, retained.pruned))
        })
    }
}
