use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::ops::ControlFlow;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use crate::recover_lock;
use providers_remote::Cancellation;
use shared_errors::{Error, RemoteConnectError};
use shared_types::remote_connect::{
    ReconnectRefusal, RemoteConnectIntent, RemoteConnectionCatalog, RemoteDisconnectReason,
    RemoteRepositoryEvent, RemoteRepositoryEventKind,
};
use tokio::runtime::Handle;
use tokio::sync::{Notify, mpsc};
use tokio::task::{JoinHandle, JoinSet};

use crate::remote_reopen::SessionFuture;
use crate::remote_repository_events::{RepositoryEventHub, RepositoryEventSubscription};

pub const RECONNECT_DELAY: Duration = Duration::from_millis(500);
pub const RECONNECT_MAX_DELAY: Duration = Duration::from_secs(60);
const RECONNECT_DOUBLINGS: u32 = 7;
pub const RECONNECT_EVENT_CAPACITY: usize = 16;
pub const MAX_PENDING_RECONNECT_EVENTS: usize = RECONNECT_EVENT_CAPACITY * 2;

pub type SessionKey = (String, String);
pub type ConnectResult<T> = std::result::Result<T, RemoteConnectError>;
pub type Intents = Arc<Mutex<HashMap<SessionKey, RemoteConnectIntent>>>;
pub type ReconnectJob = (RemoteRepositoryEvent, RemoteConnectIntent);
pub type ReconnectReceiver = mpsc::Receiver<(SessionKey, ReconnectJob)>;
type Emit<'a> = &'a dyn Fn(RemoteRepositoryEvent) -> ConnectResult<()>;

fn lock<T>(state: &Mutex<T>) -> ConnectResult<MutexGuard<'_, T>> {
    state.lock().map_err(|_| RemoteConnectError::SupervisorStopped)
}

pub fn is_transport_loss(event: &RemoteRepositoryEvent) -> bool {
    matches!(
        event.event(),
        RemoteRepositoryEventKind::Disconnected {
            reason: RemoteDisconnectReason::TransportLost,
            ..
        }
    )
}

pub fn session_key(event: &RemoteRepositoryEvent) -> SessionKey {
    (event.session_id().as_str().to_owned(), event.incarnation().as_str().to_owned())
}

pub fn catalog_key(catalog: &RemoteConnectionCatalog) -> SessionKey {
    (catalog.session_id().as_str().to_owned(), catalog.incarnation().as_str().to_owned())
}

pub fn reconnectable(error: &RemoteConnectError) -> bool {
    match error.without_diagnostics() {
        RemoteConnectError::CleanupFailed { primary, .. } => reconnectable(primary),
        RemoteConnectError::Io { .. }
        | RemoteConnectError::Timeout { .. }
        | RemoteConnectError::Exited { .. }
        | RemoteConnectError::SessionFailed { .. }
        | RemoteConnectError::HostUnreachable { .. }
        | RemoteConnectError::LauncherExited
        | RemoteConnectError::Tunnel(_)
        | RemoteConnectError::Protocol(Error::RemotePeerClosed) => true,
        _ => false,
    }
}

fn refusal(error: &RemoteConnectError) -> ReconnectRefusal {
    match error.without_diagnostics() {
        RemoteConnectError::CleanupFailed { primary, .. } => refusal(primary),
        RemoteConnectError::HostKeyChanged { .. } => ReconnectRefusal::HostKeyChanged,
        RemoteConnectError::HostKeyUnverified { .. } => ReconnectRefusal::HostKeyUnverified,
        RemoteConnectError::AuthenticationRefused { .. } => ReconnectRefusal::SignInRefused,
        _ => ReconnectRefusal::Other,
    }
}

pub fn reconnect_delay(failed: u32) -> Duration {
    match failed.checked_sub(1) {
        None => Duration::ZERO,
        Some(doublings) => RECONNECT_DELAY
            .saturating_mul(1 << doublings.min(RECONNECT_DOUBLINGS))
            .min(RECONNECT_MAX_DELAY),
    }
}

pub struct ReconnectQueue<T> {
    sender: Arc<mpsc::Sender<(SessionKey, T)>>,
    pending: Arc<Mutex<HashSet<SessionKey>>>,
    deferred: Arc<Mutex<VecDeque<(SessionKey, T)>>>,
}

pub struct WeakReconnectQueue<T> {
    sender: Weak<mpsc::Sender<(SessionKey, T)>>,
    pending: Arc<Mutex<HashSet<SessionKey>>>,
    deferred: Arc<Mutex<VecDeque<(SessionKey, T)>>>,
}

pub enum QueuePush<T> {
    Enqueued,
    Closed(T),
}

pub enum Reservation {
    Reserved,
    Duplicate,
    Full,
}

