use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use shared_errors::{Error, RemoteCloneRefusal, Result};
use shared_types::remote_catalog::GrantedRepository;
use shared_types::remote_clone::{
    CloneJobUpdate, CloneProgressFrame, CloneProgressMethod, CloneProgressOrder,
};
use shared_types::remote_events::{
    InvalidationKind, InvalidationMethod, MAX_INVALIDATION_BYTES, RepositoryInvalidation,
};
use shared_types::remote_protocol::{
    JsonRpcVersion, REMOTE_PROTOCOL_VERSION, RemoteCloneJobId, RemoteGrantId, RemoteIncarnationId,
    RemoteSessionId, RequestId, ServerWelcome,
};
use shared_types::remote_workers::WorkerOutputFrame;
use tokio::sync::Notify;
use tokio::sync::mpsc;

use crate::connection::{Cancellation, transport};

pub const CLONE_PROGRESS_QUEUE_EXHAUSTED: &str = "clone progress queue capacity exhausted";
pub const CLONE_PROGRESS_STREAM_CLOSED: &str = "clone progress stream closed";
pub(crate) const CLONE_PROGRESS_FRAME_EXCEEDS_LIMIT: &str = "clone progress frame exceeds limit";
pub const WORKER_OUTPUT_STREAM_CLOSED: &str = "worker output stream closed";
pub const WORKER_OUTPUT_QUEUE_EXHAUSTED: &str = "worker output queue capacity exhausted";
pub(crate) const WORKER_OUTPUT_FRAME_EXCEEDS_LIMIT: &str = "worker output frame exceeds limit";
pub const MAX_PENDING_WORKER_FRAMES: usize = 16;

const MAX_PENDING_EVENTS: usize = 16;
const FIRST_INVALIDATION_COUNTER: u64 = 1;
const MAX_PENDING_CLONE_PROGRESS: usize = 16;
const FIRST_CLONE_SEQUENCE: u64 = 1;
const CLONE_PROGRESS_STATE_UNAVAILABLE: &str = "clone progress sink state is unavailable";
type Validation = Pin<Box<dyn Future<Output = Result<()>> + Send>>;

pub(crate) fn clone_refusal(reason: RemoteCloneRefusal) -> Error {
    Error::RemoteClone { reason }
}

pub struct PendingInvalidation {
    pub(crate) event: RepositoryInvalidation,
    pub(crate) validate: Validation,
    pub(crate) checkpoint: Arc<dyn Fn() -> Result<()> + Send + Sync>,
}

impl PendingInvalidation {
    pub fn new(
        event: RepositoryInvalidation,
        validate: impl Future<Output = Result<()>> + Send + 'static,
        checkpoint: impl Fn() -> Result<()> + Send + Sync + 'static,
    ) -> Result<Self> {
        event.validate()?;
        if serde_json::to_vec(&event).map_err(|_| transport("invalidation encoding failed"))?.len()
            > MAX_INVALIDATION_BYTES
        {
            return Err(transport("invalidation exceeds byte budget"));
        }
        checkpoint()?;
        Ok(Self { event, validate: Box::pin(validate), checkpoint: Arc::new(checkpoint) })
    }
}

#[derive(Clone)]
pub struct InvalidationSink {
    channel: Arc<InvalidationChannel>,
}

pub struct InvalidationReceiver {
    channel: Arc<InvalidationChannel>,
    pub(crate) discontinuity: Cancellation,
}

struct InvalidationChannel {
    state: Mutex<InvalidationState>,
    ready: Notify,
    discontinuity: Cancellation,
}

// see NGG-3772
const MAX_REVOKED_GRANTS: usize = 1024;

#[derive(Default)]
struct InvalidationState {
    queue: VecDeque<PendingInvalidation>,
    latest: BTreeMap<RemoteGrantId, RepositoryInvalidation>,
    revoked: BTreeSet<RemoteGrantId>,
    revoked_order: VecDeque<RemoteGrantId>,
    newly_revoked: Vec<RemoteGrantId>,
    resync_pending: bool,
    closed: bool,
}

