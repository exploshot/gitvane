use super::*;

#[derive(Clone)]
pub(super) struct WorkerVmConfig {
    pub(super) architecture: shared_types::microvm::GuestArchitecture,
    pub(super) manifest_digest: String,
    pub(super) artifacts: SessionArtifacts,
    pub(super) scratch_root: ScratchRoot,
    pub(super) limits: ResourceLimits,
}

pub(super) struct WorkerVmState {
    pub(super) backend: Option<Arc<BackendHandle>>,
    pub(super) scratch: Option<ScratchLayer>,
    pub(super) scratch_usage: ScratchUsage,
    pub(super) attempted_launch: bool,
    pub(super) cleaned: bool,
    pub(super) guest_residue: bool,
}

pub struct MicroVmWorkerBackend {
    pub(super) config: Result<WorkerVmConfig>,
    pub(super) sessions: Arc<Mutex<BTreeMap<MicroVmSessionId, Arc<Mutex<WorkerVmState>>>>>,
}

impl MicroVmWorkerBackend {
    pub fn unavailable(refusal: Error) -> Self {
        Self { config: Err(refusal), sessions: Arc::new(Mutex::new(BTreeMap::new())) }
    }

    pub fn new(
        architecture: shared_types::microvm::GuestArchitecture,
        manifest_digest: String,
        artifacts: SessionArtifacts,
        scratch_root: ScratchRoot,
        limits: ResourceLimits,
    ) -> Result<Self> {
        artifacts.verify(architecture, &manifest_digest)?;
        Ok(Self {
            config: Ok(WorkerVmConfig {
                architecture,
                manifest_digest,
                artifacts,
                scratch_root,
                limits,
            }),
            sessions: Arc::new(Mutex::new(BTreeMap::new())),
        })
    }

    pub(super) fn config(&self) -> Result<&WorkerVmConfig> {
        self.config.as_ref().map_err(Clone::clone)
    }
}

pub(super) struct NativeWorkerSession {
    pub(super) id: MicroVmSessionId,
    pub(super) stream: Arc<Mutex<Box<dyn VmStream>>>,
    pub(super) events: Option<mpsc::Receiver<Result<SessionEvent>>>,
    pub(super) state: Arc<Mutex<WorkerVmState>>,
    pub(super) sessions: Arc<Mutex<BTreeMap<MicroVmSessionId, Arc<Mutex<WorkerVmState>>>>>,
    pub(super) grace: Duration,
}

impl ContainedWorkerSession for NativeWorkerSession {
    fn session_id(&self) -> MicroVmSessionId {
        self.id.clone()
    }

    fn acknowledge(&mut self, task: &GuestTask) -> ContainedFuture<'_, ()> {
        let stream = Arc::clone(&self.stream);
        let reader_stream = Arc::clone(&stream);
        let state = Arc::clone(&self.state);
        let id = self.id.clone();
        let acknowledge_id = id.clone();
        let events = &mut self.events;
        let request = task_protocol::encode_request(task);
        let output_updates = task.limits().output_updates;
        let runtime = task.limits().max_runtime;
        Box::pin(async move {
            let request = request?;
            tokio::task::spawn_blocking(move || {
                let mut stream = lock(&stream, &acknowledge_id)?;
                stream
                    .write_all(&request)
                    .map_err(|_| failed(MicroVmStage::Stream, &acknowledge_id))?;
                GuestTaskProtocol::new().acknowledge(&mut *stream)
            })
            .await
            .map_err(|_| failed(MicroVmStage::Handshake, &id))??;
            let deadline = Instant::now() + runtime + task_protocol::FRAME_DRAIN;
            let (sender, receiver) = mpsc::channel(EVENT_QUEUE_CAPACITY);
            let reader_id = id.clone();
            let _reader = std::thread::Builder::new()
                .name(TASK_READER_NAME.to_owned())
                .spawn(move || {
                    read_worker_events(
                        reader_stream,
                        state,
                        reader_id,
                        output_updates,
                        deadline,
                        sender,
                    )
                })
                .map_err(|_| failed(MicroVmStage::Stream, &id))?;
            *events = Some(receiver);
            Ok(())
        })
    }

    fn next_event(&mut self) -> ContainedFuture<'_, Option<SessionEvent>> {
        let id = self.id.clone();
        let events = &mut self.events;
        Box::pin(async move {
            let receiver = events.as_mut().ok_or_else(|| failed(MicroVmStage::Stream, &id))?;
            receiver.recv().await.transpose()
        })
    }

    fn stop(&mut self) -> ContainedFuture<'_, TeardownReport> {
        let state = Arc::clone(&self.state);
        let sessions = Arc::clone(&self.sessions);
        let id = self.id.clone();
        let stop_id = id.clone();
        let grace = self.grace;
        Box::pin(async move {
            let report =
                tokio::task::spawn_blocking(move || stop_worker_state(&state, &stop_id, grace))
                    .await
                    .map_err(|_| failed(MicroVmStage::Stop, &id))??;
            if clean(&report) {
                let _removed = lock(&sessions, &id)?
                    .remove(&id)
                    .ok_or_else(|| failed(MicroVmStage::Stop, &id))?;
            }
            Ok(report)
        })
    }
}

