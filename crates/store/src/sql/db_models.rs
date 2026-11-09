use diesel::prelude::*;
use shared_errors::{Error, Result};
use shared_types::pull_request_change_size::ChangeSizeStatus;

use crate::sql::filter::{SavedPrViewRecord, parse_persisted_filter, validate_supported};
use crate::sql::pull_request_sync::PullRequestSyncState;
use crate::sql::records::{
    DraftCommentRecord, ProviderAccountRecord, ProviderRepositoryRecord, PullRequestRecord,
    PullRequestReviewer, RepositoryProviderLinkRecord, RepositoryRecord, ReviewDraftRecord,
    StoredDraftComment, WorktreeRecord, deserialize_labels, fold_login, serialize_labels,
};
use crate::sql::schema::{
    conditional_request_validator, draft_comment, provider_account, provider_account_team,
    provider_account_team_refresh, provider_repository, pull_request, pull_request_inbox_entry,
    pull_request_inbox_state, pull_request_reviewer, pull_request_sync_state, repository,
    repository_provider_link, review_draft, saved_pr_view, worktree,
};
use crate::sql::types::{
    AnchorState, CommitOid, CredentialReference, DiffSide, LocalDirectoryPath, ProviderHost,
    PullRequestInboxBucket, PullRequestInboxStatus, PullRequestReviewDecision,
    PullRequestReviewerKind, PullRequestReviewerState, PullRequestState, PullRequestSyncFailure,
    PullRequestSyncStatus, RecordId, RepoRelativePath, ReviewDraftState, ReviewDraftVerdict,
    StoredDeployment, StoredProviderKind, WorktreePresence,
};

const MISSING_FAILURE_CAUSE: &str =
    "provider sync failure row is missing its failure cause columns";
const INVALID_FAILURE_RESET_AT: &str = "provider sync rate limit reset is not a unix timestamp";
const INVALID_FAILURE_STATUS: &str = "provider sync failure status is outside the supported range";

pub(crate) fn failure_columns(
    failure: &Option<PullRequestSyncFailure>,
) -> (Option<String>, Option<i32>, Option<String>) {
    match failure {
        Some(PullRequestSyncFailure::Provider(cause)) => (
            Some(cause.code().to_owned()),
            cause.status_code().map(i32::from),
            Some(cause.message().to_owned()),
        ),
        Some(PullRequestSyncFailure::RateLimited { reset_at: Some(reset_at) }) => {
            (None, None, Some(reset_at.to_string()))
        }
        _ => (None, None, None),
    }
}

pub(crate) fn failure_from_columns(
    failure: Option<PullRequestSyncFailure>,
    code: Option<String>,
    status: Option<i32>,
    message: Option<String>,
) -> Result<Option<PullRequestSyncFailure>> {
    match (failure, code, message) {
        (Some(PullRequestSyncFailure::Provider(_)), Some(code), Some(message)) => {
            let status_code = status
                .map(u16::try_from)
                .transpose()
                .map_err(|_| Error::Validation { reason: INVALID_FAILURE_STATUS.to_string() })?;
            Ok(Some(PullRequestSyncFailure::provider(&code, status_code, &message)))
        }
        (Some(PullRequestSyncFailure::Provider(_)), _, _) => {
            Err(Error::Validation { reason: MISSING_FAILURE_CAUSE.to_string() })
        }
        (Some(PullRequestSyncFailure::RateLimited { .. }), _, Some(reset_at)) => {
            let reset_at = reset_at
                .parse::<i64>()
                .map_err(|_| Error::Validation { reason: INVALID_FAILURE_RESET_AT.to_string() })?;
            Ok(Some(PullRequestSyncFailure::RateLimited { reset_at: Some(reset_at) }))
        }
        (Some(other), _, _) => Ok(Some(other)),
        (None, _, _) => Ok(None),
    }
}

#[derive(Debug, Queryable, Selectable, Identifiable, Insertable)]
#[diesel(table_name = repository)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbRepository {
    pub(crate) id: RecordId,
    pub(crate) canonical_git_dir: LocalDirectoryPath,
    pub(crate) display_name: String,
    pub(crate) last_opened_at: i64,
    pub(crate) pinned_rank: Option<i32>,
}

#[derive(Debug, Queryable, Selectable, Identifiable, Insertable)]
#[diesel(table_name = worktree)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbWorktree {
    pub(crate) id: RecordId,
    pub(crate) repository_id: RecordId,
    pub(crate) last_known_path: LocalDirectoryPath,
    pub(crate) last_seen_at: i64,
    pub(crate) presence: WorktreePresence,
}