impl InvalidationReceiver {
    pub(crate) fn discontinuity_pending(&self) -> Result<bool> {
        self.channel
            .state
            .lock()
            .map(|state| state.resync_pending || state.closed)
            .map_err(|_| transport("invalidation sink state unavailable"))
    }

    pub(crate) fn drain_revoked(
        &self,
        probe: Option<&RemoteGrantId>,
    ) -> Result<(Vec<RemoteGrantId>, bool)> {
        self.channel
            .state
            .lock()
            .map(|mut state| {
                let probed = probe.is_some_and(|grant_id| state.revoked.contains(grant_id));
                (std::mem::take(&mut state.newly_revoked), probed)
            })
            .map_err(|_| transport("invalidation sink state unavailable"))
    }

    pub(crate) fn grant_revoked(&self, grant_id: &RemoteGrantId) -> Result<bool> {
        self.channel
            .state
            .lock()
            .map(|state| state.revoked.contains(grant_id))
            .map_err(|_| transport("invalidation sink state unavailable"))
    }

    pub fn rearm(
        &mut self,
        welcome: &ServerWelcome,
        repositories: &[GrantedRepository],
    ) -> Result<Vec<RepositoryInvalidation>> {
        let mut state = self
            .channel
            .state
            .lock()
            .map_err(|_| transport("invalidation sink state unavailable"))?;
        if state.closed || !state.resync_pending {
            return Err(transport("invalidation stream is not recoverable"));
        }
        let mut grant_ids: Vec<RemoteGrantId> = repositories
            .iter()
            .map(|repository| repository.grant_id.clone())
            .filter(|grant_id| !state.revoked.contains(grant_id))
            .collect();
        for grant_id in state.latest.keys() {
            if !grant_ids.contains(grant_id) {
                grant_ids.push(grant_id.clone());
            }
        }
        let mut events = Vec::with_capacity(grant_ids.len());
        for grant_id in &grant_ids {
            let previous = state.latest.get(grant_id);
            let kind = match previous {
                Some(event) if event.kind == InvalidationKind::WatchStopped => {
                    InvalidationKind::WatchStopped
                }
                _ => InvalidationKind::ResyncRequired,
            };
            events.push(discontinuity_event(
                &welcome.session_id,
                &welcome.incarnation,
                grant_id,
                previous,
                kind,
            )?);
        }
        state.queue.clear();
        for event in &events {
            state.latest.insert(event.grant_id.clone(), event.clone());
        }
        state.resync_pending = false;
        self.channel.discontinuity.reset();
        self.channel.ready.notify_waiters();
        Ok(events)
    }

    pub async fn next(&mut self) -> Result<RepositoryInvalidation> {
        let pending = self.recv().await?.ok_or_else(|| transport("invalidation stream closed"))?;
        (pending.checkpoint)()?;
        pending.validate.await?;
        (pending.checkpoint)()?;
        Ok(pending.event)
    }

    pub(crate) async fn recv(&mut self) -> Result<Option<PendingInvalidation>> {
        loop {
            let notified = self.channel.ready.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut state = self
                    .channel
                    .state
                    .lock()
                    .map_err(|_| transport("invalidation sink state unavailable"))?;
                if state.closed {
                    return Ok(None);
                }
                if !state.resync_pending
                    && let Some(event) = state.queue.pop_front()
                {
                    return Ok(Some(event));
                }
            }
            notified.await;
        }
    }
}

impl Drop for InvalidationReceiver {
    fn drop(&mut self) {
        let mut state = match self.channel.state.lock() {
            Ok(state) => state,
            Err(error) => error.into_inner(),
        };
        state.closed = true;
        state.queue.clear();
        self.channel.discontinuity.request();
        self.channel.ready.notify_waiters();
    }
}

pub fn invalidation_channel() -> (InvalidationSink, InvalidationReceiver) {
    let discontinuity = Cancellation::default();
    let channel = Arc::new(InvalidationChannel {
        state: Mutex::new(InvalidationState::default()),
        ready: Notify::new(),
        discontinuity: discontinuity.clone(),
    });
    (
        InvalidationSink { channel: Arc::clone(&channel) },
        InvalidationReceiver { channel, discontinuity },
    )
}

