use super::*;

impl RunServices {
    pub(super) fn current_launch(&self) -> Result<RunLaunchConfig> {
        let launch = if self.reload_launch_from_store {
            RunLaunchConfig::from_store_and_host_environment(self.store.as_ref())?
        } else {
            self.launch.lock().map(|launch| launch.clone()).map_err(|_| persistence())?
        };
        let backend = self.backend.borrow();
        if backend.micro_vm_refusal.is_none()
            && backend.runner_for(IsolationClass::MicroVm).is_some()
        {
            Ok(launch.with_installed_guest_image())
        } else {
            Ok(launch)
        }
    }

    pub fn with_live_launch_config(mut self) -> Self {
        self.reload_launch_from_store = true;
        self
    }

    pub fn set_local_task_launch_override(
        &self,
        profile: Option<store::LocalTaskLaunchOverride>,
    ) -> Result<()> {
        let mut launch = self.launch.lock().map_err(|_| persistence())?;
        *launch =
            crate::agent_run_launch::set_local_task_launch_override(self.store.as_ref(), profile)?;
        Ok(())
    }

    pub fn conflict_available(&self) -> Result<bool> {
        Ok(self.conflict_model_family()?.is_some())
    }

    pub fn conflict_model_family(&self) -> Result<Option<String>> {
        self.refresh_micro_vm()?;
        let account_pool_available = self.current_account_pool()?.is_some();
        if !(self.reconciled.load(Ordering::Acquire)
            && self.history_root.is_some()
            && self.runner_configured()
            && self.runner().isolation() == IsolationClass::MicroVm
            && account_pool_available
            && self.account_lanes_configured())
        {
            return Ok(None);
        }
        let cli = self.cli_for_run(RunKind::Conflict, None)?;
        match self
            .current_launch()?
            .resolve_guest_run(cli)
            .and_then(|_| self.validate_micro_vm_model(cli, None))
        {
            Ok(_) => {}
            Err(Error::MicroVmRefused { .. }) => return Ok(None),
            Err(error) => return Err(error),
        }
        Ok(Some(self.current_launch()?.resolve_guest_run(cli)?.profile.program))
    }

    pub fn new_isolated(
        scope: Arc<RepositoryScope>,
        store: Arc<SqlStore>,
        scheduler: GitScheduler,
        leases: Arc<LeaseService>,
        capacity: usize,
        launch: RunLaunchConfig,
    ) -> Result<Self> {
        let mut services = Self::new(scope, store, scheduler, leases, capacity, launch)?;
        services.install_unavailable_runner();
        Ok(services)
    }

    pub fn new_isolated_no_accounts(
        scope: Arc<RepositoryScope>,
        store: Arc<SqlStore>,
        scheduler: GitScheduler,
        leases: Arc<LeaseService>,
        capacity: usize,
        launch: RunLaunchConfig,
    ) -> Result<Self> {
        let mut services =
            Self::new_inner(scope, store, scheduler, leases, capacity, launch, false)?;
        services.install_unavailable_runner();
        Ok(services.with_no_accounts())
    }

    pub(super) fn install_unavailable_runner(&mut self) {
        let runner: Arc<dyn AgentRunner> = Arc::new(UnavailableRunner);
        self.backend.send_modify(|backend| backend.replace_runner(&self.store, runner, false));
    }

    pub fn new(
        scope: Arc<RepositoryScope>,
        store: Arc<SqlStore>,
        scheduler: GitScheduler,
        leases: Arc<LeaseService>,
        capacity: usize,
        launch: RunLaunchConfig,
    ) -> Result<Self> {
        Self::new_inner(scope, store, scheduler, leases, capacity, launch, true)
    }

