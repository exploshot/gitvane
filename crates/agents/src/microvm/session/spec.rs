use super::*;

pub struct SessionSpec {
    pub(super) description: SessionDescription,
    pub(super) fence: RepositoryLeaseFence,
    pub(super) worktree: AgentWorktreeIdentity,
    pub(super) active_checkout: PathBuf,
    pub(super) artifacts: SessionArtifacts,
    pub(super) scratch_root: ScratchRoot,
    pub(super) limits: ResourceLimits,
    pub(super) physical_scratch_bytes: u64,
    pub(super) egress_revision: u64,
    pub(super) egress_account_id: Option<shared_types::account_registry::AccountId>,
    pub(super) network_policy: Option<(Vec<String>, Vec<String>)>,
    pub(super) selected_cli_profile: Option<SelectedCliProfile>,
    pub(super) restored_environment:
        Option<(Arc<AgentEnvironmentCache>, SelectedAgentEnvironmentSnapshot)>,
    pub(super) restored_source: Option<std::fs::File>,
    pub(super) launch_fence: Option<Arc<dyn crate::RunStartFence>>,
}

#[derive(Clone)]
pub struct SessionCapacity {
    pub(super) scratch_root: ScratchRoot,
    pub(super) limits: ResourceLimits,
}

impl SessionCapacity {
    pub fn new(scratch_root: ScratchRoot, limits: ResourceLimits) -> Self {
        Self { scratch_root, limits }
    }
}

impl SessionSpec {
    pub fn new(
        description: SessionDescription,
        fence: RepositoryLeaseFence,
        worktree: AgentWorktreeIdentity,
        active_checkout: PathBuf,
        artifacts: SessionArtifacts,
        capacity: SessionCapacity,
        egress_revision: u64,
    ) -> Result<Self> {
        if description.isolation() != IsolationClass::MicroVm
            || description.state != MicroVmState::Preparing
            || egress_revision == 0
            || worktree.canonical_path == active_checkout
            || !active_checkout.is_absolute()
        {
            return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::InsufficientIsolation));
        }
        Ok(Self {
            description,
            fence,
            worktree,
            active_checkout,
            artifacts,
            scratch_root: capacity.scratch_root,
            limits: capacity.limits,
            physical_scratch_bytes: capacity.limits.scratch_bytes,
            egress_revision,
            egress_account_id: None,
            network_policy: None,
            selected_cli_profile: None,
            restored_environment: None,
            restored_source: None,
            launch_fence: None,
        })
    }

    pub fn with_selected_cli_profile(mut self, profile: SelectedCliProfile) -> Self {
        self.selected_cli_profile = Some(profile);
        self
    }

    pub fn with_launch_fence(mut self, fence: Arc<dyn crate::RunStartFence>) -> Self {
        self.launch_fence = Some(fence);
        self
    }

    pub(super) fn with_restored_environment(
        mut self,
        cache: Arc<AgentEnvironmentCache>,
        selected: SelectedAgentEnvironmentSnapshot,
    ) -> Self {
        self.restored_environment = Some((cache, selected));
        self
    }

    pub(super) fn device_plan(
        &self,
        share: &WorktreeShare,
        scratch: &ScratchLayer,
        restored_source: Option<&std::fs::File>,
    ) -> Result<DevicePlan> {
        self.artifacts.device_plan(DevicePlanRequest {
            session_id: self.description.session_id.clone(),
            architecture: self.description.architecture,
            scratch_disk: scratch.scratch_path(),
            share: self.worktree.canonical_path.clone(),
            resources: GuestResources {
                vcpus: self.limits.vcpus,
                memory_bytes: self.limits.memory_bytes,
                scratch_bytes: self.physical_scratch_bytes,
            },
            held_share: Some(share.directory()?),
            restored_source,
            fresh_scratch: Some(scratch),
            read_only_share: false,
        })
    }

    pub(super) fn prepare_device_plan(
        &mut self,
        share: &WorktreeShare,
        scratch: &ScratchLayer,
    ) -> Result<DevicePlan> {
        match self.device_plan(share, scratch, self.restored_source.as_ref()) {
            Err(Error::AgentRun { reason: AgentRunError::EnvironmentRestoreUnavailable })
                if self.restored_source.is_some() =>
            {
                scratch.reset_environment()?;
                self.restored_source = None;
                self.restored_environment = None;
                self.device_plan(share, scratch, None)
            }
            result => result,
        }
    }

    #[cfg(feature = "test-support")]
    pub fn prepare_device_plan_for_test(
        &mut self,
        share: &WorktreeShare,
        scratch: &ScratchLayer,
    ) -> Result<DevicePlan> {
        self.prepare_device_plan(share, scratch)
    }

    pub fn with_egress_account_id(
        mut self,
        account_id: Option<shared_types::account_registry::AccountId>,
    ) -> Self {
        self.egress_account_id = account_id;
        self
    }

    pub fn with_network_policy(
        mut self,
        setup_hosts: Vec<String>,
        agent_hosts: Vec<String>,
    ) -> Self {
        self.network_policy = Some((setup_hosts, agent_hosts));
        self
    }

    pub fn description(&self) -> &SessionDescription {
        &self.description
    }

    pub fn worktree_path(&self) -> &Path {
        &self.worktree.canonical_path
    }
}

