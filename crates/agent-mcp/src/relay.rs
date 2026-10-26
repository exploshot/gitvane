use agents::RepositoryLeaseFence;
use agents::microvm::protocol::HOST_NONCE_BYTES;
use agents::microvm::session::McpHostChannel;
use serde::Deserialize;
use shared_errors::{AgentToolingRejection, Error, MicroVmSessionId, Result};
use shared_types::AgentRunId;
use std::collections::HashSet;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

pub const MAX_RELAY_LINE_BYTES: usize = 65_536;
pub const RELAY_READ_BYTES: usize = 4096;
pub const RELAY_READ_TIMEOUT: Duration = Duration::from_secs(5);
const RELAY_ATTACH_TIMEOUT: Duration = Duration::from_secs(30);
const RELAY_ATTACH_CLOCK_MARGIN: Duration = Duration::from_secs(1);

fn rejected() -> Error {
    Error::AgentTooling { reason: AgentToolingRejection::ProtocolRejected }
}

pub trait RelayChannel: Send + Sync {
    fn peer_run_id(&self) -> AgentRunId;
    fn peer_session_id(&self) -> &MicroVmSessionId;
    fn peer_nonce(&self) -> [u8; HOST_NONCE_BYTES];
    fn read(&self, max_bytes: usize) -> impl Future<Output = Result<Vec<u8>>> + Send;
    fn write(&self, bytes: &[u8]) -> impl Future<Output = Result<()>> + Send;
}

impl RelayChannel for McpHostChannel {
    fn peer_run_id(&self) -> AgentRunId {
        self.peer_run_id()
    }

    fn peer_session_id(&self) -> &MicroVmSessionId {
        self.peer_session_id()
    }

    fn peer_nonce(&self) -> [u8; HOST_NONCE_BYTES] {
        self.peer_nonce()
    }

    async fn read(&self, max_bytes: usize) -> Result<Vec<u8>> {
        self.read(max_bytes).await
    }

    async fn write(&self, bytes: &[u8]) -> Result<()> {
        self.write(bytes).await
    }
}

pub struct RelayReader<C> {
    channel: Arc<C>,
    pending: Vec<u8>,
    rejection_evidence: Option<Vec<u8>>,
    closed: bool,
    relay_observed: bool,
    opened_at: Instant,
    exit_signal: Option<Arc<AtomicBool>>,
}

pub struct RelaySender<C> {
    channel: Arc<C>,
    exit_signal: Option<Arc<AtomicBool>>,
}

#[derive(Default)]
pub struct RelayResponseBuffer {
    pending: Vec<u8>,
}

impl RelayResponseBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, byte: u8) -> Result<Option<Vec<u8>>> {
        if byte == b'\n' {
            return if self.pending.is_empty() {
                Err(Error::AgentTooling { reason: AgentToolingRejection::RejectedResult })
            } else {
                Ok(Some(std::mem::take(&mut self.pending)))
            };
        }
        if self.pending.len() >= MAX_RELAY_LINE_BYTES - 1 {
            return Err(Error::AgentTooling { reason: AgentToolingRejection::RejectedResult });
        }
        self.pending.push(byte);
        Ok(None)
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

impl<C: RelayChannel> RelayReader<C> {
    pub fn new(channel: C) -> Self {
        Self {
            channel: Arc::new(channel),
            pending: Vec::new(),
            rejection_evidence: None,
            closed: false,
            relay_observed: false,
            opened_at: Instant::now(),
            exit_signal: None,
        }
    }

    pub fn with_exit_signal(mut self, exit_signal: Option<Arc<AtomicBool>>) -> Self {
        self.exit_signal = exit_signal;
        self
    }

    pub fn channel(&self) -> &C {
        &self.channel
    }

    pub fn sender(&self) -> RelaySender<C> {
        RelaySender {
            channel: Arc::clone(&self.channel),
            exit_signal: self.exit_signal.as_ref().map(Arc::clone),
        }
    }

    pub fn take_rejection_evidence(&mut self) -> Option<Vec<u8>> {
        self.rejection_evidence.take()
    }

    pub fn closed(&self) -> bool {
        self.closed
    }

    fn mark_closed(&mut self, eof: bool) {
        self.closed = true;
        if let Some(signal) = &self.exit_signal
            && (self.relay_observed
                || (eof
                    && self.opened_at.elapsed()
                        < RELAY_ATTACH_TIMEOUT.saturating_sub(RELAY_ATTACH_CLOCK_MARGIN)))
        {
            signal.store(true, Ordering::Release);
        }
    }

