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
    conditional_request_validator, draft_comment, pr_inbox_last_used_filter, provider_account,
    provider_account_team, provider_account_team_refresh, provider_repository, pull_request,
    pull_request_inbox_entry, pull_request_inbox_state, pull_request_reviewer,
    pull_request_sync_state, repository, repository_provider_link, review_draft,
    saved_pr_inbox_filter, saved_pr_view, stack, stack_edge, stack_import,
    stack_native_chain_override, stack_node, stack_operation, stack_operation_restore_edge,
    stack_operation_step, stack_provider_binding, worktree,
};
use crate::sql::stack_records::{
    StackEdgeRecord, StackImportRecord, StackNativeChainOverrideRecord, StackNodeRecord,
    StackOperationRecord, StackOperationStateRecord, StackOperationStepRecord,
    StackProvenanceRecord, StackProviderBindingDetails, StackRecord,
    deserialize_merge_base_collapses, deserialize_pauses, deserialize_step_action,
    resolution_detail_from_columns, serialize_merge_base_collapses, serialize_pauses,
    serialize_step_action, validate_resolution_detail,
};
use crate::sql::types::{
    AnchorState, CommitOid, CredentialReference, DiffSide, LocalDirectoryPath, ProviderHost,
    PullRequestInboxBucket, PullRequestInboxStatus, PullRequestReviewDecision,
    PullRequestReviewerKind, PullRequestReviewerState, PullRequestState, PullRequestSyncFailure,
    PullRequestSyncStatus, RecordId, RepoRelativePath, ReviewDraftState, ReviewDraftVerdict,
    StoredDeployment, StoredForeignStackTool, StoredProviderKind, StoredProviderRequestState,
    StoredStackOperationKind, StoredStackOperationStateTag, StoredStackProvenanceTag,
    StoredStackResolutionProvenance, StoredStackResolutionTier, StoredStackStepState,
    WorktreePresence,
};

const MISSING_DISCOVERED_PROVIDER: &str = "discovered stack row is missing its provider column";
const MISSING_PAUSED_JSON: &str = "paused stack operation row is missing its paused_json column";
const MISSING_FAILURE_DETAIL: &str =
    "failed stack operation row is missing its failure_detail column";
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

#[derive(Debug, Queryable, Selectable, Identifiable, Insertable)]
#[diesel(table_name = stack)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbStack {
    pub(crate) id: String,
    pub(crate) repository_identity: String,
    pub(crate) trunk_branch: String,
    pub(crate) display_name: Option<String>,
    pub(crate) schema_version: i32,
    pub(crate) provenance: StoredStackProvenanceTag,
    pub(crate) discovered_provider: Option<StoredProviderKind>,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
}

fn provenance_from_columns(
    tag: StoredStackProvenanceTag,
    discovered_provider: Option<StoredProviderKind>,
) -> Result<StackProvenanceRecord> {
    match tag {
        StoredStackProvenanceTag::Native => Ok(StackProvenanceRecord::Native),
        StoredStackProvenanceTag::Imported => Ok(StackProvenanceRecord::Imported),
        StoredStackProvenanceTag::Discovered => {
            let provider = discovered_provider.ok_or_else(|| Error::Validation {
                reason: MISSING_DISCOVERED_PROVIDER.to_string(),
            })?;
            Ok(StackProvenanceRecord::Discovered { provider })
        }
    }
}

fn provenance_to_columns(
    provenance: &StackProvenanceRecord,
) -> (StoredStackProvenanceTag, Option<StoredProviderKind>) {
    match provenance {
        StackProvenanceRecord::Native => (StoredStackProvenanceTag::Native, None),
        StackProvenanceRecord::Imported => (StoredStackProvenanceTag::Imported, None),
        StackProvenanceRecord::Discovered { provider } => {
            (StoredStackProvenanceTag::Discovered, Some(*provider))
        }
    }
}

