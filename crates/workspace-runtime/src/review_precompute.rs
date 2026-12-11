use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use shared_errors::{Error, Result};
use shared_types::provider::ProviderRepository;
use shared_types::pull_request_ipc::PrSyncSummary;
use shared_types::{
    ReviewAnalysisManifest, ReviewOrderRules, ReviewRepositoryPhase, ReviewRepositoryProgress,
    WorkspaceReview,
};
use store::{
    PullRequestState, PullRequestSyncScope, RecordId, ReviewPublicationSelector, SqlStore,
};
use tokio::sync::{Mutex as AsyncMutex, Notify, Semaphore, watch};

pub const REVIEW_PRECOMPUTE_CAPACITY: usize = 128;
pub const REVIEW_PRECOMPUTE_TOTAL_CAPACITY: usize = 256;
pub const REVIEW_PRECOMPUTE_FAILURE_CAPACITY: usize = REVIEW_PRECOMPUTE_TOTAL_CAPACITY;
pub const REVIEW_PRECOMPUTE_RUNNING_CAPACITY: usize = 2;
const QUEUE_LOCK_FAILED: &str = "review precompute queue lock poisoned";
const QUEUE_CLOSED: &str = "review precompute queue is closed";

tokio::task_local! {
    static BACKGROUND_LANE: ();
}

pub(crate) fn background_lane_active() -> bool {
    BACKGROUND_LANE.try_with(|_| true).is_ok()
}

type ReviewJobFuture = Pin<Box<dyn Future<Output = Result<()>> + Send>>;

struct ReviewJob {
    account_id: String,
    key: String,
    head_oid: String,
    sequence: u64,
    cancelled: watch::Receiver<bool>,
    cooperative: bool,
    work: ReviewJobFuture,
}

struct ActiveJob {
    account_id: String,
    head_oid: String,
    order_rule_digest: Option<String>,
    origin: ReviewJobOrigin,
    sequence: u64,
    cancel: watch::Sender<bool>,
    status: watch::Sender<ReviewPrecomputeStatus>,
}

struct CurrentReviewJobKey {
    head_oid: String,
    order_rule_digest: String,
}

struct JobScope {
    order_rule_digest: Option<String>,
    origin: ReviewJobOrigin,
}

struct ReviewJobIdentity {
    account_id: String,
    key: String,
    head_oid: String,
}

struct CurrentJobRequest {
    identity: ReviewJobIdentity,
    order_rule_digest: String,
    retry_failed: bool,
}

struct EnqueuePolicy {
    cooperative: bool,
    retry_failed: bool,
}

enum ReviewJobOrigin {
    Interactive,
    Sync { account_id: String, repository_id: String },
}

impl ReviewJobOrigin {
    fn sync_scope(&self) -> Option<(String, String)> {
        match self {
            Self::Interactive => None,
            Self::Sync { account_id, repository_id } => {
                Some((account_id.clone(), repository_id.clone()))
            }
        }
    }
}

#[derive(Clone)]
struct ReviewPrecomputeFailure {
    error: Error,
    order_rule_digest: Option<String>,
    sync_scope: Option<(String, String)>,
}

#[derive(Clone)]
pub enum ReviewPrecomputeStatus {
    Progress(ReviewRepositoryProgress),
    Finished(Result<()>),
    Cancelled,
}

#[derive(Default)]
struct QueueState {
    pending: VecDeque<ReviewJob>,
    backlog: VecDeque<ReviewJob>,
    running_accounts: HashSet<String>,
    jobs: HashMap<String, ActiveJob>,
    progress: HashMap<String, ReviewRepositoryProgress>,
    failures: HashMap<(String, String), ReviewPrecomputeFailure>,
    failure_order: VecDeque<(String, String)>,
    next_sequence: u64,
    shutdown: bool,
}

#[derive(Clone)]
pub struct ReviewPrecomputeQueue {
    state: Arc<Mutex<QueueState>>,
    admission: Arc<AsyncMutex<()>>,
    execution: Arc<Semaphore>,
    changed: Arc<Notify>,
}

