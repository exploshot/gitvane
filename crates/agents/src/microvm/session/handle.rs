use super::*;

pub(super) struct SessionInner {
    pub(super) description: SessionDescription,
    pub(super) repository_id: String,
    pub(super) fence: RepositoryLeaseFence,
    pub(super) worktree_path: PathBuf,
    pub(super) limits: ResourceLimits,
    pub(super) backend: Arc<BackendHandle>,
    pub(super) artifacts: Mutex<Option<SessionArtifacts>>,
    pub(super) share: Mutex<Option<Arc<WorktreeShare>>>,
    pub(super) scratch: Mutex<Option<ScratchLayer>>,
    pub(super) services: SessionServices,
    pub(super) runtime: tokio::runtime::Handle,
    pub(super) nonce: [u8; HOST_NONCE_BYTES],
    pub(super) egress_revision: u64,
    pub(super) validator: Mutex<GuestFrameValidator>,
    pub(super) event_tx: mpsc::Sender<SessionEvent>,
    pub(super) socket_stalled_slot: Mutex<Option<mpsc::OwnedPermit<SessionEvent>>>,
    pub(super) flow_limit_slots: Mutex<Vec<mpsc::OwnedPermit<SessionEvent>>>,
    pub(super) exit_slot: Mutex<Option<mpsc::OwnedPermit<SessionEvent>>>,
    pub(super) sequence: AtomicU64,
    pub(super) output_bytes: AtomicU64,
    pub(super) stdin_closed: AtomicBool,
    pub(super) stopping: Arc<AtomicBool>,
    pub(super) terminal_event: AtomicBool,
    pub(super) event_lock: Mutex<()>,
    pub(super) egress_send_lock: Mutex<()>,
    pub(super) exit: Mutex<Option<GuestExit>>,
    pub(super) first_host_failure: Mutex<Option<HostFailureCause>>,
    pub(super) diagnostic_failure: Mutex<Option<HostFailureCause>>,
    pub(super) report: Mutex<Option<TeardownReport>>,
    pub(super) stop_lock: tokio::sync::Mutex<()>,
    pub(super) worktree_scan_lock: Arc<tokio::sync::RwLock<()>>,
    pub(super) traffic_lock: Arc<tokio::sync::Mutex<()>>,
    pub(super) status_tx: watch::Sender<RunnerLiveness>,
    pub(super) stopped_tx: watch::Sender<bool>,
    pub(super) profile_cli: Mutex<Option<String>>,
    pub(super) guest_mcp_servers: Mutex<BTreeSet<String>>,
}

pub struct MicroVmSession {
    pub(super) inner: Arc<SessionInner>,
    pub(super) restored_environment: bool,
}

#[derive(Debug)]
pub struct GuestTaskResult {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_code: i32,
}

pub(super) enum GuestTaskCompletion {
    Exited(GuestTaskResult),
    TimedOut,
}