impl InvalidationSink {
    pub fn publish(&self, event: PendingInvalidation) -> Result<()> {
        (event.checkpoint)()?;
        let mut state = self
            .channel
            .state
            .lock()
            .map_err(|_| transport("invalidation sink state unavailable"))?;
        if state.closed {
            return Err(transport("invalidation stream closed"));
        }
        let overflow = self.enqueue(&mut state, event)?;
        drop(state);
        report_sink_overflow(overflow);
        Ok(())
    }

    fn enqueue(
        &self,
        state: &mut InvalidationState,
        mut event: PendingInvalidation,
    ) -> Result<Option<RemoteGrantId>> {
        if state.revoked.contains(&event.event.grant_id) {
            return Ok(None);
        }
        event.event.sequence =
            next_invalidation_sequence(state.latest.get(&event.event.grant_id), event.event.epoch)?;
        event.event.validate()?;
        if serde_json::to_vec(&event.event)
            .map_err(|_| transport("invalidation encoding failed"))?
            .len()
            > MAX_INVALIDATION_BYTES
        {
            return Err(transport("invalidation exceeds byte budget"));
        }
        state.latest.insert(event.event.grant_id.clone(), event.event.clone());
        if state.resync_pending {
            return Ok(None);
        }
        if state.queue.len() == MAX_PENDING_EVENTS {
            let overflow = event.event.grant_id.clone();
            state.queue.clear();
            state.resync_pending = true;
            self.channel.discontinuity.request();
            self.channel.ready.notify_waiters();
            return Ok(Some(overflow));
        }
        state.queue.push_back(event);
        self.channel.ready.notify_one();
        Ok(None)
    }

    pub fn publish_discontinuity(
        &self,
        session_id: &RemoteSessionId,
        incarnation: &RemoteIncarnationId,
        grant_id: &RemoteGrantId,
        kind: InvalidationKind,
    ) -> Result<()> {
        self.publish_grant_discontinuity(session_id, incarnation, grant_id, kind, true)
    }

    #[cfg(feature = "test-support")]
    pub fn latest_kind(&self, grant_id: &RemoteGrantId) -> Result<Option<InvalidationKind>> {
        self.channel
            .state
            .lock()
            .map(|state| state.latest.get(grant_id).map(|event| event.kind.clone()))
            .map_err(|_| transport("invalidation sink state unavailable"))
    }

    pub fn publish_resync_after_restart(
        &self,
        session_id: &RemoteSessionId,
        incarnation: &RemoteIncarnationId,
        grant_id: &RemoteGrantId,
    ) -> Result<()> {
        self.publish_grant_discontinuity(
            session_id,
            incarnation,
            grant_id,
            InvalidationKind::ResyncRequired,
            false,
        )
    }

    fn publish_grant_discontinuity(
        &self,
        session_id: &RemoteSessionId,
        incarnation: &RemoteIncarnationId,
        grant_id: &RemoteGrantId,
        kind: InvalidationKind,
        keep_watch_stopped: bool,
    ) -> Result<()> {
        let mut state = self
            .channel
            .state
            .lock()
            .map_err(|_| transport("invalidation sink state unavailable"))?;
        if state.closed {
            return Ok(());
        }
        let previous = state.latest.get(grant_id).cloned();
        let kind = if keep_watch_stopped
            && previous.as_ref().is_some_and(|event| event.kind == InvalidationKind::WatchStopped)
        {
            InvalidationKind::WatchStopped
        } else {
            kind
        };
        let event =
            discontinuity_event(session_id, incarnation, grant_id, previous.as_ref(), kind)?;
        let overflow = self
            .enqueue(&mut state, PendingInvalidation::new(event, async { Ok(()) }, || Ok(()))?)?;
        drop(state);
        report_sink_overflow(overflow);
        Ok(())
    }