#[derive(Debug, Queryable, Selectable, Identifiable, Insertable)]
#[diesel(table_name = provider_account)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbProviderAccount {
    pub(crate) id: RecordId,
    pub(crate) provider_kind: StoredProviderKind,
    pub(crate) deployment: StoredDeployment,
    pub(crate) host: ProviderHost,
    pub(crate) origin: String,
    pub(crate) remote_account_id: String,
    pub(crate) credential_reference: CredentialReference,
    pub(crate) login: Option<String>,
}

#[derive(Debug, Queryable, Selectable, Identifiable, Insertable)]
#[diesel(table_name = provider_repository)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbProviderRepository {
    pub(crate) id: RecordId,
    pub(crate) provider_account_id: RecordId,
    pub(crate) remote_repository_id: String,
    pub(crate) display_name: String,
    pub(crate) full_path: String,
    pub(crate) superseded: bool,
}

#[derive(Debug, Queryable, Selectable, Identifiable, Insertable)]
#[diesel(table_name = repository_provider_link)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbRepositoryProviderLink {
    pub(crate) id: RecordId,
    pub(crate) local_repository_id: RecordId,
    pub(crate) provider_repository_id: RecordId,
    pub(crate) updated_at: i64,
}

#[derive(Debug, PartialEq, Eq, Queryable, Selectable, Identifiable, Insertable)]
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
    pub(crate) assignees_json: Option<String>,
    pub(crate) ci_status: Option<String>,
    pub(crate) has_conflict: Option<bool>,
    pub(crate) conflict_target_oid: Option<CommitOid>,
    pub(crate) conflict_attempt_head_oid: Option<CommitOid>,
    pub(crate) conflict_retry_after: Option<i64>,
    pub(crate) is_stacked: Option<bool>,
    pub(crate) provider_is_stacked: Option<bool>,
    pub(crate) additions: Option<i64>,
    pub(crate) deletions: Option<i64>,
    pub(crate) change_size_head_oid: Option<CommitOid>,
    pub(crate) change_size_base_oid: Option<CommitOid>,
    pub(crate) change_size_status: Option<String>,
    pub(crate) changes_count: Option<i64>,
    pub(crate) facts_refreshed_at: Option<i64>,
    pub(crate) head_ref_name: Option<String>,
    pub(crate) base_ref_name: Option<String>,
    pub(crate) created_at: Option<i64>,
    pub(crate) closed_at: Option<i64>,
    pub(crate) first_review_at: Option<i64>,
    pub(crate) review_rounds: Option<i64>,
    pub(crate) display_json: Option<String>,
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
#[diesel(treat_none_as_default_value = false)]
pub(crate) struct DbNewPullRequestReviewer {
    pub(crate) pull_request_id: RecordId,
    pub(crate) reviewer_kind: PullRequestReviewerKind,
    pub(crate) reviewer_login: String,
    pub(crate) review_state: PullRequestReviewerState,
}

#[derive(Debug, Queryable, Selectable, Identifiable, Insertable)]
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

#[derive(Debug, Queryable, Selectable, Identifiable, Insertable)]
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

#[derive(Debug, Queryable, Selectable, Identifiable, Insertable)]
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
    pub(crate) failure_code: Option<String>,
    pub(crate) failure_status: Option<i32>,
    pub(crate) failure_message: Option<String>,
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

#[derive(Debug, Queryable, Selectable, Identifiable, Insertable)]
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
    pub(crate) failure_code: Option<String>,
    pub(crate) failure_status: Option<i32>,
    pub(crate) failure_message: Option<String>,
    pub(crate) fact_refresh_pending: bool,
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

impl DbRepository {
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

impl DbWorktree {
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
            origin: self.origin,
            remote_account_id: self.remote_account_id,
            credential_reference: self.credential_reference,
            login: self.login,
        }
    }
}

