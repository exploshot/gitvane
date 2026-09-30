use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use shared_errors::{Error, Result};
use shared_types::{ReviewRepositoryPhase, ReviewRepositoryProgress};
use store::{PullRequestState, PullRequestSyncScope, ReviewPublicationSelector, SqlStore};
use tokio::sync::{mpsc, watch};

const ACCOUNT_QUEUE_CAPACITY: usize = 128;
const QUEUE_LOCK_FAILED: &str = "review precompute queue lock poisoned";
const QUEUE_FULL: &str = "review precompute queue is full";

type ReviewJobFuture = Pin<Box<dyn Future<Output = Result<()>> + Send>>;

struct ReviewJob {
    key: String,
    head_oid: String,
    cancelled: watch::Receiver<bool>,
    work: ReviewJobFuture,
}

struct ActiveJob {
    head_oid: String,
    cancel: watch::Sender<bool>,
}

#[derive(Default)]
struct QueueState {
    accounts: HashMap<String, mpsc::Sender<ReviewJob>>,
    jobs: HashMap<String, ActiveJob>,
    progress: HashMap<String, ReviewRepositoryProgress>,
}

#[derive(Clone, Default)]
pub struct ReviewPrecomputeQueue {
    state: Arc<Mutex<QueueState>>,
}

impl ReviewPrecomputeQueue {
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
        let mut state =
            self.state.lock().map_err(|_| Error::Ipc { detail: QUEUE_LOCK_FAILED.to_owned() })?;
        if let Some(active) = state.jobs.get(&key) {
            if active.head_oid == head_oid {
                return Ok(());
            }
        }
        let sender = match state.accounts.get(&account_id) {
            Some(sender) => sender.clone(),
            None => {
                let (sender, receiver) = mpsc::channel(ACCOUNT_QUEUE_CAPACITY);
                tokio::spawn(run_account(Arc::clone(&self.state), receiver));
                state.accounts.insert(account_id, sender.clone());
                sender
            }
        };
        let (cancel, cancelled) = watch::channel(false);
        sender
            .try_send(ReviewJob {
                key: key.clone(),
                head_oid: head_oid.clone(),
                cancelled,
                work: Box::pin(work),
            })
            .map_err(|_| Error::Ipc { detail: QUEUE_FULL.to_owned() })?;
        if let Some(active) = state.jobs.get(&key) {
            active.cancel.send_replace(true);
        }
        let job_key = key.clone();
        state.jobs.insert(key, ActiveJob { head_oid, cancel });
        state.progress.insert(
            job_key,
            ReviewRepositoryProgress {
                phase: ReviewRepositoryPhase::Resolving,
                files_done: None,
                files_total: None,
                stacks_done: None,
                stacks_total: None,
                stacks_persisted: None,
            },
        );
        Ok(())
    }

    pub fn update_progress(
        &self,
        key: &str,
        head_oid: &str,
        progress: ReviewRepositoryProgress,
    ) -> Result<()> {
        let mut state =
            self.state.lock().map_err(|_| Error::Ipc { detail: QUEUE_LOCK_FAILED.to_owned() })?;
        if state.jobs.get(key).is_some_and(|active| active.head_oid == head_oid) {
            state.progress.insert(key.to_owned(), progress);
        }
        Ok(())
    }

    pub fn progress(&self, key: &str, head_oid: &str) -> Result<Option<ReviewRepositoryProgress>> {
        let state =
            self.state.lock().map_err(|_| Error::Ipc { detail: QUEUE_LOCK_FAILED.to_owned() })?;
        if !state.jobs.get(key).is_some_and(|active| active.head_oid == head_oid) {
            return Ok(None);
        }
        Ok(state.progress.get(key).copied())
    }

    pub fn cancel(&self, key: &str) -> Result<()> {
        let mut state =
            self.state.lock().map_err(|_| Error::Ipc { detail: QUEUE_LOCK_FAILED.to_owned() })?;
        if let Some(active) = state.jobs.remove(key) {
            active.cancel.send_replace(true);
        }
        state.progress.remove(key);
        Ok(())
    }

    pub fn cancel_if_head_differs(&self, key: &str, head_oid: &str) -> Result<()> {
        let mut state =
            self.state.lock().map_err(|_| Error::Ipc { detail: QUEUE_LOCK_FAILED.to_owned() })?;
        let should_cancel = state.jobs.get(key).is_some_and(|active| active.head_oid != head_oid);
        if should_cancel {
            if let Some(active) = state.jobs.remove(key) {
                active.cancel.send_replace(true);
            }
            state.progress.remove(key);
        }
        Ok(())
    }
}

async fn run_account(state: Arc<Mutex<QueueState>>, mut receiver: mpsc::Receiver<ReviewJob>) {
    while let Some(mut job) = receiver.recv().await {
        if !*job.cancelled.borrow() {
            let result = tokio::select! {
                result = &mut job.work => Some(result),
                changed = job.cancelled.changed() => {
                    match changed {
                        Ok(()) => None,
                        Err(error) => Some(Err(Error::Ipc { detail: error.to_string() })),
                    }
                }
            };
            if let Some(Err(error)) = result {
                eprintln!("review precompute failed: {error}");
            }
        }
        match state.lock() {
            Ok(mut state) => {
                if state.jobs.get(&job.key).is_some_and(|active| active.head_oid == job.head_oid) {
                    state.jobs.remove(&job.key);
                    state.progress.remove(&job.key);
                }
            }
            Err(error) => eprintln!("{QUEUE_LOCK_FAILED}: {error}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewPrecomputeTarget {
    pub pull_request_id: String,
    pub number: u64,
    pub head_oid: String,
}

pub async fn reconcile_review_precomputes<F, Fut>(
    store: &SqlStore,
    queue: &ReviewPrecomputeQueue,
    scope: &PullRequestSyncScope,
    mut work_for: F,
) -> Result<()>
where
    F: FnMut(ReviewPrecomputeTarget) -> Fut,
    Fut: Future<Output = Result<()>> + Send + 'static,
{
    let rows = store.list_pull_requests(scope.provider_repository_id.clone()).await?;
    for row in rows {
        let key = row.id.as_str().to_owned();
        if row.state != PullRequestState::Open {
            queue.cancel(&key)?;
            continue;
        }
        queue.cancel_if_head_differs(&key, row.head_oid.as_str())?;
        let selector = ReviewPublicationSelector {
            provider_account_id: scope.provider_account_id.as_str().to_owned(),
            provider_repository_id: scope.provider_repository_id.as_str().to_owned(),
            pull_request_id: key.clone(),
        };
        let current = store.current_review_analysis_scope(selector).await?;
        if let Some(analysis_scope) = current {
            if analysis_scope.head_oid == row.head_oid.as_str()
                && store.get_review_analysis_manifest(analysis_scope).await?.is_some()
            {
                continue;
            }
        }
        let number = u64::try_from(row.number).map_err(|_| Error::Validation {
            reason: "review precompute pull request number is invalid".to_owned(),
        })?;
        let target = ReviewPrecomputeTarget {
            pull_request_id: key.clone(),
            number,
            head_oid: row.head_oid.as_str().to_owned(),
        };
        queue.enqueue(
            scope.provider_account_id.as_str().to_owned(),
            key,
            target.head_oid.clone(),
            work_for(target),
        )?;
    }
    Ok(())
}