pub(super) fn read_worker_events(
    stream: Arc<Mutex<Box<dyn VmStream>>>,
    state: Arc<Mutex<WorkerVmState>>,
    id: MicroVmSessionId,
    output_updates: usize,
    deadline: std::time::Instant,
    sender: mpsc::Sender<Result<SessionEvent>>,
) {
    let mut protocol = match GuestTaskProtocol::with_output_updates(output_updates) {
        Ok(protocol) => protocol,
        Err(error) => {
            let _sent = sender.blocking_send(Err(error));
            return;
        }
    };
    forward_worker_events(
        || {
            let stream = lock(&stream, &id)?;
            let descriptor =
                guest_stream_fd(&**stream).ok_or_else(|| failed(MicroVmStage::Stream, &id))?;
            let mut reader = DeadlineVmReader { descriptor, deadline };
            protocol.next(&mut reader, deadline)
        },
        || {
            let mut stream = lock(&stream, &id)?;
            await_guest_task_close_bounded(&mut **stream, &id, deadline)
        },
        || {
            lock(&state, &id)?.guest_residue = true;
            Ok(())
        },
        sender,
    );
}

pub(super) struct DeadlineVmReader<'a> {
    pub(super) descriptor: BorrowedFd<'a>,
    pub(super) deadline: Instant,
}

impl Read for DeadlineVmReader<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        loop {
            let remaining = self.deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let millis = remaining.as_millis().min(i32::MAX as u128) as i32;
            let mut pollfd =
                libc::pollfd { fd: self.descriptor.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            let ready = unsafe { libc::poll(&mut pollfd, 1, millis.max(1)) };
            if ready > 0 {
                if pollfd.revents & (libc::POLLERR | libc::POLLNVAL) != 0 {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
                let received = unsafe {
                    libc::recv(
                        self.descriptor.as_raw_fd(),
                        bytes.as_mut_ptr().cast(),
                        bytes.len(),
                        libc::MSG_DONTWAIT,
                    )
                };
                if received >= 0 {
                    return Ok(received as usize);
                }
                let error = io::Error::last_os_error();
                if !matches!(error.kind(), io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock) {
                    return Err(error);
                }
            }
            if ready < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                return Err(io::Error::last_os_error());
            }
        }
    }
}

pub fn await_guest_task_close_bounded(
    stream: &mut dyn VmStream,
    id: &MicroVmSessionId,
    deadline: Instant,
) -> Result<()> {
    let descriptor = guest_stream_fd(stream).ok_or_else(|| failed(MicroVmStage::Stream, id))?;
    let mut reader = DeadlineVmReader { descriptor, deadline };
    task_protocol::await_close(&mut reader, deadline)
}