    pub fn forget_grant(&self, grant_id: &RemoteGrantId) -> Result<()> {
        self.channel
            .state
            .lock()
            .map(|mut state| {
                state.latest.remove(grant_id);
                if state.revoked.insert(grant_id.clone()) {
                    state.revoked_order.push_back(grant_id.clone());
                    if state.revoked_order.len() > MAX_REVOKED_GRANTS {
                        if let Some(oldest) = state.revoked_order.pop_front() {
                            state.revoked.remove(&oldest);
                        }
                    }
                }
                state.newly_revoked.push(grant_id.clone());
            })
            .map_err(|_| transport("invalidation sink state unavailable"))
    }

    pub fn discontinue(&self) -> Result<()> {
        let mut state = self
            .channel
            .state
            .lock()
            .map_err(|_| transport("invalidation sink state unavailable"))?;
        if !state.closed {
            state.resync_pending = true;
            self.channel.discontinuity.request();
            self.channel.ready.notify_waiters();
        }
        Ok(())
    }

    pub fn close(&self) -> Result<()> {
        let mut state = self
            .channel
            .state
            .lock()
            .map_err(|_| transport("invalidation sink state unavailable"))?;
        state.closed = true;
        state.queue.clear();
        self.channel.discontinuity.request();
        self.channel.ready.notify_waiters();
        Ok(())
    }

    pub fn closure_requested(&self) -> Result<bool> {
        self.channel
            .state
            .lock()
            .map(|state| state.closed)
            .map_err(|_| transport("invalidation sink state unavailable"))
    }
}

fn next_invalidation_sequence(
    previous: Option<&RepositoryInvalidation>,
    epoch: RequestId,
) -> Result<RequestId> {
    let sequence = match previous {
        Some(previous) if epoch == previous.epoch => previous
            .sequence
            .value()
            .checked_add(1)
            .ok_or_else(|| transport("invalidation sequence exhausted"))?,
        Some(previous) if epoch < previous.epoch => {
            return Err(transport("invalidation epoch regressed"));
        }
        Some(_) | None => FIRST_INVALIDATION_COUNTER,
    };
    RequestId::new(sequence)
}

fn discontinuity_event(
    session_id: &RemoteSessionId,
    incarnation: &RemoteIncarnationId,
    grant_id: &RemoteGrantId,
    previous: Option<&RepositoryInvalidation>,
    kind: InvalidationKind,
) -> Result<RepositoryInvalidation> {
    if previous
        .is_some_and(|event| &event.session_id != session_id || &event.incarnation != incarnation)
    {
        return Err(transport("invalidation belongs to another remote session"));
    }
    let (epoch, generation, timestamp) = match previous {
        Some(previous) => (previous.epoch, previous.generation, previous.timestamp),
        None => (
            RequestId::new(FIRST_INVALIDATION_COUNTER)?,
            RequestId::new(FIRST_INVALIDATION_COUNTER)?,
            RequestId::new(FIRST_INVALIDATION_COUNTER)?,
        ),
    };
    let event = RepositoryInvalidation {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        method: InvalidationMethod::RepositoryInvalidated,
        session_id: session_id.clone(),
        incarnation: incarnation.clone(),
        grant_id: grant_id.clone(),
        epoch,
        sequence: next_invalidation_sequence(previous, epoch)?,
        generation,
        kind,
        head_oid: None,
        updated_refs: Vec::new(),
        dirty_worktrees: Vec::new(),
        timestamp,
    };
    event.validate()?;
    Ok(event)
}

#[derive(Clone, Copy)]
pub enum InvalidationDiscontinuitySource {
    SinkOverflow,
    ClientQueueOverflow,
    WorkerStreamFailure,
}

impl std::fmt::Display for InvalidationDiscontinuitySource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let source = match self {
            Self::SinkOverflow => "sink-overflow",
            Self::ClientQueueOverflow => "client-queue-overflow",
            Self::WorkerStreamFailure => "worker-stream-failure",
        };
        formatter.write_str(source)
    }
}

pub struct ClientInvalidations {
    channel: Arc<ClientInvalidationChannel>,
}

