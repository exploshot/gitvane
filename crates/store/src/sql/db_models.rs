use diesel::prelude::*;
use shared_errors::Result;

use crate::sql::filter::{parse_persisted_filter, validate_supported, SavedPrViewRecord};
use crate::sql::pull_request_sync::PullRequestSyncState;
use crate::sql::records::{
    deserialize_labels, fold_login, serialize_labels, DraftCommentRecord, ProviderAccountRecord,
    ProviderRepositoryRecord, PullRequestRecord, PullRequestReviewer, RepositoryProviderLinkRecord,
    RepositoryRecord, ReviewDraftRecord, StoredDraftComment, WorktreeRecord,
};
use crate::sql::schema::{
    conditional_request_validator, draft_comment, pr_inbox_last_used_filter, provider_account,
    provider_account_team, provider_account_team_refresh, provider_repository, pull_request,
    pull_request_inbox_entry, pull_request_inbox_state, pull_request_reviewer,
    pull_request_sync_state, repository, repository_provider_link, review_draft,
    saved_pr_inbox_filter, saved_pr_view, worktree,
};
use crate::sql::types::{
    AnchorState, CommitOid, CredentialReference, DiffSide, LocalDirectoryPath, ProviderHost,
    PullRequestInboxBucket, PullRequestInboxStatus, PullRequestReviewDecision,
    PullRequestReviewerKind, PullRequestReviewerState, PullRequestState, PullRequestSyncFailure,
    PullRequestSyncStatus, RecordId, RepoRelativePath, ReviewDraftState, ReviewDraftVerdict,
    StoredDeployment, StoredProviderKind, WorktreePresence,
};

#[derive(Debug, Queryable, Selectable, Identifiable)]
#[diesel(table_name = repository)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbRepository {
    pub(crate) id: RecordId,
    pub(crate) canonical_git_dir: LocalDirectoryPath,
    pub(crate) display_name: String,
    pub(crate) last_opened_at: i64,
    pub(crate) pinned_rank: Option<i32>,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = repository)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbNewRepository {
    pub(crate) id: RecordId,
    pub(crate) canonical_git_dir: LocalDirectoryPath,
    pub(crate) display_name: String,
    pub(crate) last_opened_at: i64,
    pub(crate) pinned_rank: Option<i32>,
}

#[derive(Debug, Queryable, Selectable, Identifiable)]
#[diesel(table_name = worktree)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbWorktree {
    pub(crate) id: RecordId,
    pub(crate) repository_id: RecordId,
    pub(crate) last_known_path: LocalDirectoryPath,
    pub(crate) last_seen_at: i64,
    pub(crate) presence: WorktreePresence,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = worktree)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbNewWorktree {
    pub(crate) id: RecordId,
    pub(crate) repository_id: RecordId,
    pub(crate) last_known_path: LocalDirectoryPath,
    pub(crate) last_seen_at: i64,
    pub(crate) presence: WorktreePresence,
}

#[derive(Debug, Queryable, Selectable, Identifiable)]
#[diesel(table_name = provider_account)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbProviderAccount {
    pub(crate) id: RecordId,
    pub(crate) provider_kind: StoredProviderKind,
    pub(crate) deployment: StoredDeployment,
    pub(crate) host: ProviderHost,
    pub(crate) remote_account_id: String,
    pub(crate) credential_reference: CredentialReference,
    pub(crate) login: Option<String>,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = provider_account)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbNewProviderAccount {
    pub(crate) id: RecordId,
    pub(crate) provider_kind: StoredProviderKind,
    pub(crate) deployment: StoredDeployment,
    pub(crate) host: ProviderHost,
    pub(crate) remote_account_id: String,
    pub(crate) credential_reference: CredentialReference,
    pub(crate) login: Option<String>,
}