impl Default for ReviewPrecomputeQueue {
    fn default() -> Self {
        Self {
            state: Arc::new(Mutex::new(QueueState::default())),
            admission: Arc::new(AsyncMutex::new(())),
            execution: Arc::new(Semaphore::new(REVIEW_PRECOMPUTE_RUNNING_CAPACITY)),
            changed: Arc::new(Notify::new()),
        }
    }
}

#[derive(Clone)]
pub struct ReviewPrecomputeCancellation {
    cancelled: watch::Receiver<bool>,
}

impl ReviewPrecomputeCancellation {
    pub fn checkpoint(&self) -> Result<()> {
        if *self.cancelled.borrow() {
            return Err(Error::ReviewAnalysisCancelled);
        }
        Ok(())
    }

    pub async fn race<F: Future>(&self, work: F) -> Result<F::Output> {
        let mut cancelled = self.cancelled.clone();
        if *cancelled.borrow_and_update() {
            return Err(Error::ReviewAnalysisCancelled);
        }
        tokio::pin!(work);
        tokio::select! {
            biased;
            changed = cancelled.changed() => {
                changed.map_err(|error| Error::Ipc { detail: error.to_string() })?;
                Err(Error::ReviewAnalysisCancelled)
            }
            result = &mut work => Ok(result),
        }
    }
}

impl ReviewPrecomputeQueue {
    pub async fn with_sync_admission<F: Future>(&self, work: F) -> F::Output {
        let _admission = self.admission.lock().await;
        work.await
    }

