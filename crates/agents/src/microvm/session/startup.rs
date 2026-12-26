use super::*;

pub(super) struct StartupGuard {
    pub(super) id: MicroVmSessionId,
    pub(super) services: SessionServices,
    pub(super) runtime: tokio::runtime::Handle,
    pub(super) share: Option<WorktreeShare>,
    pub(super) challenge: Option<crate::microvm::share::ShareChallenge>,
    pub(super) scratch: Option<ScratchLayer>,
    pub(super) backend: Option<Arc<BackendHandle>>,
    pub(super) profile_cli: Option<String>,
    pub(super) profile_nonce: Option<[u8; HOST_NONCE_BYTES]>,
    pub(super) gateway_issued: bool,
    pub(super) pending: Option<tokio::task::JoinHandle<Result<()>>>,
    pub(super) base_view_lease: Option<BaseViewLease>,
    pub(super) armed: bool,
}

impl StartupGuard {
    pub(super) fn new(
        spec: &SessionSpec,
        services: SessionServices,
        runtime: tokio::runtime::Handle,
        share: WorktreeShare,
    ) -> Self {
        Self {
            id: spec.description.session_id.clone(),
            services,
            runtime,
            share: Some(share),
            challenge: None,
            scratch: None,
            backend: None,
            profile_cli: None,
            profile_nonce: None,
            gateway_issued: false,
            pending: None,
            base_view_lease: spec.artifacts.base_view_lease(),
            armed: true,
        }
    }

    pub(super) fn scratch_path(&self) -> Result<String> {
        let scratch =
            self.scratch.as_ref().ok_or_else(|| failed(MicroVmStage::Preflight, &self.id))?;
        scratch
            .scratch_path()
            .into_os_string()
            .into_string()
            .map_err(|_| refused(MicroVmStage::Preflight, MicroVmRefusal::UnsafeWorktree))
    }

    pub(super) async fn persist_identity(
        &mut self,
        id: &MicroVmSessionId,
        run_fence: u64,
        backend: String,
    ) -> Result<()> {
        let identity = serde_json::to_string(&PersistedRecoveryIdentity {
            session_id: id.as_str().to_owned(),
            run_fence,
            backend,
            backend_exited: false,
        })
        .map_err(|_| failed(MicroVmStage::Boot, id))?;
        let operation = self.services.records.process_identity(id.clone(), identity);
        self.persist(operation).await
    }

    pub(super) async fn persist(&mut self, operation: SessionFuture<()>) -> Result<()> {
        self.pending = Some(tokio::spawn(operation));
        let result = self
            .pending
            .as_mut()
            .ok_or_else(|| failed(MicroVmStage::Reconcile, &self.id))?
            .await
            .map_err(|_| failed(MicroVmStage::Reconcile, &self.id))?;
        self.pending = None;
        result
    }

    pub(super) fn launch(&mut self, spec: &mut SessionSpec) -> Result<Arc<BackendHandle>> {
        let share = self.share.as_ref().ok_or_else(|| failed(MicroVmStage::Boot, &self.id))?;
        let scratch = self.scratch.as_ref().ok_or_else(|| failed(MicroVmStage::Boot, &self.id))?;
        let fence = spec.launch_fence.clone();
        let mut launch = || {
            share.revalidate_for_mount()?;
            let backend = Arc::new(self.services.backend.launch(spec, share, scratch)?);
            self.backend = Some(backend);
            share.revalidate_after_mount()
        };
        match fence {
            Some(fence) => fence.publish(&mut launch)?,
            None => launch()?,
        }
        self.backend.clone().ok_or_else(|| failed(MicroVmStage::Boot, &self.id))
    }

    pub(super) fn finish(mut self) -> Result<(WorktreeShare, ScratchLayer, Arc<BackendHandle>)> {
        if self.challenge.is_some() {
            return Err(failed(MicroVmStage::Mount, &self.id));
        }
        let share = self.share.take().ok_or_else(|| failed(MicroVmStage::Boot, &self.id))?;
        let scratch = self.scratch.take().ok_or_else(|| failed(MicroVmStage::Boot, &self.id))?;
        let backend = self.backend.take().ok_or_else(|| failed(MicroVmStage::Boot, &self.id))?;
        self.armed = false;
        Ok((share, scratch, backend))
    }

    pub(super) async fn abort<T>(self, error: Error) -> Result<T> {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let mut guard = self;
        guard.armed = false;
        let id = guard.id.clone();
        let runtime = guard.runtime.clone();
        runtime.spawn(async move {
            let result = guard.settle(false).await;
            let _ = sender.send(result);
        });
        let cleanup = receiver
            .await
            .map_err(|_| failed(MicroVmStage::Reconcile, &id))
            .and_then(|result| result);
        match cleanup {
            Ok(()) => Err(error),
            Err(cleanup) => Err(error.with_cleanup(cleanup)),
        }
    }

