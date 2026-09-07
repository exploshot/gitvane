use rusqlite::{params, Connection, OptionalExtension, Row};
use shared_errors::Result;

use crate::sql::error::sql_err;
use crate::sql::filter::{SavedPrViewRecord, SavedViewFilter};
use crate::sql::ids::RecordId;
use crate::sql::records::{
    AnchorState, DiffSide, DraftCommentRecord, ProviderAccountRecord, ProviderRepositoryRecord,
    PullRequestRecord, PullRequestState, RepositoryRecord, ReviewDraftRecord, ReviewDraftState,
    ReviewDraftVerdict, StoredDeployment, StoredProviderKind, WorktreePresence, WorktreeRecord,
};
use crate::sql::schema::{
    DRAFT_COMMENT_TABLE, PROVIDER_ACCOUNT_TABLE, PROVIDER_REPOSITORY_TABLE, PULL_REQUEST_TABLE,
    REPOSITORY_TABLE, REVIEW_DRAFT_TABLE, SAVED_PR_VIEW_TABLE, WORKTREE_TABLE,
};

const UPSERT_OPERATION: &str = "sql_upsert";
const UPDATE_OPERATION: &str = "sql_update";
const DELETE_OPERATION: &str = "sql_delete";
const SELECT_OPERATION: &str = "sql_select";
const TRANSACTION_OPERATION: &str = "sql_transaction";
const COMMIT_OPERATION: &str = "sql_commit";

const UPSERT_REPOSITORY: &str = "INSERT INTO repository
    (id, canonical_git_dir, display_name, last_opened_at, pinned_rank)
    VALUES (?1, ?2, ?3, ?4, ?5)
    ON CONFLICT(id) DO UPDATE SET
        canonical_git_dir = excluded.canonical_git_dir,
        display_name = excluded.display_name,
        last_opened_at = excluded.last_opened_at,
        pinned_rank = excluded.pinned_rank";

const UPDATE_REPOSITORY_PATH: &str =
    "UPDATE repository SET canonical_git_dir = ?2, last_opened_at = ?3 WHERE id = ?1";

const UPSERT_WORKTREE: &str = "INSERT INTO worktree
    (id, repository_id, last_known_path, last_seen_at, presence)
    VALUES (?1, ?2, ?3, ?4, ?5)
    ON CONFLICT(id) DO UPDATE SET
        repository_id = excluded.repository_id,
        last_known_path = excluded.last_known_path,
        last_seen_at = excluded.last_seen_at,
        presence = excluded.presence";

const UPDATE_WORKTREE_PATH: &str =
    "UPDATE worktree SET last_known_path = ?2, last_seen_at = ?3 WHERE id = ?1";

const UPDATE_WORKTREE_PRESENCE: &str =
    "UPDATE worktree SET presence = ?2, last_seen_at = ?3 WHERE id = ?1";

const DELETE_WORKTREE: &str = "DELETE FROM worktree WHERE id = ?1";

const UPSERT_PROVIDER_ACCOUNT: &str = "INSERT INTO provider_account
    (id, provider_kind, deployment, host, remote_account_id, credential_reference)
    VALUES (?1, ?2, ?3, ?4, ?5, ?6)
    ON CONFLICT(id) DO UPDATE SET
        provider_kind = excluded.provider_kind,
        deployment = excluded.deployment,
        host = excluded.host,
        remote_account_id = excluded.remote_account_id,
        credential_reference = excluded.credential_reference";

const UPSERT_PROVIDER_REPOSITORY: &str = "INSERT INTO provider_repository
    (id, provider_account_id, remote_repository_id, display_name)
    VALUES (?1, ?2, ?3, ?4)
    ON CONFLICT(id) DO UPDATE SET
        provider_account_id = excluded.provider_account_id,
        remote_repository_id = excluded.remote_repository_id,
        display_name = excluded.display_name";

const UPSERT_PULL_REQUEST: &str = "INSERT INTO pull_request
    (id, provider_repository_id, remote_pull_request_id, number, title, state, head_oid,
     fetched_at)
    VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
    ON CONFLICT(id) DO UPDATE SET
        provider_repository_id = excluded.provider_repository_id,
        remote_pull_request_id = excluded.remote_pull_request_id,
        number = excluded.number,
        title = excluded.title,
        state = excluded.state,
        head_oid = excluded.head_oid,
        fetched_at = excluded.fetched_at";