    pub async fn enqueue_current_with_progress<F, Fut>(
        &self,
        store: &SqlStore,
        account_id: String,
        key: String,
        head_oid: String,
        order_rule_digest: String,
        work_for: F,
    ) -> Result<()>
    where
        F: FnOnce(ReviewPrecomputeProgressSink, ReviewPrecomputeCancellation) -> Fut,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.enqueue_current_with_subscription(
            store,
            account_id,
            key,
            head_oid,
            order_rule_digest,
            work_for,
        )
        .await
        .map(|_| ())
    }

    pub async fn enqueue_current_with_subscription<F, Fut>(
        &self,
        store: &SqlStore,
        account_id: String,
        key: String,
        head_oid: String,
        order_rule_digest: String,
        work_for: F,
    ) -> Result<watch::Receiver<ReviewPrecomputeStatus>>
    where
        F: FnOnce(ReviewPrecomputeProgressSink, ReviewPrecomputeCancellation) -> Fut,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.enqueue_current_with_policy(
            store,
            CurrentJobRequest {
                identity: ReviewJobIdentity { account_id, key, head_oid },
                order_rule_digest,
                retry_failed: true,
            },
            work_for,
        )
        .await
    }

    pub async fn enqueue_current_if_not_failed_with_progress<F, Fut>(
        &self,
        store: &SqlStore,
        account_id: String,
        key: String,
        head_oid: String,
        order_rule_digest: String,
        work_for: F,
    ) -> Result<()>
    where
        F: FnOnce(ReviewPrecomputeProgressSink, ReviewPrecomputeCancellation) -> Fut,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.enqueue_current_with_policy(
            store,
            CurrentJobRequest {
                identity: ReviewJobIdentity { account_id, key, head_oid },
                order_rule_digest,
                retry_failed: false,
            },
            work_for,
        )
        .await
        .map(|_| ())
    }

    async fn enqueue_current_with_policy<F, Fut>(
        &self,
        store: &SqlStore,
        request: CurrentJobRequest,
        work_for: F,
    ) -> Result<watch::Receiver<ReviewPrecomputeStatus>>
    where
        F: FnOnce(ReviewPrecomputeProgressSink, ReviewPrecomputeCancellation) -> Fut,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        let CurrentJobRequest { identity, order_rule_digest, retry_failed } = request;
        let _admission = self.admission.lock().await;
        let current = current_review_job_key(store, &identity.key).await?;
        if current.head_oid != identity.head_oid || current.order_rule_digest != order_rule_digest {
            return Err(Error::ReviewAnalysisStale {
                pull_request_id: identity.key,
                requested_head_oid: identity.head_oid,
                current_head_oid: current.head_oid,
            });
        }
        self.enqueue_inner(
            identity,
            JobScope {
                order_rule_digest: Some(order_rule_digest),
                origin: ReviewJobOrigin::Interactive,
            },
            EnqueuePolicy { cooperative: true, retry_failed },
            work_for,
        )
    }

    pub fn enqueue_with_progress<F, Fut>(
        &self,
        account_id: String,
        key: String,
        head_oid: String,
        order_rule_digest: String,
        work_for: F,
    ) -> Result<()>
    where
        F: FnOnce(ReviewPrecomputeProgressSink, ReviewPrecomputeCancellation) -> Fut,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.enqueue_with_subscription(account_id, key, head_oid, order_rule_digest, work_for)
            .map(|_| ())
    }

    pub fn enqueue_with_subscription<F, Fut>(
        &self,
        account_id: String,
        key: String,
        head_oid: String,
        order_rule_digest: String,
        work_for: F,
    ) -> Result<watch::Receiver<ReviewPrecomputeStatus>>
    where
        F: FnOnce(ReviewPrecomputeProgressSink, ReviewPrecomputeCancellation) -> Fut,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.enqueue_inner(
            ReviewJobIdentity { account_id, key, head_oid },
            JobScope {
                order_rule_digest: Some(order_rule_digest),
                origin: ReviewJobOrigin::Interactive,
            },
            EnqueuePolicy { cooperative: true, retry_failed: true },
            work_for,
        )
    }

    pub fn enqueue<F>(
        &self,
        account_id: String,
        key: String,
        head_oid: String,
        work: F,
    ) -> Result<()>
    where
        F: Future<Output = Result<()>> + Send + 'static,
    {
        self.enqueue_inner(
            ReviewJobIdentity { account_id, key, head_oid },
            JobScope { order_rule_digest: None, origin: ReviewJobOrigin::Interactive },
            EnqueuePolicy { cooperative: false, retry_failed: true },
            |_, _| work,
        )
        .map(|_| ())
    }

    pub fn enqueue_with_progress_for_sync_scope<F, Fut>(
        &self,
        account_id: String,
        key: String,
        head_oid: String,
        order_rule_digest: String,
        sync_scope: (String, String),
        work_for: F,
    ) -> Result<()>
    where
        F: FnOnce(ReviewPrecomputeProgressSink, ReviewPrecomputeCancellation) -> Fut,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        self.enqueue_inner(
            ReviewJobIdentity { account_id, key, head_oid },
            JobScope {
                order_rule_digest: Some(order_rule_digest),
                origin: ReviewJobOrigin::Sync {
                    account_id: sync_scope.0,
                    repository_id: sync_scope.1,
                },
            },
            EnqueuePolicy { cooperative: true, retry_failed: true },
            work_for,
        )
        .map(|_| ())
    }

    fn enqueue_inner<F, Fut>(
        &self,
        identity: ReviewJobIdentity,
        scope: JobScope,
        policy: EnqueuePolicy,
        work_for: F,
    ) -> Result<watch::Receiver<ReviewPrecomputeStatus>>
    where
        F: FnOnce(ReviewPrecomputeProgressSink, ReviewPrecomputeCancellation) -> Fut,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        let EnqueuePolicy { cooperative, retry_failed } = policy;
        tokio::runtime::Handle::try_current()
            .map_err(|_| Error::ReviewPrecomputeRuntimeUnavailable)?;
        let ReviewJobIdentity { account_id, key, head_oid } = identity;
        let JobScope { order_rule_digest, origin } = scope;
        let mut state = self.state.lock().map_err(|_| queue_lock_error())?;
        if state.shutdown {
            return Err(Error::Ipc { detail: QUEUE_CLOSED.to_owned() });
        }
        if !retry_failed
            && let Some(failure) = state.failures.get(&(key.clone(), head_oid.clone()))
            && (failure.order_rule_digest.as_ref() == order_rule_digest.as_ref()
                || failure.order_rule_digest.is_none())
        {
            return Err(failure.error.clone());
        }
        if let Some(active) = state.jobs.get_mut(&key).filter(|active| {
            active.head_oid == head_oid && active.order_rule_digest == order_rule_digest
        }) {
            if matches!(origin, ReviewJobOrigin::Interactive) {
                active.origin = ReviewJobOrigin::Interactive;
            }
            return Ok(active.status.subscribe());
        }
        if matches!(origin, ReviewJobOrigin::Sync { .. })
            && let Some(active) = state.jobs.get(&key)
            && matches!(active.origin, ReviewJobOrigin::Interactive)
        {
            return Ok(active.status.subscribe());
        }
        let total_jobs = state.backlog.len() + state.pending.len() + state.running_accounts.len();
        let replaced_queued_jobs =
            state.pending.iter().chain(&state.backlog).filter(|job| job.key == key).count();
        if total_jobs - replaced_queued_jobs >= REVIEW_PRECOMPUTE_TOTAL_CAPACITY {
            return Err(Error::ReviewPrecomputeCapacityBusy {
                capacity: REVIEW_PRECOMPUTE_TOTAL_CAPACITY as u32,
            });
        }
        state.next_sequence = state.next_sequence.checked_add(1).ok_or_else(|| Error::Ipc {
            detail: "review precompute sequence exhausted".to_owned(),
        })?;
        let sequence = state.next_sequence;
        if let Some(active) = state.jobs.remove(&key) {
            active.cancel.send_replace(true);
            active.status.send_replace(ReviewPrecomputeStatus::Cancelled);
        }
        state.pending.retain(|job| job.key != key);
        state.backlog.retain(|job| job.key != key);
        state.progress.remove(&key);
        state.failures.retain(|(job_key, _), _| job_key != &key);
        retain_failure_order(&mut state);
        let (cancel, cancelled) = watch::channel(false);
        let initial = ReviewRepositoryProgress {
            phase: ReviewRepositoryPhase::Resolving,
            files_done: None,
            files_total: None,
            stacks_done: None,
            stacks_total: None,
            stacks_persisted: None,
            stage: None,
        };
        let (status, receiver) = watch::channel(ReviewPrecomputeStatus::Progress(initial));
        let sink = ReviewPrecomputeProgressSink { queue: self.clone(), key: key.clone(), sequence };
        let cancellation = ReviewPrecomputeCancellation { cancelled: cancelled.clone() };
        state.backlog.push_back(ReviewJob {
            account_id: account_id.clone(),
            key: key.clone(),
            head_oid: head_oid.clone(),
            sequence,
            cancelled,
            cooperative,
            work: Box::pin(work_for(sink, cancellation)),
        });
        state.jobs.insert(
            key.clone(),
            ActiveJob { account_id, head_oid, order_rule_digest, origin, sequence, cancel, status },
        );
        state.progress.insert(key, initial);
        drop(state);
        self.dispatch()?;
        Ok(receiver)
    }

    fn dispatch(&self) -> Result<()> {
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|_| Error::ReviewPrecomputeRuntimeUnavailable)?;
        let mut state = self.state.lock().map_err(|_| queue_lock_error())?;
        while state.pending.len() + state.running_accounts.len() < REVIEW_PRECOMPUTE_CAPACITY {
            let Some(job) = state.backlog.pop_front() else { break };
            state.pending.push_back(job);
        }
        while let Some(index) =
            state.pending.iter().position(|job| !state.running_accounts.contains(&job.account_id))
        {
            let job = state.pending.remove(index).ok_or_else(queue_lock_error)?;
            state.running_accounts.insert(job.account_id.clone());
            let queue = self.clone();
            let account_id = job.account_id.clone();
            let key = job.key.clone();
            let head_oid = job.head_oid.clone();
            let sequence = job.sequence;
            let execution = Arc::clone(&self.execution);
            let work = tokio::spawn(async move {
                let mut cancelled = job.cancelled;
                let cancellation = ReviewPrecomputeCancellation { cancelled: cancelled.clone() };
                match cancellation.race(execution.acquire_owned()).await {
                    Ok(Ok(_permit)) => {
                        let work = BACKGROUND_LANE.scope((), job.work);
                        if job.cooperative {
                            Some(work.await)
                        } else {
                            tokio::select! {
                                biased;
                                changed = cancelled.changed() => match changed {
                                    Ok(()) => None,
                                    Err(error) => Some(Err(Error::Ipc { detail: error.to_string() })),
                                },
                                result = work => Some(result),
                            }
                        }
                    }
                    Ok(Err(_)) => Some(Err(Error::ReviewPrecomputeRuntimeUnavailable)),
                    Err(_) => None,
                }
            });
            runtime.spawn(async move {
                let result = match work.await {
                    Ok(result) => result,
                    Err(error) => Some(Err(Error::Ipc { detail: error.to_string() })),
                };
                if let Err(error) = queue.finish(&account_id, &key, &head_oid, sequence, result) {
                    eprintln!("review precompute settlement failed: {error}");
                }
            });
            while state.pending.len() + state.running_accounts.len() < REVIEW_PRECOMPUTE_CAPACITY {
                let Some(job) = state.backlog.pop_front() else { break };
                state.pending.push_back(job);
            }
        }
        Ok(())
    }

    fn finish(
        &self,
        account_id: &str,
        key: &str,
        head_oid: &str,
        sequence: u64,
        result: Option<Result<()>>,
    ) -> Result<()> {
        let mut state = self.state.lock().map_err(|_| queue_lock_error())?;
        state.running_accounts.remove(account_id);
        if state.jobs.get(key).is_some_and(|active| active.sequence == sequence) {
            let active = state.jobs.remove(key).ok_or_else(queue_lock_error)?;
            let sync_scope = active.origin.sync_scope();
            state.progress.remove(key);
            active.status.send_replace(match &result {
                Some(outcome) => ReviewPrecomputeStatus::Finished(outcome.clone()),
                None => ReviewPrecomputeStatus::Cancelled,
            });
            match result {
                Some(Ok(())) => {
                    state.failures.remove(&(key.to_owned(), head_oid.to_owned()));
                    retain_failure_order(&mut state);
                }
                Some(Err(error)) => {
                    record_failure(
                        &mut state,
                        key,
                        head_oid,
                        active.order_rule_digest,
                        error,
                        sync_scope,
                    );
                }
                None => {}
            }
        }
        drop(state);
        self.changed.notify_waiters();
        self.dispatch()
    }

    pub fn update_progress(
        &self,
        key: &str,
        sequence: u64,
        progress: ReviewRepositoryProgress,
    ) -> Result<()> {
        let mut state = self.state.lock().map_err(|_| queue_lock_error())?;
        if state.jobs.get(key).is_some_and(|active| active.sequence == sequence) {
            let active = state.jobs.get(key).ok_or_else(queue_lock_error)?;
            active.status.send_replace(ReviewPrecomputeStatus::Progress(progress));
            state.progress.insert(key.to_owned(), progress);
        }
        Ok(())
    }

    pub fn progress(&self, key: &str, head_oid: &str) -> Result<Option<ReviewRepositoryProgress>> {
        let state = self.state.lock().map_err(|_| queue_lock_error())?;
        if let Some(failure) = state.failures.get(&(key.to_owned(), head_oid.to_owned())) {
            return Err(failure.error.clone());
        }
        if !state.jobs.get(key).is_some_and(|active| active.head_oid == head_oid) {
            return Ok(None);
        }
        Ok(state.progress.get(key).copied())
    }

    pub fn has_job(&self, key: &str, head_oid: &str, order_rule_digest: &str) -> Result<bool> {
        let state = self.state.lock().map_err(|_| queue_lock_error())?;
        Ok(state.jobs.get(key).is_some_and(|active| {
            active.head_oid == head_oid
                && active.order_rule_digest.as_deref() == Some(order_rule_digest)
        }))
    }

    pub fn failure(&self, key: &str, head_oid: &str) -> Result<Option<Error>> {
        let state = self.state.lock().map_err(|_| queue_lock_error())?;
        Ok(state
            .failures
            .get(&(key.to_owned(), head_oid.to_owned()))
            .map(|failure| failure.error.clone()))
    }

    pub fn failure_for_revision(
        &self,
        key: &str,
        head_oid: &str,
        order_rule_digest: &str,
    ) -> Result<Option<Error>> {
        let state = self.state.lock().map_err(|_| queue_lock_error())?;
        Ok(state.failures.get(&(key.to_owned(), head_oid.to_owned())).and_then(|failure| {
            (failure.order_rule_digest.as_deref() == Some(order_rule_digest)
                || failure.order_rule_digest.is_none())
            .then(|| failure.error.clone())
        }))
    }

    pub fn record_failure(&self, key: &str, head_oid: &str, error: Error) -> Result<()> {
        let mut state = self.state.lock().map_err(|_| queue_lock_error())?;
        record_failure(&mut state, key, head_oid, None, error, None);
        Ok(())
    }

    pub fn record_failure_for_revision(
        &self,
        key: &str,
        head_oid: &str,
        order_rule_digest: &str,
        error: Error,
    ) -> Result<()> {
        let mut state = self.state.lock().map_err(|_| queue_lock_error())?;
        record_failure(&mut state, key, head_oid, Some(order_rule_digest.to_owned()), error, None);
        Ok(())
    }

    pub fn record_failure_for_sync_scope(
        &self,
        key: &str,
        head_oid: &str,
        provider_account_id: &str,
        provider_repository_id: &str,
        error: Error,
    ) -> Result<()> {
        let mut state = self.state.lock().map_err(|_| queue_lock_error())?;
        record_failure(
            &mut state,
            key,
            head_oid,
            None,
            error,
            Some((provider_account_id.to_owned(), provider_repository_id.to_owned())),
        );
        Ok(())
    }

    pub fn prune_failures_for_sync_scope(
        &self,
        provider_account_id: &str,
        provider_repository_id: &str,
        current_rows: &HashSet<(String, String)>,
    ) -> Result<()> {
        let mut state = self.state.lock().map_err(|_| queue_lock_error())?;
        let sync_scope = (provider_account_id.to_owned(), provider_repository_id.to_owned());
        state.failures.retain(|key, failure| {
            failure.sync_scope.as_ref() != Some(&sync_scope) || current_rows.contains(key)
        });
        retain_failure_order(&mut state);
        Ok(())
    }

    pub fn cancel(&self, key: &str) -> Result<()> {
        let mut state = self.state.lock().map_err(|_| queue_lock_error())?;
        cancel_key(&mut state, key);
        drop(state);
        self.changed.notify_one();
        self.dispatch()
    }

    pub fn cancel_sync(&self, key: &str) -> Result<()> {
        let mut state = self.state.lock().map_err(|_| queue_lock_error())?;
        if state
            .jobs
            .get(key)
            .is_some_and(|active| matches!(active.origin, ReviewJobOrigin::Sync { .. }))
        {
            cancel_key(&mut state, key);
        }
        drop(state);
        self.changed.notify_one();
        self.dispatch()
    }

    pub fn cancel_sync_if_head_differs(&self, key: &str, head_oid: &str) -> Result<()> {
        let mut state = self.state.lock().map_err(|_| queue_lock_error())?;
        if state.jobs.get(key).is_some_and(|active| {
            matches!(active.origin, ReviewJobOrigin::Sync { .. }) && active.head_oid != head_oid
        }) {
            cancel_key(&mut state, key);
        }
        state.failures.retain(|(job_key, old_head), _| job_key != key || old_head == head_oid);
        retain_failure_order(&mut state);
        drop(state);
        self.changed.notify_one();
        self.dispatch()
    }

    pub fn cancel_if_head_differs(&self, key: &str, head_oid: &str) -> Result<()> {
        let mut state = self.state.lock().map_err(|_| queue_lock_error())?;
        if state.jobs.get(key).is_some_and(|active| active.head_oid != head_oid) {
            cancel_key(&mut state, key);
        }
        state.failures.retain(|(job_key, old_head), _| job_key != key || old_head == head_oid);
        retain_failure_order(&mut state);
        drop(state);
        self.changed.notify_one();
        self.dispatch()
    }

    pub fn cancel_account(&self, account_id: &str) -> Result<()> {
        let mut state = self.state.lock().map_err(|_| queue_lock_error())?;
        let keys = state
            .jobs
            .iter()
            .filter(|(_, active)| active.account_id == account_id)
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        for key in keys {
            cancel_key(&mut state, &key);
        }
        drop(state);
        self.changed.notify_one();
        self.dispatch()
    }

    pub async fn shutdown_and_drain(&self) -> Result<()> {
        {
            let mut state = self.state.lock().map_err(|_| queue_lock_error())?;
            state.shutdown = true;
            let pending = state.pending.drain(..).collect::<Vec<_>>();
            let backlog = state.backlog.drain(..).collect::<Vec<_>>();
            for job in pending.into_iter().chain(backlog) {
                if let Some(active) = state.jobs.remove(&job.key) {
                    active.cancel.send_replace(true);
                    active.status.send_replace(ReviewPrecomputeStatus::Cancelled);
                }
                state.progress.remove(&job.key);
            }
        }
        loop {
            let notified = self.changed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let state = self.state.lock().map_err(|_| queue_lock_error())?;
                if state.running_accounts.is_empty() {
                    return Ok(());
                }
            }
            notified.await;
        }
    }
}