#[derive(Debug, Queryable, Selectable, Identifiable)]
#[diesel(table_name = provider_repository)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbProviderRepository {
    pub(crate) id: RecordId,
    pub(crate) provider_account_id: RecordId,
    pub(crate) remote_repository_id: String,
    pub(crate) display_name: String,
    pub(crate) full_path: String,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = provider_repository)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbNewProviderRepository {
    pub(crate) id: RecordId,
    pub(crate) provider_account_id: RecordId,
    pub(crate) remote_repository_id: String,
    pub(crate) display_name: String,
    pub(crate) full_path: String,
}

#[derive(Debug, Queryable, Selectable, Identifiable)]
#[diesel(table_name = repository_provider_link)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbRepositoryProviderLink {
    pub(crate) id: RecordId,
    pub(crate) local_repository_id: RecordId,
    pub(crate) provider_repository_id: RecordId,
    pub(crate) updated_at: i64,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = repository_provider_link)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbNewRepositoryProviderLink {
    pub(crate) id: RecordId,
    pub(crate) local_repository_id: RecordId,
    pub(crate) provider_repository_id: RecordId,
    pub(crate) updated_at: i64,
}

#[derive(Debug, Queryable, Selectable, Identifiable)]
#[diesel(table_name = pull_request)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbPullRequest {
    pub(crate) id: RecordId,
    pub(crate) provider_repository_id: RecordId,
    pub(crate) remote_pull_request_id: String,
    pub(crate) number: i32,
    pub(crate) title: String,
    pub(crate) state: PullRequestState,
    pub(crate) head_oid: CommitOid,
    pub(crate) fetched_at: i64,
    pub(crate) base_oid: Option<CommitOid>,
    pub(crate) author: Option<String>,
    pub(crate) labels_json: Option<String>,
    pub(crate) review_decision: Option<PullRequestReviewDecision>,
    pub(crate) provider_updated_at: Option<i64>,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = pull_request)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbNewPullRequest {
    pub(crate) id: RecordId,
    pub(crate) provider_repository_id: RecordId,
    pub(crate) remote_pull_request_id: String,
    pub(crate) number: i32,
    pub(crate) title: String,
    pub(crate) state: PullRequestState,
    pub(crate) head_oid: CommitOid,
    pub(crate) fetched_at: i64,
    pub(crate) base_oid: Option<CommitOid>,
    pub(crate) author: Option<String>,
    pub(crate) labels_json: Option<String>,
    pub(crate) review_decision: Option<PullRequestReviewDecision>,
    pub(crate) provider_updated_at: Option<i64>,
}

#[derive(Debug, Queryable, Selectable)]
#[diesel(table_name = pull_request_reviewer)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbPullRequestReviewer {
    pub(crate) reviewer_kind: PullRequestReviewerKind,
    pub(crate) reviewer_login: String,
    pub(crate) review_state: PullRequestReviewerState,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = pull_request_reviewer)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbNewPullRequestReviewer {
    pub(crate) pull_request_id: RecordId,
    pub(crate) reviewer_kind: PullRequestReviewerKind,
    pub(crate) reviewer_login: String,
    pub(crate) review_state: PullRequestReviewerState,
}

#[derive(Debug, Queryable, Selectable, Identifiable)]
#[diesel(table_name = review_draft)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbReviewDraft {
    pub(crate) id: RecordId,
    pub(crate) pull_request_id: RecordId,
    pub(crate) local_repository_id: RecordId,
    pub(crate) worktree_id: Option<RecordId>,
    pub(crate) base_oid: CommitOid,
    pub(crate) head_oid: CommitOid,
    pub(crate) state: ReviewDraftState,
    pub(crate) verdict: ReviewDraftVerdict,
    pub(crate) body: String,
    pub(crate) updated_at: i64,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = review_draft)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbNewReviewDraft {
    pub(crate) id: RecordId,
    pub(crate) pull_request_id: RecordId,
    pub(crate) local_repository_id: RecordId,
    pub(crate) worktree_id: Option<RecordId>,
    pub(crate) base_oid: CommitOid,
    pub(crate) head_oid: CommitOid,
    pub(crate) state: ReviewDraftState,
    pub(crate) verdict: ReviewDraftVerdict,
    pub(crate) body: String,
    pub(crate) updated_at: i64,
}