const UPSERT_REVIEW_DRAFT: &str = "INSERT INTO review_draft
    (id, pull_request_id, local_repository_id, worktree_id, base_oid, head_oid, state, verdict,
     body, updated_at)
    VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
    ON CONFLICT(id) DO UPDATE SET
        pull_request_id = excluded.pull_request_id,
        local_repository_id = excluded.local_repository_id,
        worktree_id = excluded.worktree_id,
        base_oid = excluded.base_oid,
        head_oid = excluded.head_oid,
        state = excluded.state,
        verdict = excluded.verdict,
        body = excluded.body,
        updated_at = excluded.updated_at";

const DELETE_DRAFT_COMMENTS: &str = "DELETE FROM draft_comment WHERE review_draft_id = ?1";

const INSERT_DRAFT_COMMENT: &str = "INSERT INTO draft_comment
    (id, review_draft_id, path, side, line_start, line_end, context_hash, body, anchor_head_oid,
     anchor_state, updated_at)
    VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)";

const SELECT_REVIEW_DRAFT: &str = "SELECT id, pull_request_id, local_repository_id, worktree_id,
    base_oid, head_oid, state, verdict, body, updated_at FROM review_draft WHERE id = ?1";

const SELECT_REVIEW_DRAFTS_BY_STATE: &str =
    "SELECT id, pull_request_id, local_repository_id, worktree_id, base_oid, head_oid, state,
     verdict, body, updated_at FROM review_draft WHERE state = ?1 ORDER BY updated_at DESC";

const SELECT_DRAFT_COMMENTS: &str = "SELECT id, review_draft_id, path, side, line_start, line_end,
    context_hash, body, anchor_head_oid, anchor_state, updated_at FROM draft_comment
    WHERE review_draft_id = ?1 ORDER BY path, line_start, id";

const UPDATE_PULL_REQUEST_HEAD: &str =
    "UPDATE pull_request SET head_oid = ?2, fetched_at = ?3 WHERE id = ?1";

const MARK_ANCHORS_STALE: &str = "UPDATE draft_comment
    SET anchor_state = 'stale', updated_at = ?3
    WHERE anchor_state = 'fresh'
      AND anchor_head_oid <> ?2
      AND review_draft_id IN (SELECT id FROM review_draft WHERE pull_request_id = ?1)";

const UPSERT_SAVED_PR_VIEW: &str = "INSERT INTO saved_pr_view
    (id, name, validated_filter_json, sort_order, updated_at)
    VALUES (?1, ?2, ?3, ?4, ?5)
    ON CONFLICT(id) DO UPDATE SET
        name = excluded.name,
        validated_filter_json = excluded.validated_filter_json,
        sort_order = excluded.sort_order,
        updated_at = excluded.updated_at";

const SELECT_SAVED_PR_VIEWS: &str =
    "SELECT id, name, validated_filter_json, sort_order, updated_at FROM saved_pr_view
     ORDER BY sort_order, name";

const COUNT_DRAFT_COMMENTS: &str = "SELECT COUNT(*) FROM draft_comment WHERE review_draft_id = ?1";

pub(crate) fn upsert_repository(
    connection: &mut Connection,
    record: &RepositoryRecord,
) -> Result<()> {
    record.validated()?;
    connection
        .execute(
            UPSERT_REPOSITORY,
            params![
                record.id,
                record.canonical_git_dir,
                record.display_name,
                record.last_opened_at,
                record.pinned_rank
            ],
        )
        .map(|_| ())
        .map_err(sql_err(UPSERT_OPERATION, REPOSITORY_TABLE))
}

pub(crate) fn update_repository_path(
    connection: &mut Connection,
    repository_id: &RecordId,
    canonical_git_dir: &str,
    last_opened_at: i64,
) -> Result<()> {
    crate::sql::records::validate_locator(canonical_git_dir)?;
    connection
        .execute(UPDATE_REPOSITORY_PATH, params![repository_id, canonical_git_dir, last_opened_at])
        .map(|_| ())
        .map_err(sql_err(UPDATE_OPERATION, REPOSITORY_TABLE))
}

pub(crate) fn upsert_worktree(connection: &mut Connection, record: &WorktreeRecord) -> Result<()> {
    record.validated()?;
    connection
        .execute(
            UPSERT_WORKTREE,
            params![
                record.id,
                record.repository_id,
                record.last_known_path,
                record.last_seen_at,
                record.presence
            ],
        )
        .map(|_| ())
        .map_err(sql_err(UPSERT_OPERATION, WORKTREE_TABLE))
}