fn promote_deferred_with<T>(
    sender: &mpsc::Sender<(SessionKey, T)>,
    deferred: &Mutex<VecDeque<(SessionKey, T)>>,
) {
    let mut deferred = recover_lock(deferred);
    while let Some((key, value)) = deferred.pop_front() {
        match sender.try_send((key, value)) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full((key, value)))
            | Err(mpsc::error::TrySendError::Closed((key, value))) => {
                deferred.push_front((key, value));
                break;
            }
        }
    }
}

impl<T> ReconnectQueue<T> {
    pub fn new() -> (Self, mpsc::Receiver<(SessionKey, T)>) {
        let (sender, receiver) = mpsc::channel(RECONNECT_EVENT_CAPACITY);
        (
            Self {
                sender: Arc::new(sender),
                pending: Arc::new(Mutex::new(HashSet::new())),
                deferred: Arc::new(Mutex::new(VecDeque::new())),
            },
            receiver,
        )
    }

    pub fn downgrade(&self) -> WeakReconnectQueue<T> {
        WeakReconnectQueue {
            sender: Arc::downgrade(&self.sender),
            pending: Arc::clone(&self.pending),
            deferred: Arc::clone(&self.deferred),
        }
    }

    pub fn reserve(&self, key: &SessionKey) -> Reservation {
        let mut pending = recover_lock(&self.pending);
        if pending.contains(key) {
            return Reservation::Duplicate;
        }
        if pending.len() >= MAX_PENDING_RECONNECT_EVENTS {
            return Reservation::Full;
        }
        pending.insert(key.clone());
        Reservation::Reserved
    }

    pub fn reserve_or_emit<E>(
        &self,
        key: &SessionKey,
        event: E,
        emit: impl FnOnce(E) -> ConnectResult<()>,
    ) -> ConnectResult<Option<E>> {
        match self.reserve(key) {
            Reservation::Reserved => Ok(Some(event)),
            Reservation::Duplicate => Ok(None),
            Reservation::Full => {
                emit(event)?;
                Ok(None)
            }
        }
    }

    pub fn push_reserved(&self, key: SessionKey, value: T) -> QueuePush<T> {
        let mut pending = recover_lock(&self.pending);
        match self.sender.try_send((key.clone(), value)) {
            Ok(()) => QueuePush::Enqueued,
            Err(mpsc::error::TrySendError::Full((key, value))) => {
                recover_lock(&self.deferred).push_back((key, value));
                QueuePush::Enqueued
            }
            Err(mpsc::error::TrySendError::Closed((_, value))) => {
                pending.remove(&key);
                QueuePush::Closed(value)
            }
        }
    }

    pub fn release(&self, key: &SessionKey) {
        recover_lock(&self.pending).remove(key);
    }

    pub fn promote_deferred(&self) {
        promote_deferred_with(&self.sender, &self.deferred);
    }
}

impl<T> Clone for ReconnectQueue<T> {
    fn clone(&self) -> Self {
        Self {
            sender: Arc::clone(&self.sender),
            pending: Arc::clone(&self.pending),
            deferred: Arc::clone(&self.deferred),
        }
    }
}

impl<T> WeakReconnectQueue<T> {
    pub fn promote_deferred(&self) {
        if let Some(sender) = self.sender.upgrade() {
            promote_deferred_with(&sender, &self.deferred);
        }
    }

    pub fn release(&self, key: &SessionKey) {
        recover_lock(&self.pending).remove(key);
    }

    pub fn is_open(&self) -> bool {
        self.sender.upgrade().is_some()
    }
}

pub struct ReconnectIntake {
    queue: ReconnectQueue<ReconnectJob>,
    intents: Intents,
    stop: Cancellation,
}

impl ReconnectIntake {
    pub fn new(intents: Intents, stop: Cancellation) -> (Self, ReconnectReceiver) {
        let (queue, receiver) = ReconnectQueue::new();
        (Self { queue, intents, stop }, receiver)
    }

    pub fn weak_queue(&self) -> WeakReconnectQueue<ReconnectJob> {
        self.queue.downgrade()
    }

    pub fn route(
        &self,
        event: RemoteRepositoryEvent,
        passthrough: Emit<'_>,
        announce: Emit<'_>,
    ) -> ConnectResult<()> {
        if !is_transport_loss(&event) || self.stop.requested() {
            return passthrough(event);
        }
        let key = session_key(&event);
        let Some(event) = self.queue.reserve_or_emit(&key, event, |event| {
            let _ = lock(&self.intents)?.remove(&key);
            passthrough(event)
        })?
        else {
            return Ok(());
        };
        let intent = match lock(&self.intents) {
            Ok(mut intents) => intents.remove(&key),
            Err(error) => {
                self.queue.release(&key);
                return Err(error);
            }
        };
        match intent {
            None => {
                self.queue.release(&key);
                passthrough(event)
            }
            Some(intent) => {
                if let Err(error) = announce(event.clone().reconnecting()) {
                    lock(&self.intents)?.insert(key.clone(), intent);
                    self.queue.release(&key);
                    return Err(error);
                }
                match self.queue.push_reserved(key.clone(), (event, intent)) {
                    QueuePush::Enqueued => Ok(()),
                    QueuePush::Closed((event, _)) => passthrough(event),
                }
            }
        }
    }
}

