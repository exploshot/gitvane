use shared_errors::{AutomaticReviewRejection, Error, Result};
use shared_types::RepositoryIdentity;
use shared_types::agent_runtime::AgentRunId;
use shared_types::automatic_review::{
    AutomaticReviewSettings, AutomaticReviewState, FindingState, ReviewFinding, ReviewSkip,
    StoredAutomaticReview, StoredAutomaticReviewRepository,
};
use shared_types::multiplan::ProviderPrIdentity;

use crate::SqlStore;
use crate::engine::{
    AUTOMATIC_REVIEW_DEFAULTS, AUTOMATIC_REVIEW_REPOSITORIES, AUTOMATIC_REVIEWS, Record, RecordKey,
    RecordVersion, Snapshot,
};
use crate::error::store_failure;

const RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, Copy)]
pub struct ReviewRepository<'a> {
    pub directory: &'a str,
    pub identity: &'a RepositoryIdentity,
}

#[derive(Debug, Clone, Copy)]
pub struct ReviewBudget<'a> {
    pub day: &'a str,
    pub daily_limit: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewStart {
    pub record: Option<StoredAutomaticReview>,
    pub superseded: Option<AgentRunId>,
}

impl ReviewRepository<'_> {
    fn key(&self) -> RecordKey {
        RecordKey::new().text(self.directory)
    }

    fn review_key(&self, pull_request: &ProviderPrIdentity) -> RecordKey {
        self.key()
            .text(&pull_request.provider_account_id)
            .text(&pull_request.repository_remote_id)
            .text(&pull_request.remote_pull_request_id)
    }

    fn owns(&self, directory_identity: &str) -> bool {
        directory_identity == self.identity.as_str()
    }

    fn row(&self, snapshot: &Snapshot) -> Result<(RecordVersion, StoredAutomaticReviewRepository)> {
        let stored = snapshot.get(&AUTOMATIC_REVIEW_REPOSITORIES, &self.key())?;
        let version = version_of(stored.as_ref());
        let row = match stored {
            Some(record) if self.owns(&record.value.directory_identity) => record.value,
            Some(_) | None => StoredAutomaticReviewRepository {
                directory_identity: self.identity.as_str().to_owned(),
                settings: None,
                muted: Vec::new(),
                counted_day: String::new(),
                started_that_day: 0,
            },
        };
        Ok((version, row))
    }

    fn review(
        &self,
        snapshot: &Snapshot,
        key: &RecordKey,
    ) -> Result<(RecordVersion, Option<StoredAutomaticReview>)> {
        let stored = snapshot.get(&AUTOMATIC_REVIEWS, key)?;
        let version = version_of(stored.as_ref());
        let review = stored
            .map(|record| record.value)
            .filter(|review| self.owns(&review.directory_identity));
        Ok((version, review))
    }
}

fn version_of<V>(stored: Option<&Record<V>>) -> RecordVersion {
    stored.map_or(RecordVersion::ABSENT, |record| record.version)
}

pub fn get_default_review_settings(store: &SqlStore) -> Result<Option<AutomaticReviewSettings>> {
    let stored = store.durable().get(&AUTOMATIC_REVIEW_DEFAULTS, &RecordKey::new())?;
    Ok(stored.map(|record| record.value))
}

pub fn put_default_review_settings(
    store: &SqlStore,
    settings: &AutomaticReviewSettings,
) -> Result<()> {
    settings.validate()?;
    store.durable().put(&AUTOMATIC_REVIEW_DEFAULTS, &RecordKey::new(), settings)
}

pub fn get_review_repository(
    store: &SqlStore,
    repository: ReviewRepository<'_>,
) -> Result<StoredAutomaticReviewRepository> {
    Ok(repository.row(&store.durable().snapshot()?)?.1)
}

pub fn put_repository_review_settings(
    store: &SqlStore,
    repository: ReviewRepository<'_>,
    settings: Option<&AutomaticReviewSettings>,
) -> Result<()> {
    if let Some(settings) = settings {
        settings.validate()?;
    }
    change_repository(store, repository, |row| row.settings = settings.cloned())
}

pub fn clear_muted_review_patterns(
    store: &SqlStore,
    repository: ReviewRepository<'_>,
) -> Result<()> {
    change_repository(store, repository, |row| row.muted.clear())
}

