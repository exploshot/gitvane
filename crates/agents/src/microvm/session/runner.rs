use super::*;

pub struct MicroVmRunner {
    pub(super) architecture: shared_types::microvm::GuestArchitecture,
    pub(super) manifest_digest: String,
    pub(super) artifacts: SessionArtifacts,
    pub(super) scratch_root: ScratchRoot,
    pub(super) limits: ResourceLimits,
    pub(super) egress_revision: u64,
    pub(super) services: SessionServices,
    pub(super) selected_cli_profile: Option<Arc<SelectedCliProfileLoader>>,
    pub(super) layer_loader: Option<Arc<GuestLayerLoader>>,
    pub(super) limits_loader: Option<Arc<dyn Fn() -> Result<ResourceLimits> + Send + Sync>>,
    pub(super) base_view_lease_loader: Option<Arc<BaseViewLeaseLoader>>,
}

pub type BaseViewLeaseLoader =
    dyn Fn() -> Result<Arc<dyn std::any::Any + Send + Sync>> + Send + Sync;

pub type SelectedCliProfileLoader = dyn Fn(
        AgentRunId,
        Option<AccountId>,
    ) -> Pin<Box<dyn Future<Output = Result<SelectedCliProfile>> + Send>>
    + Send
    + Sync;
pub type GuestLayerLoader =
    dyn Fn(&str) -> Pin<Box<dyn Future<Output = Result<GuestLayerDisk>> + Send>> + Send + Sync;

impl MicroVmRunner {
    pub fn manifest_digest(&self) -> &str {
        &self.manifest_digest
    }

    pub fn new(
        architecture: shared_types::microvm::GuestArchitecture,
        manifest_digest: String,
        artifacts: SessionArtifacts,
        scratch_root: ScratchRoot,
        limits: ResourceLimits,
        egress_revision: u64,
        services: SessionServices,
    ) -> Result<Self> {
        if egress_revision == 0 {
            return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation));
        }
        let _ = SessionDescription::new(
            AgentRunId::generate()?,
            IsolationClass::MicroVm,
            architecture,
            manifest_digest.clone(),
        )?;
        Ok(Self {
            architecture,
            manifest_digest,
            artifacts,
            scratch_root,
            limits,
            egress_revision,
            services,
            selected_cli_profile: None,
            layer_loader: None,
            limits_loader: None,
            base_view_lease_loader: None,
        })
    }

    pub fn with_layer_loader(mut self, loader: Arc<GuestLayerLoader>) -> Self {
        self.layer_loader = Some(loader);
        self
    }

    pub fn with_selected_cli_profile(mut self, loader: Arc<SelectedCliProfileLoader>) -> Self {
        self.selected_cli_profile = Some(loader);
        self
    }

    pub fn with_limits_loader(
        mut self,
        loader: Arc<dyn Fn() -> Result<ResourceLimits> + Send + Sync>,
    ) -> Self {
        self.limits_loader = Some(loader);
        self
    }

    pub fn with_base_view_lease_loader(mut self, loader: Arc<BaseViewLeaseLoader>) -> Self {
        self.base_view_lease_loader = Some(loader);
        self
    }
}

pub(super) struct RunnerVmHandle {
    pub(super) session: Arc<MicroVmSession>,
    pub(super) guest_mcp: Option<GuestMcpRun>,
    pub(super) status: watch::Receiver<RunnerLiveness>,
    pub(super) events: Mutex<Option<SessionEvents>>,
}

impl MicroVmBackendHandle for RunnerVmHandle {
    fn console_tail(&self) -> Result<Option<Vec<u8>>> {
        self.session.inner.backend.console_tail()
    }

    fn recorded_exit(&self) -> Result<Option<GuestExit>> {
        let inner = &self.session.inner;
        Ok(lock(&inner.exit, &inner.description.session_id)?.clone())
    }