#[derive(Debug, Queryable, Selectable, Identifiable)]
#[diesel(table_name = draft_comment)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbDraftComment {
    pub(crate) id: RecordId,
    pub(crate) review_draft_id: RecordId,
    pub(crate) path: RepoRelativePath,
    pub(crate) side: DiffSide,
    pub(crate) line_start: i32,
    pub(crate) line_end: i32,
    pub(crate) context_hash: String,
    pub(crate) body: String,
    pub(crate) anchor_head_oid: CommitOid,
    pub(crate) anchor_state: AnchorState,
    pub(crate) updated_at: i64,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = draft_comment)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbNewDraftComment {
    pub(crate) id: RecordId,
    pub(crate) review_draft_id: RecordId,
    pub(crate) path: RepoRelativePath,
    pub(crate) side: DiffSide,
    pub(crate) line_start: i32,
    pub(crate) line_end: i32,
    pub(crate) context_hash: String,
    pub(crate) body: String,
    pub(crate) anchor_head_oid: CommitOid,
    pub(crate) anchor_state: AnchorState,
    pub(crate) updated_at: i64,
}

#[derive(Debug, Queryable, Selectable, Identifiable)]
#[diesel(table_name = saved_pr_view)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbSavedPrView {
    pub(crate) id: RecordId,
    pub(crate) provider_account_id: Option<RecordId>,
    pub(crate) name: String,
    pub(crate) validated_filter_json: String,
    pub(crate) sort_order: i32,
    pub(crate) updated_at: i64,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = saved_pr_view)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbNewSavedPrView {
    pub(crate) id: RecordId,
    pub(crate) provider_account_id: Option<RecordId>,
    pub(crate) name: String,
    pub(crate) validated_filter_json: String,
    pub(crate) sort_order: i32,
    pub(crate) updated_at: i64,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = pull_request_inbox_entry)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbNewPullRequestInboxEntry {
    pub(crate) provider_account_id: RecordId,
    pub(crate) bucket: PullRequestInboxBucket,
    pub(crate) pull_request_id: RecordId,
    pub(crate) is_draft: bool,
    pub(crate) sweep_generation: i64,
}

#[derive(Debug, Queryable, Selectable, Insertable)]
#[diesel(table_name = pull_request_inbox_state)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbPullRequestInboxState {
    pub(crate) provider_account_id: RecordId,
    pub(crate) bucket: PullRequestInboxBucket,
    pub(crate) sweep_generation: i64,
    pub(crate) status: PullRequestInboxStatus,
    pub(crate) failure: Option<PullRequestSyncFailure>,
    pub(crate) last_attempt_at: i64,
    pub(crate) last_complete_at: Option<i64>,
}

#[derive(Debug, Queryable, Selectable, Insertable)]
#[diesel(table_name = saved_pr_inbox_filter)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbSavedPrInboxFilter {
    pub(crate) id: RecordId,
    pub(crate) name: String,
    pub(crate) validated_filter_json: Option<String>,
    pub(crate) include_drafts: bool,
    pub(crate) sort_order: i32,
    pub(crate) updated_at: i64,
}

#[derive(Debug, Queryable, Selectable, Insertable)]
#[diesel(table_name = pr_inbox_last_used_filter)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbPrInboxLastUsedFilter {
    pub(crate) slot: i32,
    pub(crate) bucket: PullRequestInboxBucket,
    pub(crate) validated_filter_json: Option<String>,
    pub(crate) include_drafts: bool,
    pub(crate) saved_filter_id: Option<RecordId>,
    pub(crate) updated_at: i64,
}

#[derive(Debug, Queryable, Selectable, Insertable)]
#[diesel(table_name = provider_account_team)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbProviderAccountTeam {
    pub(crate) provider_account_id: RecordId,
    pub(crate) organization_login: String,
    pub(crate) team_slug: String,
}