pub trait SessionBackend: Send + Sync {
    fn verify_artifacts(&self, spec: &SessionSpec) -> Result<()>;
    fn verify_host(&self, spec: &SessionSpec) -> Result<()>;
    fn verify_sandbox(&self, spec: &SessionSpec) -> Result<()>;
    fn launch(
        &self,
        spec: &mut SessionSpec,
        share: &WorktreeShare,
        scratch: &ScratchLayer,
    ) -> Result<BackendHandle>;
    fn recover(&self, record: &MicroVmRecord, attempt: RunAttempt) -> Result<TeardownReport>;
}

pub trait SessionRecords: Send + Sync {
    fn preparing(&self, record: NewMicroVmRecord) -> SessionFuture<()>;
    fn transition(
        &self,
        id: MicroVmSessionId,
        expected: MicroVmState,
        next: MicroVmState,
    ) -> SessionFuture<()>;
    fn process_identity(&self, id: MicroVmSessionId, identity: String) -> SessionFuture<()>;
    fn process_exited(
        &self,
        id: MicroVmSessionId,
        expected_identity: String,
        stopped_identity: String,
    ) -> SessionFuture<()>;
    fn profile_revoked(&self, id: MicroVmSessionId) -> SessionFuture<()>;
    fn residue(&self, id: MicroVmSessionId, items: Vec<TeardownResidue>) -> SessionFuture<()>;
    fn record(&self, id: MicroVmSessionId) -> SessionFuture<Option<MicroVmRecord>>;
    fn unsettled(&self) -> SessionFuture<Vec<MicroVmRecord>>;
}

pub struct SqlSessionRecords {
    pub(super) store: Arc<SqlStore>,
}

impl SqlSessionRecords {
    pub fn new(store: Arc<SqlStore>) -> Self {
        Self { store }
    }
}

impl SessionRecords for SqlSessionRecords {
    fn preparing(&self, record: NewMicroVmRecord) -> SessionFuture<()> {
        let store = Arc::clone(&self.store);
        Box::pin(async move { store.record_microvm_preparing(record).await })
    }

    fn transition(
        &self,
        id: MicroVmSessionId,
        expected: MicroVmState,
        next: MicroVmState,
    ) -> SessionFuture<()> {
        let store = Arc::clone(&self.store);
        Box::pin(async move { store.transition_microvm_state(id, expected, next).await })
    }

    fn process_identity(&self, id: MicroVmSessionId, identity: String) -> SessionFuture<()> {
        let store = Arc::clone(&self.store);
        Box::pin(async move { store.record_microvm_process_identity(id, identity).await })
    }

    fn process_exited(
        &self,
        id: MicroVmSessionId,
        expected_identity: String,
        stopped_identity: String,
    ) -> SessionFuture<()> {
        let store = Arc::clone(&self.store);
        Box::pin(async move {
            store.record_microvm_process_exited(id, expected_identity, stopped_identity).await
        })
    }

    fn profile_revoked(&self, id: MicroVmSessionId) -> SessionFuture<()> {
        let store = Arc::clone(&self.store);
        Box::pin(async move { store.record_microvm_profile_revoked(id).await })
    }

    fn residue(&self, id: MicroVmSessionId, items: Vec<TeardownResidue>) -> SessionFuture<()> {
        let store = Arc::clone(&self.store);
        Box::pin(async move { store.record_microvm_residue(id, items).await })
    }

    fn record(&self, id: MicroVmSessionId) -> SessionFuture<Option<MicroVmRecord>> {
        let store = Arc::clone(&self.store);
        Box::pin(async move { store.get_microvm_record(id).await })
    }

    fn unsettled(&self) -> SessionFuture<Vec<MicroVmRecord>> {
        let store = Arc::clone(&self.store);
        Box::pin(async move { store.list_unsettled_microvms().await })
    }
}

pub trait SessionGateway: Send + Sync {
    fn issue(
        &self,
        session: &MicroVmSessionId,
        nonce: &[u8],
        revision: u64,
        account_id: Option<&shared_types::account_registry::AccountId>,
    ) -> Result<Vec<u8>>;
    fn bind_run(&self, _session: &MicroVmSessionId, _run_id: AgentRunId) -> Result<()> {
        Ok(())
    }
    fn revoke(&self, session: &MicroVmSessionId) -> Result<()>;
    fn switch_policy(
        &self,
        _session: &MicroVmSessionId,
        _repository_id: &str,
        _setup_hosts: &[String],
        _agent_hosts: &[String],
        _credentials_enabled: bool,
    ) -> Result<()> {
        Err(Error::AgentRun { reason: AgentRunError::EnvironmentNetworkUnavailable })
    }
    fn request(
        &self,
        session: MicroVmSessionId,
        nonce: [u8; HOST_NONCE_BYTES],
        revision: u64,
        request: GatewayEgressRequest,
    ) -> GatewayFuture<'_>;
}