    pub(super) async fn settle(mut self, cancelled: bool) -> Result<()> {
        let pending_error = match self.pending.take() {
            Some(pending) => match pending.await {
                Ok(Ok(())) => None,
                Ok(Err(error)) => Some(error),
                Err(_) => Some(failed(MicroVmStage::Reconcile, &self.id)),
            },
            None => None,
        };
        let challenge_error =
            self.challenge.take().and_then(|mut challenge| challenge.remove().err());
        let gateway_error =
            if self.gateway_issued { self.services.gateway.revoke(&self.id).err() } else { None };
        let Some(scratch) = self.scratch.take() else {
            return self
                .share
                .as_mut()
                .ok_or_else(|| failed(MicroVmStage::Reconcile, &self.id))?
                .discard_unstarted();
        };
        let backend = self.backend.take();
        let mut share = self.share.take();
        let (mut state, mut lookup_error) = match self.services.records.unsettled().await {
            Ok(records) => (
                records
                    .into_iter()
                    .find(|record| record.session.session_id == self.id)
                    .map(|record| record.session.state),
                None,
            ),
            Err(error) => (None, Some(error)),
        };
        if state.is_none() {
            match self.services.records.record(self.id.clone()).await {
                Ok(Some(record)) => {
                    state = Some(record.session.state);
                    lookup_error = None;
                }
                Ok(None) => {}
                Err(error) => {
                    lookup_error = Some(match lookup_error {
                        Some(lookup_error) => lookup_error.with_cleanup(error),
                        None => error,
                    });
                }
            }
        }
        let profile_exchange_failed =
            if let (Some(cli), Some(nonce)) = (&self.profile_cli, self.profile_nonce) {
                revoke_profile(
                    &self.services,
                    &self.id,
                    nonce,
                    cli,
                    PROFILE_SEQUENCE + OUTPUT_SEQUENCE_STEP,
                )
                .await
                .is_err()
            } else {
                false
            };
        let settled = match state {
            Some(state) => {
                let mut residue = Vec::new();
                if challenge_error.is_some() {
                    residue.push(residue_step(ResidueKind::Mount, &self.id, "share-challenge"));
                }
                if gateway_error.is_some() {
                    residue.push(residue_step(ResidueKind::Socket, &self.id, GATEWAY_RESIDUE));
                }
                if profile_exchange_failed {
                    residue.push(residue_step(ResidueKind::Socket, &self.id, PROFILE_RESIDUE));
                }
                self.fail_start(scratch, backend.as_ref(), share, state, residue, cancelled).await
            }
            None => {
                let closed = self.services.transport.close(&self.id);
                let stopped = stop_without_record_state(&self.id, backend).await;
                let git_cleanup = if stopped.is_ok() {
                    match share.as_mut() {
                        Some(share) => share.discard_unstarted(),
                        None => Err(failed(MicroVmStage::Reconcile, &self.id)),
                    }
                } else {
                    Err(failed(MicroVmStage::Stop, &self.id))
                };
                let mut residue = vec![
                    residue_item(ResidueKind::Record, &self.id),
                    residue_item(ResidueKind::Overlay, &self.id),
                ];
                if closed.is_err() || gateway_error.is_some() {
                    residue.push(residue_item(ResidueKind::Socket, &self.id));
                }
                if profile_exchange_failed {
                    residue.push(residue_step(ResidueKind::Socket, &self.id, PROFILE_RESIDUE));
                }
                if stopped.is_err() {
                    retain_base_view_lease(&self.id, self.base_view_lease.take());
                    residue.push(residue_item(ResidueKind::VmProcess, &self.id));
                }
                if challenge_error.is_some() {
                    residue.push(residue_item(ResidueKind::Mount, &self.id));
                }
                match self.services.records.residue(self.id.clone(), residue.clone()).await {
                    Ok(()) => {
                        let error = Error::MicroVmTeardown { session_id: self.id.clone(), residue };
                        match lookup_error {
                            Some(lookup_error) => Err(lookup_error.with_cleanup(error)),
                            None => Err(error),
                        }
                    }
                    Err(Error::RecordNotFound { .. }) => {
                        closed?;
                        stopped?;
                        discard_unstarted(scratch)?;
                        git_cleanup?;
                        if let Some(error) = gateway_error {
                            return Err(error);
                        }
                        match lookup_error {
                            Some(error) => Err(error),
                            None => Ok(()),
                        }
                    }
                    Err(error) => {
                        let unresolved =
                            Error::MicroVmTeardown { session_id: self.id.clone(), residue };
                        match lookup_error {
                            Some(lookup_error) => {
                                Err(lookup_error.with_cleanup(error.with_cleanup(unresolved)))
                            }
                            None => Err(error.with_cleanup(unresolved)),
                        }
                    }
                }
            }
        };
        if let Some(error) = challenge_error {
            return Err(error);
        }
        settled?;
        match pending_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

impl Drop for StartupGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let cleanup = Self {
            id: self.id.clone(),
            services: self.services.clone(),
            runtime: self.runtime.clone(),
            share: self.share.take(),
            challenge: self.challenge.take(),
            scratch: self.scratch.take(),
            backend: self.backend.take(),
            profile_cli: self.profile_cli.take(),
            profile_nonce: self.profile_nonce.take(),
            gateway_issued: self.gateway_issued,
            pending: self.pending.take(),
            base_view_lease: self.base_view_lease.take(),
            armed: false,
        };
        self.armed = false;
        self.runtime.spawn(async move {
            if let Err(error) = cleanup.settle(true).await {
                eprintln!("microVM startup cleanup failed: {error}");
            }
        });
    }
}