pub fn read_handshake_frame_bounded(
    stream: &mut dyn VmStream,
    id: &MicroVmSessionId,
    timeout: Duration,
) -> Result<GuestFrame> {
    let descriptor = guest_stream_fd(stream).ok_or_else(|| failed(MicroVmStage::Handshake, id))?;
    let deadline = Instant::now() + timeout;
    let mut reader = DeadlineVmReader { descriptor, deadline };
    GuestFrame::read_from(&mut reader, FrameLimits::default()).map_err(|error| match error {
        Error::MicroVmRefused { reason, .. } => refused(MicroVmStage::Handshake, reason),
        error => error,
    })
}

pub fn read_output_ready_bounded(
    stream: &mut dyn VmStream,
    id: &MicroVmSessionId,
    nonce: &[u8; HOST_NONCE_BYTES],
) -> Result<()> {
    let frame = read_handshake_frame_bounded(stream, id, CLI_ACK_DEADLINE)?;
    if frame.channel() != GuestChannel::Stdio(StdioChannel::Stdout)
        || frame.session_id() != id
        || frame.nonce() != nonce
        || frame.sequence() != OUTPUT_SEQUENCE_STEP
        || frame.payload() != OUTPUT_READY_MESSAGE
    {
        return Err(refused(MicroVmStage::Handshake, MicroVmRefusal::InvalidGuestProtocol));
    }
    Ok(())
}

pub fn forward_worker_events(
    mut read: impl FnMut() -> Result<(SessionEvent, bool)>,
    mut await_close: impl FnMut() -> Result<()>,
    mut mark_residue: impl FnMut() -> Result<()>,
    sender: mpsc::Sender<Result<SessionEvent>>,
) {
    loop {
        let decoded = read();
        let (event, residue) = match decoded {
            Ok(value) => value,
            Err(error) => {
                let _ = sender.blocking_send(Err(error));
                break;
            }
        };
        if residue && let Err(error) = mark_residue() {
            let _ = sender.blocking_send(Err(error));
            break;
        }
        let terminal = matches!(event, SessionEvent::Exited { .. });
        if terminal && let Err(error) = await_close() {
            let _ = sender.blocking_send(Err(error));
            break;
        }
        if sender.blocking_send(Ok(event)).is_err() || terminal {
            break;
        }
    }
}

impl ContainedWorkerBackend for MicroVmWorkerBackend {
    fn preflight(&self, task: &GuestTask) -> WorkerResult<()> {
        task_protocol::encode_request(task).map_err(WorkerError::Operation)?;
        let config = self.config().map_err(WorkerError::Operation)?;
        config
            .artifacts
            .verify(config.architecture, &config.manifest_digest)
            .map_err(WorkerError::Operation)?;
        #[cfg(target_os = "macos")]
        crate::microvm::macos::check_virtualization_entitlement()
            .map_err(WorkerError::Operation)?;
        #[cfg(target_os = "linux")]
        {
            crate::microvm::linux::LinuxHost::check_kvm(&crate::microvm::linux::RealLinuxHost)
                .map_err(WorkerError::Operation)?;
            crate::microvm::linux::LinuxHost::check_user_namespace(
                &crate::microvm::linux::RealLinuxHost,
            )
            .map_err(WorkerError::Operation)?;
        }
        Ok(())
    }

    fn session_id(&self) -> Result<MicroVmSessionId> {
        MicroVmSessionId::try_from(AgentRunId::generate()?.to_hex())
    }

