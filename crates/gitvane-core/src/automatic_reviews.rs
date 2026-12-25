use std::collections::{HashMap, HashSet};
use std::future::ready;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use providers::contract::dto::{ChangeRequest, ChangeRequestState};
use shared_errors::{Error, Result};
use shared_types::automatic_review::{
    AutomaticReviewState, ReviewSkip, ReviewTrigger, StoredAutomaticReview,
};
use shared_types::multiplan::ProviderPrIdentity;
use shared_types::provider::ProviderRepository;
use store::{PullRequestState, PullRequestSyncScope, RecordId, SqlStore};
use workspace_runtime::agent_runs::RunServices;
use workspace_runtime::automatic_review::{
    ReviewClaim, ReviewRuns, ReviewStanding, ReviewSubject, automatic_review_settings,
    claim_review, claim_with, daily_limit_reached, finish_review, forget_old_reviews,
    running_reviews, skip_before_fetch, stored_review, unnamed_review_runs,
};
use workspace_runtime::dashboard_session::DashboardSession;

use crate::notifications::{NotifierLock, PullRequestFact, PullRequestScan, merged};
use crate::pr_fact_refresh::read_only_repository;
use crate::provider_environment::ProviderEnvironment;
use crate::provider_pull_request_lookup::resolve_provider_repository;
use crate::provider_service::change_standing_on_provider;
use crate::review_analysis::{admitted_linked_repository, admitted_linked_review_repository};
use crate::review_checkout::{
    ensure_pull_request_head, fetch_review_branches, forget_review_branches,
};

const LOCK_FILE: &str = "automatic-reviews.lock";
const SETTLE_MS: i64 = 60 * 1000;
const RETRY_MS: i64 = 10 * 60 * 1000;
const TIME_UNKNOWN: &str = "The time of the check is outside the calendar";
const BASE_UNKNOWN: &str = "The provider did not name the base commit of the pull request";

type Key = (String, String);

#[derive(Debug)]
struct HeadSince {
    head_oid: String,
    since_ms: i64,
}

#[derive(Debug)]
pub struct AutomaticReviews {
    lock: NotifierLock,
    seen: HashMap<Key, HeadSince>,
    offered: HashMap<Key, HeadSince>,
    active: HashSet<Key>,
    swept: HashSet<String>,
}

pub enum ReviewOutcome {
    NotApplicable,
    Skipped(ReviewSkip),
    Finished(Box<StoredAutomaticReview>),
}

pub fn review_day() -> String {
    day_of(jiff::Timestamp::now())
}

fn day_of(at: jiff::Timestamp) -> String {
    at.to_zoned(jiff::tz::TimeZone::system()).date().to_string()
}

fn is_decided(store: &SqlStore, common: &Path, fact: &PullRequestFact, day: &str) -> Result<bool> {
    let Some(review) = stored_review(store, common, &fact.identity)? else {
        return Ok(false);
    };
    if review.head_oid != fact.head_oid {
        return Ok(false);
    }
    match review.state {
        AutomaticReviewState::Ready
        | AutomaticReviewState::Failed { .. }
        | AutomaticReviewState::Skipped(ReviewSkip::ChangeTooLarge) => Ok(true),
        AutomaticReviewState::Skipped(ReviewSkip::DailyLimitReached) => {
            daily_limit_reached(store, common, day)
        }
        AutomaticReviewState::Skipped(_) | AutomaticReviewState::Running { .. } => Ok(false),
    }
}

fn trigger_of(fact: &PullRequestFact) -> Option<ReviewTrigger> {
    if fact.review_requested {
        Some(ReviewTrigger::ReviewRequested)
    } else if fact.authored {
        Some(ReviewTrigger::OwnPullRequest)
    } else {
        None
    }
}

fn repository_of(identity: &ProviderPrIdentity) -> Key {
    (identity.provider_account_id.clone(), identity.repository_remote_id.clone())
}

fn key_of(identity: &ProviderPrIdentity) -> Key {
    (identity.provider_account_id.clone(), identity.remote_pull_request_id.clone())
}

async fn local_clone(store: &SqlStore, identity: &ProviderPrIdentity) -> Result<Option<PathBuf>> {
    let account = RecordId::parse(&identity.provider_account_id)?;
    let Some(repository) = store
        .find_provider_repository_by_remote_id(account, identity.repository_remote_id.clone())
        .await?
    else {
        return Ok(None);
    };
    let Some(link) =
        store.find_repository_provider_link_by_provider_repository(repository.id).await?
    else {
        return Ok(None);
    };
    let Some(local) = store.find_repository(link.local_repository_id).await? else {
        return Ok(None);
    };
    let common = PathBuf::from(local.canonical_git_dir.as_str());
    let present = common
        .try_exists()
        .map_err(|_| Error::RepositoryPathUnavailable { path: common.clone() })?;
    Ok(present.then_some(common))
}

