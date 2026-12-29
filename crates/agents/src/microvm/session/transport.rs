use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

pub struct NativeGuestTransport {
    pub(super) control: Mutex<Option<Box<dyn VmStream>>>,
    pub(super) egress: Mutex<Option<Box<dyn VmStream>>>,
    pub(super) control_abort: Mutex<Option<OwnedFd>>,
    pub(super) output_abort: Mutex<Option<OwnedFd>>,
    pub(super) egress_abort: Mutex<Option<OwnedFd>>,
    pub(super) peer: Mutex<Option<(MicroVmSessionId, [u8; HOST_NONCE_BYTES])>>,
    pub(super) output_tx: mpsc::Sender<Result<GuestFrame>>,
    pub(super) output_rx: tokio::sync::Mutex<mpsc::Receiver<Result<GuestFrame>>>,
    pub(super) outbound_sequence: AtomicU64,
}

impl NativeGuestTransport {
    pub fn new() -> Self {
        let (output_tx, output_rx) = mpsc::channel(EVENT_QUEUE_CAPACITY);
        Self {
            control: Mutex::new(None),
            egress: Mutex::new(None),
            control_abort: Mutex::new(None),
            output_abort: Mutex::new(None),
            egress_abort: Mutex::new(None),
            peer: Mutex::new(None),
            output_tx,
            output_rx: tokio::sync::Mutex::new(output_rx),
            outbound_sequence: AtomicU64::new(OUTPUT_SEQUENCE_START),
        }
    }

    pub(super) fn peer(&self) -> Result<(MicroVmSessionId, [u8; HOST_NONCE_BYTES])> {
        self.peer
            .lock()
            .map_err(|_| refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol))?
            .clone()
            .ok_or_else(|| refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol))
    }
}

impl Default for NativeGuestTransport {
    fn default() -> Self {
        Self::new()
    }
}

pub(super) fn guest_stream_descriptor(stream: &dyn VmStream) -> Option<RawFd> {
    guest_stream_fd(stream).map(|descriptor| descriptor.as_raw_fd())
}

pub(super) fn guest_stream_fd(stream: &dyn VmStream) -> Option<BorrowedFd<'_>> {
    if let Some(socket) = stream.as_any().downcast_ref::<std::os::unix::net::UnixStream>() {
        Some(socket.as_fd())
    } else {
        stream.as_any().downcast_ref::<std::fs::File>().map(|file| file.as_fd())
    }
}

pub fn clear_idle_read_timeout(
    stream: &dyn VmStream,
    id: &MicroVmSessionId,
    stage: MicroVmStage,
) -> Result<()> {
    let descriptor = guest_stream_descriptor(stream).ok_or_else(|| failed(stage, id))?;
    let no_timeout = libc::timeval { tv_sec: 0, tv_usec: 0 };
    let configured = unsafe {
        libc::setsockopt(
            descriptor,
            libc::SOL_SOCKET,
            libc::SO_RCVTIMEO,
            (&raw const no_timeout).cast(),
            std::mem::size_of::<libc::timeval>() as libc::socklen_t,
        )
    };
    if configured != 0 {
        return Err(failed(stage, id));
    }
    Ok(())
}

impl NativeGuestTransport {
    fn open_relay(
        &self,
        backend: &BackendHandle,
        channel: GuestChannel,
        hello: &[u8],
    ) -> Result<Box<dyn VmStream>> {
        let (id, nonce) = self.peer()?;
        let mut stream = backend.connect_vsock(RELAY_PORT)?;
        let sequence = self
            .outbound_sequence
            .fetch_add(OUTPUT_SEQUENCE_STEP, Ordering::AcqRel)
            .checked_add(OUTPUT_SEQUENCE_STEP)
            .ok_or_else(|| failed(MicroVmStage::Stream, &id))?;
        let frame = GuestFrame::new(
            channel,
            id.clone(),
            nonce,
            sequence,
            hello.to_vec(),
            FrameLimits::default(),
        )?;
        stream
            .write_all(&frame.encode(FrameLimits::default())?)
            .map_err(|_| failed(MicroVmStage::Stream, &id))?;
        Ok(stream)
    }
}