struct ClientInvalidationChannel {
    state: Mutex<ClientInvalidationState>,
    ready: Notify,
}

#[derive(Default)]
struct ClientInvalidationState {
    queue: VecDeque<RepositoryInvalidation>,
    pending: BTreeMap<RemoteGrantId, RepositoryInvalidation>,
    closed: bool,
}

impl ClientInvalidationState {
    fn next_event(&mut self) -> Result<Option<RepositoryInvalidation>> {
        if let Some(grant) = self.pending.keys().next().cloned() {
            let event = self
                .pending
                .remove(&grant)
                .ok_or_else(|| transport("client invalidation state unavailable"))?;
            self.queue.retain(|queued| {
                queued.grant_id != grant
                    || queued.epoch > event.epoch
                    || (queued.epoch == event.epoch
                        && queued.sequence.value() > event.sequence.value())
            });
            return Ok(Some(event));
        }
        Ok(self.queue.pop_front())
    }
}

impl ClientInvalidations {
    pub fn take_pending(&mut self) -> Result<Vec<RepositoryInvalidation>> {
        let mut state = self
            .channel
            .state
            .lock()
            .map_err(|_| transport("client invalidation state unavailable"))?;
        if state.closed {
            return Err(Error::RemotePeerClosed);
        }
        let mut pending = Vec::new();
        while let Some(event) = state.next_event()? {
            pending.push(event);
        }
        Ok(pending)
    }

    pub async fn next(&mut self) -> Result<RepositoryInvalidation> {
        loop {
            let notified = self.channel.ready.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let mut state = self
                    .channel
                    .state
                    .lock()
                    .map_err(|_| transport("client invalidation state unavailable"))?;
                if state.closed {
                    return Err(Error::RemotePeerClosed);
                }
                if let Some(event) = state.next_event()? {
                    return Ok(event);
                }
            }
            notified.await;
        }
    }
}

impl Drop for ClientInvalidations {
    fn drop(&mut self) {
        let mut state = match self.channel.state.lock() {
            Ok(state) => state,
            Err(error) => error.into_inner(),
        };
        state.closed = true;
        state.queue.clear();
        state.pending.clear();
        self.channel.ready.notify_waiters();
    }
}

pub(crate) struct ClientInvalidationQueue {
    channel: Arc<ClientInvalidationChannel>,
}

impl ClientInvalidationQueue {
    pub fn publish(&self, mut event: RepositoryInvalidation) -> Result<()> {
        let mut state = self
            .channel
            .state
            .lock()
            .map_err(|_| transport("client invalidation state unavailable"))?;
        if state.closed {
            return Err(Error::RemotePeerClosed);
        }
        if state.pending.contains_key(&event.grant_id) || state.queue.len() == MAX_PENDING_EVENTS {
            let stopped = event.kind == InvalidationKind::WatchStopped
                || state
                    .pending
                    .get(&event.grant_id)
                    .into_iter()
                    .chain(state.queue.iter().filter(|queued| queued.grant_id == event.grant_id))
                    .any(|earlier| earlier.kind == InvalidationKind::WatchStopped);
            event.kind = if stopped {
                InvalidationKind::WatchStopped
            } else {
                InvalidationKind::ResyncRequired
            };
            event.head_oid = None;
            event.updated_refs.clear();
            event.dirty_worktrees.clear();
            let grant = event.grant_id.clone();
            let newly_pending = state.pending.insert(grant.clone(), event).is_none();
            drop(state);
            self.channel.ready.notify_one();
            if newly_pending {
                eprintln!(
                    "remote invalidation discontinuity source={} grant={}",
                    InvalidationDiscontinuitySource::ClientQueueOverflow,
                    grant.as_str()
                );
            }
            return Ok(());
        }
        state.queue.push_back(event);
        drop(state);
        self.channel.ready.notify_one();
        Ok(())
    }
}