#[derive(Debug, Queryable, Selectable, Insertable)]
#[diesel(table_name = provider_account_team_refresh)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbProviderAccountTeamRefresh {
    pub(crate) provider_account_id: RecordId,
    pub(crate) refreshed_at: i64,
}

#[derive(Debug, Queryable, Selectable, Insertable)]
#[diesel(table_name = conditional_request_validator)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbConditionalRequestValidator {
    pub(crate) account_scope: String,
    pub(crate) request_key: String,
    pub(crate) etag: Option<String>,
    pub(crate) last_modified: Option<String>,
    pub(crate) stored_at: i64,
}

#[derive(Debug, Queryable, Selectable, Identifiable)]
#[diesel(table_name = pull_request_sync_state)]
#[diesel(primary_key(provider_repository_id))]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbPullRequestSyncState {
    pub(crate) provider_repository_id: RecordId,
    pub(crate) generation: i64,
    pub(crate) revision: i64,
    pub(crate) status: PullRequestSyncStatus,
    pub(crate) next_cursor: Option<String>,
    pub(crate) last_attempt_at: i64,
    pub(crate) last_page_at: Option<i64>,
    pub(crate) last_complete_at: Option<i64>,
    pub(crate) failure: Option<PullRequestSyncFailure>,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = pull_request_sync_state)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbNewPullRequestSyncState {
    pub(crate) provider_repository_id: RecordId,
    pub(crate) generation: i64,
    pub(crate) revision: i64,
    pub(crate) status: PullRequestSyncStatus,
    pub(crate) next_cursor: Option<String>,
    pub(crate) last_attempt_at: i64,
    pub(crate) last_page_at: Option<i64>,
    pub(crate) last_complete_at: Option<i64>,
    pub(crate) failure: Option<PullRequestSyncFailure>,
}

impl DbRepository {
    pub(crate) fn into_record(self) -> RepositoryRecord {
        RepositoryRecord {
            id: self.id,
            canonical_git_dir: self.canonical_git_dir,
            display_name: self.display_name,
            last_opened_at: self.last_opened_at,
            pinned_rank: self.pinned_rank,
        }
    }
}

impl DbNewRepository {
    pub(crate) fn from_record(record: &RepositoryRecord) -> Self {
        Self {
            id: record.id.clone(),
            canonical_git_dir: record.canonical_git_dir.clone(),
            display_name: record.display_name.clone(),
            last_opened_at: record.last_opened_at,
            pinned_rank: record.pinned_rank,
        }
    }
}

impl DbWorktree {
    pub(crate) fn into_record(self) -> WorktreeRecord {
        WorktreeRecord {
            id: self.id,
            repository_id: self.repository_id,
            last_known_path: self.last_known_path,
            last_seen_at: self.last_seen_at,
            presence: self.presence,
        }
    }
}

impl DbNewWorktree {
    pub(crate) fn from_record(record: &WorktreeRecord) -> Self {
        Self {
            id: record.id.clone(),
            repository_id: record.repository_id.clone(),
            last_known_path: record.last_known_path.clone(),
            last_seen_at: record.last_seen_at,
            presence: record.presence,
        }
    }
}

impl DbProviderAccount {
    pub(crate) fn into_record(self) -> ProviderAccountRecord {
        ProviderAccountRecord {
            id: self.id,
            provider_kind: self.provider_kind,
            deployment: self.deployment,
            host: self.host,
            remote_account_id: self.remote_account_id,
            credential_reference: self.credential_reference,
            login: self.login,
        }
    }
}

impl DbNewProviderAccount {
    pub(crate) fn from_record(record: &ProviderAccountRecord) -> Self {
        Self {
            id: record.id.clone(),
            provider_kind: record.provider_kind,
            deployment: record.deployment,
            host: record.host.clone(),
            remote_account_id: record.remote_account_id.clone(),
            credential_reference: record.credential_reference.clone(),
            login: record.login.clone(),
        }
    }
}