impl StartupGuard {
    pub(super) async fn fail_start(
        self,
        scratch: ScratchLayer,
        backend: Option<&Arc<BackendHandle>>,
        mut share: Option<WorktreeShare>,
        state: MicroVmState,
        mut residue: Vec<TeardownResidue>,
        cancelled: bool,
    ) -> Result<()> {
        let id = &self.id;
        let services = &self.services;
        let transport = Arc::clone(&services.transport);
        let close = tokio::time::timeout(
            CONTROL_STOP_SEND_TIMEOUT,
            tokio::task::spawn_blocking(move || {
                transport.close_stdin(OUTPUT_SEQUENCE_START + OUTPUT_SEQUENCE_STEP)
            }),
        )
        .await
        .map_err(|_| failed(MicroVmStage::Stop, id))
        .and_then(|result| result.map_err(|_| failed(MicroVmStage::Stop, id)))
        .and_then(|result| result);
        let stdin_send_failed = close.is_err();
        let transport_closed = services.transport.close(id).is_ok();
        if services.records.transition(id.clone(), state, MicroVmState::Failed).await.is_err() {
            residue.push(residue_item(ResidueKind::Record, id));
        }
        if cancelled {
            residue.push(residue_step(ResidueKind::Record, id, "startup-cancelled"));
        } else if services
            .records
            .transition(id.clone(), MicroVmState::Failed, MicroVmState::Stopping)
            .await
            .is_err()
        {
            residue.push(residue_item(ResidueKind::Record, id));
        }
        let mut backend_stopped = backend.is_none();
        #[cfg(not(target_os = "macos"))]
        let mut backend_exited = backend.is_none();
        #[cfg(target_os = "macos")]
        if backend.is_none() {
            let session_id = id.clone();
            let stopped = tokio::task::spawn_blocking(move || {
                crate::microvm::macos::stop_failed_boot(&session_id)
            })
            .await;
            if !matches!(stopped, Ok(Ok(_))) {
                backend_stopped = false;
                residue.push(residue_item(ResidueKind::VmProcess, id));
            }
        }
        if let Some(backend) = backend {
            let backend = Arc::clone(backend);
            let stopped =
                tokio::task::spawn_blocking(move || stop_backend(&backend, DEFAULT_STOP_GRACE))
                    .await
                    .map_err(|_| failed(MicroVmStage::Stop, id))
                    .and_then(|result| result);
            #[cfg(not(target_os = "macos"))]
            {
                backend_exited = backend_processes_exited(&stopped);
            }
            match stopped {
                Ok(_) => backend_stopped = true,
                Err(Error::MicroVmTeardown { residue: items, .. }) => {
                    if items.is_empty() {
                        residue.push(residue_item(ResidueKind::VmProcess, id));
                    } else {
                        residue.extend(items);
                    }
                }
                Err(_) => residue.push(residue_item(ResidueKind::VmProcess, id)),
            }
        }
        if !transport_closed {
            residue.push(residue_item(ResidueKind::Socket, id));
        }
        if !backend_stopped && stdin_send_failed {
            residue.push(residue_step(ResidueKind::Socket, id, STDIN_RESIDUE));
        }
        #[cfg(target_os = "macos")]
        let cleanup_permitted =
            persist_backend_exit(services.records.as_ref(), id, backend_stopped, &mut residue)
                .await;
        #[cfg(not(target_os = "macos"))]
        let cleanup_permitted = backend_exited;
        if !cleanup_permitted {
            retain_base_view_lease(id, self.base_view_lease.clone());
        }
        if cleanup_permitted {
            if !matches!(share.as_mut().map(WorktreeShare::discard_unstarted), Some(Ok(()))) {
                residue.push(residue_item(ResidueKind::Overlay, id));
            }
            match scratch.discard() {
                Ok(items) => residue.extend(items),
                Err(_) => residue.push(residue_item(ResidueKind::Overlay, id)),
            }
        } else {
            residue.push(residue_item(ResidueKind::Overlay, id));
        }
        services.records.residue(id.clone(), residue.clone()).await?;
        if cancelled && residue.len() == CLEAN_CANCELLATION_RESIDUE_COUNT {
            return Ok(());
        }
        if residue.is_empty() && !cancelled {
            services
                .records
                .transition(id.clone(), MicroVmState::Stopping, MicroVmState::Stopped)
                .await?;
            Ok(())
        } else {
            Err(Error::MicroVmTeardown { session_id: id.clone(), residue })
        }
    }
}