fn change_repository(
    store: &SqlStore,
    repository: ReviewRepository<'_>,
    change: impl Fn(&mut StoredAutomaticReviewRepository),
) -> Result<()> {
    store.durable().update(|snapshot, writes| {
        let (version, mut row) = repository.row(snapshot)?;
        change(&mut row);
        writes.put_if(&AUTOMATIC_REVIEW_REPOSITORIES, &repository.key(), version, &row)?;
        Ok(())
    })
}

pub fn get_automatic_review(
    store: &SqlStore,
    repository: ReviewRepository<'_>,
    pull_request: &ProviderPrIdentity,
) -> Result<Option<StoredAutomaticReview>> {
    let snapshot = store.durable().snapshot()?;
    Ok(repository.review(&snapshot, &repository.review_key(pull_request))?.1)
}

pub fn get_automatic_review_of_run(
    store: &SqlStore,
    repository: ReviewRepository<'_>,
    run: AgentRunId,
) -> Result<Option<StoredAutomaticReview>> {
    let reviews = store.durable().snapshot()?.scan_values(&AUTOMATIC_REVIEWS, &repository.key())?;
    Ok(reviews.into_iter().find(|review| {
        repository.owns(&review.directory_identity)
            && matches!(review.state, AutomaticReviewState::Running { run_id, .. } if run_id == run)
    }))
}

pub fn list_automatic_reviews(store: &SqlStore) -> Result<Vec<(String, StoredAutomaticReview)>> {
    store
        .durable()
        .snapshot()?
        .scan_prefix(&AUTOMATIC_REVIEWS, &RecordKey::new())?
        .into_iter()
        .map(|(key, record)| Ok((directory_of(&key)?, record.value)))
        .collect()
}

fn directory_of(key: &RecordKey) -> Result<String> {
    key.texts()?
        .into_iter()
        .next()
        .ok_or_else(|| store_failure("list", AUTOMATIC_REVIEWS.name(), "review key is empty"))
}

pub fn with_user_marks(
    mut findings: Vec<ReviewFinding>,
    held: &[ReviewFinding],
) -> Vec<ReviewFinding> {
    for finding in &mut findings {
        if held.iter().any(|held| held.id == finding.id && held.state == FindingState::NotUseful) {
            finding.state = FindingState::NotUseful;
        }
    }
    findings
}

fn may_start_again(state: &AutomaticReviewState, candidate: &AutomaticReviewState) -> bool {
    match state {
        AutomaticReviewState::Running { .. }
        | AutomaticReviewState::Ready
        | AutomaticReviewState::Failed { .. }
        | AutomaticReviewState::Skipped(
            ReviewSkip::PullRequestClosed | ReviewSkip::ChangeTooLarge,
        ) => false,
        AutomaticReviewState::Skipped(_) => state != candidate,
    }
}

pub fn start_automatic_review(
    store: &SqlStore,
    repository: ReviewRepository<'_>,
    budget: ReviewBudget<'_>,
    candidate: &StoredAutomaticReview,
) -> Result<ReviewStart> {
    let unchanged = ReviewStart { record: None, superseded: None };
    let key = repository.review_key(&candidate.pull_request);
    store.durable().update(|snapshot, writes| {
        let (review_version, held) = repository.review(snapshot, &key)?;
        let mut record = candidate.clone();
        let (repository_version, mut row) = repository.row(snapshot)?;
        let starts = matches!(record.state, AutomaticReviewState::Running { .. });
        if starts {
            if row.counted_day.as_str() < budget.day {
                budget.day.clone_into(&mut row.counted_day);
                row.started_that_day = 0;
            }
            if row.started_that_day >= budget.daily_limit {
                record.state = AutomaticReviewState::Skipped(ReviewSkip::DailyLimitReached);
            }
        }
        let mut superseded = None;
        if let Some(held) = held {
            if held.head_oid == record.head_oid && !may_start_again(&held.state, &record.state) {
                return Ok(unchanged.clone());
            }
            if let AutomaticReviewState::Running { run_id, .. } = held.state {
                superseded = Some(run_id);
            }
            if record.state == AutomaticReviewState::Ready {
                record.findings = with_user_marks(record.findings, &held.findings);
            } else {
                record.reviewed_head = held.reviewed_head;
                record.findings = held.findings;
            }
        }
        if matches!(record.state, AutomaticReviewState::Running { .. }) {
            row.started_that_day += 1;
            writes.put_if(
                &AUTOMATIC_REVIEW_REPOSITORIES,
                &repository.key(),
                repository_version,
                &row,
            )?;
        }
        writes.put_if(&AUTOMATIC_REVIEWS, &key, review_version, &record)?;
        Ok(ReviewStart { record: Some(record), superseded })
    })
}