pub async fn open_review_records(
    store: &SqlStore,
    common: &Path,
) -> Result<Vec<StoredAutomaticReview>> {
    let path = common
        .to_str()
        .ok_or_else(|| Error::RepositoryPathUnavailable { path: common.to_path_buf() })?;
    let path = store::LocalDirectoryPath::parse(path)?;
    let Some(local) = store.find_repository_by_canonical_git_dir(path).await? else {
        return Ok(Vec::new());
    };
    let Some(link) = store.find_repository_provider_link_by_local_repository(local.id).await?
    else {
        return Ok(Vec::new());
    };
    let Some(repository) = store.find_provider_repository(link.provider_repository_id).await?
    else {
        return Ok(Vec::new());
    };
    let scope = PullRequestSyncScope {
        provider_account_id: repository.provider_account_id.clone(),
        provider_repository_id: repository.id,
    };
    let mut records = Vec::new();
    let mut after = None;
    loop {
        let page = store
            .read_pull_request_cache_filtered(
                scope.clone(),
                Some(PullRequestState::Open),
                after.take(),
            )
            .await?;
        for pull_request in page.items {
            let identity = ProviderPrIdentity {
                provider_account_id: repository.provider_account_id.as_str().to_owned(),
                repository_remote_id: repository.remote_repository_id.clone(),
                remote_pull_request_id: pull_request.remote_pull_request_id,
            };
            records.extend(stored_review(store, common, &identity)?);
        }
        let Some(next) = page.next_cursor else {
            return Ok(records);
        };
        after = Some(next);
    }
}