impl DbProviderAccount {
    pub(crate) fn from_record(record: &ProviderAccountRecord) -> Self {
        Self {
            id: record.id.clone(),
            provider_kind: record.provider_kind,
            deployment: record.deployment,
            host: record.host.clone(),
            origin: record.origin.clone(),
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

impl DbProviderRepository {
    pub(crate) fn from_record(record: &ProviderRepositoryRecord) -> Self {
        Self {
            id: record.id.clone(),
            provider_account_id: record.provider_account_id.clone(),
            remote_repository_id: record.remote_repository_id.clone(),
            display_name: record.display_name.clone(),
            full_path: record.full_path.clone(),
            superseded: false,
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

impl DbRepositoryProviderLink {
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
            facts: crate::sql::records::PullRequestFacts {
                created_at: self.created_at,
                closed_at: self.closed_at,
                first_review_at: self.first_review_at,
                review_rounds: self.review_rounds,
                presence: shared_types::pull_request_fact_presence::PullRequestFactPresence {
                    assignees: self.assignees_json.is_some(),
                    ci_status: self.ci_status.is_some(),
                    has_conflict: self.has_conflict.is_some()
                        || self.conflict_attempt_head_oid.is_some()
                        || self.conflict_retry_after.is_some(),
                    is_stacked: self.provider_is_stacked.is_some(),
                    additions: self.additions.is_some() || self.change_size_head_oid.is_some(),
                    deletions: self.deletions.is_some() || self.change_size_head_oid.is_some(),
                    changes_count: self.changes_count.is_some(),
                    head_ref_name: self.head_ref_name.is_some(),
                    base_ref_name: self.base_ref_name.is_some(),
                },
                assignees: self.assignees_json.map(|raw| deserialize_labels(&raw)).transpose()?,
                ci_status: self.ci_status,
                has_conflict: self.has_conflict,
                conflict_target_oid: self.conflict_target_oid,
                conflict_attempt_head_oid: self.conflict_attempt_head_oid,
                conflict_retry_after: self.conflict_retry_after,
                is_stacked: self.is_stacked,
                additions: self.additions,
                deletions: self.deletions,
                change_size_head_oid: self.change_size_head_oid,
                change_size_base_oid: self.change_size_base_oid,
                change_size_status: self
                    .change_size_status
                    .as_deref()
                    .map(ChangeSizeStatus::parse)
                    .transpose()?,
                changes_count: self.changes_count,
                head_ref_name: self.head_ref_name,
                base_ref_name: self.base_ref_name,
            },
            display: match self.display_json {
                Some(raw) => crate::sql::records::deserialize_pull_request_display(&raw)?,
                None => shared_types::PullRequestDisplay::default(),
            },
        };
        record.validated()?;
        Ok(record)
    }
}

impl DbPullRequest {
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
            assignees_json: record
                .facts
                .assignees
                .as_ref()
                .map(|names| serialize_labels(names))
                .transpose()?,
            ci_status: record.facts.ci_status.clone(),
            has_conflict: record.facts.has_conflict,
            conflict_target_oid: record.facts.conflict_target_oid.clone(),
            conflict_attempt_head_oid: record.facts.conflict_attempt_head_oid.clone(),
            conflict_retry_after: record.facts.conflict_retry_after,
            is_stacked: record.facts.is_stacked,
            provider_is_stacked: record.facts.is_stacked,
            additions: record.facts.additions,
            deletions: record.facts.deletions,
            change_size_head_oid: record.facts.change_size_head_oid.clone(),
            change_size_base_oid: record.facts.change_size_base_oid.clone(),
            change_size_status: record
                .facts
                .change_size_status
                .map(|status| status.as_str().to_owned()),
            changes_count: record.facts.changes_count,
            facts_refreshed_at: record.facts.refresh_marker_at(record.fetched_at, &record.head_oid),
            head_ref_name: record.facts.head_ref_name.clone(),
            base_ref_name: record.facts.base_ref_name.clone(),
            created_at: record.facts.created_at,
            closed_at: record.facts.closed_at,
            first_review_at: record.facts.first_review_at,
            review_rounds: record.facts.review_rounds,
            display_json: Some(crate::sql::records::serialize_pull_request_display(
                &record.display,
            )?),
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

impl DbReviewDraft {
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

impl DbDraftComment {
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

impl DbSavedPrView {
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
    pub(crate) fn into_record(self) -> Result<PullRequestSyncState> {
        let failure = failure_from_columns(
            self.failure,
            self.failure_code,
            self.failure_status,
            self.failure_message,
        )?;
        Ok(PullRequestSyncState {
            provider_repository_id: self.provider_repository_id,
            generation: self.generation,
            revision: self.revision,
            status: self.status,
            next_cursor: self.next_cursor,
            last_attempt_at: self.last_attempt_at,
            last_page_at: self.last_page_at,
            last_complete_at: self.last_complete_at,
            failure,
        })
    }
}

impl DbPullRequestSyncState {
    pub(crate) fn from_record(record: &PullRequestSyncState) -> Self {
        let (failure_code, failure_status, failure_message) = failure_columns(&record.failure);
        Self {
            provider_repository_id: record.provider_repository_id.clone(),
            generation: record.generation,
            revision: record.revision,
            status: record.status,
            next_cursor: record.next_cursor.clone(),
            last_attempt_at: record.last_attempt_at,
            last_page_at: record.last_page_at,
            last_complete_at: record.last_complete_at,
            failure: record.failure.clone(),
            failure_code,
            failure_status,
            failure_message,
            fact_refresh_pending: false,
        }
    }
}
