use super::{TrackerClient, ValidatedTrackerConnection, validate_issue_id};
use shared_errors::{Error, Result};
use shared_types::{TrackerIssueOutcome, TrackerIssuePreview, TrackerUnavailableReason};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::watch;

pub const PREVIEW_CACHE_CAPACITY: usize = 500;
pub const PREVIEW_PENDING_CAPACITY: usize = 32;
pub const PREVIEW_CONNECTION_CAPACITY: usize = 64;
pub const PREVIEW_CACHE_TTL: Duration = Duration::from_secs(300);
pub const PREVIEW_BATCH_CAPACITY: usize = 16;
const MAX_CONNECTION_ID_BYTES: usize = 64;
const FETCH_TIMEOUT: Duration = Duration::from_secs(20);

pub type PreviewResult = std::result::Result<TrackerIssueOutcome, Arc<Error>>;
pub type PreviewFetch<'a> = Pin<Box<dyn Future<Output = Result<TrackerIssueOutcome>> + Send + 'a>>;
pub type PreviewBatchFetch<'a> =
    Pin<Box<dyn Future<Output = Result<Vec<TrackerIssuePreview>>> + Send + 'a>>;

pub trait PreviewFetcher: Send + Sync {
    fn connection(&self) -> &ValidatedTrackerConnection;
    fn fetch<'a>(&'a self, issue_id: &'a str) -> PreviewFetch<'a>;
    fn fetch_batch<'a>(&'a self, issue_ids: &'a [String]) -> PreviewBatchFetch<'a>;
}