pub type GatewayFuture<'a> =
    Pin<Box<dyn Future<Output = Result<GatewayEgressOutcome>> + Send + 'a>>;

#[derive(Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum GatewayEgressMethod {
    Get,
    Post,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GatewayEgressRequest {
    pub capability: Vec<u8>,
    pub url: String,
    pub method: GatewayEgressMethod,
    pub account_id: String,
    pub body: Vec<u8>,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
}

pub struct GatewayEgressResponse {
    pub status: u16,
    pub body: GatewayEgressBody,
}

pub enum GatewayEgressBody {
    Complete(Vec<u8>),
    Streaming(mpsc::Receiver<Result<Option<Vec<u8>>>>),
    Chunked(mpsc::Receiver<Result<Option<Vec<u8>>>>),
    WebSocket {
        accept: String,
        sender: mpsc::Sender<Vec<u8>>,
        receiver: mpsc::Receiver<Result<Option<Vec<u8>>>>,
    },
}

pub enum GatewayEgressVerdict {
    Allowed { status: u16, elapsed_ms: u64 },
    Denied(EgressDenyReason),
}

pub struct GatewayEgressDecision {
    pub host: EgressHost,
    pub verdict: GatewayEgressVerdict,
}

pub struct GatewayEgressOutcome {
    pub decisions: Vec<GatewayEgressDecision>,
    pub response: Result<GatewayEgressResponse>,
}

pub trait SessionClock: Send + Sync {
    fn now(&self) -> Instant;
}

pub struct SystemSessionClock;

impl SessionClock for SystemSessionClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

pub trait GuestTransport: Send + Sync {
    fn handshake(
        &self,
        backend: &BackendHandle,
        description: &SessionDescription,
        nonce: &[u8; HOST_NONCE_BYTES],
        mount_identity: &MountIdentity,
    ) -> Result<GuestHandshake>;
    fn send(&self, frame: GuestFrame) -> Result<()>;
    fn exchange(&self, frame: GuestFrame) -> Result<GuestFrame>;
    fn exchange_bounded(&self, frame: GuestFrame, timeout: Duration) -> Result<GuestFrame>;
    fn abort_exchange(&self) -> Result<()> {
        Ok(())
    }
    fn next(&self) -> Pin<Box<dyn Future<Output = Result<GuestFrame>> + Send + '_>>;
    fn close_stdin(&self, sequence: u64) -> Result<()>;
    fn close(&self, id: &MicroVmSessionId) -> Result<()>;
    fn open_mcp(&self, backend: &BackendHandle, hello: &[u8]) -> Result<Box<dyn VmStream>>;
    fn start_egress(
        &self,
        backend: &BackendHandle,
        session: &MicroVmSessionId,
        nonce: [u8; HOST_NONCE_BYTES],
        capability: &[u8],
    ) -> Result<()>;
}

pub(super) type WorktreeRevalidator = dyn Fn(&WorktreeShare) -> Result<()> + Send + Sync;

#[derive(Clone)]
pub struct SessionServices {
    pub(super) backend: Arc<dyn SessionBackend>,
    pub(super) records: Arc<dyn SessionRecords>,
    pub(super) gateway: Arc<dyn SessionGateway>,
    pub(super) transport: Arc<dyn GuestTransport>,
    pub(super) transport_factory: Option<Arc<dyn Fn() -> Arc<dyn GuestTransport> + Send + Sync>>,
    pub(super) clock: Arc<dyn SessionClock>,
    pub(super) worktree_revalidator: Arc<WorktreeRevalidator>,
}

impl SessionServices {
    pub fn new(
        backend: Arc<dyn SessionBackend>,
        records: Arc<dyn SessionRecords>,
        gateway: Arc<dyn SessionGateway>,
        transport: Arc<dyn GuestTransport>,
        clock: Arc<dyn SessionClock>,
    ) -> Self {
        Self {
            backend,
            records,
            gateway,
            transport,
            transport_factory: None,
            clock,
            worktree_revalidator: Arc::new(WorktreeShare::revalidate),
        }
    }

    pub fn with_transport_factory(
        mut self,
        factory: Arc<dyn Fn() -> Arc<dyn GuestTransport> + Send + Sync>,
    ) -> Self {
        self.transport_factory = Some(factory);
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_worktree_revalidator_for_test(
        mut self,
        revalidator: Arc<WorktreeRevalidator>,
    ) -> Self {
        self.worktree_revalidator = revalidator;
        self
    }

    pub(super) fn for_session(mut self) -> Self {
        if let Some(factory) = &self.transport_factory {
            self.transport = factory();
        }
        self
    }
}