impl GuestTransport for NativeGuestTransport {
    fn handshake(
        &self,
        backend: &BackendHandle,
        description: &SessionDescription,
        nonce: &[u8; HOST_NONCE_BYTES],
        mount_identity: &MountIdentity,
    ) -> Result<GuestHandshake> {
        let connecting_since = Instant::now();
        let mut control = connect_session_stream(backend, &description.session_id)?;
        let mut greeting = Vec::with_capacity(
            CONTROL_HELLO.len()
                + description.guest_manifest_sha256().len()
                + mount_identity.sha256.len(),
        );
        greeting.extend_from_slice(CONTROL_HELLO);
        greeting.extend_from_slice(description.guest_manifest_sha256().as_bytes());
        greeting.extend_from_slice(mount_identity.sha256.as_bytes());
        let hello = GuestFrame::new(
            GuestChannel::Control,
            description.session_id.clone(),
            *nonce,
            OUTPUT_SEQUENCE_STEP,
            greeting,
            FrameLimits::default(),
        )?;
        control
            .write_all(&hello.encode(FrameLimits::default())?)
            .map_err(|_| failed(MicroVmStage::Handshake, &description.session_id))?;
        let reply = read_handshake_frame_bounded(
            control.as_mut(),
            &description.session_id,
            CLI_ACK_DEADLINE,
        )?;
        if reply.channel() != GuestChannel::Control
            || reply.session_id() != &description.session_id
            || reply.nonce() != nonce
            || reply.sequence() != OUTPUT_SEQUENCE_START
        {
            return Err(refused(MicroVmStage::Handshake, MicroVmRefusal::InvalidGuestProtocol));
        }
        let handshake = GuestHandshake::decode(reply.payload())?;
        let descriptor = guest_stream_descriptor(control.as_ref())
            .ok_or_else(|| failed(MicroVmStage::Handshake, &description.session_id))?;
        let borrowed = unsafe { BorrowedFd::borrow_raw(descriptor) };
        let abort = rustix::io::dup(borrowed)
            .map_err(|_| failed(MicroVmStage::Handshake, &description.session_id))?;
        *self
            .control_abort
            .lock()
            .map_err(|_| failed(MicroVmStage::Handshake, &description.session_id))? = Some(abort);
        *self
            .control
            .lock()
            .map_err(|_| failed(MicroVmStage::Handshake, &description.session_id))? = Some(control);
        *self
            .peer
            .lock()
            .map_err(|_| failed(MicroVmStage::Handshake, &description.session_id))? =
            Some((description.session_id.clone(), *nonce));
        let mut output = connect_guest_stream(
            backend,
            &description.session_id,
            SESSION_CONNECT_WAIT.saturating_sub(connecting_since.elapsed()),
        )?;
        let output_registration = GuestFrame::new(
            GuestChannel::Control,
            description.session_id.clone(),
            *nonce,
            OUTPUT_SEQUENCE_STEP,
            CONTROL_OUTPUT_REGISTRATION.to_vec(),
            FrameLimits::default(),
        )?;
        output
            .write_all(&output_registration.encode(FrameLimits::default())?)
            .map_err(|_| failed(MicroVmStage::Handshake, &description.session_id))?;
        read_output_ready_bounded(output.as_mut(), &description.session_id, nonce)?;
        clear_idle_read_timeout(output.as_ref(), &description.session_id, MicroVmStage::Handshake)?;
        let descriptor = guest_stream_descriptor(output.as_ref())
            .ok_or_else(|| failed(MicroVmStage::Handshake, &description.session_id))?;
        let borrowed = unsafe { BorrowedFd::borrow_raw(descriptor) };
        let abort = rustix::io::dup(borrowed)
            .map_err(|_| failed(MicroVmStage::Handshake, &description.session_id))?;
        *self
            .output_abort
            .lock()
            .map_err(|_| failed(MicroVmStage::Handshake, &description.session_id))? = Some(abort);
        let output_tx = self.output_tx.clone();
        std::thread::Builder::new()
            .name(OUTPUT_READER_NAME.to_owned())
            .spawn(move || {
                loop {
                    let frame = GuestFrame::read_from(&mut output, FrameLimits::default());
                    let failed = frame.is_err();
                    if output_tx.blocking_send(frame).is_err() || failed {
                        break;
                    }
                }
            })
            .map_err(|_| failed(MicroVmStage::Handshake, &description.session_id))?;
        Ok(handshake)
    }