pub async fn drain_reconnects<F, Fut>(
    mut receiver: ReconnectReceiver,
    queue: WeakReconnectQueue<ReconnectJob>,
    mut handle: F,
) where
    F: FnMut(RemoteRepositoryEvent, RemoteConnectIntent) -> Fut,
    Fut: Future<Output = ControlFlow<()>>,
{
    while let Some((key, (event, intent))) = receiver.recv().await {
        queue.promote_deferred();
        if handle(event, intent).await.is_break() {
            break;
        }
        queue.release(&key);
    }
}

pub trait ReconnectTarget: Send + Sync + 'static {
    fn reconnect<'a>(
        &'a self,
        event: &'a RemoteRepositoryEvent,
        intent: RemoteConnectIntent,
    ) -> SessionFuture<'a, RemoteConnectionCatalog>;
}

#[derive(Default)]
struct Retry {
    now: Notify,
    abandoned: Cancellation,
}

struct LostRepository {
    key: SessionKey,
    endpoint: String,
    retry: Arc<Retry>,
}

type Lost = Arc<Mutex<Vec<LostRepository>>>;

pub struct ReconnectSupervision {
    stop: Cancellation,
    lost: Lost,
    worker: JoinHandle<()>,
    _subscription: RepositoryEventSubscription,
}

impl ReconnectSupervision {
    pub fn start(
        runtime: &Handle,
        events: RepositoryEventHub,
        intents: Intents,
        target: Arc<dyn ReconnectTarget>,
    ) -> Self {
        let stop = Cancellation::default();
        let (intake, receiver) = ReconnectIntake::new(intents, stop.clone());
        let queue = intake.weak_queue();
        let announcements = events.clone();
        let subscription = events.subscribe(Arc::new(move |event: &RemoteRepositoryEvent| {
            intake.route(event.clone(), &|_| Ok(()), &|announced| announcements.publish(&announced))
        }));
        let lost = Lost::default();
        let tracked = Arc::clone(&lost);
        let mut retries = JoinSet::new();
        let worker = runtime.spawn(drain_reconnects(receiver, queue, move |event, intent| {
            let retry = Arc::new(Retry::default());
            let key = session_key(&event);
            recover_lock(&tracked).push(LostRepository {
                key: key.clone(),
                endpoint: event.endpoint().to_owned(),
                retry: Arc::clone(&retry),
            });
            let (target, events, tracked) =
                (Arc::clone(&target), events.clone(), Arc::clone(&tracked));
            while retries.try_join_next().is_some() {}
            retries.spawn(async move {
                supervise_loss(target.as_ref(), &events, &retry, event, intent).await;
                recover_lock(&tracked).retain(|lost| lost.key != key);
            });
            std::future::ready(ControlFlow::Continue(()))
        }));
        Self { stop, lost, worker, _subscription: subscription }
    }

    pub fn retry_now(&self, session_id: &str) {
        for lost in recover_lock(&self.lost).iter().filter(|lost| lost.key.0 == session_id) {
            lost.retry.now.notify_one();
        }
    }

    pub fn abandon_unless(&self, open: impl Fn(&str) -> bool) -> Vec<String> {
        let mut abandoned = Vec::new();
        recover_lock(&self.lost).retain(|lost| {
            let keep = open(&lost.endpoint);
            if !keep {
                lost.retry.abandoned.request();
                abandoned.push(lost.key.0.clone());
            }
            keep
        });
        abandoned
    }
}

impl Drop for ReconnectSupervision {
    fn drop(&mut self) {
        self.stop.request();
        self.worker.abort();
    }
}

async fn supervise_loss(
    target: &dyn ReconnectTarget,
    events: &RepositoryEventHub,
    retry: &Retry,
    event: RemoteRepositoryEvent,
    intent: RemoteConnectIntent,
) {
    let mut delay = Some(reconnect_delay(0));
    let mut failed = 0u32;
    loop {
        let pause = async move {
            match delay {
                Some(delay) => tokio::time::sleep(delay).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            biased;
            _ = retry.abandoned.cancelled() => return,
            _ = retry.now.notified() => {}
            _ = pause => {}
        }
        let (next, announced) = match target.reconnect(&event, intent.clone()).await {
            Ok(catalog) => (None, event.clone().reconnected(catalog)),
            Err(error) if reconnectable(&error) => {
                failed = failed.saturating_add(1);
                (Some(Some(reconnect_delay(failed))), event.clone().reconnecting())
            }
            Err(error) => {
                tracing::warn!(%error, "remote reconnect refused");
                let announced = event.clone().reconnect_failed(refusal(&error), error.to_string());
                (Some(None), announced)
            }
        };
        if let Err(error) = events.publish(&announced) {
            tracing::warn!(%error, "remote reconnect event delivery failed");
        }
        match next {
            Some(next) => delay = next,
            None => return,
        }
    }
}