async fn current_review_job_key(store: &SqlStore, key: &str) -> Result<CurrentReviewJobKey> {
    let row = store.find_pull_request(RecordId::parse(key)?).await?.ok_or_else(|| {
        Error::Validation { reason: "review precompute pull request is absent".to_owned() }
    })?;
    let repository =
        store.find_provider_repository(row.provider_repository_id).await?.ok_or_else(|| {
            Error::Validation { reason: "review precompute repository is absent".to_owned() }
        })?;
    let rules = store::get_app_settings(store)?
        .map_or_else(ReviewOrderRules::default, |settings| settings.review_order);
    let (table, _) = rules.resolve(&repository.remote_repository_id);
    Ok(CurrentReviewJobKey {
        head_oid: row.head_oid.as_str().to_owned(),
        order_rule_digest: table.digest(),
    })
}

fn queue_lock_error() -> Error {
    Error::Ipc { detail: QUEUE_LOCK_FAILED.to_owned() }
}

fn precompute_failure(key: &str, head_oid: &str, error: Error) -> Error {
    Error::ReviewPrecomputeFailed {
        pull_request_id: key.to_owned(),
        head_oid: head_oid.to_owned(),
        source: Box::new(error),
    }
}

fn record_failure(
    state: &mut QueueState,
    key: &str,
    head_oid: &str,
    order_rule_digest: Option<String>,
    error: Error,
    sync_scope: Option<(String, String)>,
) {
    let failure_key = (key.to_owned(), head_oid.to_owned());
    let sync_scope = sync_scope.or_else(|| {
        state.failures.get(&failure_key).and_then(|failure| failure.sync_scope.clone())
    });
    state.failures.insert(
        failure_key.clone(),
        ReviewPrecomputeFailure {
            error: precompute_failure(key, head_oid, error),
            order_rule_digest,
            sync_scope,
        },
    );
    state.failure_order.retain(|existing| existing != &failure_key);
    state.failure_order.push_back(failure_key);
    while state.failures.len() > REVIEW_PRECOMPUTE_FAILURE_CAPACITY {
        if let Some(oldest_key) = state.failure_order.pop_front() {
            state.failures.remove(&oldest_key);
        }
    }
}