impl DbProviderRepository {
    pub(crate) fn into_record(self) -> ProviderRepositoryRecord {
        ProviderRepositoryRecord {
            id: self.id,
            provider_account_id: self.provider_account_id,
            remote_repository_id: self.remote_repository_id,
            display_name: self.display_name,
            full_path: self.full_path,
        }
    }
}

impl DbNewProviderRepository {
    pub(crate) fn from_record(record: &ProviderRepositoryRecord) -> Self {
        Self {
            id: record.id.clone(),
            provider_account_id: record.provider_account_id.clone(),
            remote_repository_id: record.remote_repository_id.clone(),
            display_name: record.display_name.clone(),
            full_path: record.full_path.clone(),
        }
    }
}

impl DbRepositoryProviderLink {
    pub(crate) fn into_record(self) -> RepositoryProviderLinkRecord {
        RepositoryProviderLinkRecord {
            id: self.id,
            local_repository_id: self.local_repository_id,
            provider_repository_id: self.provider_repository_id,
            updated_at: self.updated_at,
        }
    }
}

impl DbNewRepositoryProviderLink {
    pub(crate) fn from_record(record: &RepositoryProviderLinkRecord) -> Self {
        Self {
            id: record.id.clone(),
            local_repository_id: record.local_repository_id.clone(),
            provider_repository_id: record.provider_repository_id.clone(),
            updated_at: record.updated_at,
        }
    }
}

impl DbPullRequest {
    pub(crate) fn into_record(self) -> Result<PullRequestRecord> {
        let labels = match self.labels_json {
            Some(raw) => Some(deserialize_labels(&raw)?),
            None => None,
        };
        let record = PullRequestRecord {
            id: self.id,
            provider_repository_id: self.provider_repository_id,
            remote_pull_request_id: self.remote_pull_request_id,
            number: self.number,
            title: self.title,
            state: self.state,
            head_oid: self.head_oid,
            fetched_at: self.fetched_at,
            base_oid: self.base_oid,
            author: self.author,
            labels,
            review_decision: self.review_decision,
            provider_updated_at: self.provider_updated_at,
        };
        record.validated()?;
        Ok(record)
    }
}

impl DbNewPullRequest {
    pub(crate) fn from_record(record: &PullRequestRecord) -> Result<Self> {
        let labels_json = match &record.labels {
            Some(labels) => Some(serialize_labels(labels)?),
            None => None,
        };
        Ok(Self {
            id: record.id.clone(),
            provider_repository_id: record.provider_repository_id.clone(),
            remote_pull_request_id: record.remote_pull_request_id.clone(),
            number: record.number,
            title: record.title.clone(),
            state: record.state,
            head_oid: record.head_oid.clone(),
            fetched_at: record.fetched_at,
            base_oid: record.base_oid.clone(),
            author: record.author.clone(),
            labels_json,
            review_decision: record.review_decision,
            provider_updated_at: record.provider_updated_at,
        })
    }
}

impl DbPullRequestReviewer {
    pub(crate) fn into_record(self) -> Result<PullRequestReviewer> {
        let record = PullRequestReviewer {
            login: self.reviewer_login,
            kind: self.reviewer_kind,
            state: self.review_state,
        };
        record.validated()?;
        Ok(record)
    }
}

impl DbNewPullRequestReviewer {
    pub(crate) fn from_record(pull_request_id: &RecordId, record: &PullRequestReviewer) -> Self {
        Self {
            pull_request_id: pull_request_id.clone(),
            reviewer_kind: record.kind,
            reviewer_login: fold_login(&record.login),
            review_state: record.state,
        }
    }
}

impl DbReviewDraft {
    pub(crate) fn into_record(self) -> ReviewDraftRecord {
        ReviewDraftRecord {
            id: self.id,
            pull_request_id: self.pull_request_id,
            local_repository_id: self.local_repository_id,
            worktree_id: self.worktree_id,
            base_oid: self.base_oid,
            head_oid: self.head_oid,
            state: self.state,
            verdict: self.verdict,
            body: self.body,
            updated_at: self.updated_at,
        }
    }
}