    fn probe_liveness(&self) -> AgentRunFuture<bool> {
        let inner = Arc::clone(&self.session.inner);
        Box::pin(async move {
            if inner.stopping.load(Ordering::Acquire)
                || lock(&inner.report, &inner.description.session_id)?.is_some()
            {
                return Ok(false);
            }
            let probe_inner = Arc::clone(&inner);
            let live = tokio::task::spawn_blocking(move || probe_inner.backend.probe_liveness())
                .await
                .map_err(|_| failed(MicroVmStage::Boot, &inner.description.session_id))??;
            Ok(live && !inner.stopping.load(Ordering::Acquire))
        })
    }

    fn send_inbox_doorbell(
        &self,
        run_id: AgentRunId,
        fence: RepositoryLeaseFence,
        revision: u64,
    ) -> AgentRunFuture<()> {
        let session = Arc::clone(&self.session);
        Box::pin(async move { session.send_inbox_doorbell(run_id, fence, revision).await })
    }

    fn open_host_mcp_channel(
        &self,
        run_id: AgentRunId,
        fence: RepositoryLeaseFence,
    ) -> AgentRunFuture<McpHostChannel> {
        let session = Arc::clone(&self.session);
        Box::pin(async move { session.open_host_mcp_channel(run_id, fence, RELAY_PORT).await })
    }
    fn session_id(&self) -> MicroVmSessionId {
        self.session.description().session_id.clone()
    }

    fn isolation(&self) -> IsolationClass {
        IsolationClass::MicroVm
    }

    fn terminal_status(&self) -> watch::Receiver<RunnerLiveness> {
        self.status.clone()
    }

    fn take_events(&self) -> Result<SessionEvents> {
        self.events
            .lock()
            .map_err(|_| failed(MicroVmStage::Stream, &self.session.description().session_id))?
            .take()
            .ok_or_else(|| failed(MicroVmStage::Stream, &self.session.description().session_id))
    }

    fn cancel(&self) {
        let inner = Arc::clone(&self.session.inner);
        self.session.inner.runtime.spawn(async move {
            let _ = stop_inner(&inner, DEFAULT_STOP_GRACE).await;
        });
    }

    fn stop(&self) -> AgentRunFuture<TeardownReport> {
        let inner = Arc::clone(&self.session.inner);
        let guest_mcp = self.guest_mcp.clone();
        Box::pin(async move {
            let report = stop_inner(&inner, DEFAULT_STOP_GRACE).await;
            if lock(&inner.report, &inner.description.session_id)?.is_some()
                && let Some(run) = guest_mcp
            {
                run.clear_after_teardown()?;
            }
            report
        })
    }
}

pub(super) fn environment_setup_task(
    command: &AgentEnvironmentCommand,
    runtime: Duration,
    path: Option<&str>,
    stage: &str,
) -> Result<GuestTask> {
    let executable = if command.executable.starts_with('/') {
        PathBuf::from(&command.executable)
    } else {
        Path::new(ENVIRONMENT_GUEST_BIN).join(&command.executable)
    };
    task_protocol::supported_executable(&executable)
        .map_err(|_| Error::AgentRun { reason: AgentRunError::EnvironmentSetupUnsupported })?;
    let mut environment = match path {
        Some(value) => vec![(OsString::from(ENVIRONMENT_PATH_KEY), OsString::from(value))],
        None => Vec::new(),
    };
    environment.push((OsString::from(ENVIRONMENT_STAGE_KEY), OsString::from(stage)));
    let profile = WorkerProcessProfile::new(
        executable,
        command.args.iter().map(OsString::from).collect(),
        environment,
    )
    .map_err(|_| Error::AgentRun { reason: AgentRunError::EnvironmentSetupUnsupported })?;
    GuestTask::new(WorkerProcessLaunch {
        profile: Arc::new(profile),
        input: None,
        limits: WorkerProcessLimits {
            max_runtime: runtime.min(ENVIRONMENT_SETUP_RUNTIME),
            termination_grace: ENVIRONMENT_SETUP_STOP_WINDOW,
            drain_deadline: ENVIRONMENT_SETUP_STOP_WINDOW,
            output_updates: crate::MAX_WORKER_OUTPUT_UPDATES,
        },
    })
    .map(GuestTask::for_environment_setup)
    .map_err(|_| Error::AgentRun { reason: AgentRunError::EnvironmentSetupUnsupported })
}