fn cancel_key(state: &mut QueueState, key: &str) {
    if let Some(active) = state.jobs.remove(key) {
        active.cancel.send_replace(true);
        active.status.send_replace(ReviewPrecomputeStatus::Cancelled);
    }
    state.pending.retain(|job| job.key != key);
    state.backlog.retain(|job| job.key != key);
    state.progress.remove(key);
    state.failures.retain(|(job_key, _), _| job_key != key);
    retain_failure_order(state);
}

fn retain_failure_order(state: &mut QueueState) {
    let failures = &state.failures;
    state.failure_order.retain(|key| failures.contains_key(key));
}

#[derive(Clone)]
pub struct ReviewPrecomputeProgressSink {
    queue: ReviewPrecomputeQueue,
    key: String,
    sequence: u64,
}

impl ReviewPrecomputeProgressSink {
    pub fn update(&self, progress: ReviewRepositoryProgress) -> Result<()> {
        self.queue.update_progress(&self.key, self.sequence, progress)
    }
}

pub fn enqueue_missing_review_precompute<F, Fut>(
    queue: &ReviewPrecomputeQueue,
    account_id: String,
    key: String,
    head_oid: String,
    order_rule_digest: String,
    work_for: F,
) -> Result<()>
where
    F: FnOnce(ReviewPrecomputeProgressSink, ReviewPrecomputeCancellation) -> Fut,
    Fut: Future<Output = Result<()>> + Send + 'static,
{
    queue.enqueue_with_progress(account_id, key, head_oid, order_rule_digest, work_for)
}

