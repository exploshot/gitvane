use super::*;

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
        if self.injected_credentials.holds(record.run.run_id)? {
            return Ok(None);
        }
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
        Ok(Some(
            PoolPackage::new(
                run.run_id,
                family,
                record.input.as_ref().and_then(|input| input.account_pin()).cloned(),
                true,
            )?
            .enable_fallback_on_limit()
            .without_host_only(self.accounts_for_this_computer_only(run.required_isolation)?),
        ))
    }

    fn accounts_for_this_computer_only(
        &self,
        isolation: IsolationClass,
    ) -> Result<Vec<shared_types::account_registry::AccountId>> {
        let Some(root) = &self.lane_profile_root else {
            return Ok(Vec::new());
        };
        if isolation == IsolationClass::Host || !cfg!(target_os = "macos") {
            return Ok(Vec::new());
        }
        let registry = self.store.load_configured_account_registry()?;
        Ok(registry
            .accounts()
            .iter()
            .filter(|profile| agents::needs_sign_in_on_this_computer(profile, root))
            .map(|profile| profile.id.clone())
            .collect())
    }

    pub(super) async fn acquire_account(
        &self,
        record: &AgentRunRecord,
    ) -> Result<Option<(Option<AccountLeaseGuard>, Option<agents::PreparedLaneLaunch>)>> {
        let Some(package) = self.account_package(record)? else {
            return Ok(Some((None, self.injected_lane_launch(record).await?)));
        };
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

    pub(super) fn subscription_tool(
        &self,
        run_id: AgentRunId,
        lease: Option<&AccountLeaseGuard>,
    ) -> Result<AccountToolKind> {
        match lease {
            Some(lease) => Ok(lease.leased_account()?.tool),
            None => Ok(self.injected_credentials.egress(run_id)?.ok_or_else(persistence)?.0),
        }
    }

    pub(super) async fn injected_lane_launch(
        &self,
        record: &AgentRunRecord,
    ) -> Result<Option<agents::PreparedLaneLaunch>> {
        let Some((tool, account)) = self.injected_credentials.egress(record.run.run_id)? else {
            return Ok(None);
        };
        let (model, request) = launch_request(record)?;
        let (request, relay) = self.apply_host_relay(record, request)?;
        let launch = agents::injected_subscription_launch(tool, &model, &request, &account)?;
        self.finish_injected_prepared_launch(record, launch, relay).await.map(Some)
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
            return Ok(agents::PreparedLaneLaunch::guest(launch));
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
        Ok(agents::PreparedLaneLaunch { launch, relay, host_key, server_environment })
    }

    async fn finish_injected_prepared_launch(
        &self,
        record: &AgentRunRecord,
        launch: LaneLaunch,
        relay: Option<agents::HostRelayListener>,
    ) -> Result<agents::PreparedLaneLaunch> {
        if record.run.required_isolation != IsolationClass::Host {
            return Ok(agents::PreparedLaneLaunch::guest(launch));
        }
        if relay.is_none() {
            return Err(run_error(AgentRunError::IsolationUnavailable {
                required: IsolationClass::Host.to_string(),
                micro_vm_refusal: None,
            }));
        }
        if matches!(launch, LaneLaunch::ApiKey { .. }) {
            return Err(Error::AgentTooling {
                reason: AgentToolingRejection::HostKeyConfigurationRejected,
            });
        }
        let server_environment = Vec::new();
        Ok(agents::PreparedLaneLaunch { launch, relay, host_key: None, server_environment })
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

    pub(super) fn dispatch_capacity(&self, record: &AgentRunRecord) -> Result<usize> {
        let worker_limit = self.leases.capacity();
        let configured = crate::operational_settings::app_settings(self.store.as_ref())?
            .agents
            .max_concurrent_agents as usize;
        let Some(package) = self.account_package(record)? else {
            return Ok(self.capacity.min(configured).min(worker_limit));
        };
        let pool = self.current_account_pool()?.ok_or_else(persistence)?;
        Ok(self
            .capacity
            .min(configured)
            .min(pool.capacity(&package.model_family)?)
            .min(worker_limit))
    }
}