impl DbStack {
    pub(crate) fn into_record(
        self,
        nodes: Vec<StackNodeRecord>,
        edges: Vec<StackEdgeRecord>,
        native_chain_overrides: Vec<StackNativeChainOverrideRecord>,
        frozen_branches: Vec<String>,
    ) -> Result<StackRecord> {
        let provenance = provenance_from_columns(self.provenance, self.discovered_provider)?;
        let record = StackRecord {
            id: self.id,
            repository_identity: self.repository_identity,
            trunk_branch: self.trunk_branch,
            display_name: self.display_name,
            schema_version: self.schema_version,
            provenance,
            nodes,
            edges,
            native_chain_overrides,
            frozen_branches,
            created_at_unix_ms: self.created_at,
            updated_at_unix_ms: self.updated_at,
        };
        record.validated()?;
        Ok(record)
    }
}

impl DbStack {
    pub(crate) fn from_record(record: &StackRecord) -> Self {
        let (provenance, discovered_provider) = provenance_to_columns(&record.provenance);
        Self {
            id: record.id.clone(),
            repository_identity: record.repository_identity.clone(),
            trunk_branch: record.trunk_branch.clone(),
            display_name: record.display_name.clone(),
            schema_version: record.schema_version,
            provenance,
            discovered_provider,
            created_at: record.created_at_unix_ms,
            updated_at: record.updated_at_unix_ms,
        }
    }
}

#[derive(Debug, Queryable, Selectable)]
#[diesel(table_name = stack_node)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbStackNode {
    pub(crate) branch_name: String,
    pub(crate) tip_oid: CommitOid,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = stack_node)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbNewStackNode {
    pub(crate) stack_id: String,
    pub(crate) branch_name: String,
    pub(crate) tip_oid: CommitOid,
}

impl DbStackNode {
    pub(crate) fn into_record(
        self,
        provider_binding: Option<StackProviderBindingDetails>,
    ) -> StackNodeRecord {
        StackNodeRecord { branch_name: self.branch_name, tip_oid: self.tip_oid, provider_binding }
    }
}

impl DbNewStackNode {
    pub(crate) fn from_record(stack_id: &str, record: &StackNodeRecord) -> Self {
        Self {
            stack_id: stack_id.to_string(),
            branch_name: record.branch_name.clone(),
            tip_oid: record.tip_oid.clone(),
        }
    }
}

#[derive(Debug, Queryable, Selectable)]
#[diesel(table_name = stack_edge)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbStackEdge {
    pub(crate) child_branch: String,
    pub(crate) parent_branch: String,
    pub(crate) fork_oid: CommitOid,
    pub(crate) is_primary: bool,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = stack_edge)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbNewStackEdge {
    pub(crate) stack_id: String,
    pub(crate) child_branch: String,
    pub(crate) parent_branch: String,
    pub(crate) fork_oid: CommitOid,
    pub(crate) is_primary: bool,
}

impl DbStackEdge {
    pub(crate) fn into_record(self) -> StackEdgeRecord {
        StackEdgeRecord {
            child_branch: self.child_branch,
            parent_branch: self.parent_branch,
            fork_oid: self.fork_oid,
            primary: self.is_primary,
        }
    }
}

#[derive(Debug, Queryable, Selectable)]
#[diesel(table_name = stack_operation_restore_edge)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbStackOperationRestoreEdge {
    pub(crate) child_branch: String,
    pub(crate) parent_branch: String,
    pub(crate) fork_oid: CommitOid,
    pub(crate) is_primary: bool,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = stack_operation_restore_edge)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbNewStackOperationRestoreEdge {
    pub(crate) operation_id: RecordId,
    pub(crate) child_branch: String,
    pub(crate) parent_branch: String,
    pub(crate) fork_oid: CommitOid,
    pub(crate) is_primary: bool,
}

impl DbStackOperationRestoreEdge {
    pub(crate) fn into_record(self) -> StackEdgeRecord {
        StackEdgeRecord {
            child_branch: self.child_branch,
            parent_branch: self.parent_branch,
            fork_oid: self.fork_oid,
            primary: self.is_primary,
        }
    }
}