pub(crate) fn update_worktree_path(
    connection: &mut Connection,
    worktree_id: &RecordId,
    last_known_path: &str,
    last_seen_at: i64,
) -> Result<()> {
    crate::sql::records::validate_locator(last_known_path)?;
    connection
        .execute(UPDATE_WORKTREE_PATH, params![worktree_id, last_known_path, last_seen_at])
        .map(|_| ())
        .map_err(sql_err(UPDATE_OPERATION, WORKTREE_TABLE))
}

pub(crate) fn set_worktree_presence(
    connection: &mut Connection,
    worktree_id: &RecordId,
    presence: WorktreePresence,
    last_seen_at: i64,
) -> Result<()> {
    connection
        .execute(UPDATE_WORKTREE_PRESENCE, params![worktree_id, presence, last_seen_at])
        .map(|_| ())
        .map_err(sql_err(UPDATE_OPERATION, WORKTREE_TABLE))
}

pub(crate) fn delete_worktree(connection: &mut Connection, worktree_id: &RecordId) -> Result<()> {
    connection
        .execute(DELETE_WORKTREE, params![worktree_id])
        .map(|_| ())
        .map_err(sql_err(DELETE_OPERATION, WORKTREE_TABLE))
}

pub(crate) fn upsert_provider_account(
    connection: &mut Connection,
    record: &ProviderAccountRecord,
) -> Result<()> {
    record.validated()?;
    connection
        .execute(
            UPSERT_PROVIDER_ACCOUNT,
            params![
                record.id,
                record.provider_kind,
                record.deployment,
                record.host,
                record.remote_account_id,
                record.credential_reference
            ],
        )
        .map(|_| ())
        .map_err(sql_err(UPSERT_OPERATION, PROVIDER_ACCOUNT_TABLE))
}

pub(crate) fn upsert_provider_repository(
    connection: &mut Connection,
    record: &ProviderRepositoryRecord,
) -> Result<()> {
    record.validated()?;
    connection
        .execute(
            UPSERT_PROVIDER_REPOSITORY,
            params![
                record.id,
                record.provider_account_id,
                record.remote_repository_id,
                record.display_name
            ],
        )
        .map(|_| ())
        .map_err(sql_err(UPSERT_OPERATION, PROVIDER_REPOSITORY_TABLE))
}

pub(crate) fn upsert_pull_request(
    connection: &mut Connection,
    record: &PullRequestRecord,
) -> Result<()> {
    record.validated()?;
    connection
        .execute(
            UPSERT_PULL_REQUEST,
            params![
                record.id,
                record.provider_repository_id,
                record.remote_pull_request_id,
                record.number,
                record.title,
                record.state,
                record.head_oid,
                record.fetched_at
            ],
        )
        .map(|_| ())
        .map_err(sql_err(UPSERT_OPERATION, PULL_REQUEST_TABLE))
}

pub(crate) fn save_review_draft(
    connection: &mut Connection,
    draft: &ReviewDraftRecord,
    comments: &[DraftCommentRecord],
) -> Result<()> {
    draft.validated()?;
    for comment in comments {
        comment.validated()?;
    }
    let transaction =
        connection.transaction().map_err(sql_err(TRANSACTION_OPERATION, REVIEW_DRAFT_TABLE))?;
    transaction
        .execute(
            UPSERT_REVIEW_DRAFT,
            params![
                draft.id,
                draft.pull_request_id,
                draft.local_repository_id,
                draft.worktree_id,
                draft.base_oid,
                draft.head_oid,
                draft.state,
                draft.verdict,
                draft.body,
                draft.updated_at
            ],
        )
        .map_err(sql_err(UPSERT_OPERATION, REVIEW_DRAFT_TABLE))?;
    transaction
        .execute(DELETE_DRAFT_COMMENTS, params![draft.id])
        .map_err(sql_err(DELETE_OPERATION, DRAFT_COMMENT_TABLE))?;
    for comment in comments {
        transaction
            .execute(
                INSERT_DRAFT_COMMENT,
                params![
                    comment.id,
                    comment.review_draft_id,
                    comment.path,
                    comment.side,
                    comment.line_start,
                    comment.line_end,
                    comment.context_hash,
                    comment.body,
                    comment.anchor_head_oid,
                    comment.anchor_state,
                    comment.updated_at
                ],
            )
            .map_err(sql_err(UPSERT_OPERATION, DRAFT_COMMENT_TABLE))?;
    }
    transaction.commit().map_err(sql_err(COMMIT_OPERATION, REVIEW_DRAFT_TABLE))
}