    pub(super) fn new_inner(
        scope: Arc<RepositoryScope>,
        store: Arc<SqlStore>,
        scheduler: GitScheduler,
        leases: Arc<LeaseService>,
        capacity: usize,
        launch: RunLaunchConfig,
        load_existing_pool: bool,
    ) -> Result<Self> {
        let runner: Arc<dyn AgentRunner> = Arc::new(UnavailableRunner);

        if capacity == 0 {
            return Err(Error::invalid_agent_run(InvalidRequestSite::RunCapacityZero));
        }
        let account_pool = if load_existing_pool {
            agents::AccountPool::load_existing(
                Arc::clone(&store),
                Arc::new(agents::SystemAccountPoolClock),
            )?
            .map(Arc::new)
        } else {
            None
        };
        let backend = IsolationBackend::new(&store, runner, false);
        let injected_credentials = InjectedCredentials::observing(&store)?;
        Ok(Self {
            scope,
            reconciliation_repository: None,
            store,
            scheduler,
            leases,
            capacity,
            account_pool,
            lane_dispatcher: None,
            lane_profile_root: None,
            durable_account_pool: load_existing_pool,
            require_account_pool: false,
            admission: Arc::new(Mutex::new(())),
            reconciled: Arc::new(AtomicBool::new(false)),
            reconcile_lock: Arc::new(AsyncMutex::new(())),
            dispatch_lock: Arc::new(AsyncMutex::new(())),
            queue_worker_started: Arc::new(AtomicBool::new(false)),
            queue_notify: Arc::new(Notify::new()),
            settlement_notify: Arc::new(Notify::new()),
            queue_lifetime: Arc::new(()),
            command_run_ids: None,
            launch: Arc::new(Mutex::new(launch)),
            reload_launch_from_store: false,
            backend: Arc::new(watch::channel(backend).0),
            micro_vm_redetector: None,
            redetect_lock: Arc::new(Mutex::new(())),
            mcp_host: None,
            injected_credentials,
            bus: None,
            live: Arc::new(AsyncMutex::new(HashMap::new())),
            abandoned_authors: Arc::new(AsyncMutex::new(HashSet::new())),
            terminal_recovery: Arc::new(AsyncMutex::new(HashMap::new())),
            terminal_recovery_errors: Arc::new(AsyncMutex::new(HashSet::new())),
            microvm_recovery_errors: Arc::new(AsyncMutex::new(HashMap::new())),
            recovery_completion_errors: Arc::new(AsyncMutex::new(HashMap::new())),
            pending_terminal_settlements: Arc::new(AsyncMutex::new(HashSet::new())),
            pending_recovery_proofs: Arc::new(AsyncMutex::new(HashMap::new())),
            outputs: Arc::new(AsyncMutex::new(HashMap::new())),
            retained_outputs: Arc::new(AsyncMutex::new(HashMap::new())),
            idle_wakes: Arc::new(AsyncMutex::new(HashSet::new())),
            dispatch_backoff: Arc::new(AsyncMutex::new(DispatchBackoff::default())),
            history_root: None,
            granted_only: false,
            paused_proofs: Arc::new(AsyncMutex::new(HashMap::new())),
        })
    }

    pub fn with_micro_vm_runner(
        self,
        runner: Arc<agents::microvm::session::MicroVmRunner>,
    ) -> Self {
        self.backend.send_modify(|backend| backend.attach_micro_vm(&self.store, runner));
        self
    }

    pub fn with_micro_vm_redetector(mut self, redetector: Arc<MicroVmRedetector>) -> Self {
        self.micro_vm_redetector = Some(redetector);
        self
    }

    pub fn with_os_sandbox_runner(self) -> Result<Self> {
        let runner: Arc<dyn AgentRunner> = Arc::new(agents::DirectProcessRunner::os_sandbox(
            Arc::clone(&self.leases),
            Arc::clone(&self.store),
        )?);
        self.backend.send_modify(|backend| backend.replace_runner(&self.store, runner, true));
        Ok(self)
    }

    pub fn with_mcp_host(mut self, host: Arc<dyn RunMcpHost>) -> Self {
        self.mcp_host = Some(host);
        self
    }

    pub fn injected_credentials(&self) -> InjectedCredentials {
        self.injected_credentials.clone()
    }

    pub fn with_owned_command_runs(mut self) -> Self {
        self.command_run_ids = Some(Arc::new(Mutex::new(HashSet::new())));
        self
    }

    pub(super) fn permits_run(&self, run_id: AgentRunId) -> Result<bool> {
        match &self.command_run_ids {
            Some(ids) => Ok(ids.lock().map_err(|_| persistence())?.contains(&run_id)),
            None => Ok(true),
        }
    }

    pub fn with_bus(mut self, bus: BusService) -> Self {
        self.bus = Some(bus);
        self
    }

    pub fn bus(&self) -> Option<&BusService> {
        self.bus.as_ref()
    }

    pub fn guest_layer_root(&self) -> Option<&Path> {
        self.history_root.as_deref()
    }

    pub fn with_history_root(mut self, root: PathBuf) -> Self {
        self.history_root = Some(root);
        self
    }

    pub fn with_granted_scope(mut self) -> Self {
        self.granted_only = true;
        self
    }

    pub(super) fn in_granted_scope(&self, record: &AgentRunRecord) -> bool {
        !self.granted_only
            || self
                .scope
                .admitted_worktree_for_common_directory(Path::new(&record.run.repository_id))
                .is_ok()
    }

    pub(super) fn in_reconciliation_scope(&self, record: &AgentRunRecord) -> bool {
        self.in_granted_scope(record)
            && self
                .reconciliation_repository
                .as_deref()
                .is_none_or(|repository_id| record.run.repository_id == repository_id)
    }

    pub fn with_reconciliation_repository(mut self, repository_id: String) -> Self {
        self.reconciliation_repository = Some(repository_id);
        self
    }

    pub fn with_account_pool(mut self, account_pool: Arc<agents::AccountPool>) -> Self {
        self.account_pool = Some(account_pool);
        self.durable_account_pool = false;
        self.require_account_pool = false;
        self
    }

    pub fn with_lane_dispatcher(mut self, dispatcher: Arc<LaneDispatcher>) -> Self {
        self.lane_dispatcher = Some(dispatcher);
        self.lane_profile_root = None;
        self
    }

    pub fn with_durable_account_lanes(mut self, profile_root: PathBuf) -> Self {
        self.account_pool = None;
        self.lane_dispatcher = None;
        self.lane_profile_root = Some(profile_root);
        self.durable_account_pool = true;
        self.require_account_pool = true;
        self
    }

    pub fn with_no_accounts(mut self) -> Self {
        self.account_pool = None;
        self.durable_account_pool = true;
        self.require_account_pool = true;
        self
    }
}