impl PreviewFetcher for TrackerClient {
    fn connection(&self) -> &ValidatedTrackerConnection {
        &self.connection
    }
    fn fetch<'a>(&'a self, issue_id: &'a str) -> PreviewFetch<'a> {
        Box::pin(self.issue_preview(issue_id))
    }
    fn fetch_batch<'a>(&'a self, issue_ids: &'a [String]) -> PreviewBatchFetch<'a> {
        Box::pin(self.issue_previews(issue_ids))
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

impl PreviewGeneration {
    pub fn number(&self) -> u64 {
        self.number
    }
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
    pending: HashMap<Key, Pending>,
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
    detail_loaded: bool,
    expires: Duration,
    sequence: u64,
}

struct Pending {
    id: u64,
    detail_loaded: bool,
    sender: watch::Sender<Option<PreviewResult>>,
    worker: Option<tokio::task::AbortHandle>,
    waiters: usize,
    background: bool,
    keep_alive: bool,
    refresh_requests: HashSet<String>,
}

struct LookupReservation {
    inner: Arc<Inner>,
    key: Key,
    id: u64,
    counted_waiter: bool,
    request_id: Option<String>,
}

impl Drop for LookupReservation {
    fn drop(&mut self) {
        let mut state = match self.inner.state.lock() {
            Ok(state) => state,
            Err(poisoned) => poisoned.into_inner(),
        };
        let Some(pending) = state.pending.get_mut(&self.key) else { return };
        if pending.id != self.id {
            return;
        }
        if self.counted_waiter && pending.waiters > 0 {
            pending.waiters -= 1;
        }
        if let Some(request_id) = &self.request_id {
            pending.refresh_requests.remove(request_id);
        }
        if pending.waiters == 0
            && !pending.keep_alive
            && pending.refresh_requests.is_empty()
            && let Some(pending) = state.pending.remove(&self.key)
        {
            if let Some(worker) = pending.worker {
                worker.abort();
            }
            pending
                .sender
                .send_replace(Some(Err(Arc::new(failure("issue preview lookup was cancelled")))));
        }
    }
}

struct WarmReservation {
    inner: Arc<Inner>,
    keys: Vec<(Key, u64)>,
}

struct WarmBatch {
    count: usize,
    outcomes: HashMap<String, TrackerIssueOutcome>,
    pending: Vec<(String, watch::Receiver<Option<PreviewResult>>)>,
    _reservations: Vec<LookupReservation>,
}

impl Drop for WarmReservation {
    fn drop(&mut self) {
        for (key, id) in &self.keys {
            complete(
                &self.inner,
                key,
                *id,
                Err(Arc::new(failure("issue preview batch was cancelled"))),
            );
        }
    }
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

    pub fn lookup_fresh(
        &self,
        connection: &ValidatedTrackerConnection,
        issue_id: &str,
        generation: &PreviewGeneration,
    ) -> Result<Option<TrackerIssueOutcome>> {
        self.lookup_fresh_internal(connection, issue_id, generation, false)
    }

    pub fn lookup_detail_fresh(
        &self,
        connection: &ValidatedTrackerConnection,
        issue_id: &str,
        generation: &PreviewGeneration,
    ) -> Result<Option<TrackerIssueOutcome>> {
        self.lookup_fresh_internal(connection, issue_id, generation, true)
    }

    fn lookup_fresh_internal(
        &self,
        connection: &ValidatedTrackerConnection,
        issue_id: &str,
        generation: &PreviewGeneration,
        detail_required: bool,
    ) -> Result<Option<TrackerIssueOutcome>> {
        validate_issue_id(issue_id)?;
        let connection = connection.connection();
        if generation.connection_id != connection.connection_id {
            return Err(failure("issue preview generation belongs to another connection"));
        }
        let key = Key {
            connection_id: connection.connection_id.clone(),
            base_url: connection.base_url.clone(),
            issue_id: issue_id.to_owned(),
            generation: generation.number,
        };
        let mut state = lock(&self.inner)?;
        if !current(&state, &key) {
            return Ok(None);
        }
        let now = checked_time(&self.inner, &mut state)?;
        let sequence = next_sequence(&mut state)?;
        match state.entries.get_mut(&key) {
            Some(entry) if entry.expires > now && (!detail_required || entry.detail_loaded) => {
                entry.sequence = sequence;
                Ok(Some(entry.outcome.clone()))
            }
            _ => Ok(None),
        }
    }

    pub async fn warm(
        &self,
        client: Arc<dyn PreviewFetcher>,
        issue_ids: &[String],
        generation: PreviewGeneration,
    ) -> Result<usize> {
        self.warm_batch(client, issue_ids, generation).await.map(|batch| batch.count)
    }

    pub async fn warm_outcomes(
        &self,
        client: Arc<dyn PreviewFetcher>,
        issue_ids: &[String],
        generation: PreviewGeneration,
    ) -> Result<Vec<TrackerIssueOutcome>> {
        let connection = client.connection().connection().clone();
        let mut batch = self.warm_batch(client, issue_ids, generation.clone()).await?;
        for (issue_id, mut receiver) in batch.pending {
            let outcome = loop {
                if let Some(result) = receiver.borrow().clone() {
                    break result
                        .map_err(|_| failure("issue preview batch pending lookup failed"))?;
                }
                receiver
                    .changed()
                    .await
                    .map_err(|_| failure("issue preview batch completion channel closed"))?;
            };
            batch.outcomes.insert(issue_id, outcome);
        }
        let state = lock(&self.inner)?;
        if state.generations.get(&generation.connection_id) != Some(&generation.number) {
            return Ok(issue_ids
                .iter()
                .map(|issue_id| {
                    let key = Key {
                        connection_id: connection.connection_id.clone(),
                        base_url: connection.base_url.clone(),
                        issue_id: issue_id.clone(),
                        generation: generation.number,
                    };
                    unavailable(&key, TrackerUnavailableReason::ConnectionUnavailable)
                })
                .collect());
        }
        issue_ids
            .iter()
            .map(|issue_id| {
                batch
                    .outcomes
                    .remove(issue_id)
                    .ok_or_else(|| failure("issue preview batch outcome missing"))
            })
            .collect()
    }

    async fn warm_batch(
        &self,
        client: Arc<dyn PreviewFetcher>,
        issue_ids: &[String],
        generation: PreviewGeneration,
    ) -> Result<WarmBatch> {
        if issue_ids.is_empty() || issue_ids.len() > PREVIEW_BATCH_CAPACITY {
            return Err(failure("invalid issue preview batch size"));
        }
        let connection = client.connection().connection();
        if connection.connection_id != generation.connection_id {
            return Err(failure("issue preview batch generation belongs to another connection"));
        }
        let mut requested = std::collections::HashSet::new();
        for issue_id in issue_ids {
            validate_issue_id(issue_id)?;
            if !requested.insert(issue_id.as_str()) {
                return Err(failure("duplicate issue preview batch key"));
            }
        }
        let (missing, keys, mut outcomes, pending, reservations) = {
            let mut state = lock(&self.inner)?;
            if state.generations.get(&generation.connection_id) != Some(&generation.number) {
                let outcomes = issue_ids
                    .iter()
                    .map(|issue_id| {
                        let key = Key {
                            connection_id: connection.connection_id.clone(),
                            base_url: connection.base_url.clone(),
                            issue_id: issue_id.clone(),
                            generation: generation.number,
                        };
                        (
                            issue_id.clone(),
                            unavailable(&key, TrackerUnavailableReason::ConnectionUnavailable),
                        )
                    })
                    .collect();
                return Ok(WarmBatch {
                    count: 0,
                    outcomes,
                    pending: Vec::new(),
                    _reservations: Vec::new(),
                });
            }
            let now = checked_time(&self.inner, &mut state)?;
            let mut missing = Vec::new();
            let mut keys = Vec::new();
            let mut outcomes = HashMap::new();
            let mut receivers = Vec::new();
            let mut reservations = Vec::new();
            for issue_id in issue_ids {
                let key = Key {
                    connection_id: connection.connection_id.clone(),
                    base_url: connection.base_url.clone(),
                    issue_id: issue_id.clone(),
                    generation: generation.number,
                };
                if let Some(entry) = state.entries.get(&key).filter(|entry| entry.expires > now) {
                    outcomes.insert(issue_id.clone(), entry.outcome.clone());
                    continue;
                }
                if let Some(pending) = state.pending.get_mut(&key) {
                    pending.waiters += 1;
                    receivers.push((issue_id.clone(), pending.sender.subscribe()));
                    reservations.push(LookupReservation {
                        inner: Arc::clone(&self.inner),
                        key,
                        id: pending.id,
                        counted_waiter: true,
                        request_id: None,
                    });
                    continue;
                }
                if state.pending.values().filter(|pending| pending.background).count()
                    >= PREVIEW_PENDING_CAPACITY
                {
                    outcomes.insert(
                        issue_id.clone(),
                        unavailable(
                            &key,
                            TrackerUnavailableReason::RateLimited {
                                retry_after_seconds:
                                    super::super::issue_retry_after::MIN_RETRY_SECONDS,
                            },
                        ),
                    );
                    continue;
                }
                let id = next_sequence(&mut state)?;
                let (sender, _) = watch::channel(None);
                state.pending.insert(
                    key.clone(),
                    Pending {
                        id,
                        detail_loaded: false,
                        sender,
                        worker: None,
                        waiters: 0,
                        background: true,
                        keep_alive: true,
                        refresh_requests: HashSet::new(),
                    },
                );
                missing.push(issue_id.clone());
                keys.push((key, id));
            }
            (missing, keys, outcomes, receivers, reservations)
        };
        if missing.is_empty() {
            return Ok(WarmBatch { count: 0, outcomes, pending, _reservations: reservations });
        }
        let reservation = WarmReservation { inner: Arc::clone(&self.inner), keys };
        let requested: std::collections::HashSet<&str> =
            missing.iter().map(String::as_str).collect();
        let issues = tokio::time::timeout(FETCH_TIMEOUT, client.fetch_batch(&missing))
            .await
            .map_err(|_| failure("issue preview batch timed out"))??;
        if issues.len() > missing.len() {
            return Err(failure("issue preview batch exceeded request"));
        }
        let mut returned = std::collections::HashSet::new();
        for issue in &issues {
            if issue.connection_id != connection.connection_id
                || !requested.contains(issue.issue_id.as_str())
                || !returned.insert(issue.issue_id.as_str())
            {
                return Err(failure("issue preview batch response identity mismatch"));
            }
        }
        let count = returned.len();
        drop(returned);
        for issue in issues {
            let key = Key {
                connection_id: connection.connection_id.clone(),
                base_url: connection.base_url.clone(),
                issue_id: issue.issue_id.clone(),
                generation: generation.number,
            };
            let id = reservation
                .keys
                .iter()
                .find(|(reserved, _)| reserved == &key)
                .map(|(_, id)| *id)
                .ok_or_else(|| failure("issue preview batch reservation missing"))?;
            let outcome = TrackerIssueOutcome::Found { issue: Box::new(issue) };
            outcomes.insert(key.issue_id.clone(), outcome.clone());
            complete(&self.inner, &key, id, Ok(outcome));
        }
        for (key, id) in &reservation.keys {
            if !outcomes.contains_key(&key.issue_id) {
                let outcome = TrackerIssueOutcome::NotFound {
                    connection_id: key.connection_id.clone(),
                    issue_id: key.issue_id.clone(),
                };
                outcomes.insert(key.issue_id.clone(), outcome.clone());
                complete(&self.inner, key, *id, Ok(outcome));
            }
        }
        drop(reservation);
        let state = lock(&self.inner)?;
        if state.generations.get(&generation.connection_id) != Some(&generation.number) {
            let outcomes = issue_ids
                .iter()
                .map(|issue_id| {
                    let key = Key {
                        connection_id: connection.connection_id.clone(),
                        base_url: connection.base_url.clone(),
                        issue_id: issue_id.clone(),
                        generation: generation.number,
                    };
                    (
                        issue_id.clone(),
                        unavailable(&key, TrackerUnavailableReason::ConnectionUnavailable),
                    )
                })
                .collect();
            return Ok(WarmBatch {
                count: 0,
                outcomes,
                pending: Vec::new(),
                _reservations: reservations,
            });
        }
        Ok(WarmBatch { count, outcomes, pending, _reservations: reservations })
    }

    pub async fn lookup(
        &self,
        client: Arc<dyn PreviewFetcher>,
        issue_id: &str,
        generation: PreviewGeneration,
    ) -> PreviewResult {
        self.lookup_with_request(client, issue_id, generation, None).await
    }

    pub async fn lookup_with_request(
        &self,
        client: Arc<dyn PreviewFetcher>,
        issue_id: &str,
        generation: PreviewGeneration,
        request_id: Option<&str>,
    ) -> PreviewResult {
        self.lookup_internal(client, issue_id, generation, request_id, true, false).await
    }

    pub async fn lookup_detail(
        &self,
        client: Arc<dyn PreviewFetcher>,
        issue_id: &str,
        generation: PreviewGeneration,
    ) -> PreviewResult {
        self.lookup_internal(client, issue_id, generation, None, false, true).await
    }

    pub async fn lookup_revalidated_with_request(
        &self,
        client: Arc<dyn PreviewFetcher>,
        issue_id: &str,
        generation: PreviewGeneration,
        request_id: Option<&str>,
    ) -> PreviewResult {
        self.lookup_internal(client, issue_id, generation, request_id, false, false).await
    }

    async fn lookup_internal(
        &self,
        client: Arc<dyn PreviewFetcher>,
        issue_id: &str,
        generation: PreviewGeneration,
        request_id: Option<&str>,
        serve_stale: bool,
        detail_required: bool,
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
        loop {
            let (mut receiver, stale, id, counted_waiter, detail_loaded) = {
                let mut state = lock(&self.inner).map_err(Arc::new)?;
                if !current(&state, &key) {
                    return Ok(unavailable(&key, TrackerUnavailableReason::ConnectionUnavailable));
                }
                let now = checked_time(&self.inner, &mut state).map_err(Arc::new)?;
                let sequence = next_sequence(&mut state).map_err(Arc::new)?;
                let stale = if let Some(entry) = state
                    .entries
                    .get_mut(&key)
                    .filter(|entry| !detail_required || entry.detail_loaded)
                {
                    entry.sequence = sequence;
                    if entry.expires > now {
                        return Ok(entry.outcome.clone());
                    }
                    Some(entry.outcome.clone())
                } else {
                    None
                };
                let counted_waiter = stale.is_none() || (!serve_stale && request_id.is_none());
                let (receiver, id, detail_loaded) = if let Some(pending) =
                    state.pending.get_mut(&key)
                {
                    if counted_waiter {
                        pending.waiters += 1;
                    } else if let Some(request_id) = request_id {
                        pending.refresh_requests.insert(request_id.to_owned());
                    } else {
                        pending.keep_alive = true;
                    }
                    (pending.sender.subscribe(), pending.id, pending.detail_loaded)
                } else {
                    let background = stale.is_some();
                    if state
                        .pending
                        .values()
                        .filter(|pending| pending.background == background)
                        .count()
                        >= PREVIEW_PENDING_CAPACITY
                    {
                        return match stale {
                            Some(outcome) if serve_stale => Ok(outcome),
                            _ => Ok(unavailable(
                                &key,
                                TrackerUnavailableReason::RateLimited {
                                    retry_after_seconds:
                                        super::super::issue_retry_after::MIN_RETRY_SECONDS,
                                },
                            )),
                        };
                    }
                    let id = next_sequence(&mut state).map_err(Arc::new)?;
                    let (sender, receiver) = watch::channel(None);
                    let requested = key.issue_id.clone();
                    let client = Arc::clone(&client);
                    let mut worker = runtime.spawn(async move { client.fetch(&requested).await });
                    let abort = worker.abort_handle();
                    let mut refresh_requests = HashSet::new();
                    if stale.is_some()
                        && let Some(request_id) = request_id
                    {
                        refresh_requests.insert(request_id.to_owned());
                    }
                    state.pending.insert(
                        key.clone(),
                        Pending {
                            id,
                            detail_loaded: true,
                            sender,
                            worker: Some(abort),
                            waiters: usize::from(counted_waiter),
                            background,
                            keep_alive: stale.is_some() && request_id.is_none() && serve_stale,
                            refresh_requests,
                        },
                    );
                    let inner = Arc::clone(&self.inner);
                    let job_key = key.clone();
                    runtime.spawn(async move {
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
                                    Err(_) => Err(Arc::new(failure(
                                        "issue preview worker did not complete",
                                    ))),
                                }
                            }
                        };
                        complete(&inner, &job_key, id, outcome);
                    });
                    (receiver, id, true)
                };
                (receiver, stale, id, counted_waiter, detail_loaded)
            };
            if let Some(outcome) = stale.filter(|_| serve_stale) {
                return Ok(outcome);
            }
            let _reservation = LookupReservation {
                inner: Arc::clone(&self.inner),
                key: key.clone(),
                id,
                counted_waiter,
                request_id: request_id.map(str::to_owned),
            };
            loop {
                let current = receiver.borrow().clone();
                if let Some(outcome) = current {
                    if !detail_required
                        || detail_loaded
                        || !matches!(&outcome, Ok(TrackerIssueOutcome::Found { .. }))
                    {
                        return outcome;
                    }
                    break;
                }
                receiver
                    .changed()
                    .await
                    .map_err(|_| Arc::new(failure("issue preview completion channel closed")))?;
            }
        }
    }

    pub fn cancel_refresh_request(&self, request_id: &str) -> Result<()> {
        let mut state = lock(&self.inner)?;
        let keys: Vec<Key> = state
            .pending
            .iter_mut()
            .filter_map(|(key, pending)| {
                if !pending.refresh_requests.remove(request_id)
                    || pending.keep_alive
                    || pending.waiters > 0
                    || !pending.refresh_requests.is_empty()
                {
                    return None;
                }
                Some(key.clone())
            })
            .collect();
        for key in keys {
            if let Some(pending) = state.pending.remove(&key) {
                if let Some(worker) = pending.worker {
                    worker.abort();
                }
                pending.sender.send_replace(Some(Err(Arc::new(failure(
                    "issue preview refresh was cancelled",
                )))));
            }
        }
        Ok(())
    }
}

