use shared_errors::Result;
use shared_types::pull_request_change_size::ChangeSizeStatus;

use crate::engine::RecordKey;
use crate::sql::filter::{SavedPrViewRecord, parse_persisted_filter, validate_supported};
use crate::sql::pull_request_sync::PullRequestSyncState;
use crate::sql::records::{
    PullRequestRecord, ReviewDraftRecord, deserialize_labels, serialize_labels,
};
use crate::sql::types::{CommitOid, PullRequestReviewDecision, PullRequestState, RecordId};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PullRequestRefreshFacts {
    pub(crate) id: RecordId,
    pub(crate) provider_repository_id: RecordId,
    pub(crate) state: PullRequestState,
    pub(crate) head_oid: CommitOid,
    pub(crate) base_oid: Option<CommitOid>,
    pub(crate) has_conflict: Option<bool>,
    pub(crate) conflict_attempt_head_oid: Option<CommitOid>,
    pub(crate) conflict_retry_after: Option<i64>,
    pub(crate) facts_refreshed_at: Option<i64>,
    pub(crate) change_size_status: Option<String>,
    pub(crate) change_size_head_oid: Option<CommitOid>,
    pub(crate) change_size_base_oid: Option<CommitOid>,
    pub(crate) conflict_attempts: u32,
}

impl PullRequestRefreshFacts {
    pub(crate) fn key(&self) -> RecordKey {
        Self::repository_prefix(&self.provider_repository_id).text(self.id.as_str())
    }

    pub(crate) fn repository_prefix(provider_repository_id: &RecordId) -> RecordKey {
        RecordKey::new().text(provider_repository_id.as_str())
    }
}

impl From<&StoredPullRequest> for PullRequestRefreshFacts {
    fn from(stored: &StoredPullRequest) -> Self {
        Self { conflict_attempts: stored.conflict_attempts, ..Self::from(&stored.view) }
    }
}

impl From<&PullRequestFilterView> for PullRequestRefreshFacts {
    fn from(stored: &PullRequestFilterView) -> Self {
        Self {
            id: stored.id.clone(),
            provider_repository_id: stored.provider_repository_id.clone(),
            state: stored.state,
            head_oid: stored.head_oid.clone(),
            base_oid: stored.base_oid.clone(),
            has_conflict: stored.has_conflict,
            conflict_attempt_head_oid: stored.conflict_attempt_head_oid.clone(),
            conflict_retry_after: stored.conflict_retry_after,
            facts_refreshed_at: stored.facts_refreshed_at,
            change_size_status: stored.change_size_status.clone(),
            change_size_head_oid: stored.change_size_head_oid.clone(),
            change_size_base_oid: stored.change_size_base_oid.clone(),
            conflict_attempts: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PullRequestFilterView {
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
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StoredPullRequest {
    pub(crate) view: PullRequestFilterView,
    pub(crate) created_at: Option<i64>,
    pub(crate) closed_at: Option<i64>,
    pub(crate) first_review_at: Option<i64>,
    pub(crate) review_rounds: Option<i64>,
    pub(crate) display_json: Option<String>,
    pub(crate) conflict_attempts: u32,
}

impl std::ops::Deref for StoredPullRequest {
    type Target = PullRequestFilterView;

    fn deref(&self) -> &Self::Target {
        &self.view
    }
}

impl std::ops::DerefMut for StoredPullRequest {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.view
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StoredReviewDraft {
    pub(crate) record: ReviewDraftRecord,
    pub(crate) submission_started_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StoredSavedPrView {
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
        let labels = match self.view.labels_json {
            Some(raw) => Some(deserialize_labels(&raw)?),
            None => None,
        };
        let record = PullRequestRecord {
            id: self.view.id,
            provider_repository_id: self.view.provider_repository_id,
            remote_pull_request_id: self.view.remote_pull_request_id,
            number: self.view.number,
            title: self.view.title,
            state: self.view.state,
            head_oid: self.view.head_oid,
            fetched_at: self.view.fetched_at,
            base_oid: self.view.base_oid,
            author: self.view.author,
            labels,
            review_decision: self.view.review_decision,
            provider_updated_at: self.view.provider_updated_at,
            facts: crate::sql::records::PullRequestFacts {
                created_at: self.created_at,
                closed_at: self.closed_at,
                first_review_at: self.first_review_at,
                review_rounds: self.review_rounds,
                presence: shared_types::pull_request_fact_presence::PullRequestFactPresence {
                    assignees: self.view.assignees_json.is_some(),
                    ci_status: self.view.ci_status.is_some(),
                    has_conflict: self.view.has_conflict.is_some()
                        || self.view.conflict_attempt_head_oid.is_some()
                        || self.view.conflict_retry_after.is_some(),
                    is_stacked: self.view.provider_is_stacked.is_some(),
                    additions: self.view.additions.is_some()
                        || self.view.change_size_head_oid.is_some(),
                    deletions: self.view.deletions.is_some()
                        || self.view.change_size_head_oid.is_some(),
                    changes_count: self.view.changes_count.is_some(),
                    head_ref_name: self.view.head_ref_name.is_some(),
                    base_ref_name: self.view.base_ref_name.is_some(),
                },
                assignees: self
                    .view
                    .assignees_json
                    .map(|raw| deserialize_labels(&raw))
                    .transpose()?,
                ci_status: self.view.ci_status,
                has_conflict: self.view.has_conflict,
                conflict_target_oid: self.view.conflict_target_oid,
                conflict_attempt_head_oid: self.view.conflict_attempt_head_oid,
                conflict_retry_after: self.view.conflict_retry_after,
                conflict_attempts: self.conflict_attempts,
                is_stacked: self.view.is_stacked,
                additions: self.view.additions,
                deletions: self.view.deletions,
                change_size_head_oid: self.view.change_size_head_oid,
                change_size_base_oid: self.view.change_size_base_oid,
                change_size_status: self
                    .view
                    .change_size_status
                    .as_deref()
                    .map(ChangeSizeStatus::parse)
                    .transpose()?,
                changes_count: self.view.changes_count,
                head_ref_name: self.view.head_ref_name,
                base_ref_name: self.view.base_ref_name,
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
            view: PullRequestFilterView::from_record(record, labels_json)?,
            created_at: record.facts.created_at,
            closed_at: record.facts.closed_at,
            first_review_at: record.facts.first_review_at,
            review_rounds: record.facts.review_rounds,
            display_json: Some(crate::sql::records::serialize_pull_request_display(
                &record.display,
            )?),
            conflict_attempts: record.facts.conflict_attempts,
        })
    }
}

impl PullRequestFilterView {
    pub(crate) fn from_record(
        record: &PullRequestRecord,
        labels_json: Option<String>,
    ) -> Result<Self> {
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
        })
    }
}

impl StoredSavedPrView {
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

impl StoredSavedPrView {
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