impl DbNewStackOperationRestoreEdge {
    pub(crate) fn from_edge(operation_id: &RecordId, edge: DbStackEdge) -> Self {
        Self {
            operation_id: operation_id.clone(),
            child_branch: edge.child_branch,
            parent_branch: edge.parent_branch,
            fork_oid: edge.fork_oid,
            is_primary: edge.is_primary,
        }
    }
}

impl DbNewStackEdge {
    pub(crate) fn from_record(stack_id: &str, record: &StackEdgeRecord) -> Self {
        Self {
            stack_id: stack_id.to_string(),
            child_branch: record.child_branch.clone(),
            parent_branch: record.parent_branch.clone(),
            fork_oid: record.fork_oid.clone(),
            is_primary: record.primary,
        }
    }
}

#[derive(Debug, Queryable, Selectable)]
#[diesel(table_name = stack_provider_binding)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbStackProviderBinding {
    pub(crate) provider: StoredProviderKind,
    pub(crate) account_id: String,
    pub(crate) remote_repository_id: String,
    pub(crate) source_repository_id: Option<String>,
    pub(crate) change_request_number: i64,
    pub(crate) last_seen_head_oid: CommitOid,
    pub(crate) target_branch: String,
    pub(crate) state: StoredProviderRequestState,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = stack_provider_binding)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbNewStackProviderBinding {
    pub(crate) stack_id: String,
    pub(crate) branch_name: String,
    pub(crate) provider: StoredProviderKind,
    pub(crate) account_id: String,
    pub(crate) remote_repository_id: String,
    pub(crate) source_repository_id: Option<String>,
    pub(crate) change_request_number: i64,
    pub(crate) last_seen_head_oid: CommitOid,
    pub(crate) target_branch: String,
    pub(crate) state: StoredProviderRequestState,
}

impl DbStackProviderBinding {
    pub(crate) fn into_record(self) -> StackProviderBindingDetails {
        StackProviderBindingDetails {
            provider: self.provider,
            account_id: self.account_id,
            remote_repository_id: self.remote_repository_id,
            source_repository_id: self.source_repository_id,
            change_request_number: self.change_request_number,
            last_seen_head_oid: self.last_seen_head_oid,
            target_branch: self.target_branch,
            state: self.state,
        }
    }
}

impl DbNewStackProviderBinding {
    pub(crate) fn from_record(
        stack_id: &str,
        branch_name: &str,
        record: &StackProviderBindingDetails,
    ) -> Self {
        Self {
            stack_id: stack_id.to_string(),
            branch_name: branch_name.to_string(),
            provider: record.provider,
            account_id: record.account_id.clone(),
            remote_repository_id: record.remote_repository_id.clone(),
            source_repository_id: record.source_repository_id.clone(),
            change_request_number: record.change_request_number,
            last_seen_head_oid: record.last_seen_head_oid.clone(),
            target_branch: record.target_branch.clone(),
            state: record.state,
        }
    }
}

#[derive(Debug, Queryable, Selectable, Identifiable, Insertable)]
#[diesel(table_name = stack_import)]
#[diesel(primary_key(stack_id))]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbStackImport {
    pub(crate) stack_id: String,
    pub(crate) tool: StoredForeignStackTool,
    pub(crate) location: String,
    pub(crate) detected_format: String,
    pub(crate) detected_version: String,
    pub(crate) imported_snapshot_digest: String,
    pub(crate) imported_at: i64,
}

impl DbStackImport {
    pub(crate) fn into_record(self) -> StackImportRecord {
        StackImportRecord {
            tool: self.tool,
            location: self.location,
            detected_format: self.detected_format,
            detected_version: self.detected_version,
            digest: self.imported_snapshot_digest,
            imported_at_unix_ms: self.imported_at,
        }
    }
}

