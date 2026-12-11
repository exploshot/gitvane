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

    #[cfg(feature = "test-support")]
    pub fn resolved_guest_run_launch(&self, cli: AgentCli) -> Result<agents::GuestRunLaunch> {
        self.current_launch()?.resolve_guest_run(cli)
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
        #[cfg(feature = "test-support")]
        if std::env::var(TEST_DIRECT_RUNNER_ENVIRONMENT)
            .is_ok_and(|value| value == TEST_DIRECT_RUNNER_ENABLED)
        {
            return;
        }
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
        #[cfg(not(feature = "test-support"))]
        let runner: Arc<dyn AgentRunner> = Arc::new(UnavailableRunner);
        #[cfg(feature = "test-support")]
        let runner: Arc<dyn AgentRunner> =
            Arc::new(agents::DirectProcessRunner::new(Arc::clone(&leases), Arc::clone(&store)));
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
        let backend = IsolationBackend::new(&store, runner, cfg!(feature = "test-support"));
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
            pool_family: None,
            pool_wait_for_cooling: true,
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
            #[cfg(feature = "test-support")]
            environment_plan_override: None,
            granted_only: false,
            paused_proofs: Arc::new(AsyncMutex::new(HashMap::new())),
            #[cfg(feature = "test-support")]
            resume_before_transition: None,
            #[cfg(feature = "test-support")]
            resume_after_transition: None,
            #[cfg(feature = "test-support")]
            submit_after_admission: None,
            #[cfg(feature = "test-support")]
            terminal_before_session: None,
            #[cfg(feature = "test-support")]
            read_after_selection: None,
            #[cfg(feature = "test-support")]
            output_before_finish: None,
            #[cfg(feature = "test-support")]
            output_after_diagnostic: None,
            #[cfg(feature = "test-support")]
            idle_wake_after_resume: None,
            #[cfg(feature = "test-support")]
            idle_wake_before_resume: None,
            #[cfg(feature = "test-support")]
            idle_wake_duplicate: None,
            #[cfg(feature = "test-support")]
            terminal_transition_failures: Arc::new(AtomicUsize::new(0)),
            #[cfg(feature = "test-support")]
            terminal_settlement_failures: Arc::new(AtomicUsize::new(0)),
            #[cfg(feature = "test-support")]
            account_completion_failure: Arc::new(AtomicBool::new(false)),
            #[cfg(feature = "test-support")]
            account_completion_failure_run: None,
            #[cfg(feature = "test-support")]
            before_limit_pool: None,
            #[cfg(feature = "test-support")]
            fallback_after_account_acquire: None,
            #[cfg(feature = "test-support")]
            before_store_admission: None,
            #[cfg(feature = "test-support")]
            before_launch: None,
            #[cfg(feature = "test-support")]
            fail_before_launch: false,
            #[cfg(feature = "test-support")]
            before_inbox_observe: None,
            #[cfg(feature = "test-support")]
            before_inbox_stop: None,
            #[cfg(feature = "test-support")]
            before_queued_cancel_transition: None,
            #[cfg(feature = "test-support")]
            state_notify: Arc::new(Notify::new()),
            #[cfg(feature = "test-support")]
            author_settlement_waits: tokio::sync::watch::channel(Vec::new()).0,
            #[cfg(feature = "test-support")]
            control_requests: tokio::sync::watch::channel(Vec::new()).0,
            #[cfg(feature = "test-support")]
            author_transition_count: Arc::new(AtomicUsize::new(0)),
            #[cfg(feature = "test-support")]
            after_author_transition: None,
        })
    }

    #[cfg(feature = "test-support")]
    pub fn with_runner_for_test(mut self, runner: Arc<dyn AgentRunner>) -> Self {
        self.backend.send_modify(|backend| backend.replace_runner(&self.store, runner, true));
        if self.account_pool.is_none() && self.lane_profile_root.is_none() {
            self.durable_account_pool = false;
        }
        self
    }

    #[cfg(feature = "test-support")]
    pub fn attach_micro_vm_runner_for_test(&self, runner: Arc<dyn AgentRunner>) {
        self.backend
            .send_modify(|backend| backend.attach_micro_vm_runner_for_test(&self.store, runner));
    }

    #[cfg(feature = "test-support")]
    pub fn with_launch_for_test(mut self, launch: RunLaunchConfig) -> Self {
        self.launch = Arc::new(Mutex::new(launch));
        self.reload_launch_from_store = false;
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_terminal_transition_failures_for_test(
        mut self,
        failures: Arc<AtomicUsize>,
    ) -> Self {
        self.terminal_transition_failures = failures;
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_terminal_settlement_failures_for_test(
        mut self,
        failures: Arc<AtomicUsize>,
    ) -> Self {
        self.terminal_settlement_failures = failures;
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_account_completion_failure_for_test(mut self, failure: Arc<AtomicBool>) -> Self {
        self.account_completion_failure = failure;
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_account_completion_failure_for_run_test(
        mut self,
        run_id: AgentRunId,
        enabled: Arc<AtomicBool>,
    ) -> Self {
        self.account_completion_failure_run = Some((run_id, enabled));
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_before_limit_pool_for_test(mut self, gate: Arc<RunGate>) -> Self {
        self.before_limit_pool = Some(gate);
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_fallback_after_account_acquire_for_test(mut self, gate: Arc<RunGate>) -> Self {
        self.fallback_after_account_acquire = Some(gate);
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_before_store_admission_for_test(mut self, gate: Arc<RunGate>) -> Self {
        self.before_store_admission = Some(Arc::new(AsyncMutex::new(Some(gate))));
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_before_launch_for_test(mut self, gate: Arc<RunGate>) -> Self {
        self.before_launch = Some(Arc::new(AsyncMutex::new(Some(gate))));
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_fail_before_launch_for_test(mut self) -> Self {
        self.fail_before_launch = true;
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_before_inbox_observe_for_test(mut self, gate: Arc<RunGate>) -> Self {
        self.before_inbox_observe = Some(gate);
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_before_inbox_stop_for_test(mut self, gate: Arc<RunGate>) -> Self {
        self.before_inbox_stop = Some(Arc::new(AsyncMutex::new(Some(gate))));
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_before_queued_cancel_transition_for_test(mut self, gate: Arc<RunGate>) -> Self {
        self.before_queued_cancel_transition = Some(gate);
        self
    }

    #[cfg(feature = "test-support")]
    pub fn state_notifications_for_test(&self) -> Arc<Notify> {
        Arc::clone(&self.state_notify)
    }

    #[cfg(feature = "test-support")]
    pub fn author_settlement_waits_for_test(
        &self,
    ) -> tokio::sync::watch::Receiver<Vec<AgentRunId>> {
        self.author_settlement_waits.subscribe()
    }

    #[cfg(feature = "test-support")]
    pub fn control_requests_for_test(&self) -> tokio::sync::watch::Receiver<Vec<AgentRunId>> {
        self.control_requests.subscribe()
    }

    #[cfg(feature = "test-support")]
    pub fn with_after_author_transition_for_test(
        mut self,
        ordinal: usize,
        gate: Arc<RunGate>,
    ) -> Self {
        self.after_author_transition = Some((ordinal, gate));
        self
    }

    #[cfg(feature = "test-support")]
    pub fn reset_reconciliation_for_test(&self) {
        self.reconciled.store(false, Ordering::Release);
    }

    #[cfg(feature = "test-support")]
    pub async fn terminal_recovery_pending_for_test(&self, run_id: AgentRunId) -> bool {
        self.terminal_recovery.lock().await.contains_key(&run_id)
    }

    #[cfg(feature = "test-support")]
    pub async fn forget_output_slot_for_test(&self, run_id: AgentRunId) {
        self.outputs.lock().await.remove(&run_id);
    }

    #[cfg(feature = "test-support")]
    pub fn run_lease_fence_for_test(&self, record: &AgentRunRecord) -> Result<Option<u64>> {
        let repository = self
            .scope
            .admitted_worktree_for_common_directory(Path::new(&record.run.repository_id))?;
        let repository_path = repository.to_str().ok_or_else(persistence)?;
        let worktree_path = agent_worktree_path(repository_path, record.run.run_id)?;
        let admission = Arc::new(self.scope.admit(&repository)?);
        let backend = RepositoryLocalLeaseBackend::for_run_worktree(
            Arc::clone(&self.scope),
            admission.clone(),
            &worktree_path,
        )?;
        backend
            .current_record()
            .map(|record| record.map(|record| record.fence().get()))
            .map_err(|error| map_lease_error(&admission, error))
    }

    #[cfg(feature = "test-support")]
    pub fn with_resume_gates_for_test(
        mut self,
        before: Option<Arc<RunGate>>,
        after: Option<Arc<RunGate>>,
    ) -> Self {
        self.resume_before_transition = before;
        self.resume_after_transition = after;
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_submit_gate_for_test(mut self, gate: Arc<RunGate>) -> Self {
        self.submit_after_admission = Some(gate);
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_output_gates_for_test(
        mut self,
        terminal: Option<Arc<RunGate>>,
        read: Option<Arc<RunGate>>,
    ) -> Self {
        self.terminal_before_session = terminal;
        self.read_after_selection = read;
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_output_before_finish_for_test(mut self, gate: Arc<RunGate>) -> Self {
        self.output_before_finish = Some(gate);
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_output_after_diagnostic_for_test(mut self, gate: Arc<RunGate>) -> Self {
        self.output_after_diagnostic = Some(gate);
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_idle_wake_gates_for_test(
        mut self,
        after_resume: Arc<RunGate>,
        duplicate: Arc<Notify>,
    ) -> Self {
        self.idle_wake_after_resume = Some(after_resume);
        self.idle_wake_duplicate = Some(duplicate);
        self
    }

    #[cfg(feature = "test-support")]
    pub fn with_idle_wake_before_resume_for_test(
        mut self,
        gate: Arc<RunGate>,
        duplicate: Arc<Notify>,
    ) -> Self {
        self.idle_wake_before_resume = Some(Arc::new(AsyncMutex::new(Some(gate))));
        self.idle_wake_duplicate = Some(duplicate);
        self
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

    #[cfg(feature = "test-support")]
    pub fn with_environment_plan_for_test(
        mut self,
        plan: AgentEnvironmentPlan,
        data_dir: PathBuf,
    ) -> Self {
        self.environment_plan_override = Some((plan, data_dir));
        self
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

    #[cfg(feature = "test-support")]
    pub fn lane_dispatcher_for_test(&self) -> Option<&LaneDispatcher> {
        self.lane_dispatcher.as_deref()
    }

    #[cfg(feature = "test-support")]
    pub fn lane_profile_root_for_test(&self) -> Option<&Path> {
        self.lane_profile_root.as_deref()
    }

    pub fn with_no_accounts(mut self) -> Self {
        self.account_pool = None;
        self.durable_account_pool = true;
        self.require_account_pool = true;
        self
    }

    pub fn with_model_account_policy(
        mut self,
        account_pool: Arc<agents::AccountPool>,
        model_family: String,
        wait_for_cooling: bool,
    ) -> Self {
        self.account_pool = Some(account_pool);
        self.durable_account_pool = false;
        self.require_account_pool = false;
        self.pool_family = Some(model_family);
        self.pool_wait_for_cooling = wait_for_cooling;
        self
    }
}
