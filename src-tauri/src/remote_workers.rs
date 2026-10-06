use std::future::{Future, poll_fn};
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::Poll;

use providers_remote::{ClientCloneProgress, ClientInvalidations, ClientWorkerOutput};
use serde::Serialize;
use shared_errors::{Error, RemoteConnectError as ConnectError};
use shared_types::remote_clone::CloneProgressFrame;
use shared_types::remote_connect::RemoteConnectionCatalog;
use shared_types::remote_events::RepositoryInvalidation;
use shared_types::remote_protocol::RemoteGrantId;
use shared_types::remote_workers::{
    WorkerOutcome, WorkerOutputFrame, WorkerOutputUpdate, WorkerProfile, WorkerStream,
};
use specta::Type;

use super::{REGISTRY_CLOSED, refused, transport};

pub const MAX_UNACKNOWLEDGED_WORKER_OUTPUTS: u64 = 64;
const STREAMS: usize = 3;
const SUBSCRIBER_MISSING: &str = "remote worker output has no subscriber";
const SUBSCRIBER_STALLED: &str = "remote worker output subscriber stalled";
const SUBSCRIPTION_SUPERSEDED: &str = "remote worker output subscription superseded";
const SUBSCRIPTIONS_EXHAUSTED: &str = "remote worker output subscriptions exhausted";
const SUBSCRIPTION_UNACKNOWLEDGED: &str = "remote worker output still unacknowledged";
const ACKNOWLEDGEMENT_OUT_OF_RANGE: &str = "remote worker output acknowledgement out of range";

static NEXT_SUBSCRIPTION: AtomicU64 = AtomicU64::new(1);

pub(super) type SendOutput =
    Arc<dyn Fn(RemoteWorkerOutputEvent) -> Result<(), ConnectError> + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWorkerSubscription {
    pub id: u64,
    pub unacknowledged_limit: u64,
}

// One channel per owner window, credit-bounded by acknowledgements so the
// renderer queue stays finite; ids are process-unique. See NGG-243.
#[derive(Default)]
pub(super) struct OutputOwner {
    subscription: Option<u64>,
    send: Option<SendOutput>,
    sent: u64,
    acknowledged: u64,
    closed: bool,
}
impl OutputOwner {
    fn outstanding(&self) -> u64 {
        self.sent - self.acknowledged
    }

