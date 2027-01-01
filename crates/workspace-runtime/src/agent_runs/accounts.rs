use super::*;
use crate::vm_sign_ins;

struct ProgramFetch(Arc<AtomicBool>);

impl Drop for ProgramFetch {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn claude_program_missing() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::ProgramMissing {
            program: shared_errors::HostProgramKind::ClaudeCode,
        },
    }
}

async fn claude_program_stored(data_dir: PathBuf) -> Result<bool> {
    tokio::task::spawn_blocking(move || vm_sign_ins::claude_program_stored(&data_dir))
        .await
        .map_err(|_| persistence())?
}

async fn download_claude_program(
    runner: &agents::microvm::session::MicroVmRunner,
    data_dir: PathBuf,
) -> Result<()> {
    runner.load_layer(crate::guest_layers::CLAUDE_CODE_LAYER_NAME).await.map(drop).map_err(
        |cause| match cause {
            error @ Error::MicroVmRefused {
                reason: MicroVmRefusal::ProgramDownloadFailed { .. },
                ..
            } => error,
            cause => {
                eprintln!("Claude Code program download failed: {cause}");
                claude_program_missing()
            }
        },
    )?;
    if claude_program_stored(data_dir).await? { Ok(()) } else { Err(claude_program_missing()) }
}

pub(super) fn host_relay_target(relay: &agents::HostRelayListener) -> Result<agents::RelayTarget> {
    let program = std::env::current_exe().map_err(|_| {
        run_error(AgentRunError::IsolationUnavailable {
            required: IsolationClass::Host.to_string(),
            micro_vm_refusal: None,
        })
    })?;
    Ok(agents::RelayTarget::Host { program, environment: relay.environment() })
}

impl RunServices {
    pub(super) fn current_account_pool(&self) -> Result<Option<Arc<agents::AccountPool>>> {
        if self.durable_account_pool {
            return agents::AccountPool::load_existing(
                Arc::clone(&self.store),
                Arc::new(agents::SystemAccountPoolClock),
            )
            .map(|pool| pool.map(Arc::new));
        }
        Ok(self.account_pool.clone())
    }

    pub(super) fn account_lanes_configured(&self) -> bool {
        self.lane_dispatcher.is_some() || self.lane_profile_root.is_some()
    }

    pub(super) fn account_lanes_active(&self) -> Result<bool> {
        if self.lane_dispatcher.is_some() {
            return Ok(true);
        }
        if self.lane_profile_root.is_none() {
            return Ok(false);
        }
        Ok(self.current_account_pool()?.is_some())
    }

    pub(super) fn current_lane_dispatcher(
        &self,
        pool: Arc<agents::AccountPool>,
    ) -> Result<Option<Arc<LaneDispatcher>>> {
        if let Some(profile_root) = &self.lane_profile_root {
            let registry = self.store.load_configured_account_registry()?;
            return crate::agent_run_accounts::model_lane_dispatcher(pool, registry, profile_root)
                .map(Some);
        }
        Ok(self.lane_dispatcher.clone())
    }

    pub(super) fn account_package(&self, record: &AgentRunRecord) -> Result<Option<PoolPackage>> {
        if self.current_account_pool()?.is_none() {
            if self.require_account_pool || self.durable_account_pool {
                return Err(run_error(AgentRunError::PoolNoAccounts));
            }
            return Ok(None);
        }
        let run = &record.run;
        let family = {
            let cli = if let Some(cli) = record.input.as_ref().and_then(AgentRunInput::selected_cli)
            {
                cli
            } else if self.account_lanes_configured() {
                let input = record.input.as_ref().ok_or_else(|| {
                    run_error(AgentRunError::InputUnavailable { run_id: run.run_id.to_hex() })
                })?;
                if input.provider_model().is_none() {
                    return Err(run_error(AgentRunError::ModelRequired));
                }
                return Err(Error::invalid_agent_run(
                    InvalidRequestSite::AccountLaneModelUnresolved,
                ));
            } else {
                self.cli_for_run(run.kind, None)?
            };
            model_family(tool_for_cli(cli)).to_owned()
        };
        let package = PoolPackage::new(
            run.run_id,
            family,
            record.input.as_ref().and_then(|input| input.account_pin()).cloned(),
            true,
        )?
        .enable_fallback_on_limit();
        let Some(root) = self
            .lane_profile_root
            .as_ref()
            .filter(|_| run.required_isolation == IsolationClass::MicroVm)
        else {
            return Ok(Some(package));
        };
        let sign_ins = vm_sign_ins::counted(&self.store.load_configured_account_registry()?, root)?;
        let settings = crate::operational_settings::app_settings(self.store.as_ref())?;
        let stays = !settings.agents.continue_with_other_account_at_limit;
        Ok(Some(package.in_virtual_machine(sign_ins, stays)))
    }

