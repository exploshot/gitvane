use super::{TrackerClient, ValidatedTrackerConnection, validate_issue_id};
use shared_errors::{Error, Result};
use shared_types::{TrackerIssueOutcome, TrackerUnavailableReason};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::watch;

pub const PREVIEW_CACHE_CAPACITY: usize = 500;
pub const PREVIEW_PENDING_CAPACITY: usize = 32;
pub const PREVIEW_CONNECTION_CAPACITY: usize = 64;
pub const PREVIEW_CACHE_TTL: Duration = Duration::from_secs(300);
const MAX_CONNECTION_ID_BYTES: usize = 64;
const FETCH_TIMEOUT: Duration = Duration::from_secs(20);

pub type PreviewResult = std::result::Result<TrackerIssueOutcome, Arc<Error>>;
pub type PreviewFetch<'a> = Pin<Box<dyn Future<Output = Result<TrackerIssueOutcome>> + Send + 'a>>;

pub trait PreviewFetcher: Send + Sync {
    fn connection(&self) -> &ValidatedTrackerConnection;
    fn fetch<'a>(&'a self, issue_id: &'a str) -> PreviewFetch<'a>;
}

impl PreviewFetcher for TrackerClient {
    fn connection(&self) -> &ValidatedTrackerConnection {
        &self.connection
    }
    fn fetch<'a>(&'a self, issue_id: &'a str) -> PreviewFetch<'a> {
        Box::pin(self.issue_preview(issue_id))
    }
}

pub trait PreviewClock: Send + Sync {
    fn now(&self) -> Duration;
}

struct SystemClock(Instant);
impl PreviewClock for SystemClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
}

#[derive(Clone)]
pub struct PreviewGeneration {
    connection_id: String,
    number: u64,
}

#[derive(Clone)]
pub struct PreviewCache {
    inner: Arc<Inner>,
}

struct Inner {
    clock: Arc<dyn PreviewClock>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    generations: HashMap<String, u64>,
    next_generation: u64,
    entries: HashMap<Key, Entry>,
    pending: HashMap<Key, watch::Sender<Option<PreviewResult>>>,
    sequence: u64,
    last_time: Duration,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    connection_id: String,
    base_url: String,
    issue_id: String,
    generation: u64,
}
struct Entry {
    outcome: TrackerIssueOutcome,
    expires: Duration,
    sequence: u64,
}

impl Default for PreviewCache {
    fn default() -> Self {
        Self::with_clock(Arc::new(SystemClock(Instant::now())))
    }
}

impl PreviewCache {
    pub fn with_clock(clock: Arc<dyn PreviewClock>) -> Self {
        Self { inner: Arc::new(Inner { clock, state: Mutex::new(State::default()) }) }
    }

    pub fn snapshot(&self, connection_id: &str) -> Result<PreviewGeneration> {
        validate_connection_id(connection_id)?;
        let mut state = lock(&self.inner)?;
        let number = match state.generations.get(connection_id) {
            Some(number) => *number,
            None => {
                state.next_generation = state
                    .next_generation
                    .checked_add(1)
                    .ok_or_else(|| failure("issue preview generation exhausted"))?;
                if state.generations.len() >= PREVIEW_CONNECTION_CAPACITY {
                    let oldest = state
                        .generations
                        .iter()
                        .min_by_key(|(_, number)| *number)
                        .map(|(id, _)| id.clone())
                        .ok_or_else(|| failure("issue preview connection state invalid"))?;
                    invalidate(&mut state, &oldest);
                }
                let number = state.next_generation;
                state.generations.insert(connection_id.to_owned(), number);
                number
            }
        };
        Ok(PreviewGeneration { connection_id: connection_id.to_owned(), number })
    }

    pub fn invalidate_connection(&self, connection_id: &str) -> Result<()> {
        validate_connection_id(connection_id)?;
        let mut state = lock(&self.inner)?;
        invalidate(&mut state, connection_id);
        Ok(())
    }