    pub(super) fn subscribe_channel(
        &mut self,
        send: SendOutput,
    ) -> shared_errors::Result<RemoteWorkerSubscription> {
        if self.closed {
            return Err(transport(REGISTRY_CLOSED));
        }
        if self.outstanding() > 0 {
            return Err(transport(SUBSCRIPTION_UNACKNOWLEDGED));
        }
        let id = NEXT_SUBSCRIPTION
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |id| id.checked_add(1))
            .map_err(|_exhausted| transport(SUBSCRIPTIONS_EXHAUSTED))?;
        *self = Self { subscription: Some(id), send: Some(send), ..Self::default() };
        Ok(RemoteWorkerSubscription { id, unacknowledged_limit: MAX_UNACKNOWLEDGED_WORKER_OUTPUTS })
    }

    pub(super) fn acknowledge(&mut self, id: u64, delivered: u64) -> shared_errors::Result<()> {
        if self.subscription != Some(id) {
            return Err(transport(SUBSCRIPTION_SUPERSEDED));
        }
        if delivered < self.acknowledged || delivered > self.sent {
            return Err(Error::Validation { reason: ACKNOWLEDGEMENT_OUT_OF_RANGE.to_owned() });
        }
        self.acknowledged = delivered;
        Ok(())
    }

    pub(super) fn ready(&self) -> shared_errors::Result<()> {
        if self.closed {
            return Err(transport(REGISTRY_CLOSED));
        }
        if self.send.is_none() {
            return Err(transport(SUBSCRIBER_MISSING));
        }
        if self.outstanding() >= MAX_UNACKNOWLEDGED_WORKER_OUTPUTS {
            return Err(transport(SUBSCRIBER_STALLED));
        }
        Ok(())
    }

    pub(super) fn deliver(&mut self, event: RemoteWorkerOutputEvent) -> Result<(), ConnectError> {
        let send = self.send.clone().ok_or_else(|| refused(SUBSCRIBER_MISSING))?;
        if self.outstanding() >= MAX_UNACKNOWLEDGED_WORKER_OUTPUTS {
            self.send = None;
            return Err(refused(SUBSCRIBER_STALLED));
        }
        let sent = self.sent.checked_add(1).ok_or_else(|| refused(SUBSCRIPTIONS_EXHAUSTED))?;
        if let Err(error) = send(event) {
            self.send = None;
            return Err(error);
        }
        self.sent = sent;
        Ok(())
    }

    pub(super) fn close(&mut self) {
        self.closed = true;
        self.send = None;
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWorkerOrigin {
    pub endpoint: String,
    pub session_id: String,
    pub incarnation: String,
    pub grant_id: String,
}
impl RemoteWorkerOrigin {
    pub(super) fn bound(
        catalog: &RemoteConnectionCatalog,
        endpoint: &str,
        grant: &RemoteGrantId,
    ) -> Self {
        Self {
            endpoint: endpoint.to_owned(),
            session_id: catalog.session_id().as_str().to_owned(),
            incarnation: catalog.incarnation().as_str().to_owned(),
            grant_id: grant.as_str().to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWorkerProfile {
    pub profile_id: String,
    pub label: String,
}
impl From<&WorkerProfile> for RemoteWorkerProfile {
    fn from(profile: &WorkerProfile) -> Self {
        Self {
            profile_id: profile.profile_id.as_str().to_owned(),
            label: profile.label.as_str().to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWorkerLaunch {
    pub origin: RemoteWorkerOrigin,
    pub profile_id: String,
    pub task_id: String,
    pub lease_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWorkerOutputEvent {
    pub origin: RemoteWorkerOrigin,
    pub lease_id: String,
    pub sequence: u64,
    pub update: RemoteWorkerOutputUpdate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RemoteWorkerOutputUpdate {
    Chunk {
        stream: RemoteWorkerStream,
        text: String,
    },
    Truncated {
        #[serde(rename = "droppedBytes")]
        dropped_bytes: u64,
    },
    FrameLimitExceeded {},
    Finished {
        outcome: RemoteWorkerOutcome,
    },
}
impl From<&WorkerOutputUpdate> for RemoteWorkerOutputUpdate {
    fn from(update: &WorkerOutputUpdate) -> Self {
        match update {
            WorkerOutputUpdate::Chunk { stream, text } => {
                Self::Chunk { stream: (*stream).into(), text: text.as_str().to_owned() }
            }
            WorkerOutputUpdate::Truncated { dropped_bytes } => {
                Self::Truncated { dropped_bytes: dropped_bytes.value() }
            }
            WorkerOutputUpdate::FrameLimitExceeded {} => Self::FrameLimitExceeded {},
            WorkerOutputUpdate::Finished { outcome } => {
                Self::Finished { outcome: (*outcome).into() }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum RemoteWorkerStream {
    Stdout,
    Stderr,
}
impl From<WorkerStream> for RemoteWorkerStream {
    fn from(stream: WorkerStream) -> Self {
        match stream {
            WorkerStream::Stdout => Self::Stdout,
            WorkerStream::Stderr => Self::Stderr,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RemoteWorkerOutcome {
    Exited { code: u8 },
    Signaled { signal: u8 },
    Fenced,
    LaunchFailed,
}
impl From<WorkerOutcome> for RemoteWorkerOutcome {
    fn from(outcome: WorkerOutcome) -> Self {
        match outcome {
            WorkerOutcome::Exited { code } => Self::Exited { code },
            WorkerOutcome::Signaled { signal } => Self::Signaled { signal: signal.value() },
            WorkerOutcome::Fenced {} => Self::Fenced,
            WorkerOutcome::LaunchFailed {} => Self::LaunchFailed,
        }
    }
}

pub(super) fn project(
    catalog: &RemoteConnectionCatalog,
    frame: &WorkerOutputFrame,
) -> Result<RemoteWorkerOutputEvent, ConnectError> {
    if frame.session_id() != catalog.session_id() || frame.incarnation() != catalog.incarnation() {
        return Err(ConnectError::InvalidEvent);
    }
    let repository = catalog
        .repositories()
        .iter()
        .find(|repository| repository.grant_id() == frame.grant_id())
        .ok_or(ConnectError::InvalidEvent)?;
    Ok(RemoteWorkerOutputEvent {
        origin: RemoteWorkerOrigin::bound(catalog, repository.endpoint(), frame.grant_id()),
        lease_id: frame.lease_id().as_str().to_owned(),
        sequence: frame.sequence().value(),
        update: frame.update().into(),
    })
}

pub(super) trait Source: Send {
    type Item;
    fn next(&mut self) -> impl Future<Output = shared_errors::Result<Self::Item>> + Send;
}
impl Source for ClientInvalidations {
    type Item = RepositoryInvalidation;
    fn next(&mut self) -> impl Future<Output = shared_errors::Result<Self::Item>> + Send {
        ClientInvalidations::next(self)
    }
}
impl Source for ClientCloneProgress {
    type Item = CloneProgressFrame;
    fn next(&mut self) -> impl Future<Output = shared_errors::Result<Self::Item>> + Send {
        ClientCloneProgress::next(self)
    }
}
impl Source for ClientWorkerOutput {
    type Item = WorkerOutputFrame;
    fn next(&mut self) -> impl Future<Output = shared_errors::Result<Self::Item>> + Send {
        ClientWorkerOutput::next(self)
    }
}

pub(super) enum Delivery<I, P, O> {
    Invalidation(shared_errors::Result<I>),
    Progress(shared_errors::Result<P>),
    Output(shared_errors::Result<O>),
}

// Round-robin from the stream after the last one served, so no ready
// stream waits more than one round; see NGG-243.
pub(super) struct Streams<I, P, O> {
    invalidations: I,
    progress: P,
    outputs: O,
    turn: usize,
}
impl<I: Source, P: Source, O: Source> Streams<I, P, O> {
    pub(super) fn new(invalidations: I, progress: P, outputs: O) -> Self {
        Self { invalidations, progress, outputs, turn: 0 }
    }

    pub(super) async fn next(&mut self) -> Delivery<I::Item, P::Item, O::Item> {
        let Self { invalidations, progress, outputs, turn } = self;
        let mut invalidation = pin!(invalidations.next());
        let mut frame = pin!(progress.next());
        let mut output = pin!(outputs.next());
        poll_fn(|context| {
            for offset in 0..STREAMS {
                let index = (*turn + offset) % STREAMS;
                let ready = match index {
                    0 => invalidation.as_mut().poll(context).map(Delivery::Invalidation),
                    1 => frame.as_mut().poll(context).map(Delivery::Progress),
                    _ => output.as_mut().poll(context).map(Delivery::Output),
                };
                if ready.is_ready() {
                    *turn = (index + 1) % STREAMS;
                    return ready;
                }
            }
            Poll::Pending
        })
        .await
    }
}