pub(super) async fn stop_after_launch_failure(session: &MicroVmSession, primary: Error) -> Error {
    match session.stop(DEFAULT_STOP_GRACE).await {
        Ok(_) => primary,
        Err(cleanup) => primary.with_cleanup(cleanup),
    }
}

pub(super) fn environment_layer_path(
    layers: &[GuestLayerDisk],
    digests: &[String],
) -> Result<Option<String>> {
    if digests.is_empty() {
        return Ok(None);
    }
    let mut paths = Vec::new();
    for digest in digests {
        let layer = layers
            .iter()
            .find(|layer| environment_layer_matches(layer, digest))
            .ok_or(Error::AgentRun { reason: AgentRunError::EnvironmentLayerUnavailable })?;
        paths.push(format!("{ENVIRONMENT_LAYER_ROOT}/{}/bin", layer.name));
    }
    paths.push(ENVIRONMENT_GUEST_BIN.to_owned());
    Ok(Some(paths.join(ENVIRONMENT_PATH_SEPARATOR)))
}

pub(super) fn environment_layer_matches(layer: &GuestLayerDisk, digest: &str) -> bool {
    let hash = layer.sha256.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    digest == format!("{ENVIRONMENT_DIGEST_PREFIX}{hash}")
}

impl AgentRunner for MicroVmRunner {
    fn isolation(&self) -> IsolationClass {
        IsolationClass::MicroVm
    }