fn complete(inner: &Inner, key: &Key, id: u64, outcome: PreviewResult) {
    let mut state = match inner.state.lock() {
        Ok(state) => state,
        Err(poisoned) => {
            let mut state = poisoned.into_inner();
            if state.pending.get(key).is_some_and(|pending| pending.id == id)
                && let Some(pending) = state.pending.remove(key)
            {
                pending.sender.send_replace(Some(Err(Arc::new(failure(
                    "issue preview cache state unavailable",
                )))));
            }
            return;
        }
    };
    if state.pending.get(key).is_none_or(|pending| pending.id != id) {
        return;
    }
    let Some(pending) = state.pending.remove(key) else { return };
    let outcome = if !current(&state, key) {
        Ok(unavailable(key, TrackerUnavailableReason::ConnectionUnavailable))
    } else {
        match outcome {
            Ok(outcome) if matches_identity(&outcome, key) => {
                match cache_success(inner, &mut state, key, &outcome, pending.detail_loaded) {
                    Ok(()) => Ok(outcome),
                    Err(error) => Err(Arc::new(error)),
                }
            }
            Ok(_) => Err(Arc::new(failure("issue preview response identity mismatch"))),
            Err(error) => Err(error),
        }
    };
    pending.sender.send_replace(Some(outcome));
}

