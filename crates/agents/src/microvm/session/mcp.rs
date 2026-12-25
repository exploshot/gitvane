use super::*;
use crate::run_value_redaction::RunValueRedactor;

pub struct McpHostChannel {
    pub(super) peer_session_id: MicroVmSessionId,
    pub(super) peer_run_id: AgentRunId,
    pub(super) peer_nonce: [u8; HOST_NONCE_BYTES],
    pub(super) reader: Arc<Mutex<McpReader>>,
    pub(super) read_gate: tokio::sync::Mutex<()>,
    pub(super) writer: Arc<Mutex<Box<dyn VmStream>>>,
    pub(super) closer: Mutex<Box<dyn VmStream>>,
    pub(super) stopping: Arc<AtomicBool>,
    pub(super) relay_traffic: watch::Sender<Option<tokio::time::Instant>>,
    pub(super) run_clock: Arc<RunClock>,
}

pub(super) struct McpReader {
    pub(super) stream: Box<dyn VmStream>,
    pub(super) pending: VecDeque<u8>,
    pub(super) redactor: RunValueRedactor,
}

impl McpHostChannel {
    pub(crate) fn from_unix_stream(
        stream: std::os::unix::net::UnixStream,
        peer_session_id: MicroVmSessionId,
        peer_run_id: AgentRunId,
        peer_nonce: [u8; HOST_NONCE_BYTES],
        redactor: RunValueRedactor,
    ) -> Result<Self> {
        let fail = || failed(MicroVmStage::Stream, &peer_session_id);
        let writer = stream.try_clone_stream().map_err(|_| fail())?;
        let closer = stream.try_clone_stream().map_err(|_| fail())?;
        Ok(Self {
            peer_run_id,
            peer_nonce,
            reader: Arc::new(Mutex::new(McpReader {
                stream: Box::new(stream),
                pending: VecDeque::new(),
                redactor,
            })),
            read_gate: tokio::sync::Mutex::new(()),
            writer: Arc::new(Mutex::new(writer)),
            closer: Mutex::new(closer),
            stopping: Arc::new(AtomicBool::new(false)),
            relay_traffic: watch::channel(None).0,
            run_clock: Arc::default(),
            peer_session_id,
        })
    }

    pub fn peer_session_id(&self) -> &MicroVmSessionId {
        &self.peer_session_id
    }

    pub fn peer_run_id(&self) -> AgentRunId {
        self.peer_run_id
    }

    pub fn peer_nonce(&self) -> [u8; HOST_NONCE_BYTES] {
        self.peer_nonce
    }

    pub fn run_clock(&self) -> &Arc<RunClock> {
        &self.run_clock
    }

    pub(crate) fn with_run_clock(mut self, clock: Arc<RunClock>) -> Self {
        self.run_clock = clock;
        self
    }

    pub fn report_relay_traffic(
        mut self,
        traffic: watch::Sender<Option<tokio::time::Instant>>,
    ) -> Self {
        self.relay_traffic = traffic;
        self
    }

    pub async fn write(&self, bytes: &[u8]) -> Result<()> {
        if bytes.is_empty() || bytes.len() > FrameLimits::default().max_payload_bytes() {
            return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
        }
        let payload = bytes.to_vec();
        let stream = Arc::clone(&self.writer);
        let id = self.peer_session_id.clone();
        tokio::task::spawn_blocking(move || {
            stream
                .lock()
                .map_err(|_| failed(MicroVmStage::Stream, &id))?
                .write_all(&payload)
                .map_err(|_| failed(MicroVmStage::Stream, &id))
        })
        .await
        .map_err(|_| failed(MicroVmStage::Stream, &self.peer_session_id))?
    }

    pub fn shutdown(&self) -> Result<()> {
        self.closer
            .lock()
            .map_err(|_| failed(MicroVmStage::Stream, &self.peer_session_id))?
            .shutdown_stream()
            .map_err(|_| failed(MicroVmStage::Stream, &self.peer_session_id))
    }

    pub async fn read(&self, max_bytes: usize) -> Result<Vec<u8>> {
        if max_bytes == 0 || max_bytes > FrameLimits::default().max_payload_bytes() {
            return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
        }
        let _read_gate = self.read_gate.lock().await;
        loop {
            if self.stopping.load(Ordering::Acquire) {
                return Err(failed(MicroVmStage::Stream, &self.peer_session_id));
            }
            let stream = Arc::clone(&self.reader);
            let id = self.peer_session_id.clone();
            let ready = tokio::task::spawn_blocking(move || {
                let mut reader = stream.lock().map_err(|_| failed(MicroVmStage::Stream, &id))?;
                if !reader.pending.is_empty() {
                    return Ok(true);
                }
                let mut bytes = vec![0_u8; max_bytes];
                match reader.stream.read(&mut bytes) {
                    Ok(count) => {
                        let clean = if count == 0 {
                            reader.redactor.finish()
                        } else {
                            reader.redactor.push(&bytes[..count])
                        };
                        reader.pending.extend(clean);
                        Ok(count == 0 || !reader.pending.is_empty())
                    }
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::Interrupted
                                | io::ErrorKind::TimedOut
                                | io::ErrorKind::WouldBlock
                        ) =>
                    {
                        Ok(false)
                    }
                    Err(_) => Err(failed(MicroVmStage::Stream, &id)),
                }
            })
            .await
            .map_err(|_| failed(MicroVmStage::Stream, &self.peer_session_id))??;
            if ready {
                let mut reader = self
                    .reader
                    .lock()
                    .map_err(|_| failed(MicroVmStage::Stream, &self.peer_session_id))?;
                let count = max_bytes.min(reader.pending.len());
                if count > 0 {
                    self.relay_traffic.send_if_modified(|attached_at| {
                        attached_at.is_none()
                            && attached_at.replace(tokio::time::Instant::now()).is_none()
                    });
                }
                return Ok(reader.pending.drain(..count).collect());
            }
            tokio::task::yield_now().await;
        }
    }
}