pub fn update_automatic_review(
    store: &SqlStore,
    repository: ReviewRepository<'_>,
    pull_request: &ProviderPrIdentity,
    change: impl Fn(StoredAutomaticReview) -> Option<StoredAutomaticReview>,
) -> Result<Option<StoredAutomaticReview>> {
    let key = repository.review_key(pull_request);
    store.durable().update(|snapshot, writes| {
        let (version, held) = repository.review(snapshot, &key)?;
        let changed = held.and_then(&change);
        if let Some(review) = &changed {
            writes.put_if(&AUTOMATIC_REVIEWS, &key, version, review)?;
        }
        Ok(changed)
    })
}

pub fn reopen_automatic_review(
    store: &SqlStore,
    repository: ReviewRepository<'_>,
    pull_request: &ProviderPrIdentity,
) -> Result<()> {
    let key = repository.review_key(pull_request);
    store.durable().update(|snapshot, writes| {
        let (version, held) = repository.review(snapshot, &key)?;
        let Some(mut review) = held else {
            return Ok(());
        };
        if !matches!(
            review.state,
            AutomaticReviewState::Skipped(_) | AutomaticReviewState::Failed { .. }
        ) {
            return Ok(());
        }
        match review.reviewed_head.clone() {
            Some(reviewed) => {
                review.head_oid = reviewed;
                review.state = AutomaticReviewState::Ready;
                writes.put_if(&AUTOMATIC_REVIEWS, &key, version, &review)?;
            }
            None => writes.delete_if(&AUTOMATIC_REVIEWS, &key, version)?,
        }
        Ok(())
    })
}

pub fn mark_review_finding_not_useful(
    store: &SqlStore,
    repository: ReviewRepository<'_>,
    pull_request: &ProviderPrIdentity,
    finding_id: &str,
) -> Result<()> {
    let key = repository.review_key(pull_request);
    let missing = || Error::AutomaticReview { reason: AutomaticReviewRejection::NotStored };
    store.durable().update(|snapshot, writes| {
        let (review_version, review) = repository.review(snapshot, &key)?;
        let mut review = review.ok_or_else(missing)?;
        let finding = review
            .findings
            .iter_mut()
            .find(|finding| finding.id == finding_id)
            .ok_or_else(missing)?;
        finding.state = FindingState::NotUseful;
        let pattern = finding.pattern.clone();
        let (repository_version, mut row) = repository.row(snapshot)?;
        if !row.muted.contains(&pattern) {
            row.muted.push(pattern);
        }
        writes.put_if(&AUTOMATIC_REVIEWS, &key, review_version, &review)?;
        writes.put_if(
            &AUTOMATIC_REVIEW_REPOSITORIES,
            &repository.key(),
            repository_version,
            &row,
        )?;
        Ok(())
    })
}

pub fn forget_unlisted_automatic_reviews(
    store: &SqlStore,
    synced_accounts: &[String],
    listed: &[ProviderPrIdentity],
    now_ms: i64,
) -> Result<()> {
    store.durable().update(|snapshot, writes| {
        for (key, record) in snapshot.scan_prefix(&AUTOMATIC_REVIEWS, &RecordKey::new())? {
            let review = record.value;
            if synced_accounts.contains(&review.pull_request.provider_account_id)
                && !listed.contains(&review.pull_request)
                && !matches!(review.state, AutomaticReviewState::Running { .. })
                && now_ms.saturating_sub(review.updated_at_ms) > RETENTION_MS
            {
                writes.delete_if(&AUTOMATIC_REVIEWS, &key, record.version)?;
            }
        }
        Ok(())
    })
}