    fn start(
        &self,
        id: MicroVmSessionId,
        launch: ContainedVmLaunch,
    ) -> ContainedFuture<'_, Box<dyn ContainedWorkerSession>> {
        Box::pin(async move {
            let config = self.config()?.clone();
            let state = Arc::new(Mutex::new(WorkerVmState {
                backend: None,
                scratch: None,
                scratch_usage: ScratchUsage::NotMeasured,
                attempted_launch: false,
                cleaned: false,
                guest_residue: false,
            }));
            let mut sessions = lock(&self.sessions, &id)?;
            match sessions.entry(id.clone()) {
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(Arc::clone(&state));
                }
                std::collections::btree_map::Entry::Occupied(_) => {
                    return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::InvalidSessionId));
                }
            }
            drop(sessions);
            let stream = launch_worker_vm(&config, &id, &launch, &state)?;
            Ok(Box::new(NativeWorkerSession {
                id,
                stream: Arc::new(Mutex::new(stream)),
                events: None,
                state,
                sessions: Arc::clone(&self.sessions),
                grace: DEFAULT_STOP_GRACE,
            }) as Box<dyn ContainedWorkerSession>)
        })
    }

    fn stop_start(&self, id: MicroVmSessionId) -> ContainedFuture<'_, TeardownReport> {
        Box::pin(async move {
            let state = lock(&self.sessions, &id)?.get(&id).cloned();
            let report = match state {
                Some(state) => stop_worker_state(&state, &id, DEFAULT_STOP_GRACE)?,
                None => empty_worker_report(id.clone(), ScratchUsage::NotMeasured),
            };
            if clean(&report) {
                let _removed = lock(&self.sessions, &id)?.remove(&id);
            }
            Ok(report)
        })
    }

    fn force_stop(&self, id: &MicroVmSessionId) -> Result<()> {
        let state = lock(&self.sessions, id)?
            .get(id)
            .cloned()
            .ok_or_else(|| failed(MicroVmStage::Stop, id))?;
        let backend = lock(&state, id)?
            .backend
            .as_ref()
            .cloned()
            .ok_or_else(|| failed(MicroVmStage::Stop, id))?;
        backend.stop(DEFAULT_STOP_GRACE).map(|_| ())
    }
}

pub(super) fn launch_worker_vm(
    config: &WorkerVmConfig,
    id: &MicroVmSessionId,
    launch: &ContainedVmLaunch,
    state: &Arc<Mutex<WorkerVmState>>,
) -> Result<Box<dyn VmStream>> {
    validate_worker_mount(launch.directory(), launch.worktree(), launch.common(), launch.fence())?;
    let scratch = ScratchLayer::create(
        id,
        &config.scratch_root,
        &BaseImage::new(config.artifacts.base_disk.clone(), config.artifacts.base_disk_sha256),
        ScratchQuota::new(config.limits.scratch_bytes)?,
    )?;
    let scratch_path = scratch.scratch_path();
    let scratch_for_plan = scratch.clone();
    lock(state, id)?.scratch = Some(scratch);
    #[cfg(target_os = "macos")]
    let launch_started = Instant::now();
    let plan = config.artifacts.fresh_device_plan(
        DevicePlanRequest {
            session_id: id.clone(),
            architecture: config.architecture,
            scratch_disk: scratch_path,
            share: launch.worktree().to_path_buf(),
            resources: GuestResources {
                vcpus: config.limits.vcpus,
                memory_bytes: config.limits.memory_bytes,
                scratch_bytes: config.limits.scratch_bytes,
            },
            held_share: Some(launch.directory()),
            restored_source: None,
            fresh_scratch: None,
            read_only_share: false,
        },
        &scratch_for_plan,
    )?;
    lock(state, id)?.attempted_launch = true;
    #[cfg(target_os = "linux")]
    let backend = {
        let directory = config
            .artifacts
            .sidecar_directory
            .as_ref()
            .ok_or_else(|| refused(MicroVmStage::Artifact, MicroVmRefusal::MissingSidecar))?;
        let sidecars = crate::microvm::linux::LinuxSidecars::resolve_with_owner_policy(
            directory,
            config.architecture,
            config.artifacts.sidecar_owner_policy,
        )?;
        crate::microvm::backend::start_linux(&plan, &sidecars, &config.artifacts.runtime_directory)?
    };
    #[cfg(target_os = "macos")]
    let backend = crate::microvm::backend::start_macos(&plan, launch_started)?;
    let backend = Arc::new(backend);
    lock(state, id)?.backend = Some(Arc::clone(&backend));
    connect_worker_stream(&backend, id)
}