    fn send(&self, frame: GuestFrame) -> Result<()> {
        let (id, nonce) = self.peer()?;
        if frame.session_id() != &id || frame.nonce() != &nonce {
            return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
        }
        self.outbound_sequence.fetch_max(frame.sequence(), Ordering::AcqRel);
        let bytes = frame.encode(if frame.channel() == GuestChannel::Egress {
            FrameLimits::egress()
        } else {
            FrameLimits::default()
        })?;
        if frame.channel() == GuestChannel::Egress {
            let mut egress = self.egress.lock().map_err(|_| failed(MicroVmStage::Egress, &id))?;
            return egress
                .as_mut()
                .ok_or_else(|| failed(MicroVmStage::Egress, &id))?
                .write_all(&bytes)
                .map_err(|_| failed(MicroVmStage::Egress, &id));
        }
        let mut control = self.control.lock().map_err(|_| failed(MicroVmStage::Stream, &id))?;
        control
            .as_mut()
            .ok_or_else(|| failed(MicroVmStage::Stream, &id))?
            .write_all(&bytes)
            .map_err(|_| failed(MicroVmStage::Stream, &id))
    }

    fn exchange(&self, frame: GuestFrame) -> Result<GuestFrame> {
        let (id, nonce) = self.peer()?;
        if frame.session_id() != &id || frame.nonce() != &nonce {
            return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
        }
        let bytes = frame.encode(FrameLimits::default())?;
        let mut control = self.control.lock().map_err(|_| failed(MicroVmStage::Stream, &id))?;
        let stream = control.as_mut().ok_or_else(|| failed(MicroVmStage::Stream, &id))?;
        stream.write_all(&bytes).map_err(|_| failed(MicroVmStage::Stream, &id))?;
        let reply = GuestFrame::read_from(stream, FrameLimits::default())?;
        if reply.channel() != GuestChannel::Control
            || reply.session_id() != &id
            || reply.nonce() != &nonce
        {
            return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
        }
        Ok(reply)
    }

    fn exchange_bounded(&self, frame: GuestFrame, timeout: Duration) -> Result<GuestFrame> {
        let (id, _) = self.peer()?;
        let control = self.control.lock().map_err(|_| failed(MicroVmStage::Stream, &id))?;
        let stream = control.as_ref().ok_or_else(|| failed(MicroVmStage::Stream, &id))?;
        let descriptor = guest_stream_descriptor(stream.as_ref())
            .ok_or_else(|| failed(MicroVmStage::Stream, &id))?;
        let timeval = libc::timeval {
            tv_sec: timeout.as_secs().try_into().map_err(|_| failed(MicroVmStage::Stream, &id))?,
            tv_usec: u64::from(timeout.subsec_micros())
                .try_into()
                .map_err(|_| failed(MicroVmStage::Stream, &id))?,
        };
        for option in [libc::SO_RCVTIMEO, libc::SO_SNDTIMEO] {
            let result = unsafe {
                libc::setsockopt(
                    descriptor,
                    libc::SOL_SOCKET,
                    option,
                    (&raw const timeval).cast(),
                    std::mem::size_of::<libc::timeval>() as libc::socklen_t,
                )
            };
            if result != 0 {
                return Err(failed(MicroVmStage::Stream, &id));
            }
        }
        drop(control);
        self.exchange(frame)
    }

    fn abort_exchange(&self) -> Result<()> {
        let (id, _) = self.peer()?;
        let abort = self.control_abort.lock().map_err(|_| failed(MicroVmStage::Stream, &id))?;
        let descriptor = abort.as_ref().ok_or_else(|| failed(MicroVmStage::Stream, &id))?;
        let result = unsafe { libc::shutdown(descriptor.as_raw_fd(), libc::SHUT_RDWR) };
        if result != 0 {
            return Err(failed(MicroVmStage::Stream, &id));
        }
        Ok(())
    }