fn cache_success(
    inner: &Inner,
    state: &mut State,
    key: &Key,
    outcome: &TrackerIssueOutcome,
    detail_loaded: bool,
) -> Result<()> {
    if !matches!(outcome, TrackerIssueOutcome::Found { .. }) {
        if matches!(
            outcome,
            TrackerIssueOutcome::NotFound { .. } | TrackerIssueOutcome::SignInRequired { .. }
        ) {
            state.entries.remove(key);
        }
        return Ok(());
    }
    let now = checked_time(inner, state)?;
    let expires = now
        .checked_add(PREVIEW_CACHE_TTL)
        .ok_or_else(|| failure("issue preview cache clock overflow"))?;
    if state.entries.len() >= PREVIEW_CACHE_CAPACITY && !state.entries.contains_key(key) {
        let oldest = state
            .entries
            .iter()
            .min_by_key(|(_, entry)| entry.sequence)
            .map(|(key, _)| key.clone())
            .ok_or_else(|| failure("issue preview cache state invalid"))?;
        state.entries.remove(&oldest);
    }
    let sequence = next_sequence(state)?;
    state
        .entries
        .insert(key.clone(), Entry { outcome: outcome.clone(), detail_loaded, expires, sequence });
    Ok(())
}

fn invalidate(state: &mut State, connection_id: &str) {
    state.generations.remove(connection_id);
    state.entries.retain(|key, _| key.connection_id != connection_id);
    let keys: Vec<Key> =
        state.pending.keys().filter(|key| key.connection_id == connection_id).cloned().collect();
    for key in keys {
        if let Some(pending) = state.pending.remove(&key) {
            if let Some(worker) = pending.worker {
                worker.abort();
            }
            pending.sender.send_replace(Some(Ok(unavailable(
                &key,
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