fn report_sink_overflow(overflow: Option<RemoteGrantId>) {
    if let Some(grant) = overflow {
        eprintln!(
            "remote invalidation discontinuity source={} grant={}",
            InvalidationDiscontinuitySource::SinkOverflow,
            grant.as_str()
        );
    }
}

impl Drop for ClientInvalidationQueue {
    fn drop(&mut self) {
        let mut state = match self.channel.state.lock() {
            Ok(state) => state,
            Err(error) => error.into_inner(),
        };
        state.closed = true;
        self.channel.ready.notify_waiters();
    }
}

pub(crate) fn client_invalidation_channel()
-> (ClientInvalidationQueue, Cancellation, ClientInvalidations) {
    let discontinuity = Cancellation::default();
    let channel = Arc::new(ClientInvalidationChannel {
        state: Mutex::new(ClientInvalidationState::default()),
        ready: Notify::new(),
    });
    (
        ClientInvalidationQueue { channel: Arc::clone(&channel) },
        discontinuity.clone(),
        ClientInvalidations { channel },
    )
}

struct CloneProgressState {
    sequences: BTreeMap<RemoteCloneJobId, u64>,
    order: CloneProgressOrder,
}

#[derive(Clone)]
pub struct CloneProgressSink {
    session_id: RemoteSessionId,
    incarnation: RemoteIncarnationId,
    state: Arc<Mutex<CloneProgressState>>,
    sender: mpsc::Sender<CloneProgressFrame>,
}

pub struct CloneProgressReceiver {
    pub(crate) receiver: mpsc::Receiver<CloneProgressFrame>,
}

impl CloneProgressReceiver {
    pub async fn next(&mut self) -> Result<CloneProgressFrame> {
        self.receiver.recv().await.ok_or_else(|| transport(CLONE_PROGRESS_STREAM_CLOSED))
    }
}

pub fn clone_progress_channel(
    session_id: RemoteSessionId,
    incarnation: RemoteIncarnationId,
) -> (CloneProgressSink, CloneProgressReceiver) {
    let (sender, receiver) = mpsc::channel(MAX_PENDING_CLONE_PROGRESS);
    let state =
        CloneProgressState { sequences: BTreeMap::new(), order: CloneProgressOrder::default() };
    (
        CloneProgressSink { session_id, incarnation, state: Arc::new(Mutex::new(state)), sender },
        CloneProgressReceiver { receiver },
    )
}

impl CloneProgressSink {
    pub fn publish(&self, job_id: RemoteCloneJobId, update: CloneJobUpdate) -> Result<()> {
        let mut state =
            self.state.lock().map_err(|_| transport(CLONE_PROGRESS_STATE_UNAVAILABLE))?;
        let sequence = match state.sequences.get(&job_id) {
            Some(delivered) => delivered
                .checked_add(1)
                .ok_or_else(|| clone_refusal(RemoteCloneRefusal::StaleSequence))?,
            None => FIRST_CLONE_SEQUENCE,
        };
        let frame = CloneProgressFrame {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            method: CloneProgressMethod::CloneProgress,
            session_id: self.session_id.clone(),
            incarnation: self.incarnation.clone(),
            job_id: job_id.clone(),
            sequence: RequestId::new(sequence)?,
            update,
        };
        let permit = self.sender.try_reserve().map_err(|refused| match refused {
            mpsc::error::TrySendError::Full(()) => transport(CLONE_PROGRESS_QUEUE_EXHAUSTED),
            mpsc::error::TrySendError::Closed(()) => transport(CLONE_PROGRESS_STREAM_CLOSED),
        })?;
        state.order.accept(&frame, &self.session_id, &self.incarnation)?;
        let terminal = frame.update.is_terminal();
        permit.send(frame);
        if terminal {
            state.sequences.remove(&job_id);
        } else {
            state.sequences.insert(job_id, sequence);
        }
        Ok(())
    }
}

pub struct ClientCloneProgress {
    receiver: mpsc::Receiver<CloneProgressFrame>,
    disconnected: Cancellation,
}