    pub async fn lookup(
        &self,
        client: Arc<dyn PreviewFetcher>,
        issue_id: &str,
        generation: PreviewGeneration,
    ) -> PreviewResult {
        validate_issue_id(issue_id).map_err(Arc::new)?;
        let connection = client.connection().connection();
        if generation.connection_id != connection.connection_id {
            return Err(Arc::new(failure(
                "issue preview generation belongs to another connection",
            )));
        }
        let key = Key {
            connection_id: connection.connection_id.clone(),
            base_url: connection.base_url.clone(),
            issue_id: issue_id.to_owned(),
            generation: generation.number,
        };
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|_| Arc::new(failure("issue preview runtime unavailable")))?;
        let mut receiver = {
            let mut state = lock(&self.inner).map_err(Arc::new)?;
            if !current(&state, &key) {
                return Ok(unavailable(&key, TrackerUnavailableReason::ConnectionUnavailable));
            }
            let now = checked_time(&self.inner, &mut state).map_err(Arc::new)?;
            state.entries.retain(|_, entry| entry.expires > now);
            let sequence = next_sequence(&mut state).map_err(Arc::new)?;
            if let Some(entry) = state.entries.get_mut(&key) {
                entry.sequence = sequence;
                return Ok(entry.outcome.clone());
            }
            if let Some(pending) = state.pending.get(&key) {
                pending.subscribe()
            } else {
                if state.pending.len() >= PREVIEW_PENDING_CAPACITY {
                    return Ok(unavailable(
                        &key,
                        TrackerUnavailableReason::RateLimited {
                            retry_after_seconds: super::super::issue_retry_after::MIN_RETRY_SECONDS,
                        },
                    ));
                }
                let (sender, receiver) = watch::channel(None);
                state.pending.insert(key.clone(), sender);
                let inner = Arc::clone(&self.inner);
                let job_key = key.clone();
                runtime.spawn(async move {
                    let requested = job_key.issue_id.clone();
                    let mut worker = tokio::spawn(async move { client.fetch(&requested).await });
                    let outcome = match tokio::time::timeout(FETCH_TIMEOUT, &mut worker).await {
                        Ok(Ok(result)) => result.map_err(Arc::new),
                        Ok(Err(error)) if error.is_panic() => {
                            Err(Arc::new(failure("issue preview worker panicked")))
                        }
                        Ok(Err(_)) => {
                            Err(Arc::new(failure("issue preview worker did not complete")))
                        }
                        Err(_) => {
                            worker.abort();
                            match worker.await {
                                Ok(result) => result.map_err(Arc::new),
                                Err(error) if error.is_panic() => {
                                    Err(Arc::new(failure("issue preview worker panicked")))
                                }
                                Err(error) if error.is_cancelled() => {
                                    Ok(unavailable(&job_key, TrackerUnavailableReason::Network))
                                }
                                Err(_) => {
                                    Err(Arc::new(failure("issue preview worker did not complete")))
                                }
                            }
                        }
                    };
                    complete(&inner, &job_key, outcome);
                });
                receiver
            }
        };
        loop {
            if let Some(outcome) = receiver.borrow().clone() {
                return outcome;
            }
            receiver
                .changed()
                .await
                .map_err(|_| Arc::new(failure("issue preview completion channel closed")))?;
        }
    }
}

fn complete(inner: &Inner, key: &Key, outcome: PreviewResult) {
    let mut state = match inner.state.lock() {
        Ok(state) => state,
        Err(poisoned) => {
            let mut state = poisoned.into_inner();
            if let Some(pending) = state.pending.remove(key) {
                pending.send_replace(Some(Err(Arc::new(failure(
                    "issue preview cache state unavailable",
                )))));
            }
            return;
        }
    };
    let Some(pending) = state.pending.remove(key) else { return };
    let outcome = if !current(&state, key) {
        Ok(unavailable(key, TrackerUnavailableReason::ConnectionUnavailable))
    } else {
        match outcome {
            Ok(outcome) if matches_identity(&outcome, key) => {
                match cache_success(inner, &mut state, key, &outcome) {
                    Ok(()) => Ok(outcome),
                    Err(error) => Err(Arc::new(error)),
                }
            }
            Ok(_) => Err(Arc::new(failure("issue preview response identity mismatch"))),
            Err(error) => Err(error),
        }
    };
    pending.send_replace(Some(outcome));
}