    fn reject_line(&mut self) -> Error {
        self.rejection_evidence = Some(std::mem::take(&mut self.pending));
        rejected()
    }

    pub async fn line(&mut self) -> Result<Option<Vec<u8>>> {
        loop {
            if let Some(end) = self.pending.iter().position(|byte| *byte == b'\n') {
                let mut line = self.pending.drain(..=end).collect::<Vec<_>>();
                line.pop();
                if line.is_empty() {
                    self.rejection_evidence = Some(line);
                    return Err(rejected());
                }
                return Ok(Some(line));
            }
            if self.pending.len() >= MAX_RELAY_LINE_BYTES {
                return Err(self.reject_line());
            }
            let read = if self.pending.is_empty() {
                self.channel.read(RELAY_READ_BYTES).await
            } else {
                match tokio::time::timeout(RELAY_READ_TIMEOUT, self.channel.read(RELAY_READ_BYTES))
                    .await
                {
                    Ok(result) => result,
                    Err(_) => {
                        self.rejection_evidence = Some(std::mem::take(&mut self.pending));
                        return Err(Error::AgentTooling {
                            reason: AgentToolingRejection::TimedOut,
                        });
                    }
                }
            };
            let bytes = match read {
                Ok(bytes) => bytes,
                Err(error) => {
                    self.mark_closed(false);
                    return Err(error);
                }
            };
            if bytes.is_empty() {
                self.mark_closed(true);
                return if self.pending.is_empty() { Ok(None) } else { Err(self.reject_line()) };
            }
            self.relay_observed = true;
            if self.pending.len() + bytes.len() > MAX_RELAY_LINE_BYTES {
                let remaining = MAX_RELAY_LINE_BYTES - self.pending.len();
                self.pending.extend_from_slice(&bytes[..bytes.len().min(remaining)]);
                return Err(self.reject_line());
            }
            self.pending.extend_from_slice(&bytes);
        }
    }
}

impl<C: RelayChannel> RelaySender<C> {
    pub async fn send(&self, bytes: &[u8]) -> Result<()> {
        if bytes.is_empty() || bytes.len() >= MAX_RELAY_LINE_BYTES {
            return Err(rejected());
        }
        let mut line = Vec::with_capacity(bytes.len() + 1);
        line.extend_from_slice(bytes);
        line.push(b'\n');
        match self.channel.write(&line).await {
            Ok(()) => Ok(()),
            Err(error) => {
                if let Some(signal) = &self.exit_signal {
                    signal.store(true, Ordering::Release);
                }
                Err(error)
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RelayHello {
    run_id: AgentRunId,
    fence: u64,
    vm_id: MicroVmSessionId,
    nonce: [u8; HOST_NONCE_BYTES],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolContext {
    pub run_id: AgentRunId,
    pub fence: RepositoryLeaseFence,
    pub vm_id: MicroVmSessionId,
}

#[derive(Default)]
pub struct RelayAuthenticator {
    used: Mutex<HashSet<[u8; HOST_NONCE_BYTES]>>,
}

impl RelayAuthenticator {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn authenticate_relay<C: RelayChannel>(
        &self,
        channel: &mut RelayReader<C>,
        run: AgentRunId,
        fence: RepositoryLeaseFence,
        vm_id: &MicroVmSessionId,
        nonce: [u8; HOST_NONCE_BYTES],
    ) -> Result<ToolContext> {
        let line = channel.line().await?.ok_or_else(rejected)?;
        channel.rejection_evidence = Some(line.clone());
        if channel.channel().peer_run_id() != run || channel.channel().peer_session_id() != vm_id {
            return Err(rejected());
        }
        if self.used.lock().await.contains(&nonce) {
            return Err(rejected());
        }
        let hello: RelayHello = serde_json::from_slice(&line).map_err(|_| rejected())?;
        if hello.run_id != run
            || hello.fence != fence.get()
            || &hello.vm_id != vm_id
            || hello.nonce != nonce
        {
            return Err(rejected());
        }
        if !self.used.lock().await.insert(nonce) {
            return Err(rejected());
        }
        channel.rejection_evidence = None;
        Ok(ToolContext { run_id: run, fence, vm_id: vm_id.clone() })
    }
}