async fn resumed_fact(
    environment: &ProviderEnvironment,
    scan: &PullRequestScan,
    review: &StoredAutomaticReview,
) -> Result<Option<PullRequestFact>> {
    let identity = &review.pull_request;
    if !scan.synced_accounts.contains(&identity.provider_account_id) {
        return Ok(None);
    }
    let (account, repository) = match resolve_provider_repository(
        environment,
        &identity.provider_account_id,
        identity.repository_remote_id.clone(),
    )
    .await
    {
        Ok(found) => found,
        Err(Error::ProviderAccountNotConnected | Error::RepositoryProviderNotLinked) => {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    Ok(Some(PullRequestFact {
        identity: identity.clone(),
        provider_kind: account.kind,
        repository: repository.full_path,
        number: review.number,
        title: String::new(),
        authored: review.trigger == ReviewTrigger::OwnPullRequest,
        review_requested: review.trigger == ReviewTrigger::ReviewRequested,
        checks: None,
        head_oid: review.head_oid.clone(),
        head_branch: None,
        review: None,
    }))
}

impl AutomaticReviews {
    pub fn new(profile_directory: &Path) -> Self {
        Self {
            lock: NotifierLock::named(profile_directory, LOCK_FILE),
            seen: HashMap::new(),
            offered: HashMap::new(),
            active: HashSet::new(),
            swept: HashSet::new(),
        }
    }

    pub async fn due(
        &mut self,
        environment: &ProviderEnvironment,
        scan: &PullRequestScan,
        now_ms: i64,
    ) -> Result<Vec<PullRequestFact>> {
        if !self.lock.hold()? {
            return Ok(Vec::new());
        }
        let facts = merged(scan.facts.clone());
        self.seen.retain(|key, _| facts.contains_key(key));
        for (key, fact) in &facts {
            let since = HeadSince { head_oid: fact.head_oid.clone(), since_ms: now_ms };
            let held = self.seen.entry(key.clone()).or_insert(since);
            if held.head_oid != fact.head_oid {
                *held = HeadSince { head_oid: fact.head_oid.clone(), since_ms: now_ms };
            }
        }
        let store = environment.store();
        if !scan.truncated && !scan.synced_accounts.is_empty() {
            let synced: Vec<_> = scan.synced_accounts.iter().cloned().collect();
            let listed: Vec<_> = facts.values().map(|fact| fact.identity.clone()).collect();
            forget_old_reviews(store, &synced, &listed, now_ms)?;
        }
        for (_, review) in running_reviews(store)? {
            let fact = match facts.get(&key_of(&review.pull_request)) {
                Some(fact) => Some(fact.clone()),
                None => resumed_fact(environment, scan, &review).await?,
            };
            if let Some(fact) = fact.filter(|fact| self.is_free(fact, now_ms)) {
                return Ok(vec![self.offer(fact, now_ms)]);
            }
        }
        let mut waiting: Vec<_> = facts
            .into_iter()
            .filter_map(|(key, fact)| {
                let trigger = trigger_of(&fact)?;
                let settled = self
                    .seen
                    .get(&key)
                    .is_some_and(|held| now_ms.saturating_sub(held.since_ms) >= SETTLE_MS);
                (settled && self.is_free(&fact, now_ms)).then_some((trigger, fact))
            })
            .collect();
        waiting.sort_by_key(|(trigger, fact)| {
            let offered = self
                .offered
                .get(&fact.key())
                .filter(|held| held.head_oid == fact.head_oid)
                .map(|held| held.since_ms);
            (offered, *trigger != ReviewTrigger::ReviewRequested, fact.number)
        });
        let now = jiff::Timestamp::from_millisecond(now_ms)
            .map_err(|_| Error::Validation { reason: TIME_UNKNOWN.to_owned() })?;
        let day = day_of(now);
        for (trigger, fact) in waiting {
            let Some(common) = local_clone(store, &fact.identity).await? else {
                continue;
            };
            let settings = automatic_review_settings(store, &common)?;
            let enabled = match trigger {
                ReviewTrigger::ReviewRequested => settings.prepare_requested,
                ReviewTrigger::OwnPullRequest => settings.check_own,
            };
            if !enabled {
                continue;
            }
            if !is_decided(store, &common, &fact, &day)? {
                return Ok(vec![self.offer(fact, now_ms)]);
            }
        }
        Ok(Vec::new())
    }

    pub async fn tidy(
        &mut self,
        session: &DashboardSession,
        services: impl FnOnce() -> Result<Arc<RunServices>>,
    ) -> Result<()> {
        if !self.lock.hold()? {
            return Ok(());
        }
        let store = session.store();
        let unnamed = unnamed_review_runs(&store).await?;
        if !unnamed.is_empty() {
            let services = services()?;
            for run_id in unnamed {
                if let Err(error) = ReviewRuns::cancel(&*services, run_id).await {
                    tracing::warn!(%error, "a run that no review names was not cancelled");
                }
            }
        }
        if self.active.is_empty() {
            self.sweep_review_branches(session, &store).await?;
        }
        Ok(())
    }

    async fn sweep_review_branches(
        &mut self,
        session: &DashboardSession,
        store: &SqlStore,
    ) -> Result<()> {
        let scope = session.repository_scope();
        for (directory, _) in store::list_automatic_reviews(store)? {
            if self.swept.contains(&directory) {
                continue;
            }
            let common = Path::new(&directory);
            let Some(admission) = admitted_linked_repository(&scope, common)? else {
                continue;
            };
            let swept = forget_review_branches(session, admission.local(), common, None).await;
            if let Err(error) = swept {
                tracing::warn!(%error, "private branches of old reviews were not removed");
            }
            self.swept.insert(directory);
        }
        Ok(())
    }

    pub fn ended(&mut self, identity: &ProviderPrIdentity) {
        self.active.remove(&repository_of(identity));
    }

    pub fn offer_again(&mut self, identity: &ProviderPrIdentity) {
        self.offered.remove(&key_of(identity));
    }

    fn is_free(&self, fact: &PullRequestFact, now_ms: i64) -> bool {
        let recent = self.offered.get(&fact.key()).is_some_and(|held| {
            held.head_oid == fact.head_oid && now_ms.saturating_sub(held.since_ms) < RETRY_MS
        });
        !recent && !self.active.contains(&repository_of(&fact.identity))
    }

    fn offer(&mut self, fact: PullRequestFact, now_ms: i64) -> PullRequestFact {
        let offered = HeadSince { head_oid: fact.head_oid.clone(), since_ms: now_ms };
        self.offered.insert(fact.key(), offered);
        self.active.insert(repository_of(&fact.identity));
        fact
    }
}

async fn read_change(
    environment: &ProviderEnvironment,
    repository: &ProviderRepository,
    number: u64,
) -> Result<ChangeRequest> {
    change_standing_on_provider(environment.provider(), repository.clone(), number)
        .await
        .map(|standing| standing.change)
}

fn standing_of(change: &ChangeRequest, head_oid: &str) -> ReviewStanding {
    if change.state != ChangeRequestState::Open {
        ReviewStanding::Closed
    } else if change.anchors_to(head_oid) {
        ReviewStanding::Current
    } else {
        ReviewStanding::HeadMoved
    }
}

pub async fn prepare(
    environment: &ProviderEnvironment,
    session: &DashboardSession,
    services: &RunServices,
    fact: &PullRequestFact,
    on_start: impl Fn(&StoredAutomaticReview) + Send + Sync,
) -> Result<ReviewOutcome> {
    let Some(trigger) = trigger_of(fact) else {
        return Ok(ReviewOutcome::NotApplicable);
    };
    environment.provider().restore_once().await?;
    let (account, record) = match resolve_provider_repository(
        environment,
        &fact.identity.provider_account_id,
        fact.identity.repository_remote_id.clone(),
    )
    .await
    {
        Ok(found) => found,
        Err(Error::ProviderAccountNotConnected) => {
            return Ok(ReviewOutcome::Skipped(ReviewSkip::NoAccount));
        }
        Err(Error::RepositoryProviderNotLinked) => return Ok(ReviewOutcome::NotApplicable),
        Err(error) => return Err(error),
    };
    let store = environment.store();
    let scope = session.repository_scope();
    let Some((_, admission)) = admitted_linked_review_repository(&record.id, store, &scope).await?
    else {
        return Ok(ReviewOutcome::NotApplicable);
    };
    let path = admission.local().to_path_buf();
    let common = admission.common().to_path_buf();
    let day = review_day();
    let held = stored_review(store, &common, &fact.identity)?;
    if let Some(StoredAutomaticReview { state: AutomaticReviewState::Skipped(skip), .. }) =
        held.as_ref().filter(|review| review.head_oid == fact.head_oid)
        && skip_before_fetch(services, &path, false, &day)? == Some(*skip)
    {
        return Ok(ReviewOutcome::Skipped(*skip));
    }
    let connection =
        environment.provider().review_capture_connection(&account.connection_id).await?;
    let repository =
        read_only_repository(&connection.account, record.remote_repository_id, record.full_path);
    let change = read_change(environment, &repository, fact.number).await?;
    let resumed = held.filter(|review| {
        matches!(review.state, AutomaticReviewState::Running { .. })
            && (change.state != ChangeRequestState::Open || change.anchors_to(&review.head_oid))
    });
    let subject = |trigger, base_oid, head_oid| ReviewSubject {
        repository_path: path.clone(),
        pull_request: fact.identity.clone(),
        number: fact.number,
        title: change.title.clone(),
        description: change.body.clone(),
        trigger,
        from_fork: change.from_fork,
        base_oid,
        head_oid,
    };
    let work = async {
        let (subject, review) = match resumed {
            Some(review) => {
                let subject =
                    subject(review.trigger, review.base_oid.clone(), review.head_oid.clone());
                (subject, review)
            }
            None => {
                if change.state != ChangeRequestState::Open {
                    return Ok(ReviewOutcome::Skipped(ReviewSkip::PullRequestClosed));
                }
                let skipped_draft = change.draft && trigger == ReviewTrigger::ReviewRequested;
                if skipped_draft || !change.anchors_to(&fact.head_oid) {
                    return Ok(ReviewOutcome::NotApplicable);
                }
                let base_oid = change
                    .base_oid
                    .clone()
                    .ok_or_else(|| Error::Validation { reason: BASE_UNKNOWN.to_owned() })?;
                let subject = subject(trigger, base_oid, change.head_oid.clone());
                let skip = skip_before_fetch(services, &path, change.from_fork, &day)?;
                let claim = if skip.is_some() {
                    claim_with(store, services, &common, &subject, &day, skip).await?
                } else {
                    ensure_pull_request_head(
                        session,
                        path.clone(),
                        fact.number,
                        subject.head_oid.clone(),
                        ready(Ok(account.kind)),
                    )
                    .await?;
                    fetch_review_branches(
                        session,
                        &path,
                        account.kind,
                        fact.number,
                        &subject.head_oid,
                        change.source.branch_name().filter(|_| !change.from_fork),
                        change.target.branch_name(),
                    )
                    .await?;
                    claim_review(services, &subject, &day).await?
                };
                match claim {
                    ReviewClaim::Claimed(review) => (subject, *review),
                    ReviewClaim::Unchanged => return Ok(ReviewOutcome::NotApplicable),
                    ReviewClaim::Skipped(skip) => return Ok(ReviewOutcome::Skipped(skip)),
                }
            }
        };
        on_start(&review);
        let (repository, common, on_start) = (&repository, common.as_path(), &on_start);
        let (identity, head_oid, number) = (&fact.identity, subject.head_oid.as_str(), fact.number);
        let standing = move || async move {
            if let Some(current) = stored_review(store, common, identity)? {
                on_start(&current);
            }
            let change = read_change(environment, repository, number).await?;
            Ok(standing_of(&change, head_oid))
        };
        let finished = finish_review(services, &subject, standing).await?;
        Ok::<_, Error>(ReviewOutcome::Finished(Box::new(finished)))
    };
    let outcome = work.await;
    let forgotten = forget_review_branches(session, &path, &common, Some(fact.number)).await;
    if let Err(error) = forgotten {
        tracing::warn!(%error, "the private branches of an automatic review were not removed");
    }
    outcome
}
