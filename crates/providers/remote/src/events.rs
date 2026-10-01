use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use shared_errors::{Error, RemoteCloneRefusal, Result};
use shared_types::remote_clone::{
    CloneJobUpdate, CloneProgressFrame, CloneProgressMethod, CloneProgressOrder,
};
use shared_types::remote_events::{MAX_INVALIDATION_BYTES, RepositoryInvalidation};
use shared_types::remote_protocol::{
    JsonRpcVersion, REMOTE_PROTOCOL_VERSION, RemoteCloneJobId, RemoteIncarnationId,
    RemoteSessionId, RequestId,
};
use shared_types::remote_workers::WorkerOutputFrame;
use tokio::sync::mpsc;

use crate::connection::{Cancellation, transport};

pub const CLONE_PROGRESS_QUEUE_EXHAUSTED: &str = "clone progress queue capacity exhausted";
pub const CLONE_PROGRESS_STREAM_CLOSED: &str = "clone progress stream closed";
pub(crate) const CLONE_PROGRESS_FRAME_EXCEEDS_LIMIT: &str = "clone progress frame exceeds limit";
pub const WORKER_OUTPUT_STREAM_CLOSED: &str = "worker output stream closed";
pub const WORKER_OUTPUT_QUEUE_EXHAUSTED: &str = "worker output queue capacity exhausted";
pub(crate) const WORKER_OUTPUT_FRAME_EXCEEDS_LIMIT: &str = "worker output frame exceeds limit";
pub const MAX_PENDING_WORKER_FRAMES: usize = 16;

const OPEN: u8 = 0;
const CLOSED: u8 = 1;
const RESYNC_REQUIRED: u8 = 2;
const MAX_PENDING_EVENTS: usize = 16;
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
    terminal: Arc<AtomicU8>,
    sender: mpsc::Sender<PendingInvalidation>,
    discontinuity: Cancellation,
}

pub struct InvalidationReceiver {
    terminal: Arc<AtomicU8>,
    pub(crate) receiver: mpsc::Receiver<PendingInvalidation>,
    pub(crate) discontinuity: Cancellation,
}

impl InvalidationReceiver {
    pub async fn next(&mut self) -> Result<RepositoryInvalidation> {
        let pending =
            self.receiver.recv().await.ok_or_else(|| transport("invalidation stream closed"))?;
        (pending.checkpoint)()?;
        pending.validate.await?;
        (pending.checkpoint)()?;
        Ok(pending.event)
    }
}

impl Drop for InvalidationReceiver {
    fn drop(&mut self) {
        let _previous =
            self.terminal.compare_exchange(OPEN, CLOSED, Ordering::AcqRel, Ordering::Acquire);
        self.discontinuity.request();
    }
}

pub fn invalidation_channel() -> (InvalidationSink, InvalidationReceiver) {
    let (sender, receiver) = mpsc::channel(MAX_PENDING_EVENTS);
    let discontinuity = Cancellation::default();
    let terminal = Arc::new(AtomicU8::new(OPEN));
    (
        InvalidationSink {
            terminal: Arc::clone(&terminal),
            sender,
            discontinuity: discontinuity.clone(),
        },
        InvalidationReceiver { terminal, receiver, discontinuity },
    )
}

impl InvalidationSink {
    pub fn publish(&self, event: PendingInvalidation) -> Result<()> {
        (event.checkpoint)()?;
        if self.discontinuity.requested() || self.sender.try_send(event).is_err() {
            self.discontinue();
            return Err(transport("repository invalidations require resynchronization"));
        }
        Ok(())
    }
    pub fn discontinue(&self) {
        let _previous = self.terminal.compare_exchange(
            OPEN,
            RESYNC_REQUIRED,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        self.discontinuity.request();
    }
    pub fn close(&self) {
        let _previous =
            self.terminal.compare_exchange(OPEN, CLOSED, Ordering::AcqRel, Ordering::Acquire);
        self.discontinuity.request();
    }
    pub fn closure_requested(&self) -> bool {
        self.terminal.load(Ordering::Acquire) == CLOSED
    }
}

pub struct ClientInvalidations {
    receiver: mpsc::Receiver<RepositoryInvalidation>,
    discontinuity: Cancellation,
}
impl ClientInvalidations {
    pub async fn next(&mut self) -> Result<RepositoryInvalidation> {
        tokio::select! {
            biased;
            _ = self.discontinuity.cancelled() => Err(transport("invalidation connection ended; resynchronization required")),
            event = self.receiver.recv() => event.ok_or_else(|| transport("invalidation connection ended; resynchronization required")),
        }
    }
}
pub(crate) fn client_invalidation_channel()
-> (mpsc::Sender<RepositoryInvalidation>, Cancellation, ClientInvalidations) {
    let (sender, receiver) = mpsc::channel(MAX_PENDING_EVENTS);
    let discontinuity = Cancellation::default();
    (sender, discontinuity.clone(), ClientInvalidations { receiver, discontinuity })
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
            _ = self.disconnected.cancelled() => Err(transport(CLONE_PROGRESS_STREAM_CLOSED)),
            frame = self.receiver.recv() => frame.ok_or_else(|| transport(CLONE_PROGRESS_STREAM_CLOSED)),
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
        self.receiver.recv().await.ok_or_else(|| transport(WORKER_OUTPUT_STREAM_CLOSED))
    }
}

pub(crate) fn client_worker_output_channel() -> (mpsc::Sender<WorkerOutputFrame>, ClientWorkerOutput)
{
    let (sender, receiver) = mpsc::channel(MAX_PENDING_WORKER_FRAMES);
    (sender, ClientWorkerOutput { receiver })
}
