use super::*;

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
}

pub(super) struct McpReader {
    pub(super) stream: Box<dyn VmStream>,
    pub(super) pending: VecDeque<u8>,
}

impl McpHostChannel {
    #[cfg(feature = "test-support")]
    pub fn for_test(run_id: AgentRunId, relay_bytes: Vec<u8>) -> Result<Self> {
        let stream = Box::new(io::Cursor::new(relay_bytes)) as Box<dyn VmStream>;
        Self::for_test_stream(run_id, stream, Arc::new(AtomicBool::new(false)))
    }

    #[cfg(feature = "test-support")]
    pub fn for_test_stream(
        run_id: AgentRunId,
        stream: Box<dyn VmStream>,
        stopping: Arc<AtomicBool>,
    ) -> Result<Self> {
        let peer_session_id = MicroVmSessionId::try_from(run_id.to_hex())?;
        let writer = stream
            .try_clone_stream()
            .map_err(|_| failed(MicroVmStage::Stream, &peer_session_id))?;
        let closer = stream
            .try_clone_stream()
            .map_err(|_| failed(MicroVmStage::Stream, &peer_session_id))?;
        Ok(Self {
            peer_session_id,
            peer_run_id: run_id,
            peer_nonce: [0; HOST_NONCE_BYTES],
            reader: Arc::new(Mutex::new(McpReader { stream, pending: VecDeque::new() })),
            read_gate: tokio::sync::Mutex::new(()),
            writer: Arc::new(Mutex::new(writer)),
            closer: Mutex::new(closer),
            stopping,
            relay_traffic: watch::channel(None).0,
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
                        bytes.truncate(count);
                        reader.pending.extend(bytes);
                        Ok(true)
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