impl MicroVmSession {
    pub async fn start(
        spec: SessionSpec,
        services: SessionServices,
    ) -> Result<(Self, SessionEvents)> {
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|_| failed(MicroVmStage::Preflight, &spec.description.session_id))?;
        let preflight_id = spec.description.session_id.clone();
        let (preflight_services, preflight_runtime) = (services.clone(), runtime.clone());
        let (mut guard, mut spec, verified) = tokio::task::spawn_blocking(move || {
            let share = WorktreeShare::prepare(&spec.worktree, &spec.active_checkout, spec.fence)?;
            let mut guard = StartupGuard::new(&spec, preflight_services, preflight_runtime, share);
            let verified = (|| {
                guard.services.backend.verify_artifacts(&spec)?;
                guard.services.backend.verify_host(&spec)?;
                guard.services.backend.verify_sandbox(&spec)?;
                guard.scratch = Some(ScratchLayer::create(
                    &spec.description.session_id,
                    &spec.scratch_root,
                    &BaseImage::new(
                        spec.artifacts.base_disk.clone(),
                        spec.artifacts.base_disk_sha256,
                    ),
                    ScratchQuota::new(spec.physical_scratch_bytes)?,
                )?);
                Ok(())
            })();
            Ok::<_, Error>((guard, spec, verified))
        })
        .await
        .map_err(|_| failed(MicroVmStage::Preflight, &preflight_id))??;
        if let Err(error) = verified {
            return guard.abort(error).await;
        }
        let restored_source = if let Some((cache, selected)) = spec.restored_environment.as_ref() {
            let restored = guard
                .scratch
                .as_ref()
                .ok_or_else(|| failed(MicroVmStage::Preflight, &preflight_id))?
                .restore_environment(cache, selected);
            match restored {
                Ok(restored) => restored,
                Err(error) => return guard.abort(error).await,
            }
        } else {
            None
        };
        if restored_source.is_none() {
            spec.restored_environment = None;
        }
        spec.restored_source = restored_source;
        let scratch_path = guard.scratch_path()?;
        let Ok(worktree_identity) = serde_json::to_string(&spec.worktree) else {
            return guard.abort(failed(MicroVmStage::Preflight, &preflight_id)).await;
        };
        let record = NewMicroVmRecord {
            session: spec.description.clone(),
            run_fence: spec.fence.get(),
            sidecar_digest: spec.artifacts.sidecar_digest.clone(),
            process_identity: format!("{RECORD_IDENTITY_PREFIX}{}", spec.description.session_id),
            scratch_path,
            worktree_identity,
            user_layer: spec.artifacts.user_layer.clone(),
        };
        if let Err(error) = guard.persist(services.records.preparing(record)).await {
            return guard.abort(error).await;
        }
        #[cfg(target_os = "macos")]
        {
            let Ok(backend_identity) = current_process_identity_json() else {
                return guard.abort(failed(MicroVmStage::Boot, &spec.description.session_id)).await;
            };
            let Ok(identity) = serde_json::to_string(&PersistedRecoveryIdentity {
                session_id: spec.description.session_id.as_str().to_owned(),
                run_fence: spec.fence.get(),
                backend: backend_identity,
                backend_exited: false,
            }) else {
                return guard.abort(failed(MicroVmStage::Boot, &spec.description.session_id)).await;
            };
            if let Err(error) = guard
                .persist(
                    services
                        .records
                        .process_identity(spec.description.session_id.clone(), identity),
                )
                .await
            {
                return guard.abort(error).await;
            }
        }
        if let Err(error) = guard
            .persist(services.records.transition(
                spec.description.session_id.clone(),
                MicroVmState::Preparing,
                MicroVmState::Booting,
            ))
            .await
        {
            return guard.abort(error).await;
        }
        let launch_id = spec.description.session_id.clone();
        let launched = tokio::task::spawn_blocking(move || {
            let result = guard.launch(&mut spec);
            (guard, spec, result)
        })
        .await
        .map_err(|_| failed(MicroVmStage::Boot, &launch_id))?;
        let (mut guard, spec, launched) = launched;
        let restored_environment = spec.restored_source.is_some();
        let backend = match launched {
            Ok(backend) => backend,
            Err(error) => return guard.abort(error).await,
        };
        let identity_backend = Arc::clone(&backend);
        let identity =
            match tokio::task::spawn_blocking(move || identity_backend.recovery_identity())
                .await
                .map_err(|_| failed(MicroVmStage::Boot, &spec.description.session_id))
                .and_then(|result| result)
            {
                Ok(identity) => identity,
                Err(error) => return guard.abort(error).await,
            };
        if let Some(identity) = identity {
            let Ok(identity) = serde_json::to_string(&PersistedRecoveryIdentity {
                session_id: spec.description.session_id.as_str().to_owned(),
                run_fence: spec.fence.get(),
                backend: identity,
                backend_exited: false,
            }) else {
                return guard.abort(failed(MicroVmStage::Boot, &spec.description.session_id)).await;
            };
            if let Err(error) = guard
                .persist(
                    services
                        .records
                        .process_identity(spec.description.session_id.clone(), identity),
                )
                .await
            {
                return guard.abort(error).await;
            }
        }
        let mut nonce = [0_u8; HOST_NONCE_BYTES];
        if getrandom::fill(&mut nonce).is_err() {
            return guard
                .abort(failed(MicroVmStage::Handshake, &spec.description.session_id))
                .await;
        }
        let handshake_transport = Arc::clone(&services.transport);
        let handshake_backend = Arc::clone(&backend);
        let handshake_description = spec.description.clone();
        let mount_identity = match guard
            .share
            .as_ref()
            .ok_or_else(|| refused(MicroVmStage::Mount, MicroVmRefusal::ShareMountMismatch))
            .and_then(WorktreeShare::mount_identity)
        {
            Ok(identity) => identity,
            Err(error) => return guard.abort(error).await,
        };
        let binding = backend.share_binding();
        guard.challenge = if binding == ShareBinding::GuestAttestation {
            match guard
                .share
                .as_ref()
                .ok_or_else(|| refused(MicroVmStage::Mount, MicroVmRefusal::ShareMountMismatch))
                .and_then(|share| share.challenge(&nonce))
            {
                Ok(challenge) => Some(challenge),
                Err(error) => return guard.abort(error).await,
            }
        } else {
            None
        };
        let handshake = tokio::task::spawn_blocking(move || {
            handshake_transport.handshake(
                &handshake_backend,
                &handshake_description,
                &nonce,
                &mount_identity,
            )
        })
        .await
        .map_err(|_| failed(MicroVmStage::Handshake, &spec.description.session_id))
        .and_then(|result| result)
        .and_then(|handshake| {
            handshake.verify(
                &spec.description.session_id,
                &nonce,
                spec.description.guest_manifest_sha256(),
            )?;
            if binding == ShareBinding::GuestAttestation {
                let expected = guard.challenge.as_ref().ok_or_else(|| {
                    refused(MicroVmStage::Mount, MicroVmRefusal::ShareMountMismatch)
                })?;
                handshake.verify_mount_root(expected.expected())?;
            }
            Ok(())
        });
        if let Some(challenge) = guard.challenge.as_mut() {
            if let Err(error) = challenge.remove() {
                return guard.abort(error).await;
            }
            guard.challenge = None;
        }
        let cleared = guard
            .share
            .as_mut()
            .ok_or_else(|| refused(MicroVmStage::Mount, MicroVmRefusal::ShareMountMismatch))
            .and_then(WorktreeShare::clear_mount_identity);
        if let Err(error) = handshake.and(cleared) {
            return guard.abort(error).await;
        }
        if let Err(error) = backend.record_boot_event(BootTraceKind::HandshakeAccepted) {
            return guard.abort(error).await;
        }
        let capability = match services.gateway.issue(
            &spec.description.session_id,
            &nonce,
            spec.egress_revision,
            spec.egress_account_id.as_ref(),
        ) {
            Ok(capability) => capability,
            Err(error) => return guard.abort(error).await,
        };
        guard.gateway_issued = true;
        if let Err(error) =
            services.gateway.bind_run(&spec.description.session_id, spec.description.run_id)
        {
            return guard.abort(error).await;
        }
        if let Some((setup_hosts, agent_hosts)) = spec.network_policy.as_ref()
            && let Err(error) = services.gateway.switch_policy(
                &spec.description.session_id,
                &spec.worktree.repository_id,
                setup_hosts,
                agent_hosts,
                false,
            )
        {
            return guard.abort(error).await;
        }
        if capability.is_empty()
            || capability.len()
                > FrameLimits::default().max_payload_bytes() - CONTROL_CAPABILITY.len()
        {
            return guard
                .abort(refused(MicroVmStage::Egress, MicroVmRefusal::InvalidGuestProtocol))
                .await;
        }
        let mut payload = Vec::with_capacity(CONTROL_CAPABILITY.len() + capability.len());
        payload.extend_from_slice(CONTROL_CAPABILITY);
        payload.extend_from_slice(&capability);
        let installed = GuestFrame::new(
            GuestChannel::Control,
            spec.description.session_id.clone(),
            nonce,
            OUTPUT_SEQUENCE_START,
            payload,
            FrameLimits::default(),
        );
        let frame = match installed {
            Ok(frame) => frame,
            Err(error) => return guard.abort(error).await,
        };
        let transport = Arc::clone(&services.transport);
        let installed = tokio::task::spawn_blocking(move || transport.send(frame))
            .await
            .map_err(|_| failed(MicroVmStage::Egress, &spec.description.session_id))
            .and_then(|result| result);
        if let Err(error) = installed {
            return guard.abort(error).await;
        }
        let egress_transport = Arc::clone(&services.transport);
        let egress_backend = Arc::clone(&backend);
        let egress_id = spec.description.session_id.clone();
        let egress_started = tokio::task::spawn_blocking(move || {
            egress_transport.start_egress(&egress_backend, &egress_id, nonce, &capability)
        })
        .await
        .map_err(|_| failed(MicroVmStage::Egress, &spec.description.session_id))
        .and_then(|result| result);
        if let Err(error) = egress_started {
            return guard.abort(error).await;
        }
        if let Some(profile) = &spec.selected_cli_profile {
            let frame = match GuestFrame::new(
                GuestChannel::Control,
                spec.description.session_id.clone(),
                nonce,
                PROFILE_SEQUENCE,
                profile.install_payload(),
                FrameLimits::default(),
            ) {
                Ok(frame) => frame,
                Err(error) => return guard.abort(error).await,
            };
            guard.profile_cli = Some(profile.cli.clone());
            guard.profile_nonce = Some(nonce);
            let transport = Arc::clone(&services.transport);
            let id = spec.description.session_id.clone();
            let acknowledged = tokio::time::timeout(
                PROFILE_INSTALL_TIMEOUT,
                tokio::task::spawn_blocking(move || transport.exchange(frame)),
            )
            .await
            .map_err(|_| failed(MicroVmStage::Handshake, &id))
            .and_then(|result| result.map_err(|_| failed(MicroVmStage::Handshake, &id)))
            .and_then(|result| result)
            .and_then(|frame| {
                verify_profile_ack(
                    &frame,
                    &id,
                    &nonce,
                    CONTROL_PROFILE_INSTALLED,
                    &profile.cli,
                    PROFILE_SEQUENCE,
                )
            });
            if let Err(error) = acknowledged {
                return guard.abort(error).await;
            }
        }
        if let Err(error) = guard
            .persist(services.records.transition(
                spec.description.session_id.clone(),
                MicroVmState::Booting,
                MicroVmState::Ready,
            ))
            .await
        {
            return guard.abort(error).await;
        }
        let profile_cli = guard.profile_cli.clone();
        let (event_tx, events) = mpsc::channel(EVENT_QUEUE_CAPACITY);
        let socket_stalled_slot = event_tx
            .clone()
            .try_reserve_owned()
            .map_err(|_| failed(MicroVmStage::Stream, &spec.description.session_id))?;
        let mut flow_limit_slots = Vec::with_capacity(FLOW_LIMIT_EVENT_RESERVATION);
        for _ in 0..FLOW_LIMIT_EVENT_RESERVATION {
            flow_limit_slots.push(
                event_tx
                    .clone()
                    .try_reserve_owned()
                    .map_err(|_| failed(MicroVmStage::Stream, &spec.description.session_id))?,
            );
        }
        let mut egress_decision_slots = Vec::with_capacity(MAX_PENDING_EGRESS_REQUESTS);
        for _ in 0..MAX_PENDING_EGRESS_REQUESTS {
            egress_decision_slots.push(
                event_tx
                    .clone()
                    .try_reserve_owned()
                    .map_err(|_| failed(MicroVmStage::Stream, &spec.description.session_id))?,
            );
        }
        let exit_slot = event_tx
            .clone()
            .try_reserve_owned()
            .map_err(|_| failed(MicroVmStage::Stream, &spec.description.session_id))?;
        let (share, scratch, backend) = guard.finish()?;
        let (status_tx, _) = watch::channel(RunnerLiveness::Alive);
        let (stopped_tx, _) = watch::channel(false);
        let mut description = spec.description;
        description.state = MicroVmState::Ready;
        retain_base_view_lease(&description.session_id, spec.artifacts.base_view_lease());
        let validator = GuestFrameValidator::new(description.session_id.clone(), nonce);
        let inner = Arc::new(SessionInner {
            description,
            repository_id: spec.worktree.repository_id,
            fence: spec.fence,
            worktree_path: spec.worktree.canonical_path,
            limits: spec.limits,
            backend,
            artifacts: Mutex::new(Some(spec.artifacts)),
            share: Mutex::new(Some(Arc::new(share))),
            scratch: Mutex::new(Some(scratch)),
            services,
            runtime,
            nonce,
            egress_revision: spec.egress_revision,
            validator: Mutex::new(validator),
            event_tx,
            socket_stalled_slot: Mutex::new(Some(socket_stalled_slot)),
            flow_limit_slots: Mutex::new(flow_limit_slots),
            exit_slot: Mutex::new(Some(exit_slot)),
            sequence: AtomicU64::new(if profile_cli.is_some() {
                PROFILE_SEQUENCE
            } else {
                OUTPUT_SEQUENCE_START
            }),
            output_bytes: AtomicU64::new(0),
            stdin_closed: AtomicBool::new(false),
            stopping: Arc::new(AtomicBool::new(false)),
            terminal_event: AtomicBool::new(false),
            event_lock: Mutex::new(()),
            egress_send_lock: Mutex::new(()),
            exit: Mutex::new(None),
            first_host_failure: Mutex::new(None),
            diagnostic_failure: Mutex::new(None),
            report: Mutex::new(None),
            stop_lock: tokio::sync::Mutex::new(()),
            worktree_scan_lock: Arc::new(tokio::sync::RwLock::new(())),
            traffic_lock: Arc::new(tokio::sync::Mutex::new(())),
            status_tx,
            stopped_tx,
            profile_cli: Mutex::new(profile_cli),
            guest_mcp_servers: Mutex::new(BTreeSet::new()),
        });
        tokio::spawn(monitor(Arc::clone(&inner), egress_decision_slots));
        Ok((Self { inner, restored_environment }, events))
    }

    pub fn description(&self) -> &SessionDescription {
        &self.inner.description
    }

    pub fn vm_start_timing(&self) -> Option<VmStartTiming> {
        self.inner.backend.start_timing()
    }

    pub fn switch_network_policy(
        &self,
        setup_hosts: &[String],
        agent_hosts: &[String],
    ) -> Result<()> {
        self.inner.services.gateway.switch_policy(
            &self.inner.description.session_id,
            &self.inner.repository_id,
            setup_hosts,
            agent_hosts,
            true,
        )
    }

    pub(super) async fn install_profile(&self, profile: SelectedCliProfile) -> Result<()> {
        let _traffic = Arc::clone(&self.inner.traffic_lock).lock_owned().await;
        let id = &self.inner.description.session_id;
        if self.inner.stopping.load(Ordering::Acquire)
            || lock(&self.inner.profile_cli, id)?.is_some()
        {
            return Err(failed(MicroVmStage::Handshake, id));
        }
        let sequence = self.inner.next_sequence()?;
        let frame = GuestFrame::new(
            GuestChannel::Control,
            id.clone(),
            self.inner.nonce,
            sequence,
            profile.install_payload(),
            FrameLimits::default(),
        )?;
        let transport = Arc::clone(&self.inner.services.transport);
        let expected_id = id.clone();
        let reply = tokio::time::timeout(
            PROFILE_INSTALL_TIMEOUT,
            tokio::task::spawn_blocking(move || transport.exchange(frame)),
        )
        .await
        .map_err(|_| failed(MicroVmStage::Handshake, &expected_id))?
        .map_err(|_| failed(MicroVmStage::Handshake, &expected_id))??;
        verify_profile_ack(
            &reply,
            id,
            &self.inner.nonce,
            CONTROL_PROFILE_INSTALLED,
            &profile.cli,
            sequence,
        )?;
        *lock(&self.inner.profile_cli, id)? = Some(profile.cli.clone());
        Ok(())
    }

    pub(super) async fn publish_environment(
        &self,
        cache: Arc<AgentEnvironmentCache>,
        key: String,
    ) -> Result<()> {
        let id = &self.inner.description.session_id;
        let scratch = lock(&self.inner.scratch, id)?
            .as_ref()
            .ok_or_else(|| failed(MicroVmStage::Stream, id))?
            .clone();
        tokio::task::spawn_blocking(move || scratch.publish_environment(&cache, &key))
            .await
            .map_err(|_| failed(MicroVmStage::Stream, id))?
    }

    pub async fn launch_guest_task(&self, task: &GuestTask) -> Result<()> {
        let request = task_protocol::encode_request(task)?;
        self.launch_guest_request(request, GuestStdinMode::Interactive, None).await
    }

    pub async fn run_guest_task(&self, task: &GuestTask) -> Result<GuestTaskResult> {
        let request = task_protocol::encode_request(task)?;
        self.run_guest_task_request(
            request,
            task.limits().max_runtime,
            None,
            GuestStdinMode::Interactive,
        )
        .await
    }

    #[cfg(feature = "test-support")]
    pub fn console_tail_for_test(&self) -> Result<Option<Vec<u8>>> {
        self.inner.backend.console_tail()
    }

    #[cfg(feature = "test-support")]
    pub async fn run_guest_cli_for_test(
        &self,
        command: &GuestCommandSpec,
    ) -> Result<GuestTaskResult> {
        let (request, descriptor) = self.prepare_cli_request(command.clone(), false).await?;
        self.run_guest_task_request(
            request,
            self.inner.limits.runtime,
            descriptor,
            command.stdin_mode,
        )
        .await
    }

    pub(super) async fn run_guest_task_request(
        &self,
        request: Vec<u8>,
        runtime: Duration,
        bundle_descriptor: Option<crate::conflict_delivery::ConflictBundleFile>,
        stdin_mode: GuestStdinMode,
    ) -> Result<GuestTaskResult> {
        let traffic = Arc::clone(&self.inner.traffic_lock).lock_owned().await;
        if self.inner.stopping.load(Ordering::Acquire)
            || lock(&self.inner.report, &self.inner.description.session_id)?.is_some()
        {
            return Err(failed(MicroVmStage::Stream, &self.inner.description.session_id));
        }
        lock(&self.inner.share, &self.inner.description.session_id)?
            .as_ref()
            .ok_or_else(|| refused(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?
            .revalidate()?;
        let backend = Arc::clone(&self.inner.backend);
        let flight_inner = Arc::clone(&self.inner);
        let id = self.inner.description.session_id.clone();
        let deadline = runtime.saturating_add(task_protocol::FRAME_DRAIN);
        let flight_id = id.clone();
        let flight = tokio::spawn(async move {
            let connect_id = id.clone();
            let mut stream =
                tokio::task::spawn_blocking(move || connect_worker_stream(&backend, &connect_id))
                    .await
                    .map_err(|_| failed(MicroVmStage::Stream, &id))??;
            let mut cancel_stream =
                stream.try_clone_stream().map_err(|_| failed(MicroVmStage::Stream, &id))?;
            let task_id = id.clone();
            let worker_inner = Arc::clone(&flight_inner);
            let mut worker = tokio::task::spawn_blocking(move || {
                stream.write_all(&request).map_err(|_| failed(MicroVmStage::Stream, &id))?;
                let mut protocol =
                    GuestTaskProtocol::new().with_bundle_descriptor(bundle_descriptor);
                let end = Instant::now() + deadline;
                protocol.acknowledge_until(&mut stream, end)?;
                if stdin_mode == GuestStdinMode::ClosedAfterPayload {
                    worker_inner.services.transport.close_stdin(worker_inner.next_sequence()?)?;
                    worker_inner.stdin_closed.store(true, Ordering::Release);
                }
                let mut stdout = Vec::new();
                let mut stderr = Vec::new();
                loop {
                    let frame = task_protocol::read_event_frame(&mut stream, end)?;
                    if task_protocol::is_timeout_frame(&frame) {
                        task_protocol::await_close(&mut stream, end)?;
                        return Ok(GuestTaskCompletion::TimedOut);
                    }
                    let (event, residue) = protocol.decode_event(&frame)?;
                    match event {
                        SessionEvent::Stdout { bytes, .. } => {
                            stdout.extend_from_slice(bytes.as_slice())
                        }
                        SessionEvent::Stderr { bytes, .. } => {
                            stderr.extend_from_slice(bytes.as_slice())
                        }
                        SessionEvent::Exited { outcome: GuestExit::Code { code }, .. }
                            if !residue =>
                        {
                            task_protocol::await_close(&mut stream, end)?;
                            return Ok(GuestTaskCompletion::Exited(GuestTaskResult {
                                stdout,
                                stderr,
                                exit_code: code,
                            }));
                        }
                        SessionEvent::Exited { outcome: GuestExit::Signal { signal }, .. }
                            if !residue =>
                        {
                            let exit_code =
                                SIGNAL_EXIT_BASE.checked_add(signal).ok_or_else(|| {
                                    refused(
                                        MicroVmStage::Stream,
                                        MicroVmRefusal::InvalidGuestProtocol,
                                    )
                                })?;
                            task_protocol::await_close(&mut stream, end)?;
                            return Ok(GuestTaskCompletion::Exited(GuestTaskResult {
                                stdout,
                                stderr,
                                exit_code,
                            }));
                        }
                        SessionEvent::Exited { .. }
                        | SessionEvent::OutputTruncated { .. }
                        | SessionEvent::OutputFrameLimitExceeded { .. } => {
                            return Err(refused(
                                MicroVmStage::Stream,
                                MicroVmRefusal::InvalidGuestProtocol,
                            ));
                        }
                        _ => {}
                    }
                }
            });
            let result = match tokio::time::timeout(deadline, &mut worker).await {
                Ok(completed) => completed.map_err(|_| failed(MicroVmStage::Stream, &task_id))?,
                Err(_) => {
                    let mut cancellation = tokio::task::spawn_blocking(move || {
                        task_protocol::write_cancel(&mut cancel_stream)
                    });
                    let sent =
                        tokio::time::timeout(task_protocol::FRAME_DRAIN, &mut cancellation).await;
                    let cancelled = match sent {
                        Ok(Ok(result)) => result,
                        Ok(Err(_)) => Err(failed(MicroVmStage::Stream, &task_id)),
                        Err(_) => {
                            flight_inner.stopping.store(true, Ordering::Release);
                            let backend = Arc::clone(&flight_inner.backend);
                            tokio::spawn(async move {
                                let _traffic = traffic;
                                let _ = tokio::task::spawn_blocking(move || {
                                    backend.stop(DEFAULT_STOP_GRACE)
                                })
                                .await;
                                let _ = cancellation.await;
                                let _ = worker.await;
                            });
                            return Err(refused(
                                MicroVmStage::Stream,
                                MicroVmRefusal::GuestTaskTimedOut,
                            ));
                        }
                    };
                    let acknowledged =
                        tokio::time::timeout(task_protocol::FRAME_DRAIN, &mut worker).await;
                    if !matches!(
                        acknowledged,
                        Ok(Ok(Ok(GuestTaskCompletion::Exited(_) | GuestTaskCompletion::TimedOut)))
                    ) {
                        flight_inner.stopping.store(true, Ordering::Release);
                        let backend = Arc::clone(&flight_inner.backend);
                        tokio::spawn(async move {
                            let _traffic = traffic;
                            let _ = tokio::task::spawn_blocking(move || {
                                backend.stop(DEFAULT_STOP_GRACE)
                            })
                            .await;
                            let _ = worker.await;
                        });
                        let timeout =
                            refused(MicroVmStage::Stream, MicroVmRefusal::GuestTaskTimedOut);
                        return Err(match cancelled {
                            Ok(()) => timeout,
                            Err(send_error) => timeout.with_cleanup(send_error),
                        });
                    }
                    let timeout = refused(MicroVmStage::Stream, MicroVmRefusal::GuestTaskTimedOut);
                    return Err(match cancelled {
                        Ok(()) => timeout,
                        Err(send_error) => timeout.with_cleanup(send_error),
                    });
                }
            };
            match result {
                Ok(GuestTaskCompletion::Exited(result)) => Ok(result),
                Ok(GuestTaskCompletion::TimedOut) => {
                    Err(refused(MicroVmStage::Stream, MicroVmRefusal::GuestTaskTimedOut))
                }
                Err(error) => {
                    flight_inner.stopping.store(true, Ordering::Release);
                    let backend = Arc::clone(&flight_inner.backend);
                    let cleanup =
                        tokio::task::spawn_blocking(move || backend.stop(DEFAULT_STOP_GRACE))
                            .await
                            .map_err(|_| failed(MicroVmStage::Stop, &task_id))
                            .and_then(|result| result.map(|_| ()));
                    match cleanup {
                        Ok(()) => Err(error),
                        Err(cleanup) => Err(error.with_cleanup(cleanup)),
                    }
                }
            }
        });
        flight.await.map_err(|_| failed(MicroVmStage::Stream, &flight_id))?
    }

    pub fn scratch_used_bytes(&self) -> Result<u64> {
        let id = &self.inner.description.session_id;
        let scratch = lock(&self.inner.scratch, id)?;
        scratch.as_ref().ok_or_else(|| failed(MicroVmStage::Stop, id))?.used_bytes()
    }

    pub fn record_egress_denial(&self, host: EgressHost, reason: EgressDenyReason) -> Result<()> {
        let _guard = lock(&self.inner.event_lock, &self.inner.description.session_id)?;
        if self.inner.stopping.load(Ordering::Acquire) {
            return Err(failed(MicroVmStage::Egress, &self.inner.description.session_id));
        }
        if self.inner.absorb_egress_after_exit(true)? {
            return Ok(());
        }
        if self.inner.event_tx.capacity() <= OUTPUT_EVENT_RESERVATION {
            return Err(failed(MicroVmStage::Egress, &self.inner.description.session_id));
        }
        let sequence = self.inner.next_sequence()?;
        self.inner
            .event_tx
            .try_send(SessionEvent::EgressDenied { sequence, host, reason })
            .map_err(|_| failed(MicroVmStage::Egress, &self.inner.description.session_id))
    }

    pub fn into_run_handle(self, events: SessionEvents, attempt: RunAttempt) -> Result<RunHandle> {
        Arc::new(self).into_run_handle_with_guest(events, attempt, None)
    }

    pub(super) fn into_run_handle_with_guest(
        self: Arc<Self>,
        events: SessionEvents,
        attempt: RunAttempt,
        guest_mcp: Option<GuestMcpRun>,
    ) -> Result<RunHandle> {
        let run_id = self.inner.description.run_id;
        let status = self.inner.status_tx.subscribe();
        RunHandle::micro_vm(
            run_id,
            attempt,
            Box::new(RunnerVmHandle {
                session: self,
                guest_mcp,
                status,
                events: Mutex::new(Some(events)),
            }),
        )
    }

    pub async fn write_stdin(&self, bytes: &[u8]) -> Result<()> {
        if bytes.len() > FrameLimits::default().max_payload_bytes() {
            return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
        }
        let _traffic = self.inner.traffic_lock.lock().await;
        if self.inner.stdin_closed.load(Ordering::Acquire)
            || self.inner.stopping.load(Ordering::Acquire)
            || lock(&self.inner.report, &self.inner.description.session_id)?.is_some()
        {
            return Err(failed(MicroVmStage::Stream, &self.inner.description.session_id));
        }
        let frame = GuestFrame::new(
            GuestChannel::Stdio(StdioChannel::Stdin),
            self.inner.description.session_id.clone(),
            self.inner.nonce,
            self.inner.next_sequence()?,
            bytes.to_vec(),
            FrameLimits::default(),
        )?;
        let transport = Arc::clone(&self.inner.services.transport);
        let id = self.inner.description.session_id.clone();
        tokio::task::spawn_blocking(move || transport.send(frame))
            .await
            .map_err(|_| failed(MicroVmStage::Stream, &id))?
    }

    pub async fn close_stdin(&self) -> Result<()> {
        let _traffic = self.inner.traffic_lock.lock().await;
        if !self.inner.stdin_closed.load(Ordering::Acquire) {
            let sequence = self.inner.next_sequence()?;
            let transport = Arc::clone(&self.inner.services.transport);
            let id = self.inner.description.session_id.clone();
            tokio::task::spawn_blocking(move || transport.close_stdin(sequence))
                .await
                .map_err(|_| failed(MicroVmStage::Stream, &id))??;
            self.inner.stdin_closed.store(true, Ordering::Release);
        }
        Ok(())
    }

    pub async fn open_host_mcp_channel(
        &self,
        run_id: AgentRunId,
        fence: RepositoryLeaseFence,
        port: u32,
    ) -> Result<McpHostChannel> {
        if run_id != self.inner.description.run_id
            || fence != self.inner.fence
            || port != RELAY_PORT
        {
            return Err(refused(MicroVmStage::Stream, MicroVmRefusal::StaleFence));
        }
        let _traffic = self.inner.traffic_lock.lock().await;
        if lock(&self.inner.report, &self.inner.description.session_id)?.is_some() {
            return Err(failed(MicroVmStage::Stream, &self.inner.description.session_id));
        }
        if self.inner.stopping.load(Ordering::Acquire) {
            return Err(failed(MicroVmStage::Stream, &self.inner.description.session_id));
        }
        let inner = Arc::clone(&self.inner);
        let id = inner.description.session_id.clone();
        let hello = serde_json::to_vec(&serde_json::json!({
            "runId": run_id,
            "fence": fence.get(),
            "vmId": id.as_str(),
            "nonce": inner.nonce,
        }))
        .map_err(|_| refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol))?;
        let stream = tokio::task::spawn_blocking(move || {
            lock(&inner.share, &id)?
                .as_ref()
                .ok_or_else(|| refused(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?
                .revalidate()?;
            inner.services.transport.open_mcp(&inner.backend, &hello)
        })
        .await
        .map_err(|_| failed(MicroVmStage::Stream, &self.inner.description.session_id))??;
        let writer = stream
            .try_clone_stream()
            .map_err(|_| failed(MicroVmStage::Stream, &self.inner.description.session_id))?;
        let closer = stream
            .try_clone_stream()
            .map_err(|_| failed(MicroVmStage::Stream, &self.inner.description.session_id))?;
        Ok(McpHostChannel {
            peer_session_id: self.inner.description.session_id.clone(),
            peer_run_id: run_id,
            peer_nonce: self.inner.nonce,
            reader: Arc::new(Mutex::new(McpReader { stream, pending: VecDeque::new() })),
            read_gate: tokio::sync::Mutex::new(()),
            writer: Arc::new(Mutex::new(writer)),
            closer: Mutex::new(closer),
            stopping: Arc::clone(&self.inner.stopping),
            relay_traffic: watch::channel(None).0,
        })
    }

    pub async fn send_inbox_doorbell(
        &self,
        run_id: AgentRunId,
        fence: RepositoryLeaseFence,
        revision: u64,
    ) -> Result<()> {
        if run_id != self.inner.description.run_id || fence != self.inner.fence {
            return Err(refused(MicroVmStage::Stream, MicroVmRefusal::StaleFence));
        }
        if self.inner.stopping.load(Ordering::Acquire)
            || lock(&self.inner.report, &self.inner.description.session_id)?.is_some()
        {
            return Err(failed(MicroVmStage::Stream, &self.inner.description.session_id));
        }
        lock(&self.inner.share, &self.inner.description.session_id)?
            .as_ref()
            .ok_or_else(|| refused(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?
            .revalidate()?;
        let request = task_protocol::encode_inbox_doorbell(revision)?;
        let backend = Arc::clone(&self.inner.backend);
        let id = self.inner.description.session_id.clone();
        tokio::task::spawn_blocking(move || {
            let mut stream = backend.connect_vsock(RELAY_PORT)?;
            let deadline = Instant::now() + task_protocol::DOORBELL_DEADLINE;
            stream.write_all(&request).map_err(|_| failed(MicroVmStage::Stream, &id))?;
            let mut protocol = GuestTaskProtocol::new();
            protocol.acknowledge_until(&mut stream, deadline)?;
            let (event, residue) = protocol.next(&mut stream, deadline)?;
            if residue {
                return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
            }
            match event {
                SessionEvent::Exited { outcome: GuestExit::Code { code: 0 }, .. } => Ok(()),
                SessionEvent::Exited { outcome: GuestExit::Code { code }, .. } => Err(refused(
                    MicroVmStage::Stream,
                    MicroVmRefusal::InboxDoorbellDeliveryFailed { exit_code: code },
                )),
                _ => Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol)),
            }
        })
        .await
        .map_err(|_| failed(MicroVmStage::Stream, &self.inner.description.session_id))?
    }

    #[cfg(feature = "test-support")]
    pub async fn launch_cli_for_test(&self, command: GuestCommandSpec) -> Result<()> {
        self.launch_cli(command, false).await
    }

    pub(super) async fn launch_cli(
        &self,
        command: GuestCommandSpec,
        environment_overlay: bool,
    ) -> Result<()> {
        let stdin_mode = command.stdin_mode;
        let (request, bundle_descriptor) =
            self.prepare_cli_request(command, environment_overlay).await?;
        self.launch_guest_request(request, stdin_mode, bundle_descriptor).await
    }

    pub(super) async fn prepare_cli_request(
        &self,
        command: GuestCommandSpec,
        environment_overlay: bool,
    ) -> Result<(Vec<u8>, Option<crate::conflict_delivery::ConflictBundleFile>)> {
        let runtime = self.inner.limits.runtime;
        let bundle_descriptor =
            crate::conflict_delivery::launch_descriptor(&command.input, &command.stdin)?;
        let request = if bundle_descriptor.is_some() {
            let inner = Arc::clone(&self.inner);
            tokio::task::spawn_blocking(move || {
                let _scan_guard = inner.worktree_scan_lock.blocking_write();
                let mut share = lock(&inner.share, &inner.description.session_id)?;
                let share = share.as_mut().ok_or_else(|| Error::MicroVmHostRejected {
                    cause: Box::new(HostFailureCause::new(
                        HostOperation::Scan,
                        MicroVmStage::ShareRevalidation,
                        HostPredicate::SharePresent,
                    )),
                })?;
                let share = Arc::get_mut(share)
                    .ok_or_else(|| failed(MicroVmStage::Mount, &inner.description.session_id))?;
                crate::conflict_delivery::stage_for_launch(share, &command.input, &command.stdin)?;
                let request = task_protocol::encode_cli_request(
                    &command,
                    runtime,
                    crate::MAX_WORKER_OUTPUT_UPDATES,
                    environment_overlay,
                )?;
                crate::conflict_delivery::verify_staged_for_launch(
                    share,
                    &command.input,
                    &command.stdin,
                )?;
                Ok::<_, Error>(request)
            })
            .await
            .map_err(|_| failed(MicroVmStage::Mount, &self.inner.description.session_id))??
        } else {
            task_protocol::encode_cli_request(
                &command,
                runtime,
                crate::MAX_WORKER_OUTPUT_UPDATES,
                environment_overlay,
            )?
        };
        Ok((request, bundle_descriptor))
    }

    pub(super) async fn launch_guest_request(
        &self,
        request: Vec<u8>,
        stdin_mode: GuestStdinMode,
        bundle_descriptor: Option<crate::conflict_delivery::ConflictBundleFile>,
    ) -> Result<()> {
        let runtime = self.inner.limits.runtime;
        let acknowledgment_timeout = cli_ack_timeout(bundle_descriptor.as_ref(), runtime)?;
        let deadline = Instant::now() + acknowledgment_timeout;
        let backend = Arc::clone(&self.inner.backend);
        let id = self.inner.description.session_id.clone();
        let (mut stream, mut protocol) = tokio::time::timeout_at(
            tokio::time::Instant::from_std(deadline),
            tokio::task::spawn_blocking(move || {
                let mut stream = connect_guest_stream(
                    &backend,
                    &id,
                    deadline.saturating_duration_since(Instant::now()),
                )?;
                if Instant::now() >= deadline {
                    return Err(failed(MicroVmStage::Stream, &id));
                }
                stream.write_all(&request).map_err(|_| failed(MicroVmStage::Stream, &id))?;
                let mut protocol =
                    GuestTaskProtocol::with_output_updates(crate::MAX_WORKER_OUTPUT_UPDATES)?
                        .with_bundle_descriptor(bundle_descriptor);
                protocol.acknowledge_until(&mut stream, deadline)?;
                Ok::<_, Error>((stream, protocol))
            }),
        )
        .await
        .map_err(|_| failed(MicroVmStage::Stream, &self.inner.description.session_id))?
        .map_err(|_| failed(MicroVmStage::Stream, &self.inner.description.session_id))??;
        if stdin_mode == GuestStdinMode::ClosedAfterPayload {
            self.close_stdin().await?;
        }
        let inner = Arc::clone(&self.inner);
        let _reader = tokio::task::spawn_blocking(move || {
            let deadline = Instant::now() + runtime + task_protocol::FRAME_DRAIN;
            let id = &inner.description.session_id;
            let result = loop {
                if inner.stopping.load(Ordering::Acquire) {
                    break Err(failed(MicroVmStage::Stream, &inner.description.session_id));
                }
                match protocol.next(&mut stream, deadline) {
                    Ok((SessionEvent::Exited { outcome, .. }, residue)) => {
                        let closed = await_guest_task_close_bounded(&mut *stream, id, deadline);
                        if let Err(error) = closed {
                            break Err(error);
                        }
                        let mut exit = match lock(&inner.exit, &inner.description.session_id) {
                            Ok(exit) => exit,
                            Err(error) => break Err(error),
                        };
                        let recorded = match exit.as_ref() {
                            Some(
                                recorded @ (GuestExit::HostRejected { .. }
                                | GuestExit::SubscriptionRefreshFailed
                                | GuestExit::ModelKeyRefused { .. }
                                | GuestExit::Refused { .. }),
                            ) => recorded.clone(),
                            _ if residue => GuestExit::Failed { stage: MicroVmStage::Stream },
                            _ => outcome,
                        };
                        *exit = Some(recorded.clone());
                        drop(exit);
                        if let Err(error) = inner.emit_exit_event(&recorded) {
                            break Err(error);
                        }
                        break Ok(!residue);
                    }
                    Ok((event, _)) => {
                        if let Err(error) = forward_cli_event(&inner, event) {
                            break Err(error);
                        }
                    }
                    Err(error) => break Err(error),
                }
            };
            let failed_cli = !matches!(result, Ok(true));
            let recorded = match &result {
                Err(error) => record_host_failure(&inner, error, MicroVmStage::Stream),
                Ok(_) => Ok(()),
            };
            let runtime_handle = inner.runtime.clone();
            let _stop = runtime_handle.spawn(async move {
                let _ = stop_inner_with_failure(
                    &inner,
                    DEFAULT_STOP_GRACE,
                    failed_cli || recorded.is_err(),
                )
                .await;
            });
        });
        Ok(())
    }

    pub(crate) fn install_guest_mcp_server(
        &self,
        run_id: AgentRunId,
        fence: RepositoryLeaseFence,
        repository_root: &Path,
        launch: &GuestMcpLaunch,
    ) -> Result<()> {
        let (payload, reply) = launch.install_command()?;
        self.exchange_guest_mcp_command_unchecked(run_id, fence, repository_root, &payload, &reply)
    }

    pub fn exchange_guest_mcp_command(
        &self,
        run_id: AgentRunId,
        fence: RepositoryLeaseFence,
        repository_root: &Path,
        payload: &[u8],
        expected_reply: &[u8],
    ) -> Result<()> {
        if payload.starts_with(GUEST_MCP_INSTALL_COMMAND) {
            return Err(Error::AgentTooling { reason: AgentToolingRejection::ProtocolRejected });
        }
        self.exchange_guest_mcp_command_unchecked(
            run_id,
            fence,
            repository_root,
            payload,
            expected_reply,
        )
    }

    pub(super) fn exchange_guest_mcp_command_unchecked(
        &self,
        run_id: AgentRunId,
        fence: RepositoryLeaseFence,
        repository_root: &Path,
        payload: &[u8],
        expected_reply: &[u8],
    ) -> Result<()> {
        if run_id != self.inner.description.run_id
            || fence != self.inner.fence
            || repository_root != self.inner.worktree_path.as_path()
        {
            return Err(refused(MicroVmStage::Stream, MicroVmRefusal::StaleFence));
        }
        let _traffic = self
            .inner
            .traffic_lock
            .try_lock()
            .map_err(|_| failed(MicroVmStage::Stream, &self.inner.description.session_id))?;
        if self.inner.stopping.load(Ordering::Acquire)
            || lock(&self.inner.report, &self.inner.description.session_id)?.is_some()
        {
            return Err(failed(MicroVmStage::Stream, &self.inner.description.session_id));
        }
        lock(&self.inner.share, &self.inner.description.session_id)?
            .as_ref()
            .ok_or_else(|| refused(MicroVmStage::Mount, MicroVmRefusal::UnsafeWorktree))?
            .revalidate()?;
        let frame = GuestFrame::new(
            GuestChannel::Control,
            self.inner.description.session_id.clone(),
            self.inner.nonce,
            self.inner.next_sequence()?,
            payload.to_vec(),
            FrameLimits::default(),
        )?;
        let expected_sequence = frame
            .sequence()
            .checked_add(OUTPUT_SEQUENCE_STEP)
            .ok_or_else(|| failed(MicroVmStage::Stream, &self.inner.description.session_id))?;
        let reply = bounded_guest_mcp_exchange(&self.inner, frame)?;
        if reply.channel() != GuestChannel::Control
            || reply.session_id() != &self.inner.description.session_id
            || reply.nonce() != &self.inner.nonce
            || reply.sequence() != expected_sequence
            || reply.payload() != expected_reply
        {
            return Err(refused(MicroVmStage::Stream, MicroVmRefusal::InvalidGuestProtocol));
        }
        Ok(())
    }

    pub fn mark_guest_mcp_server(&self, server_id: &str) -> Result<()> {
        lock(&self.inner.guest_mcp_servers, &self.inner.description.session_id)?
            .insert(server_id.to_owned());
        Ok(())
    }

    pub(crate) fn unmark_guest_mcp_server(&self, server_id: &str) -> Result<()> {
        lock(&self.inner.guest_mcp_servers, &self.inner.description.session_id)?.remove(server_id);
        Ok(())
    }

    pub async fn stop(&self, grace: Duration) -> Result<TeardownReport> {
        stop_inner(&self.inner, grace).await
    }
}

impl Drop for MicroVmSession {
    fn drop(&mut self) {
        let inner = Arc::clone(&self.inner);
        self.inner.runtime.spawn(async move {
            let _ = stop_inner(&inner, DEFAULT_STOP_GRACE).await;
        });
    }
}