pub(crate) fn load_review_draft(
    connection: &mut Connection,
    draft_id: &RecordId,
) -> Result<Option<(ReviewDraftRecord, Vec<DraftCommentRecord>)>> {
    let raw = connection
        .query_row(SELECT_REVIEW_DRAFT, params![draft_id], read_raw_draft)
        .optional()
        .map_err(sql_err(SELECT_OPERATION, REVIEW_DRAFT_TABLE))?;
    let Some(raw) = raw else {
        return Ok(None);
    };
    let draft = hydrate_draft(raw)?;
    let comments = load_draft_comments(connection, draft_id)?;
    Ok(Some((draft, comments)))
}

pub(crate) fn load_draft_comments(
    connection: &mut Connection,
    draft_id: &RecordId,
) -> Result<Vec<DraftCommentRecord>> {
    let mut statement = connection
        .prepare(SELECT_DRAFT_COMMENTS)
        .map_err(sql_err(SELECT_OPERATION, DRAFT_COMMENT_TABLE))?;
    let rows = statement
        .query_map(params![draft_id], read_raw_comment)
        .map_err(sql_err(SELECT_OPERATION, DRAFT_COMMENT_TABLE))?;
    let mut raws = Vec::new();
    for row in rows {
        raws.push(row.map_err(sql_err(SELECT_OPERATION, DRAFT_COMMENT_TABLE))?);
    }
    raws.into_iter().map(hydrate_comment).collect()
}

pub(crate) fn list_review_drafts_by_state(
    connection: &mut Connection,
    state: ReviewDraftState,
) -> Result<Vec<ReviewDraftRecord>> {
    let mut statement = connection
        .prepare(SELECT_REVIEW_DRAFTS_BY_STATE)
        .map_err(sql_err(SELECT_OPERATION, REVIEW_DRAFT_TABLE))?;
    let rows = statement
        .query_map(params![state], read_raw_draft)
        .map_err(sql_err(SELECT_OPERATION, REVIEW_DRAFT_TABLE))?;
    let mut raws = Vec::new();
    for row in rows {
        raws.push(row.map_err(sql_err(SELECT_OPERATION, REVIEW_DRAFT_TABLE))?);
    }
    raws.into_iter().map(hydrate_draft).collect()
}

pub(crate) fn count_draft_comments(
    connection: &mut Connection,
    draft_id: &RecordId,
) -> Result<i64> {
    connection
        .query_row(COUNT_DRAFT_COMMENTS, params![draft_id], |row| row.get(0))
        .map_err(sql_err(SELECT_OPERATION, DRAFT_COMMENT_TABLE))
}

pub(crate) fn record_pull_request_head(
    connection: &mut Connection,
    pull_request_id: &RecordId,
    head_oid: &str,
    observed_at: i64,
) -> Result<u64> {
    crate::sql::records::validate_commit_oid(head_oid)?;
    let transaction =
        connection.transaction().map_err(sql_err(TRANSACTION_OPERATION, PULL_REQUEST_TABLE))?;
    transaction
        .execute(UPDATE_PULL_REQUEST_HEAD, params![pull_request_id, head_oid, observed_at])
        .map_err(sql_err(UPDATE_OPERATION, PULL_REQUEST_TABLE))?;
    let stale = transaction
        .execute(MARK_ANCHORS_STALE, params![pull_request_id, head_oid, observed_at])
        .map_err(sql_err(UPDATE_OPERATION, DRAFT_COMMENT_TABLE))?;
    transaction.commit().map_err(sql_err(COMMIT_OPERATION, PULL_REQUEST_TABLE))?;
    Ok(stale as u64)
}

pub(crate) fn upsert_saved_pr_view(
    connection: &mut Connection,
    record: &SavedPrViewRecord,
) -> Result<()> {
    record.validated()?;
    let encoded = record.filter.to_validated_json()?;
    connection
        .execute(
            UPSERT_SAVED_PR_VIEW,
            params![record.id, record.name, encoded, record.sort_order, record.updated_at],
        )
        .map(|_| ())
        .map_err(sql_err(UPSERT_OPERATION, SAVED_PR_VIEW_TABLE))
}

