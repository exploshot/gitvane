use super::*;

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
        if record.run.required_isolation == IsolationClass::OsSandbox
            || self.injected_credentials.holds(record.run.run_id)?
        {
            return Ok(None);
        }
        if self.current_account_pool()?.is_none() {
            if (self.require_account_pool || self.durable_account_pool)
                && record.run.required_isolation == IsolationClass::MicroVm
            {
                return Err(run_error(AgentRunError::PoolNoAccounts));
            }
            return Ok(None);
        }
        let run = &record.run;
        let family = match &self.pool_family {
            Some(family) => family.clone(),
            None if run.required_isolation == IsolationClass::MicroVm => {
                let cli = if let Some(cli) =
                    record.input.as_ref().and_then(AgentRunInput::selected_cli)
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
            }
            None => return Ok(None),
        };
        Ok(Some(
            PoolPackage::new(
                run.run_id,
                family,
                record.input.as_ref().and_then(|input| input.account_pin()).cloned(),
                self.pool_wait_for_cooling,
            )?
            .enable_fallback_on_limit(),
        ))
    }

    pub(super) fn acquire_account(
        &self,
        record: &AgentRunRecord,
    ) -> Result<Option<(Option<AccountLeaseGuard>, Option<LaneLaunch>)>> {
        let Some(package) = self.account_package(record)? else {
            return self.injected_lane_launch(record).map(|launch| Some((None, launch)));
        };
        let pool = self.current_account_pool()?.ok_or_else(persistence)?;
        match pool.acquire_for_dispatch(&package)? {
            PoolAdmission::Queued => Ok(None),
            PoolAdmission::Leased(lease) => {
                let lease = AccountLeaseGuard::new(Arc::clone(&pool), lease);
                self.prepare_account_dispatch(record, &package, pool, lease).map(Some)
            }
        }
    }

    pub(super) fn prepare_account_dispatch(
        &self,
        record: &AgentRunRecord,
        package: &PoolPackage,
        pool: Arc<agents::AccountPool>,
        lease: AccountLeaseGuard,
    ) -> Result<(Option<AccountLeaseGuard>, Option<LaneLaunch>)> {
        let Some(dispatcher) = self.current_lane_dispatcher(pool)? else {
            return Ok((Some(lease), None));
        };
        let (model, request) = launch_request(record)?;
        let dispatch = dispatcher.prepare_leased(package, &model, &request, lease)?;
        Ok((Some(dispatch.lease), Some(dispatch.launch)))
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

    pub(super) fn injected_lane_launch(
        &self,
        record: &AgentRunRecord,
    ) -> Result<Option<LaneLaunch>> {
        let (IsolationClass::MicroVm, Some((tool, account))) =
            (record.run.required_isolation, self.injected_credentials.egress(record.run.run_id)?)
        else {
            return Ok(None);
        };
        let (model, request) = launch_request(record)?;
        agents::injected_subscription_launch(tool, &model, &request, &account).map(Some)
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
        #[cfg(feature = "test-support")]
        if let Some(gate) = &self.fallback_after_account_acquire {
            gate.reached.notify_one();
            gate.release.notified().await;
        }
        lease.release()?;
        self.drain_queue_locked(None).await?;
        #[cfg(feature = "test-support")]
        self.state_notify.notify_waiters();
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