pub fn validate_worker_mount(
    directory: &std::fs::File,
    worktree: &Path,
    common: &Path,
    fence: u64,
) -> Result<()> {
    let held = directory
        .metadata()
        .map_err(|_| refused(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?;
    let current = std::fs::symlink_metadata(worktree)
        .map_err(|_| refused(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?;
    let git_marker = std::fs::symlink_metadata(worktree.join(LINKED_WORKTREE_GIT_MARKER))
        .map_err(|_| refused(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?;
    if !held.is_dir()
        || !current.is_dir()
        || current.file_type().is_symlink()
        || !git_marker.is_file()
        || git_marker.file_type().is_symlink()
        || held.dev() != current.dev()
        || held.ino() != current.ino()
        || worktree == common
        || fence == 0
    {
        return Err(refused(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree));
    }
    scan_held_tree(directory, held.dev(), MicroVmStage::Mount)?;
    Ok(())
}

pub fn validate_preview_snapshot_mount(directory: &std::fs::File, snapshot: &Path) -> Result<()> {
    let held = directory
        .metadata()
        .map_err(|_| refused(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?;
    let current = std::fs::symlink_metadata(snapshot)
        .map_err(|_| refused(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?;
    if !held.is_dir()
        || !current.is_dir()
        || current.file_type().is_symlink()
        || held.dev() != current.dev()
        || held.ino() != current.ino()
    {
        return Err(refused(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree));
    }
    scan_held_tree(directory, held.dev(), MicroVmStage::Mount)?;
    Ok(())
}

pub fn connect_worker_stream(
    backend: &BackendHandle,
    id: &MicroVmSessionId,
) -> Result<Box<dyn VmStream>> {
    connect_guest_stream(backend, id, TASK_CONNECT_WAIT)
}

#[cfg(feature = "test-support")]
pub fn connect_worker_stream_with_wait_for_test(
    backend: &BackendHandle,
    id: &MicroVmSessionId,
    wait: Duration,
) -> Result<Box<dyn VmStream>> {
    connect_guest_stream(backend, id, wait)
}

pub fn connect_session_stream(
    backend: &BackendHandle,
    id: &MicroVmSessionId,
) -> Result<Box<dyn VmStream>> {
    connect_guest_stream(backend, id, SESSION_CONNECT_WAIT)
}

pub(super) fn connect_guest_stream(
    backend: &BackendHandle,
    _id: &MicroVmSessionId,
    wait: Duration,
) -> Result<Box<dyn VmStream>> {
    let started = Instant::now();
    loop {
        match backend.connect_vsock(RELAY_PORT) {
            Ok(stream) => return Ok(stream),
            Err(error @ Error::MicroVmFailed { stage: MicroVmStage::Stream, .. }) => {
                if started.elapsed() >= wait {
                    return Err(error);
                }
                std::thread::sleep(TASK_CONNECT_POLL.min(wait.saturating_sub(started.elapsed())));
                if started.elapsed() >= wait {
                    return Err(error);
                }
            }
            Err(error) => return Err(error),
        }
    }
}

pub(super) fn empty_worker_report(
    id: MicroVmSessionId,
    scratch_usage: ScratchUsage,
) -> TeardownReport {
    TeardownReport {
        session_id: id,
        scratch_usage,
        guest_stopped: true,
        sidecars_reaped: true,
        mounts_released: true,
        overlay_removed: true,
        residue: Vec::new(),
    }
}

pub(super) fn scratch_usage(usage: Result<u64>) -> ScratchUsage {
    match usage {
        Ok(bytes) => ScratchUsage::Measured(bytes),
        Err(_) => ScratchUsage::Unavailable,
    }
}

pub(super) fn stop_worker_state(
    state: &Arc<Mutex<WorkerVmState>>,
    id: &MicroVmSessionId,
    grace: Duration,
) -> Result<TeardownReport> {
    #[cfg(target_os = "macos")]
    {
        stop_worker_state_with_cleanup(
            state,
            id,
            grace,
            crate::microvm::backend::stop_failed_macos_boot,
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        stop_worker_state_with_cleanup(state, id, grace)
    }
}

pub(super) fn stop_worker_state_with_cleanup(
    state: &Arc<Mutex<WorkerVmState>>,
    id: &MicroVmSessionId,
    grace: Duration,
    #[cfg(target_os = "macos")] cleanup: impl Fn(&MicroVmSessionId) -> Result<bool>,
) -> Result<TeardownReport> {
    let (backend, guest_residue, attempted_launch) = {
        let state = lock(state, id)?;
        if state.cleaned {
            return report_result(empty_worker_report(id.clone(), state.scratch_usage));
        }
        (state.backend.as_ref().cloned(), state.guest_residue, state.attempted_launch)
    };
    #[cfg(not(target_os = "macos"))]
    if attempted_launch && backend.is_none() {
        return Err(Error::MicroVmTeardown {
            session_id: id.clone(),
            residue: vec![residue_item(ResidueKind::VmProcess, id)],
        });
    }
    if let Some(backend) = backend {
        if let Err(error) = stop_backend(&backend, grace) {
            if guest_residue {
                return Err(Error::MicroVmTeardown {
                    session_id: id.clone(),
                    residue: vec![residue_item(ResidueKind::VmProcess, id)],
                });
            }
            return Err(error);
        }
        lock(state, id)?.backend = None;
    }
    #[cfg(target_os = "macos")]
    if attempted_launch {
        cleanup(id).map_err(|_| Error::MicroVmTeardown {
            session_id: id.clone(),
            residue: vec![
                residue_item(ResidueKind::VmProcess, id),
                residue_item(ResidueKind::Overlay, id),
            ],
        })?;
    }
    let scratch = { lock(state, id)?.scratch.take() };
    let mut residue = Vec::new();
    let mut overlay_removed = true;
    if let Some(scratch) = scratch {
        let usage = scratch_usage(scratch.used_bytes());
        lock(state, id)?.scratch_usage = usage;
        let discarded = scratch.discard()?;
        overlay_removed = discarded.is_empty();
        residue.extend(discarded);
    }
    if !overlay_removed {
        return Err(Error::MicroVmTeardown { session_id: id.clone(), residue });
    }
    lock(state, id)?.cleaned = true;
    let mut report = empty_worker_report(id.clone(), lock(state, id)?.scratch_usage);
    report.residue = residue;
    report_result(report)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn stop_failed_worker_launch_for_test(scratch: ScratchLayer) -> Result<TeardownReport> {
    let id = scratch.session_id().clone();
    let state = Arc::new(Mutex::new(WorkerVmState {
        backend: None,
        scratch: Some(scratch),
        scratch_usage: ScratchUsage::NotMeasured,
        attempted_launch: true,
        cleaned: false,
        guest_residue: false,
    }));
    stop_worker_state(&state, &id, DEFAULT_STOP_GRACE)
}

#[cfg(all(feature = "test-support", target_os = "macos"))]
pub fn stop_worker_with_backend_for_test(
    id: &MicroVmSessionId,
    backend: BackendHandle,
    cleanup_fails: bool,
) -> (bool, Result<TeardownReport>) {
    let state = Arc::new(Mutex::new(WorkerVmState {
        backend: Some(Arc::new(backend)),
        scratch: None,
        scratch_usage: ScratchUsage::NotMeasured,
        attempted_launch: true,
        cleaned: false,
        guest_residue: false,
    }));
    let called = AtomicBool::new(false);
    let result = stop_worker_state_with_cleanup(&state, id, DEFAULT_STOP_GRACE, |session_id| {
        called.store(true, Ordering::SeqCst);
        if cleanup_fails {
            Err(Error::MicroVmFailed {
                stage: MicroVmStage::Stop,
                session_id: session_id.clone(),
                cause: None,
            })
        } else {
            Ok(true)
        }
    });
    (called.load(Ordering::SeqCst), result)
}