pub(crate) fn list_saved_pr_views(connection: &mut Connection) -> Result<Vec<SavedPrViewRecord>> {
    let mut statement = connection
        .prepare(SELECT_SAVED_PR_VIEWS)
        .map_err(sql_err(SELECT_OPERATION, SAVED_PR_VIEW_TABLE))?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })
        .map_err(sql_err(SELECT_OPERATION, SAVED_PR_VIEW_TABLE))?;
    let mut raws = Vec::new();
    for row in rows {
        raws.push(row.map_err(sql_err(SELECT_OPERATION, SAVED_PR_VIEW_TABLE))?);
    }
    raws.into_iter()
        .map(|(id, name, filter_json, sort_order, updated_at)| {
            Ok(SavedPrViewRecord {
                id: RecordId::parse(&id)?,
                name,
                filter: SavedViewFilter::from_validated_json(&filter_json)?,
                sort_order,
                updated_at,
            })
        })
        .collect()
}

struct RawDraft {
    id: String,
    pull_request_id: String,
    local_repository_id: String,
    worktree_id: Option<String>,
    base_oid: String,
    head_oid: String,
    state: String,
    verdict: String,
    body: String,
    updated_at: i64,
}

struct RawComment {
    id: String,
    review_draft_id: String,
    path: String,
    side: String,
    line_start: i64,
    line_end: i64,
    context_hash: String,
    body: String,
    anchor_head_oid: String,
    anchor_state: String,
    updated_at: i64,
}

fn read_raw_draft(row: &Row<'_>) -> rusqlite::Result<RawDraft> {
    Ok(RawDraft {
        id: row.get(0)?,
        pull_request_id: row.get(1)?,
        local_repository_id: row.get(2)?,
        worktree_id: row.get(3)?,
        base_oid: row.get(4)?,
        head_oid: row.get(5)?,
        state: row.get(6)?,
        verdict: row.get(7)?,
        body: row.get(8)?,
        updated_at: row.get(9)?,
    })
}

fn read_raw_comment(row: &Row<'_>) -> rusqlite::Result<RawComment> {
    Ok(RawComment {
        id: row.get(0)?,
        review_draft_id: row.get(1)?,
        path: row.get(2)?,
        side: row.get(3)?,
        line_start: row.get(4)?,
        line_end: row.get(5)?,
        context_hash: row.get(6)?,
        body: row.get(7)?,
        anchor_head_oid: row.get(8)?,
        anchor_state: row.get(9)?,
        updated_at: row.get(10)?,
    })
}

fn hydrate_draft(raw: RawDraft) -> Result<ReviewDraftRecord> {
    let worktree_id = match raw.worktree_id {
        Some(id) => Some(RecordId::parse(&id)?),
        None => None,
    };
    Ok(ReviewDraftRecord {
        id: RecordId::parse(&raw.id)?,
        pull_request_id: RecordId::parse(&raw.pull_request_id)?,
        local_repository_id: RecordId::parse(&raw.local_repository_id)?,
        worktree_id,
        base_oid: raw.base_oid,
        head_oid: raw.head_oid,
        state: ReviewDraftState::parse(&raw.state)?,
        verdict: ReviewDraftVerdict::parse(&raw.verdict)?,
        body: raw.body,
        updated_at: raw.updated_at,
    })
}

fn hydrate_comment(raw: RawComment) -> Result<DraftCommentRecord> {
    Ok(DraftCommentRecord {
        id: RecordId::parse(&raw.id)?,
        review_draft_id: RecordId::parse(&raw.review_draft_id)?,
        path: raw.path,
        side: DiffSide::parse(&raw.side)?,
        line_start: raw.line_start,
        line_end: raw.line_end,
        context_hash: raw.context_hash,
        body: raw.body,
        anchor_head_oid: raw.anchor_head_oid,
        anchor_state: AnchorState::parse(&raw.anchor_state)?,
        updated_at: raw.updated_at,
    })
}

pub(crate) fn provider_kind_of(record: &ProviderAccountRecord) -> StoredProviderKind {
    record.provider_kind
}

pub(crate) fn deployment_of(record: &ProviderAccountRecord) -> StoredDeployment {
    record.deployment
}

pub(crate) fn pull_request_state_of(record: &PullRequestRecord) -> PullRequestState {
    record.state
}