fn cache_success(
    inner: &Inner,
    state: &mut State,
    key: &Key,
    outcome: &TrackerIssueOutcome,
) -> Result<()> {
    if !matches!(outcome, TrackerIssueOutcome::Found { .. }) {
        return Ok(());
    }
    let now = checked_time(inner, state)?;
    let expires = now
        .checked_add(PREVIEW_CACHE_TTL)
        .ok_or_else(|| failure("issue preview cache clock overflow"))?;
    state.entries.retain(|_, entry| entry.expires > now);
    if state.entries.len() >= PREVIEW_CACHE_CAPACITY {
        let oldest = state
            .entries
            .iter()
            .min_by_key(|(_, entry)| entry.sequence)
            .map(|(key, _)| key.clone())
            .ok_or_else(|| failure("issue preview cache state invalid"))?;
        state.entries.remove(&oldest);
    }
    let sequence = next_sequence(state)?;
    state.entries.insert(key.clone(), Entry { outcome: outcome.clone(), expires, sequence });
    Ok(())
}

fn invalidate(state: &mut State, connection_id: &str) {
    state.generations.remove(connection_id);
    state.entries.retain(|key, _| key.connection_id != connection_id);
    for (key, pending) in &state.pending {
        if key.connection_id == connection_id {
            pending.send_replace(Some(Ok(unavailable(
                key,
                TrackerUnavailableReason::ConnectionUnavailable,
            ))));
        }
    }
}

fn current(state: &State, key: &Key) -> bool {
    state.generations.get(&key.connection_id) == Some(&key.generation)
}
fn checked_time(inner: &Inner, state: &mut State) -> Result<Duration> {
    let now = inner.clock.now();
    if now < state.last_time {
        return Err(failure("issue preview cache clock moved backwards"));
    }
    state.last_time = now;
    Ok(now)
}
fn next_sequence(state: &mut State) -> Result<u64> {
    state.sequence =
        state.sequence.checked_add(1).ok_or_else(|| failure("issue preview sequence exhausted"))?;
    Ok(state.sequence)
}
fn matches_identity(outcome: &TrackerIssueOutcome, key: &Key) -> bool {
    let (connection_id, issue_id) = match outcome {
        TrackerIssueOutcome::Found { issue } => (&issue.connection_id, &issue.issue_id),
        TrackerIssueOutcome::NotFound { connection_id, issue_id }
        | TrackerIssueOutcome::SignInRequired { connection_id, issue_id }
        | TrackerIssueOutcome::Unavailable { connection_id, issue_id, .. } => {
            (connection_id, issue_id)
        }
    };
    connection_id == &key.connection_id && issue_id == &key.issue_id
}
fn unavailable(key: &Key, reason: TrackerUnavailableReason) -> TrackerIssueOutcome {
    TrackerIssueOutcome::Unavailable {
        connection_id: key.connection_id.clone(),
        issue_id: key.issue_id.clone(),
        reason,
    }
}
fn lock(inner: &Inner) -> Result<MutexGuard<'_, State>> {
    inner.state.lock().map_err(|_| failure("issue preview cache state unavailable"))
}
fn failure(detail: &str) -> Error {
    Error::Ipc { detail: detail.to_owned() }
}
fn validate_connection_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.len() > MAX_CONNECTION_ID_BYTES
        || !id.bytes().next().is_some_and(|byte| byte.is_ascii_alphanumeric())
        || !id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(Error::Validation { reason: "invalid issue preview connection ID".to_owned() });
    }
    Ok(())
}
