use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

use shared_errors::Result;
use shared_types::remote_events::{RepositoryInvalidation, MAX_INVALIDATION_BYTES};
use tokio::sync::mpsc;

use crate::connection::{transport, Cancellation};

const OPEN: u8 = 0;
const CLOSED: u8 = 1;
const RESYNC_REQUIRED: u8 = 2;
const MAX_PENDING_EVENTS: usize = 16;
type Validation = Pin<Box<dyn Future<Output = Result<()>> + Send>>;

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
pub(crate) fn client_invalidation_channel(
) -> (mpsc::Sender<RepositoryInvalidation>, Cancellation, ClientInvalidations) {
    let (sender, receiver) = mpsc::channel(MAX_PENDING_EVENTS);
    let discontinuity = Cancellation::default();
    (sender, discontinuity.clone(), ClientInvalidations { receiver, discontinuity })
}