pub async fn complete_pr_sync_with_precompute<F>(
    summary: PrSyncSummary,
    scheduling: F,
) -> Result<PrSyncSummary>
where
    F: Future<Output = Result<()>>,
{
    if matches!(summary, PrSyncSummary::Synced { .. }) {
        scheduling.await?;
    }
    Ok(summary)
}

pub async fn reconcile_review_precomputes<F, Fut>(
    store: &SqlStore,
    queue: &ReviewPrecomputeQueue,
    scope: &PullRequestSyncScope,
    repository: &ProviderRepository,
    mut work_for: F,
) -> Result<()>
where
    F: FnMut(WorkspaceReview, ReviewPrecomputeProgressSink, ReviewPrecomputeCancellation) -> Fut,
    Fut: Future<Output = Result<()>> + Send + 'static,
{
    let rules = store::get_app_settings(store)?
        .map_or_else(ReviewOrderRules::default, |settings| settings.review_order);
    let (table, _) = rules.resolve(&repository.remote_id);
    let order_rule_digest = table.digest();
    let rows = store.list_pull_requests(scope.provider_repository_id.clone()).await?;
    let current_rows = rows
        .iter()
        .map(|row| (row.id.as_str().to_owned(), row.head_oid.as_str().to_owned()))
        .collect::<HashSet<_>>();
    for row in rows {
        let key = row.id.as_str().to_owned();
        if row.state != PullRequestState::Open {
            queue.cancel_sync(&key)?;
            continue;
        }
        queue.cancel_sync_if_head_differs(&key, row.head_oid.as_str())?;
        let selector = ReviewPublicationSelector {
            provider_account_id: scope.provider_account_id.as_str().to_owned(),
            provider_repository_id: scope.provider_repository_id.as_str().to_owned(),
            pull_request_id: key.clone(),
        };
        let target = async {
            let current = store.current_review_analysis_scope(selector).await?;
            if let Some(analysis_scope) = current
                && store.get_review_analysis_manifest(analysis_scope).await?.as_ref().is_some_and(
                    |manifest| {
                        precompute_manifest_current(
                            manifest,
                            row.head_oid.as_str(),
                            &order_rule_digest,
                        )
                    },
                )
            {
                if !queue.has_job(&key, row.head_oid.as_str(), &order_rule_digest)? {
                    queue.cancel_sync(&key)?;
                }
                return Ok(None);
            }
            let number = u64::try_from(row.number).map_err(|_| Error::Validation {
                reason: "review precompute pull request number is invalid".to_owned(),
            })?;
            Ok(Some(WorkspaceReview {
                connection_id: repository.connection_id.clone(),
                remote_id: repository.remote_id.clone(),
                full_path: repository.full_path.clone(),
                number,
            }))
        }
        .await;
        let review: WorkspaceReview = match target {
            Ok(Some(target)) => target,
            Ok(None) => continue,
            Err(error) => {
                queue.record_failure_for_sync_scope(
                    &key,
                    row.head_oid.as_str(),
                    scope.provider_account_id.as_str(),
                    scope.provider_repository_id.as_str(),
                    error,
                )?;
                continue;
            }
        };
        let head_oid = row.head_oid.as_str().to_owned();
        if let Err(error) = queue.enqueue_with_progress_for_sync_scope(
            scope.provider_account_id.as_str().to_owned(),
            key.clone(),
            head_oid.clone(),
            order_rule_digest.clone(),
            (
                scope.provider_account_id.as_str().to_owned(),
                scope.provider_repository_id.as_str().to_owned(),
            ),
            |sink, cancellation| work_for(review, sink, cancellation),
        ) {
            queue.record_failure_for_sync_scope(
                &key,
                &head_oid,
                scope.provider_account_id.as_str(),
                scope.provider_repository_id.as_str(),
                error,
            )?;
        }
    }
    queue.prune_failures_for_sync_scope(
        scope.provider_account_id.as_str(),
        scope.provider_repository_id.as_str(),
        &current_rows,
    )?;
    Ok(())
}

pub fn precompute_manifest_current(
    manifest: &ReviewAnalysisManifest,
    head_oid: &str,
    order_rule_digest: &str,
) -> bool {
    manifest.complete
        && manifest.scope.head_oid == head_oid
        && manifest.order_rule_digest == order_rule_digest
}