    pub(super) async fn retry_freed_sign_ins(&self) {
        if let Err(error) = self.observe_sign_in_supply().await {
            tracing::warn!(%error, "the free sign-ins could not be read");
        }
    }

    async fn observe_sign_in_supply(&self) -> Result<()> {
        let Some(pool) = self.current_account_pool()? else { return Ok(()) };
        let held = pool.held_runs()?;
        let sign_ins = match &self.lane_profile_root {
            Some(root) => {
                vm_sign_ins::counted(&self.store.load_configured_account_registry()?, root)?
            }
            None => HashMap::new(),
        };
        self.dispatch_backoff.lock().await.observe_sign_ins(held, sign_ins);
        Ok(())
    }

    pub(super) async fn release_ended_accounts(&self) {
        if let Err(error) = self.release_ended_leases().await {
            eprintln!("agent run account cleanup failed: {error}");
        }
    }

    async fn release_ended_leases(&self) -> Result<()> {
        let Some(pool) = self.current_account_pool()? else { return Ok(()) };
        for run_id in pool.lease_holders()? {
            if self.live.lock().await.contains_key(&run_id) {
                continue;
            }
            let record = match self.store.get_agent_run(run_id).await {
                Ok(record) => record,
                Err(Error::AgentRun { reason: AgentRunError::NotFound { .. } }) => continue,
                Err(error) => return Err(error),
            };
            if !matches!(
                record.run.state,
                RunState::Completed | RunState::Failed | RunState::Cancelled
            ) {
                continue;
            }
            self.take_waiting(run_id)?;
            match self.run_folder_holder(&record) {
                Ok(Some(_)) => {}
                Ok(None) => pool.cancel(run_id)?,
                Err(error) if shared_errors::is_repository_unavailable_code(error.code()) => {
                    pool.cancel(run_id)?
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    pub(super) async fn acquire_account(
        &self,
        record: &AgentRunRecord,
    ) -> Result<Option<(Option<AccountLeaseGuard>, Option<agents::PreparedLaneLaunch>)>> {
        let Some(package) = self.account_package(record)? else {
            return Ok(Some((None, None)));
        };
        self.release_ended_accounts().await;
        let pool = self.current_account_pool()?.ok_or_else(persistence)?;
        match pool.acquire_for_dispatch(&package)? {
            PoolAdmission::Queued => Ok(None),
            PoolAdmission::Leased(lease) => {
                let lease = AccountLeaseGuard::new(Arc::clone(&pool), lease);
                self.prepare_account_dispatch(record, &package, pool, lease).await.map(Some)
            }
        }
    }

    pub(super) async fn prepare_account_dispatch(
        &self,
        record: &AgentRunRecord,
        package: &PoolPackage,
        pool: Arc<agents::AccountPool>,
        lease: AccountLeaseGuard,
    ) -> Result<(Option<AccountLeaseGuard>, Option<agents::PreparedLaneLaunch>)> {
        let Some(dispatcher) = self.current_lane_dispatcher(pool)? else {
            return Ok((Some(lease), None));
        };
        let (model, request) = launch_request(record)?;
        let (request, relay) = self.apply_host_relay(record, request)?;
        let dispatch = dispatcher.prepare_leased(package, &model, &request, lease)?;
        let prepared =
            self.finish_prepared_launch(record, &dispatch.lease, dispatch.launch, relay).await?;
        Ok((Some(dispatch.lease), Some(prepared)))
    }

    pub(super) fn subscription_tool(lease: Option<&AccountLeaseGuard>) -> Result<AccountToolKind> {
        Ok(lease.ok_or_else(persistence)?.leased_account()?.tool)
    }

    fn apply_host_relay(
        &self,
        record: &AgentRunRecord,
        request: AgentLaunchRequest,
    ) -> Result<(AgentLaunchRequest, Option<agents::HostRelayListener>)> {
        if record.run.required_isolation != IsolationClass::Host {
            return Ok((request, None));
        }
        let fence = RepositoryLeaseFence::try_from(record.lease_fence.ok_or_else(persistence)?)
            .map_err(|_| persistence())?;
        let session_id = shared_errors::MicroVmSessionId::try_from(record.run.run_id.to_hex())?;
        let relay = agents::HostRelayListener::open(record.run.run_id, fence, session_id)?;
        let request = request.with_relay(host_relay_target(&relay)?);
        Ok((request, Some(relay)))
    }

    pub(super) async fn place_host_session(
        &self,
        run_id: AgentRunId,
        lease: Option<&AccountLeaseGuard>,
        session: &CliSessionId,
    ) -> Result<()> {
        let unavailable =
            || run_error(AgentRunError::SessionUnavailable { run_id: run_id.to_hex() });
        let (Some(root), Some(lease)) = (self.lane_profile_root.clone(), lease) else {
            return Err(unavailable());
        };
        if self.live.lock().await.contains_key(&run_id) {
            return Err(unavailable());
        }
        let account = lease.leased_account().map_err(|_| unavailable())?.credential_id;
        let registry = self.store.load_configured_account_registry().map_err(|_| unavailable())?;
        let session = session.clone();
        tokio::task::spawn_blocking(move || {
            agents::place_cli_session(&root, registry.accounts(), &account, &session)
        })
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| unavailable())
    }

    async fn finish_prepared_launch(
        &self,
        record: &AgentRunRecord,
        lease: &AccountLeaseGuard,
        launch: LaneLaunch,
        relay: Option<agents::HostRelayListener>,
    ) -> Result<agents::PreparedLaneLaunch> {
        if record.run.required_isolation != IsolationClass::Host {
            if lease.leased_account()?.tool == AccountToolKind::ClaudeCode {
                self.await_claude_program(record.run.run_id).await?;
            }
            let account_disks = match &launch {
                LaneLaunch::Subscription(_) => self.lease_account_disk(lease).await?,
                LaneLaunch::ApiKey { .. } => None,
            };
            let keyed_program = match &launch {
                LaneLaunch::Subscription(_) => None,
                LaneLaunch::ApiKey { .. } => self.keyed_program(lease).await?,
            };
            return Ok(agents::PreparedLaneLaunch {
                account_disks,
                keyed_program,
                ..agents::PreparedLaneLaunch::guest(launch)
            });
        }
        if relay.is_none() {
            return Err(run_error(AgentRunError::IsolationUnavailable {
                required: IsolationClass::Host.to_string(),
                micro_vm_refusal: None,
            }));
        }
        let host_key = match &launch {
            LaneLaunch::Subscription(_) => None,
            LaneLaunch::ApiKey { .. } => {
                let account_id = lease.leased_account()?.credential_id;
                Some(self.open_host_key_credential(account_id, record.run.run_id).await?)
            }
        };
        let server_environment = Vec::new();
        Ok(agents::PreparedLaneLaunch {
            launch,
            relay,
            host_key,
            server_environment,
            account_disks: None,
            keyed_program: None,
        })
    }

    async fn keyed_program(
        &self,
        lease: &AccountLeaseGuard,
    ) -> Result<Option<agents::microvm::backend::GuestLayerDisk>> {
        let tool = lease.leased_account()?.tool;
        if tool != AccountToolKind::Antigravity {
            return Ok(None);
        }
        let data_dir = self
            .history_root
            .clone()
            .ok_or(Error::AgentHistory { reason: AgentHistoryRejection::StorageUnavailable })?;
        let store = Arc::clone(&self.store);
        tokio::task::spawn_blocking(move || {
            require_antigravity_terms(store.as_ref())?;
            vm_sign_ins::host_program_disk(&data_dir, tool)
        })
        .await
        .map_err(|_| persistence())?
    }

    async fn lease_account_disk(
        &self,
        lease: &AccountLeaseGuard,
    ) -> Result<Option<agents::microvm::backend::AccountDisks>> {
        let Some(profile_root) = self.lane_profile_root.clone() else {
            return Ok(None);
        };
        let data_dir = self
            .history_root
            .clone()
            .ok_or(Error::AgentHistory { reason: AgentHistoryRejection::StorageUnavailable })?;
        let pool = self.current_account_pool()?.ok_or_else(persistence)?;
        let account_id = lease.leased_account()?.credential_id;
        let remembered = pool.remembered_sign_in(lease.lease()?)?;
        let store = Arc::clone(&self.store);
        let (number, disks) = tokio::task::spawn_blocking(move || {
            let registry = store.load_configured_account_registry()?;
            let profile = registry
                .accounts()
                .iter()
                .find(|profile| profile.id == account_id)
                .ok_or_else(persistence)?;
            if profile.tool == AccountToolKind::Antigravity {
                require_antigravity_terms(store.as_ref())?;
            }
            vm_sign_ins::lease_for_run(&data_dir, &profile_root, profile, remembered)
        })
        .await
        .map_err(|_| persistence())??;
        pool.remember_sign_in(lease.lease()?, number)?;
        Ok(Some(disks))
    }

    async fn await_claude_program(&self, run_id: AgentRunId) -> Result<()> {
        let Some(runner) = self.micro_vm() else {
            return Ok(());
        };
        let data_dir = self
            .history_root
            .clone()
            .ok_or(Error::AgentHistory { reason: AgentHistoryRejection::StorageUnavailable })?;
        if claude_program_stored(data_dir.clone()).await? {
            return Ok(());
        }
        self.program_waiters.lock().map_err(|_| persistence())?.insert(run_id);
        if !self.program_fetching.swap(true, Ordering::AcqRel) {
            let fetching = ProgramFetch(Arc::clone(&self.program_fetching));
            let services = self.clone();
            tokio::spawn(async move {
                let outcome = download_claude_program(&runner, data_dir).await;
                if let Err(error) = services.settle_program_waiters(outcome, fetching).await {
                    eprintln!("agent runs waiting for Claude Code were not settled: {error}");
                }
            });
        }
        Err(run_error(AgentRunError::Capacity))
    }

    async fn settle_program_waiters(
        &self,
        outcome: Result<()>,
        fetching: ProgramFetch,
    ) -> Result<()> {
        let waiting = std::mem::take(&mut *self.program_waiters.lock().map_err(|_| persistence())?);
        drop(fetching);
        let _dispatch = self.dispatch_lock.lock().await;
        match outcome {
            Ok(()) => {
                let mut backoff = self.dispatch_backoff.lock().await;
                waiting.into_iter().for_each(|run_id| backoff.clear(run_id));
            }
            Err(error) if self.finishing.load(Ordering::Acquire) => return Err(error),
            Err(error) => {
                let failure = RunFailure::Validation { reason: error.to_string() };
                for run_id in waiting {
                    self.fail_queued(run_id, failure.clone()).await?;
                }
            }
        }
        self.queue_notify.notify_one();
        Ok(())
    }

    async fn open_host_key_credential(
        &self,
        account_id: AccountId,
        run_id: AgentRunId,
    ) -> Result<agents::HostKeyRunCredential> {
        let opener = self
            .key_lease_opener
            .as_ref()
            .ok_or(Error::ModelKeyRefused { reason: ModelKeyRefusal::LocalAddressUnavailable })?;
        let profile_root = self.lane_profile_root.as_deref().ok_or_else(persistence)?;
        let registry = self.store.load_configured_account_registry()?;
        let profile = registry
            .accounts()
            .iter()
            .find(|profile| profile.id == account_id)
            .ok_or_else(persistence)?;
        let directory = agents::ensure_key_profile_directory(profile_root, profile)?;
        let lease = opener(account_id, run_id).await?;
        agents::HostKeyRunCredential::new(lease, directory)
    }

    pub(super) fn dispatch_fallback(
        &self,
        run_id: AgentRunId,
        lease: AccountLeaseGuard,
    ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + '_>> {
        Box::pin(async move {
            let _dispatch = self.dispatch_lock.lock().await;
            self.dispatch_fallback_inner(run_id, lease).await
        })
    }

    pub(super) async fn dispatch_fallback_inner(
        &self,
        run_id: AgentRunId,
        mut lease: AccountLeaseGuard,
    ) -> Result<()> {
        let record = self.store.get_agent_run(run_id).await?;
        if record.run.state != RunState::Queued {
            return Ok(());
        }
        lease.release()?;
        self.drain_queue_locked(None).await?;

        Ok(())
    }

    pub(super) fn dispatch_capacity(&self) -> Result<usize> {
        let configured = crate::operational_settings::app_settings(self.store.as_ref())?
            .agents
            .max_concurrent_agents as usize;
        Ok(self.capacity.min(configured).min(self.leases.capacity()))
    }
}

fn require_antigravity_terms(store: &SqlStore) -> Result<()> {
    if crate::operational_settings::app_settings(store)?.antigravity_terms_confirmed {
        return Ok(());
    }
    Err(run_error(AgentRunError::AntigravityTermsUnconfirmed))
}