    fn start(&self, context: RunContext) -> AgentRunFuture<RunHandle> {
        let architecture = self.architecture;
        let digest = self.manifest_digest.clone();
        let artifacts = self.artifacts.clone();
        let base_view_lease_loader = self.base_view_lease_loader.clone();
        let scratch_root = self.scratch_root.clone();
        let limits = self.limits;
        let limits_loader = self.limits_loader.clone();
        let revision = self.egress_revision;
        let services = self.services.clone().for_session();
        let selected_cli_profile = self.selected_cli_profile.clone();
        let layer_loader = self.layer_loader.clone();
        Box::pin(async move {
            let artifacts = match base_view_lease_loader {
                Some(loader) => {
                    let lease =
                        tokio::task::spawn_blocking(move || loader()).await.map_err(|_| {
                            refused(MicroVmStage::Artifact, MicroVmRefusal::RunnerUnavailable)
                        })??;
                    artifacts.with_base_view_lease(lease)
                }
                None => artifacts,
            };
            let limits = match limits_loader {
                Some(loader) => loader()?,
                None => limits,
            };
            context.input.validate()?;
            let crate::RunLaunch::Guest(guest_run) = &context.launch else {
                return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::MissingLaunchProfile));
            };
            let guest_launch = guest_run.profile.clone();
            let (guest_program, guest_cli_layer) = match guest_launch.program.as_str() {
                CODEX_CLI => (CODEX_PROGRAM, CODEX_CLI),
                CLAUDE_CLI => (CLAUDE_PROGRAM, CLAUDE_CLI_LAYER),
                _ => {
                    return Err(refused(
                        MicroVmStage::Preflight,
                        MicroVmRefusal::InvalidGuestProtocol,
                    ));
                }
            };
            let guest_environment = guest_launch
                .environment_names
                .iter()
                .map(|name| {
                    guest_run
                        .environment
                        .iter()
                        .find(|(key, _)| key.as_os_str() == std::ffi::OsStr::new(name.as_str()))
                        .cloned()
                        .ok_or_else(|| {
                            refused(
                                MicroVmStage::Preflight,
                                MicroVmRefusal::InvalidGuestLaunchEnvironment,
                            )
                        })
                })
                .collect::<Result<Vec<_>>>()?;
            if context.account_lease.as_ref().is_some_and(|lease| lease.run_id != context.run_id) {
                return Err(Error::invalid_agent_run(InvalidRequestSite::AccountLeaseRunMismatch));
            }
            if context.required_isolation != IsolationClass::MicroVm {
                return Err(refused(
                    MicroVmStage::Preflight,
                    MicroVmRefusal::InsufficientIsolation,
                ));
            }
            if matches!(
                context.lane_launch.as_ref(),
                Some(LaneLaunch::ApiKey { .. } | LaneLaunch::Local { .. })
            ) {
                return Err(Error::AgentTooling {
                    reason: AgentToolingRejection::ModelUnavailable,
                });
            }
            let description = SessionDescription::new(
                context.run_id,
                IsolationClass::MicroVm,
                architecture,
                digest,
            )?;
            let run_id = context.run_id;
            let fence = context.lease_fence;
            let repository_identity = context.worktree.repository_id.clone();
            let worktree_path = context.worktree.canonical_path.clone();
            let admission = context.guest_mcp;
            let mut environment = context.environment;
            let restored_environment_key = context.restored_environment_key;
            let egress_account_id = context.egress_account_id;
            let mut spec = SessionSpec::new(
                description,
                fence,
                context.worktree,
                PathBuf::from(context.repository_path),
                artifacts,
                SessionCapacity::new(scratch_root, limits),
                revision,
            )?
            .with_egress_account_id(egress_account_id);
            if let Some(environment) = environment.as_ref() {
                spec = spec.with_network_policy(
                    environment.setup_network.clone(),
                    environment.agent_network.clone(),
                );
            }
            let mut guest_command;
            let mut deferred_profile = None;
            if let Some(LaneLaunch::Subscription(command)) = context.lane_launch.as_ref() {
                let loader = selected_cli_profile.as_ref().ok_or(Error::AgentTooling {
                    reason: AgentToolingRejection::ModelUnavailable,
                })?;
                let account = context.account_lease.as_ref().map(|lease| lease.account_id.clone());
                let profile = loader(context.run_id, account).await?;
                let expected_program = match profile.cli.as_str() {
                    CODEX_CLI => CODEX_PROGRAM,
                    CLAUDE_CLI => CLAUDE_PROGRAM,
                    _ => {
                        return Err(refused(
                            MicroVmStage::Preflight,
                            MicroVmRefusal::InvalidGuestProtocol,
                        ));
                    }
                };
                if command.program != expected_program || command.program != guest_program {
                    return Err(refused(
                        MicroVmStage::Preflight,
                        MicroVmRefusal::InvalidGuestProtocol,
                    ));
                }
                let mut command = guest_subscription_command(command, &profile.cli)?;
                append_guest_launch_arguments(&mut command, &guest_launch.arguments)?;
                for (name, value) in &guest_environment {
                    let name = name.to_str().ok_or_else(|| {
                        refused(
                            MicroVmStage::Preflight,
                            MicroVmRefusal::InvalidGuestLaunchEnvironment,
                        )
                    })?;
                    let value = value.to_str().ok_or_else(|| {
                        refused(
                            MicroVmStage::Preflight,
                            MicroVmRefusal::InvalidGuestLaunchEnvironment,
                        )
                    })?;
                    if command.environment.iter().any(|(key, _)| key == name) {
                        return Err(refused(
                            MicroVmStage::Preflight,
                            MicroVmRefusal::InvalidGuestLaunchEnvironment,
                        ));
                    }
                    command.environment.push((name.to_owned(), value.to_owned()));
                }
                guest_command = command;
                if environment.as_ref().is_some_and(|plan| !plan.setup.is_empty()) {
                    deferred_profile = Some(profile);
                } else {
                    spec = spec.with_selected_cli_profile(profile);
                }
            } else {
                let model = context
                    .input
                    .provider_model()
                    .cloned()
                    .ok_or(Error::AgentRun { reason: AgentRunError::ModelRequired })?;
                let request = AgentLaunchRequest::new(
                    context.input.clone(),
                    vec![model.clone()],
                    Vec::new(),
                )?;
                let mut command = match guest_launch.program.as_str() {
                    CODEX_CLI => CodexDriver::new(model, None).guest_launch(&request)?,
                    CLAUDE_CLI => ClaudeCodeDriver::new(model).guest_launch(&request)?,
                    _ => {
                        return Err(refused(
                            MicroVmStage::Preflight,
                            MicroVmRefusal::InvalidGuestProtocol,
                        ));
                    }
                };
                append_guest_launch_arguments(&mut command, &guest_launch.arguments)?;
                for (name, value) in &guest_environment {
                    let name = name.to_str().ok_or_else(|| {
                        refused(
                            MicroVmStage::Preflight,
                            MicroVmRefusal::InvalidGuestLaunchEnvironment,
                        )
                    })?;
                    let value = value.to_str().ok_or_else(|| {
                        refused(
                            MicroVmStage::Preflight,
                            MicroVmRefusal::InvalidGuestLaunchEnvironment,
                        )
                    })?;
                    if command.environment.iter().any(|(key, _)| key == name) {
                        return Err(refused(
                            MicroVmStage::Preflight,
                            MicroVmRefusal::InvalidGuestLaunchEnvironment,
                        ));
                    }
                    command.environment.push((name.to_owned(), value.to_owned()));
                }
                guest_command = command;
            }
            let bundle_descriptor = crate::conflict_delivery::launch_descriptor(
                &guest_command.input,
                &guest_command.stdin,
            )?;
            if let Some(bundle) = &bundle_descriptor {
                spec.physical_scratch_bytes =
                    crate::conflict_delivery::conflict_bundle_scratch_bytes(
                        limits.scratch_bytes,
                        bundle.bytes,
                    )?;
                ScratchQuota::new(spec.physical_scratch_bytes)?;
            }
            if environment.is_none()
                && !spec.artifacts.layers.iter().any(|layer| layer.name == guest_cli_layer)
            {
                let fetch = layer_loader.as_ref().ok_or_else(|| {
                    refused(MicroVmStage::Artifact, MicroVmRefusal::GuestLayerUnavailable)
                })?;
                let layer = fetch(guest_cli_layer).await.map_err(|_| {
                    refused(MicroVmStage::Artifact, MicroVmRefusal::GuestLayerUnavailable)
                })?;
                if layer.name != guest_cli_layer {
                    return Err(refused(
                        MicroVmStage::Artifact,
                        MicroVmRefusal::GuestLayerUnavailable,
                    ));
                }
                spec.artifacts.layers.push(layer);
            }
            let layer_path = if let Some(environment) = environment.as_ref() {
                if let Some(prepared) = environment.prepared_key.as_ref() {
                    spec.artifacts.layers.retain(|layer| {
                        prepared
                            .mounted_layers
                            .iter()
                            .any(|(name, digest)| layer.name == *name && layer.sha256 == *digest)
                    });
                }
                for digest in &environment.toolchain_layers {
                    if spec
                        .artifacts
                        .layers
                        .iter()
                        .any(|layer| environment_layer_matches(layer, digest))
                    {
                        continue;
                    }
                    let fetch = layer_loader.as_ref().ok_or(Error::AgentRun {
                        reason: AgentRunError::EnvironmentLayerUnavailable,
                    })?;
                    let layer = fetch(digest).await.map_err(|_| Error::AgentRun {
                        reason: AgentRunError::EnvironmentLayerUnavailable,
                    })?;
                    if !environment_layer_matches(&layer, digest)
                        || spec.artifacts.layers.iter().any(|existing| existing.name == layer.name)
                    {
                        return Err(Error::AgentRun {
                            reason: AgentRunError::EnvironmentLayerUnavailable,
                        });
                    }
                    spec.artifacts.layers.push(layer);
                }
                for (name, digest) in &environment.cli_layers {
                    if spec.artifacts.layers.iter().any(|layer| {
                        layer.name == *name && environment_layer_matches(layer, digest)
                    }) {
                        continue;
                    }
                    let fetch = layer_loader.as_ref().ok_or(Error::AgentRun {
                        reason: AgentRunError::EnvironmentLayerUnavailable,
                    })?;
                    let layer = fetch(name).await.map_err(|_| Error::AgentRun {
                        reason: AgentRunError::EnvironmentLayerUnavailable,
                    })?;
                    if layer.name != *name
                        || !environment_layer_matches(&layer, digest)
                        || spec.artifacts.layers.iter().any(|existing| existing.name == layer.name)
                    {
                        return Err(Error::AgentRun {
                            reason: AgentRunError::EnvironmentLayerUnavailable,
                        });
                    }
                    spec.artifacts.layers.push(layer);
                }
                if let Some(LaneLaunch::Subscription(command)) = context.lane_launch.as_ref() {
                    let required = match command.program {
                        CODEX_PROGRAM => CODEX_CLI,
                        CLAUDE_PROGRAM => CLAUDE_CLI_LAYER,
                        _ => {
                            return Err(Error::AgentRun {
                                reason: AgentRunError::EnvironmentLayerUnavailable,
                            });
                        }
                    };
                    if !spec.artifacts.layers.iter().any(|layer| layer.name == required) {
                        return Err(Error::AgentRun {
                            reason: AgentRunError::EnvironmentLayerUnavailable,
                        });
                    }
                }
                environment_layer_path(&spec.artifacts.layers, &environment.toolchain_layers)?
            } else {
                None
            };
            if let Some(plan) = environment.take() {
                let mounted = spec
                    .artifacts
                    .layers
                    .iter()
                    .map(|layer| (layer.name.clone(), layer.sha256))
                    .collect::<Vec<_>>();
                if let Some(prepared) = plan.prepared_key.as_ref() {
                    prepared.verify(architecture, spec.artifacts.image_digest(), &mounted)?;
                    environment = Some(plan);
                } else {
                    environment = Some(plan.with_guest_artifacts(
                        architecture,
                        spec.artifacts.image_digest(),
                        &mounted,
                    )?);
                }
            }
            if let Some(plan) = environment.as_ref() {
                plan.ensure_setup_cache_capacity(limits.scratch_bytes)?;
            }
            let cache_environment = environment
                .as_ref()
                .is_some_and(|plan| spec.physical_scratch_bytes <= plan.cache.budget_bytes());
            environment =
                environment.map(|plan| plan.with_scratch_capacity(spec.physical_scratch_bytes));
            if let Some(path) = layer_path.as_ref() {
                guest_command.environment.retain(|(name, _)| name.as_str() != ENVIRONMENT_PATH_KEY);
                guest_command.environment.push((ENVIRONMENT_PATH_KEY.to_owned(), path.clone()));
            }
            let setup_required = match environment.as_ref() {
                Some(environment) => {
                    environment.setup_required(restored_environment_key.as_ref())?
                }
                None => false,
            };
            let setup_tasks = match environment.as_ref() {
                Some(environment) if !environment.setup.is_empty() => {
                    let stage = environment.staged_directory_name()?;
                    environment
                        .setup
                        .iter()
                        .map(|command| {
                            environment_setup_task(
                                command,
                                limits.runtime,
                                layer_path.as_deref(),
                                stage,
                            )
                        })
                        .collect::<Result<Vec<_>>>()?
                }
                _ => Vec::new(),
            };
            let restore_requested = cache_environment && !setup_required;
            if restore_requested
                && let Some(environment) = environment.as_ref()
                && !environment.setup.is_empty()
            {
                let selected = restored_environment_key.ok_or(Error::AgentRun {
                    reason: AgentRunError::EnvironmentRestoreUnavailable,
                })?;
                spec = spec.with_restored_environment(Arc::clone(&environment.cache), selected);
            }
            let attempt = context.attempt;
            spec = spec.with_launch_fence(context.launch_fence);
            let (session, events) = MicroVmSession::start(spec, services).await?;
            let setup_skipped =
                restore_requested && (setup_tasks.is_empty() || session.restored_environment);
            let session = Arc::new(session);
            if let Some(environment) = environment.as_ref() {
                for task in setup_tasks.iter().filter(|_| !setup_skipped) {
                    match session.run_guest_task(task).await {
                        Ok(result) if result.exit_code == 0 => {}
                        Ok(_) => {
                            let primary =
                                Error::AgentRun { reason: AgentRunError::EnvironmentSetupFailed };
                            return Err(stop_after_launch_failure(&session, primary).await);
                        }
                        Err(error) => {
                            let primary = if matches!(
                                error.root_cause(),
                                Error::MicroVmRefused {
                                    reason: MicroVmRefusal::GuestTaskTimedOut,
                                    ..
                                }
                            ) {
                                let timeout = Error::AgentRun {
                                    reason: AgentRunError::EnvironmentSetupTimedOut,
                                };
                                match error {
                                    Error::PrimaryCleanup { cleanup, .. } => {
                                        timeout.with_cleanup(*cleanup)
                                    }
                                    _ => timeout,
                                }
                            } else {
                                error
                            };
                            return Err(stop_after_launch_failure(&session, primary).await);
                        }
                    }
                }
                if !setup_skipped
                    && !setup_tasks.is_empty()
                    && cache_environment
                    && let Err(error) = session
                        .publish_environment(
                            Arc::clone(&environment.cache),
                            environment.snapshot_key.clone(),
                        )
                        .await
                {
                    return Err(stop_after_launch_failure(&session, error).await);
                }
                if !setup_skipped
                    && let Err(error) = environment.cache.record_setup(&environment.snapshot_key)
                {
                    session.stop(DEFAULT_STOP_GRACE).await?;
                    return Err(error);
                }
                if let Err(error) = environment
                    .cache
                    .record_setup_decision(&environment.snapshot_key, setup_skipped)
                {
                    session.stop(DEFAULT_STOP_GRACE).await?;
                    return Err(error);
                }
                if let Err(error) = session
                    .switch_network_policy(&environment.setup_network, &environment.agent_network)
                {
                    session.stop(DEFAULT_STOP_GRACE).await?;
                    return Err(error);
                }
            }
            if let Some(profile) = deferred_profile
                && let Err(error) = session.install_profile(profile).await
            {
                session.stop(DEFAULT_STOP_GRACE).await?;
                return Err(error);
            }
            let guest_mcp = if let Some(admission) = admission {
                let vm: Arc<dyn GuestMcpVm> = session.clone();
                let run = match GuestMcpRun::new(
                    run_id,
                    fence,
                    repository_identity,
                    admission.grant.configuration_digest().to_owned(),
                    worktree_path,
                    vm,
                ) {
                    Ok(run) => run,
                    Err(error) => {
                        session.stop(DEFAULT_STOP_GRACE).await?;
                        return Err(error);
                    }
                };
                if let Err(error) = prepare_guest_servers(
                    &run,
                    &admission.effective,
                    &admission.activations,
                    &admission.grant,
                ) {
                    session.stop(DEFAULT_STOP_GRACE).await?;
                    return Err(error);
                }
                Some(run)
            } else {
                None
            };
            let environment_overlay =
                environment.as_ref().is_some_and(|plan| !plan.setup.is_empty());
            if let Err(error) = session.launch_cli(guest_command, environment_overlay).await {
                return Err(stop_after_launch_failure(&session, error).await);
            }
            let handle = session.into_run_handle_with_guest(events, attempt, guest_mcp)?;
            Ok(handle)
        })
    }

    fn inspect(&self, handle: &RunHandle) -> AgentRunFuture<RunnerLiveness> {
        handle.inspect_micro_vm()
    }

    fn stop(&self, handle: &RunHandle) -> AgentRunFuture<RunnerStopReport> {
        handle.stop_micro_vm()
    }

    fn recover_lost(
        &self,
        run_id: AgentRunId,
        attempt: RunAttempt,
        fence: RepositoryLeaseFence,
    ) -> AgentRunFuture<Option<RunnerStopProof>> {
        let records = Arc::clone(&self.services.records);
        let backend = Arc::clone(&self.services.backend);
        Box::pin(async move {
            let unsettled = records.unsettled().await?;
            let matching: Vec<_> = unsettled
                .into_iter()
                .filter(|record| record.session.run_id == run_id && record.run_fence == fence.get())
                .collect();
            if matching.is_empty() {
                return Ok(Some(RunnerStopProof::process_identity_stopped(run_id, attempt, fence)));
            }
            let mut residue = Vec::new();
            let mut first_id = None;
            let mut identity_recorded = true;
            for record in matching {
                identity_recorded &=
                    serde_json::from_str::<PersistedRecoveryIdentity>(&record.process_identity)
                        .is_ok();
                if first_id.is_none() {
                    first_id = Some(record.session.session_id.clone());
                }
                let recovery_backend = Arc::clone(&backend);
                let recovery_record = record.clone();
                let recovered = tokio::task::spawn_blocking(move || {
                    recovery_backend.recover(&recovery_record, attempt)
                })
                .await
                .map_err(|_| failed(MicroVmStage::Reconcile, &record.session.session_id))
                .and_then(|result| result);
                match recovered {
                    Ok(report) if clean(&report) => {
                        release_base_view_lease(&record.session.session_id);
                        records.residue(record.session.session_id.clone(), Vec::new()).await?;
                        if record.session.state != MicroVmState::Stopping {
                            let current = if matches!(
                                record.session.state,
                                MicroVmState::Preparing | MicroVmState::Booting
                            ) {
                                records
                                    .transition(
                                        record.session.session_id.clone(),
                                        record.session.state,
                                        MicroVmState::Failed,
                                    )
                                    .await?;
                                MicroVmState::Failed
                            } else {
                                record.session.state
                            };
                            records
                                .transition(
                                    record.session.session_id.clone(),
                                    current,
                                    MicroVmState::Stopping,
                                )
                                .await?;
                        }
                    }
                    Ok(report) => {
                        let mut items = report.residue;
                        retain_recorded_residue(&mut items, &record.residue);
                        if items.is_empty() {
                            items.push(residue_item(
                                ResidueKind::Record,
                                &record.session.session_id,
                            ));
                        }
                        records.residue(record.session.session_id.clone(), items.clone()).await?;
                        residue.extend(items);
                    }
                    Err(Error::MicroVmTeardown { residue: items, .. }) => {
                        let mut items = items;
                        retain_recorded_residue(&mut items, &record.residue);
                        if items.is_empty() {
                            items.push(residue_item(
                                ResidueKind::Record,
                                &record.session.session_id,
                            ));
                        }
                        records.residue(record.session.session_id.clone(), items.clone()).await?;
                        residue.extend(items);
                    }
                    Err(error) => return Err(error),
                }
            }
            if residue.is_empty() {
                Ok(identity_recorded
                    .then(|| RunnerStopProof::process_identity_stopped(run_id, attempt, fence)))
            } else {
                let id = first_id.ok_or_else(|| Error::AgentRun {
                    reason: AgentRunError::RunnerLost { run_id: run_id.to_hex() },
                })?;
                Err(Error::MicroVmTeardown { session_id: id, residue })
            }
        })
    }

    fn complete_recovery(&self, proof: RunnerStopProof) -> AgentRunFuture<()> {
        let records = Arc::clone(&self.services.records);
        Box::pin(async move {
            let unsettled = records.unsettled().await?;
            for record in unsettled.into_iter().filter(|record| {
                record.session.run_id == proof.run_id()
                    && record.run_fence == proof.fence().get()
                    && record.session.state == MicroVmState::Stopping
            }) {
                records
                    .transition(
                        record.session.session_id,
                        MicroVmState::Stopping,
                        MicroVmState::Stopped,
                    )
                    .await?;
            }
            Ok(())
        })
    }
}