impl ClientCloneProgress {
    pub async fn next(&mut self) -> Result<CloneProgressFrame> {
        tokio::select! {
            biased;
            _ = self.disconnected.cancelled() => Err(Error::RemotePeerClosed),
            frame = self.receiver.recv() => frame.ok_or(Error::RemotePeerClosed),
        }
    }
}

pub(crate) fn client_clone_progress_channel()
-> (mpsc::Sender<CloneProgressFrame>, Cancellation, ClientCloneProgress) {
    let (sender, receiver) = mpsc::channel(MAX_PENDING_CLONE_PROGRESS);
    let disconnected = Cancellation::default();
    (sender, disconnected.clone(), ClientCloneProgress { receiver, disconnected })
}

// Senders await capacity, so a slow socket backpressures into the owned
// process's own bounded, truncating output queue; see NGG-243.
#[derive(Clone)]
pub struct WorkerFrameSink {
    sender: mpsc::Sender<WorkerDelivery>,
}

pub struct WorkerFrameReceiver {
    pub(crate) receiver: mpsc::Receiver<WorkerDelivery>,
}

pub(crate) struct WorkerDelivery {
    pub(crate) frame: WorkerOutputFrame,
    receipt: Option<TerminalReceipt>,
}

impl WorkerDelivery {
    pub(crate) fn written(self) -> WorkerOutputFrame {
        if let Some(receipt) = self.receipt {
            receipt.complete(true);
        }
        self.frame
    }
    fn abandon(self) {
        if let Some(receipt) = self.receipt {
            receipt.complete(false);
        }
    }
}

type ReceiptAction = Box<dyn FnOnce(bool) + Send>;

// Runs synchronously once the terminal frame was written, before the server
// reads another request, or with `false` when it is dropped; see NGG-243.
pub struct TerminalReceipt(Option<ReceiptAction>);

impl TerminalReceipt {
    pub fn new(action: impl FnOnce(bool) + Send + 'static) -> Self {
        Self(Some(Box::new(action)))
    }
    pub fn complete(mut self, written: bool) {
        if let Some(action) = self.0.take() {
            action(written);
        }
    }
}

impl Drop for TerminalReceipt {
    fn drop(&mut self) {
        if let Some(action) = self.0.take() {
            action(false);
        }
    }
}

pub fn worker_frame_channel() -> (WorkerFrameSink, WorkerFrameReceiver) {
    let (sender, receiver) = mpsc::channel(MAX_PENDING_WORKER_FRAMES);
    (WorkerFrameSink { sender }, WorkerFrameReceiver { receiver })
}

impl WorkerFrameSink {
    pub async fn send(&self, frame: WorkerOutputFrame) -> Result<()> {
        let delivery = WorkerDelivery { frame, receipt: None };
        self.sender.send(delivery).await.map_err(|_| transport(WORKER_OUTPUT_STREAM_CLOSED))
    }

    pub async fn send_terminal(&self, frame: WorkerOutputFrame, receipt: TerminalReceipt) {
        let delivery = WorkerDelivery { frame, receipt: Some(receipt) };
        match self.sender.send(delivery).await {
            Ok(()) => {}
            Err(mpsc::error::SendError(undelivered)) => undelivered.abandon(),
        }
    }
}

impl WorkerFrameReceiver {
    pub async fn next(&mut self) -> Result<WorkerOutputFrame> {
        let delivery = self.receiver.recv().await;
        Ok(delivery.ok_or_else(|| transport(WORKER_OUTPUT_STREAM_CLOSED))?.written())
    }
}

pub struct ClientWorkerOutput {
    receiver: mpsc::Receiver<WorkerOutputFrame>,
}

impl ClientWorkerOutput {
    pub async fn next(&mut self) -> Result<WorkerOutputFrame> {
        self.receiver.recv().await.ok_or(Error::RemotePeerClosed)
    }
}

pub(crate) fn client_worker_output_channel() -> (mpsc::Sender<WorkerOutputFrame>, ClientWorkerOutput)
{
    let (sender, receiver) = mpsc::channel(MAX_PENDING_WORKER_FRAMES);
    (sender, ClientWorkerOutput { receiver })
}