impl DbStackImport {
    pub(crate) fn from_record(stack_id: &str, record: &StackImportRecord) -> Self {
        Self {
            stack_id: stack_id.to_string(),
            tool: record.tool,
            location: record.location.clone(),
            detected_format: record.detected_format.clone(),
            detected_version: record.detected_version.clone(),
            imported_snapshot_digest: record.digest.clone(),
            imported_at: record.imported_at_unix_ms,
        }
    }
}

#[derive(Debug, Queryable, Selectable)]
#[diesel(table_name = stack_native_chain_override)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbStackNativeChainOverride {
    pub(crate) fork_branch: String,
    pub(crate) native_child_branch: String,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = stack_native_chain_override)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbNewStackNativeChainOverride {
    pub(crate) stack_id: String,
    pub(crate) fork_branch: String,
    pub(crate) native_child_branch: String,
}

impl DbStackNativeChainOverride {
    pub(crate) fn into_record(self) -> StackNativeChainOverrideRecord {
        StackNativeChainOverrideRecord {
            fork_branch: self.fork_branch,
            native_child_branch: self.native_child_branch,
        }
    }
}

impl DbNewStackNativeChainOverride {
    pub(crate) fn from_record(stack_id: &str, record: &StackNativeChainOverrideRecord) -> Self {
        Self {
            stack_id: stack_id.to_string(),
            fork_branch: record.fork_branch.clone(),
            native_child_branch: record.native_child_branch.clone(),
        }
    }
}

#[derive(Debug, Queryable, Selectable, Identifiable, Insertable)]
#[diesel(table_name = stack_operation)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbStackOperation {
    pub(crate) id: RecordId,
    pub(crate) stack_id: String,
    pub(crate) repository_identity: String,
    pub(crate) kind: StoredStackOperationKind,
    pub(crate) state: StoredStackOperationStateTag,
    pub(crate) paused_json: Option<String>,
    pub(crate) failure_detail: Option<String>,
    pub(crate) created_at: i64,
    pub(crate) updated_at: i64,
    pub(crate) merge_base_collapse_json: Option<String>,
}

fn operation_state_from_columns(
    tag: StoredStackOperationStateTag,
    paused_json: Option<String>,
    failure_detail: Option<String>,
) -> Result<StackOperationStateRecord> {
    match tag {
        StoredStackOperationStateTag::Planned => Ok(StackOperationStateRecord::Planned),
        StoredStackOperationStateTag::Running => Ok(StackOperationStateRecord::Running),
        StoredStackOperationStateTag::Completed => Ok(StackOperationStateRecord::Completed),
        StoredStackOperationStateTag::Aborted => Ok(StackOperationStateRecord::Aborted),
        StoredStackOperationStateTag::Paused => {
            let raw = paused_json
                .ok_or_else(|| Error::Validation { reason: MISSING_PAUSED_JSON.to_string() })?;
            let pauses = deserialize_pauses(&raw)?;
            Ok(StackOperationStateRecord::Paused { pauses })
        }
        StoredStackOperationStateTag::Failed => {
            let detail = failure_detail
                .ok_or_else(|| Error::Validation { reason: MISSING_FAILURE_DETAIL.to_string() })?;
            Ok(StackOperationStateRecord::Failed { detail })
        }
    }
}

pub(crate) fn operation_state_to_columns(
    state: &StackOperationStateRecord,
) -> Result<(StoredStackOperationStateTag, Option<String>, Option<String>)> {
    match state {
        StackOperationStateRecord::Planned => {
            Ok((StoredStackOperationStateTag::Planned, None, None))
        }
        StackOperationStateRecord::Running => {
            Ok((StoredStackOperationStateTag::Running, None, None))
        }
        StackOperationStateRecord::Completed => {
            Ok((StoredStackOperationStateTag::Completed, None, None))
        }
        StackOperationStateRecord::Aborted => {
            Ok((StoredStackOperationStateTag::Aborted, None, None))
        }
        StackOperationStateRecord::Paused { pauses } => {
            let raw = serialize_pauses(pauses)?;
            Ok((StoredStackOperationStateTag::Paused, Some(raw), None))
        }
        StackOperationStateRecord::Failed { detail } => {
            Ok((StoredStackOperationStateTag::Failed, None, Some(detail.clone())))
        }
    }
}