    fn next(&self) -> Pin<Box<dyn Future<Output = Result<GuestFrame>> + Send + '_>> {
        Box::pin(async move {
            self.output_rx
                .lock()
                .await
                .recv()
                .await
                .ok_or_else(|| refused(MicroVmStage::Stream, MicroVmRefusal::GuestStreamClosed))?
        })
    }

    fn close_stdin(&self, sequence: u64) -> Result<()> {
        let peer = self
            .peer
            .lock()
            .map_err(|_| refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol))?
            .clone();
        let Some((id, nonce)) = peer else {
            return Ok(());
        };
        self.send(GuestFrame::new(
            GuestChannel::Control,
            id,
            nonce,
            sequence,
            CONTROL_STDIN_CLOSED.to_vec(),
            FrameLimits::default(),
        )?)
    }

    fn close(&self, id: &MicroVmSessionId) -> Result<()> {
        let control_abort =
            self.control_abort.lock().map_err(|_| failed(MicroVmStage::Stop, id))?.take();
        let output_abort =
            self.output_abort.lock().map_err(|_| failed(MicroVmStage::Stop, id))?.take();
        let egress_abort =
            self.egress_abort.lock().map_err(|_| failed(MicroVmStage::Stop, id))?.take();
        let mut shutdown_failed = false;
        for descriptor in [control_abort, output_abort, egress_abort].into_iter().flatten() {
            if unsafe { libc::shutdown(descriptor.as_raw_fd(), libc::SHUT_RDWR) } != 0
                && std::io::Error::last_os_error().kind() != std::io::ErrorKind::NotConnected
            {
                shutdown_failed = true;
            }
        }
        self.control.lock().map_err(|_| failed(MicroVmStage::Stop, id))?.take();
        self.egress.lock().map_err(|_| failed(MicroVmStage::Stop, id))?.take();
        if shutdown_failed {
            return Err(failed(MicroVmStage::Stop, id));
        }
        Ok(())
    }

    fn open_mcp(&self, backend: &BackendHandle, hello: &[u8]) -> Result<Box<dyn VmStream>> {
        self.open_relay(backend, GuestChannel::Mcp, hello)
    }

    fn open_shell(&self, backend: &BackendHandle, hello: &[u8]) -> Result<Box<dyn VmStream>> {
        self.open_relay(backend, GuestChannel::Shell, hello)
    }

    fn start_egress(
        &self,
        backend: &BackendHandle,
        session: &MicroVmSessionId,
        nonce: [u8; HOST_NONCE_BYTES],
        capability: &[u8],
    ) -> Result<()> {
        let started = Instant::now();
        let mut stream = loop {
            match backend.connect_vsock(EGRESS_PORT) {
                Ok(stream) => break stream,
                Err(Error::MicroVmFailed { stage: MicroVmStage::Stream, .. })
                    if started.elapsed() < TASK_CONNECT_WAIT =>
                {
                    std::thread::sleep(TASK_CONNECT_POLL);
                }
                Err(error) => return Err(error),
            }
        };
        let host_time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| failed(MicroVmStage::Egress, session))?;
        let bootstrap = GuestFrame::new(
            GuestChannel::Control,
            session.clone(),
            nonce,
            host_time.as_secs(),
            capability.to_vec(),
            FrameLimits::default(),
        )?;
        stream
            .write_all(&bootstrap.encode(FrameLimits::default())?)
            .map_err(|_| failed(MicroVmStage::Egress, session))?;
        clear_idle_read_timeout(stream.as_ref(), session, MicroVmStage::Egress)?;
        let descriptor = guest_stream_descriptor(stream.as_ref())
            .ok_or_else(|| failed(MicroVmStage::Egress, session))?;
        let timeout = libc::timeval {
            tv_sec: EGRESS_WRITE_TIMEOUT
                .as_secs()
                .try_into()
                .map_err(|_| failed(MicroVmStage::Egress, session))?,
            tv_usec: u64::from(EGRESS_WRITE_TIMEOUT.subsec_micros())
                .try_into()
                .map_err(|_| failed(MicroVmStage::Egress, session))?,
        };
        if unsafe {
            libc::setsockopt(
                descriptor,
                libc::SOL_SOCKET,
                libc::SO_SNDTIMEO,
                (&raw const timeout).cast(),
                std::mem::size_of::<libc::timeval>() as libc::socklen_t,
            )
        } != 0
        {
            return Err(failed(MicroVmStage::Egress, session));
        }
        let borrowed = unsafe { BorrowedFd::borrow_raw(descriptor) };
        let abort = rustix::io::dup(borrowed).map_err(|_| failed(MicroVmStage::Egress, session))?;
        *self.egress_abort.lock().map_err(|_| failed(MicroVmStage::Egress, session))? = Some(abort);
        let mut reader =
            stream.try_clone_stream().map_err(|_| failed(MicroVmStage::Egress, session))?;
        *self.egress.lock().map_err(|_| failed(MicroVmStage::Egress, session))? = Some(stream);
        *self.peer.lock().map_err(|_| failed(MicroVmStage::Egress, session))? =
            Some((session.clone(), nonce));
        let sender = self.output_tx.clone();
        std::thread::Builder::new()
            .name(EGRESS_READER_NAME.to_owned())
            .spawn(move || {
                loop {
                    let frame = GuestFrame::read_from(&mut reader, FrameLimits::egress());
                    let failed = frame.is_err();
                    if sender.blocking_send(frame).is_err() || failed {
                        break;
                    }
                }
            })
            .map_err(|_| failed(MicroVmStage::Egress, session))?;
        Ok(())
    }
}
