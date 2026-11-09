use diesel::prelude::*;
use shared_errors::Result;
use shared_types::pull_request_change_size::ChangeSizeStatus;

use crate::sql::filter::{SavedPrViewRecord, parse_persisted_filter, validate_supported};
use crate::sql::pull_request_sync::PullRequestSyncState;
use crate::sql::records::{
    DraftCommentRecord, PullRequestRecord, ReviewDraftRecord, StoredDraftComment,
    deserialize_labels, serialize_labels,
};
use crate::sql::schema::{draft_comment, review_draft, saved_pr_view};
use crate::sql::types::{
    AnchorState, CommitOid, DiffSide, PullRequestReviewDecision, PullRequestState, RecordId,
    RepoRelativePath, ReviewDraftState, ReviewDraftVerdict,
};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StoredPullRequest {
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

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StoredPullRequestInboxEntry {
    pub(crate) pull_request_id: RecordId,
    pub(crate) is_draft: bool,
    pub(crate) sweep_generation: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StoredPullRequestSyncState {
    pub(crate) record: PullRequestSyncState,
    pub(crate) fact_refresh_pending: bool,
}

impl StoredPullRequest {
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

impl StoredPullRequest {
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