impl DbStackOperation {
    pub(crate) fn into_record(
        self,
        steps: Vec<StackOperationStepRecord>,
    ) -> Result<StackOperationRecord> {
        let state =
            operation_state_from_columns(self.state, self.paused_json, self.failure_detail)?;
        let merge_base_collapses =
            deserialize_merge_base_collapses(self.merge_base_collapse_json.as_deref())?;
        let record = StackOperationRecord {
            id: self.id,
            stack_id: self.stack_id,
            repository_identity: self.repository_identity,
            kind: self.kind,
            state,
            steps,
            merge_base_collapses,
            created_at_unix_ms: self.created_at,
            updated_at_unix_ms: self.updated_at,
        };
        record.validated()?;
        Ok(record)
    }
}

impl DbStackOperation {
    pub(crate) fn from_record(record: &StackOperationRecord) -> Result<Self> {
        let (state, paused_json, failure_detail) = operation_state_to_columns(&record.state)?;
        let merge_base_collapse_json =
            serialize_merge_base_collapses(&record.merge_base_collapses)?;
        Ok(Self {
            id: record.id.clone(),
            stack_id: record.stack_id.clone(),
            repository_identity: record.repository_identity.clone(),
            kind: record.kind,
            state,
            paused_json,
            failure_detail,
            created_at: record.created_at_unix_ms,
            updated_at: record.updated_at_unix_ms,
            merge_base_collapse_json,
        })
    }
}

#[derive(Debug, Queryable, Selectable)]
#[diesel(table_name = stack_operation_step)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbStackOperationStep {
    pub(crate) ordinal: i32,
    pub(crate) branch_name: String,
    pub(crate) action_json: String,
    pub(crate) state: StoredStackStepState,
    pub(crate) resolution: Option<StoredStackResolutionTier>,
    pub(crate) action_version: i32,
    pub(crate) resolution_engine_version: Option<i64>,
    pub(crate) resolution_provenance: Option<StoredStackResolutionProvenance>,
}

#[derive(Debug, Insertable)]
#[diesel(table_name = stack_operation_step)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
pub(crate) struct DbNewStackOperationStep {
    pub(crate) operation_id: RecordId,
    pub(crate) ordinal: i32,
    pub(crate) branch_name: String,
    pub(crate) action_json: String,
    pub(crate) state: StoredStackStepState,
    pub(crate) resolution: Option<StoredStackResolutionTier>,
    pub(crate) action_version: i32,
    pub(crate) resolution_engine_version: Option<i64>,
    pub(crate) resolution_provenance: Option<StoredStackResolutionProvenance>,
}

impl DbStackOperationStep {
    pub(crate) fn into_record(self) -> Result<StackOperationStepRecord> {
        let action = deserialize_step_action(self.action_version, &self.action_json)?;
        let resolution_detail = resolution_detail_from_columns(
            self.resolution_engine_version,
            self.resolution_provenance,
        )?;
        validate_resolution_detail(self.resolution, resolution_detail)?;
        Ok(StackOperationStepRecord {
            ordinal: self.ordinal,
            branch_name: self.branch_name,
            action,
            state: self.state,
            resolution: self.resolution,
            resolution_detail,
        })
    }
}

impl DbNewStackOperationStep {
    pub(crate) fn from_record(
        operation_id: &RecordId,
        record: &StackOperationStepRecord,
    ) -> Result<Self> {
        let (action_version, action_json) = serialize_step_action(&record.action)?;
        Ok(Self {
            operation_id: operation_id.clone(),
            ordinal: record.ordinal,
            branch_name: record.branch_name.clone(),
            action_json,
            state: record.state,
            resolution: record.resolution,
            action_version,
            resolution_engine_version: record
                .resolution_detail
                .map(|detail| i64::from(detail.engine_version)),
            resolution_provenance: record.resolution_detail.map(|detail| detail.provenance),
        })
    }
}