impl DbNewReviewDraft {
    pub(crate) fn from_record(record: &ReviewDraftRecord) -> Self {
        Self {
            id: record.id.clone(),
            pull_request_id: record.pull_request_id.clone(),
            local_repository_id: record.local_repository_id.clone(),
            worktree_id: record.worktree_id.clone(),
            base_oid: record.base_oid.clone(),
            head_oid: record.head_oid.clone(),
            state: record.state,
            verdict: record.verdict,
            body: record.body.clone(),
            updated_at: record.updated_at,
        }
    }
}

impl DbDraftComment {
    pub(crate) fn into_record(self) -> StoredDraftComment {
        StoredDraftComment {
            anchor_state: self.anchor_state,
            comment: DraftCommentRecord {
                id: self.id,
                review_draft_id: self.review_draft_id,
                path: self.path,
                side: self.side,
                line_start: self.line_start,
                line_end: self.line_end,
                context_hash: self.context_hash,
                body: self.body,
                anchor_head_oid: self.anchor_head_oid,
                updated_at: self.updated_at,
            },
        }
    }
}

impl DbNewDraftComment {
    pub(crate) fn from_record(record: &DraftCommentRecord, anchor_state: AnchorState) -> Self {
        Self {
            id: record.id.clone(),
            review_draft_id: record.review_draft_id.clone(),
            path: record.path.clone(),
            side: record.side,
            line_start: record.line_start,
            line_end: record.line_end,
            context_hash: record.context_hash.clone(),
            body: record.body.clone(),
            anchor_head_oid: record.anchor_head_oid.clone(),
            anchor_state,
            updated_at: record.updated_at,
        }
    }
}

impl DbSavedPrView {
    pub(crate) fn into_record(self) -> Result<SavedPrViewRecord> {
        let record = self.into_record_allowing_unsupported()?;
        validate_supported(&record.filter)?;
        Ok(record)
    }

    pub(crate) fn into_record_allowing_unsupported(self) -> Result<SavedPrViewRecord> {
        let filter = parse_persisted_filter(&self.validated_filter_json)?;
        Ok(SavedPrViewRecord {
            id: self.id,
            provider_account_id: self.provider_account_id,
            name: self.name,
            filter,
            sort_order: self.sort_order,
            updated_at: self.updated_at,
        })
    }
}

impl DbNewSavedPrView {
    pub(crate) fn from_record(record: &SavedPrViewRecord) -> Result<Self> {
        Ok(Self {
            id: record.id.clone(),
            provider_account_id: record.provider_account_id.clone(),
            name: record.name.clone(),
            validated_filter_json: record.filter.to_validated_json()?,
            sort_order: record.sort_order,
            updated_at: record.updated_at,
        })
    }
}

impl DbPullRequestSyncState {
    pub(crate) fn into_record(self) -> PullRequestSyncState {
        PullRequestSyncState {
            provider_repository_id: self.provider_repository_id,
            generation: self.generation,
            revision: self.revision,
            status: self.status,
            next_cursor: self.next_cursor,
            last_attempt_at: self.last_attempt_at,
            last_page_at: self.last_page_at,
            last_complete_at: self.last_complete_at,
            failure: self.failure,
        }
    }
}

impl DbNewPullRequestSyncState {
    pub(crate) fn from_record(record: &PullRequestSyncState) -> Self {
        Self {
            provider_repository_id: record.provider_repository_id.clone(),
            generation: record.generation,
            revision: record.revision,
            status: record.status,
            next_cursor: record.next_cursor.clone(),
            last_attempt_at: record.last_attempt_at,
            last_page_at: record.last_page_at,
            last_complete_at: record.last_complete_at,
            failure: record.failure,
        }
    }
}
