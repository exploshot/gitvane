use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use providers_remote::ClientWorkerOutput;
use serde::Serialize;
use shared_errors::{Error, RemoteConnectError as ConnectError};
use shared_types::remote_connect::RemoteConnectionCatalog;
use shared_types::remote_protocol::RemoteGrantId;
use shared_types::remote_workers::{
    WorkerOutcome, WorkerOutputFrame, WorkerOutputUpdate, WorkerProfile, WorkerStream,
};

use crate::remote_connections::REMOTE_ENDPOINT_NOT_GRANTED;

pub const MAX_UNACKNOWLEDGED_WORKER_OUTPUTS: u64 = 64;
const REGISTRY_CLOSED: &str = "remote registry closed";
const SUBSCRIBER_MISSING: &str = "remote worker output has no subscriber";
const SUBSCRIBER_STALLED: &str = "remote worker output subscriber stalled";
const SUBSCRIPTION_SUPERSEDED: &str = "remote worker output subscription superseded";
const SUBSCRIPTIONS_EXHAUSTED: &str = "remote worker output subscriptions exhausted";
const SUBSCRIPTION_UNACKNOWLEDGED: &str = "remote worker output still unacknowledged";
const ACKNOWLEDGEMENT_OUT_OF_RANGE: &str = "remote worker output acknowledgement out of range";

static NEXT_SUBSCRIPTION: AtomicU64 = AtomicU64::new(1);

pub type SendOutput =
    Arc<dyn Fn(RemoteWorkerOutputEvent) -> Result<(), ConnectError> + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWorkerSubscription {
    pub id: u64,
    pub unacknowledged_limit: u64,
}

// see NGG-243
#[derive(Default)]
pub struct OutputOwner {
    subscription: Option<u64>,
    send: Option<SendOutput>,
    sent: u64,
    acknowledged: u64,
    closed: bool,
    ended: Option<String>,
}
impl OutputOwner {
    fn outstanding(&self) -> u64 {
        self.sent - self.acknowledged
    }

    pub fn subscribe_channel(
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

    pub fn acknowledge(&mut self, id: u64, delivered: u64) -> shared_errors::Result<()> {
        if self.subscription != Some(id) {
            return Err(transport(SUBSCRIPTION_SUPERSEDED));
        }
        if delivered < self.acknowledged || delivered > self.sent {
            return Err(Error::Validation { reason: ACKNOWLEDGEMENT_OUT_OF_RANGE.to_owned() });
        }
        self.acknowledged = delivered;
        Ok(())
    }

    pub fn ready(&self) -> shared_errors::Result<()> {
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

    pub fn unsubscribe(&mut self, id: u64) {
        if self.subscription == Some(id) {
            *self = Self { closed: self.closed, ended: self.ended.take(), ..Self::default() };
        }
    }

    pub fn deliver(&mut self, event: RemoteWorkerOutputEvent) -> Result<(), ConnectError> {
        if self.closed {
            return Err(refused(REGISTRY_CLOSED));
        }
        let Some(send) = self.send.clone() else { return Ok(()) };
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

    pub fn close(&mut self) {
        self.closed = true;
        self.send = None;
    }

    pub fn end(&mut self, reason: String) {
        self.close();
        self.ended = Some(reason);
    }

    pub fn ended(&self) -> Option<&str> {
        self.ended.as_deref()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWorkerOrigin {
    pub endpoint: String,
    pub session_id: String,
    pub incarnation: String,
    pub grant_id: String,
}
impl RemoteWorkerOrigin {
    pub fn for_endpoint(
        catalog: &RemoteConnectionCatalog,
        endpoint: &str,
    ) -> shared_errors::Result<Self> {
        let repository = catalog
            .repositories()
            .iter()
            .find(|repository| repository.endpoint() == endpoint)
            .ok_or(Error::RemoteTransport { reason: REMOTE_ENDPOINT_NOT_GRANTED })?;
        Ok(Self::bound(catalog, endpoint, repository.grant_id()))
    }

    pub fn bound(catalog: &RemoteConnectionCatalog, endpoint: &str, grant: &RemoteGrantId) -> Self {
        Self {
            endpoint: endpoint.to_owned(),
            session_id: catalog.session_id().as_str().to_owned(),
            incarnation: catalog.incarnation().as_str().to_owned(),
            grant_id: grant.as_str().to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWorkerLaunch {
    pub origin: RemoteWorkerOrigin,
    pub profile_id: String,
    pub task_id: String,
    pub lease_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteWorkerOutputEvent {
    pub origin: RemoteWorkerOrigin,
    pub lease_id: String,
    pub sequence: u64,
    pub update: RemoteWorkerOutputUpdate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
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
    OutputCutOff {},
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
            WorkerOutputUpdate::OutputCutOff {} => Self::OutputCutOff {},
            WorkerOutputUpdate::FrameLimitExceeded {} => Self::FrameLimitExceeded {},
            WorkerOutputUpdate::Finished { outcome } => {
                Self::Finished { outcome: (*outcome).into() }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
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

pub fn project(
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

pub trait WorkerFrames: Send {
    fn next(&mut self) -> impl Future<Output = shared_errors::Result<WorkerOutputFrame>> + Send;
}
impl WorkerFrames for ClientWorkerOutput {
    fn next(&mut self) -> impl Future<Output = shared_errors::Result<WorkerOutputFrame>> + Send {
        ClientWorkerOutput::next(self)
    }
}

pub trait CatalogSource {
    fn project(&self, frame: &WorkerOutputFrame) -> Result<RemoteWorkerOutputEvent, ConnectError>;
}

impl CatalogSource for RemoteConnectionCatalog {
    fn project(&self, frame: &WorkerOutputFrame) -> Result<RemoteWorkerOutputEvent, ConnectError> {
        project(self, frame)
    }
}

impl CatalogSource for Mutex<RemoteConnectionCatalog> {
    fn project(&self, frame: &WorkerOutputFrame) -> Result<RemoteWorkerOutputEvent, ConnectError> {
        let catalog = self.lock().map_err(|_| ConnectError::SupervisorStopped)?;
        project(&catalog, frame)
    }
}

pub async fn forward_worker_output(
    catalog: &impl CatalogSource,
    outputs: &Mutex<OutputOwner>,
    mut frames: impl WorkerFrames,
) -> ConnectError {
    loop {
        let delivered = match frames.next().await {
            Ok(frame) => catalog.project(&frame).and_then(|event| {
                outputs.lock().map_err(|_| ConnectError::SupervisorStopped)?.deliver(event)
            }),
            Err(error) => Err(ConnectError::Protocol(error)),
        };
        if let Err(error) = delivered {
            break error;
        }
    }
}

fn transport(reason: &'static str) -> Error {
    Error::RemoteTransport { reason }
}

fn refused(reason: &'static str) -> ConnectError {
    ConnectError::Protocol(transport(reason))
}
