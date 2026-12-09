use super::*;

impl RunServices {
    pub async fn submit(&self, request: AgentRunRequest) -> Result<AgentRun> {
        self.submit_with_author_isolation(request, false).await
    }

    pub(super) async fn submit_with_author_isolation(
        &self,
        request: AgentRunRequest,
        automatic_author_isolation: bool,
    ) -> Result<AgentRun> {
        self.refresh_micro_vm()?;
        let dispatch = Arc::clone(&self.dispatch_lock).lock_owned().await;
        let run =
            Box::pin(self.admit_submission(request, automatic_author_isolation, false)).await?;
        if run.state != RunState::Queued {
            return Ok(run);
        }
        self.spawn_submitted_dispatch(run.run_id, Some(dispatch))
            .await
            .map_err(|_| persistence())??;
        Ok(self.store.get_agent_run(run.run_id).await?.run)
    }

    pub async fn submit_external_admitted(&self, request: AgentRunRequest) -> Result<AgentRun> {
        self.submit_external_admitted_with_credential(request, None).await
    }

    pub async fn submit_external_admitted_with_credential(
        &self,
        request: AgentRunRequest,
        credential: Option<SelectedCliProfile>,
    ) -> Result<AgentRun> {
        if request.kind == RunKind::Conflict {
            return Err(Error::ConflictAgentRefused {
                reason: ConflictAgentRefusal::InvalidBundle,
            });
        }
        let run_id = request.run_id;
        let inserted = match credential {
            Some(credential) => {
                match self.store.get_agent_run(run_id).await {
                    Ok(_) => {
                        return Err(Error::invalid_agent_run(
                            InvalidRequestSite::RunRequestMismatch,
                        ));
                    }
                    Err(Error::AgentRun { reason: AgentRunError::NotFound { .. } }) => {}
                    Err(error) => return Err(error),
                }
                let run_tool = tool_for_cli(self.cli_for_run(request.kind, Some(&request.input))?);
                let tool = tool_for_cli_id(credential.cli())
                    .filter(|tool| *tool == run_tool)
                    .ok_or_else(|| run_error(AgentRunError::AccountCredentialUnavailable))?;
                let account = request
                    .input
                    .account_pin()
                    .cloned()
                    .ok_or_else(|| run_error(AgentRunError::AccountCredentialUnavailable))?;
                if !self.injected_credentials.insert_if_absent(run_id, credential, tool, account)? {
                    return Err(Error::invalid_agent_run(InvalidRequestSite::RunRequestMismatch));
                }
                true
            }
            None => false,
        };
        let admitted = Box::pin(self.admit_submission(request, false, inserted)).await;
        let queued = matches!(&admitted, Ok(run) if run.state == RunState::Queued);
        if inserted && !queued {
            self.injected_credentials.forget(run_id)?;
        }
        let run = admitted?;
        if !queued {
            return Ok(run);
        }
        self.spawn_submitted_dispatch(run.run_id, None);
        Ok(run)
    }

    pub(super) fn spawn_submitted_dispatch(
        &self,
        run_id: AgentRunId,
        dispatch: Option<tokio::sync::OwnedMutexGuard<()>>,
    ) -> tokio::task::JoinHandle<Result<(bool, bool)>> {
        let services = self.clone();
        tokio::spawn(async move {
            let _dispatch = match dispatch {
                Some(dispatch) => dispatch,
                None => Arc::clone(&services.dispatch_lock).lock_owned().await,
            };
            let result = Box::pin(services.drain_queue_locked(Some(run_id))).await;
            if let Err(error) = &result {
                eprintln!("agent run queue drain failed while submitting {run_id}: {error}");
            }
            result
        })
    }

    pub(super) async fn settle_dispatch_error(
        &self,
        run_id: AgentRunId,
        error: &Error,
    ) -> Result<()> {
        let current = self.store.get_agent_run(run_id).await?;
        if !matches!(current.run.state, RunState::Queued | RunState::Preparing) {
            return Ok(());
        }
        if current.run.state == RunState::Queued
            && matches!(
                error,
                Error::AgentRun {
                    reason: AgentRunError::Capacity
                        | AgentRunError::OutputRetentionCapacity
                        | AgentRunError::LeaseOccupied { .. }
                        | AgentRunError::RevisionConflict { .. }
                } | Error::RepositoryCheckoutCoordinationBusy { .. }
                    | Error::RepositoryLeaseBusy { .. }
                    | Error::RepositoryScopeBusy
            )
        {
            return Ok(());
        }
        let failed = match transition_record_async(
            self.store.as_ref(),
            &current,
            launch_error_transition(error),
        )
        .await
        {
            Ok(failed) => failed,
            Err(Error::AgentRun { reason: AgentRunError::RevisionConflict { .. } }) => {
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        if failed.state == RunState::Failed {
            self.store.release_agent_run_pending_output(run_id).await?;
            if failed.worktree_id.is_some() && failed.disposition == WorktreeDisposition::Active {
                let current = self.store.get_agent_run(run_id).await?;
                transition_record_async(
                    self.store.as_ref(),
                    &current,
                    RunTransition::Cleanup(WorktreeDisposition::RetainedUnknown),
                )
                .await?;
            }
        }
        #[cfg(feature = "test-support")]
        self.state_notify.notify_waiters();
        Ok(())
    }

    pub(super) async fn admit_submission(
        &self,
        request: AgentRunRequest,
        automatic_author_isolation: bool,
        injected: bool,
    ) -> Result<AgentRun> {
        if request.kind == RunKind::Author {
            let _ = parse_author_task(&request.task_ref)?;
        }
        let mut request =
            if automatic_author_isolation { request } else { self.authorize_request(request)? };
        let stored_input = match self.store.get_agent_run(request.run_id).await {
            Ok(record) => Some(record.input.ok_or_else(|| {
                Error::invalid_agent_run(InvalidRequestSite::StoredRunInputMissing)
            })?),
            Err(Error::AgentRun { reason: AgentRunError::NotFound { .. } }) => None,
            Err(error) => return Err(error),
        };
        if let Some(input) = stored_input {
            if request.input.provider_model().is_none()
                && let Some(model) = input.provider_model()
            {
                request.input = request.input.with_provider_model(model.clone());
            }
            if let Some(cli) = input.selected_cli() {
                request.input = request.input.with_selected_cli(cli);
            } else if automatic_author_isolation {
                request.input = self.pin_run_cli(request.kind, request.input)?;
            }
        } else {
            if let Some(selected) = request.input.selected_cli() {
                let configured = self.cli_for_run(request.kind, None)?;
                if selected != configured {
                    return Err(Error::invalid_agent_run(InvalidRequestSite::SelectedCliMismatch));
                }
            }
            let account_lanes_active = self.account_lanes_active()?;
            if account_lanes_active
                || request.required_isolation == IsolationClass::MicroVm
                || automatic_author_isolation
            {
                let cli = self.cli_for_run(request.kind, Some(&request.input))?;
                if account_lanes_active && request.input.provider_model().is_none() {
                    request.input = request.input.with_provider_model(self.model_for(cli)?);
                }
                request.input = request.input.with_selected_cli(cli);
            }
        }
        if automatic_author_isolation && request.kind == RunKind::Author {
            request.required_isolation =
                self.effective_isolation_for(request.kind, Some(&request.input))?;
            request = self.authorize_request(request)?;
        }
        if request.required_isolation == IsolationClass::MicroVm
            && self.micro_vm_runner_attached()
            && request.input.provider_model().is_none()
        {
            let cli = self.cli_for_run(request.kind, Some(&request.input))?;
            request.input = request.input.with_provider_model(self.model_for(cli)?);
        }
        self.select_runner(request.required_isolation)?;
        let cli = self.cli_for_run(request.kind, Some(&request.input))?;
        self.resolve_run_launch(request.required_isolation, cli)?;
        if self.require_account_pool
            && !injected
            && request.required_isolation == IsolationClass::MicroVm
            && self.current_account_pool()?.is_none()
        {
            return Err(run_error(AgentRunError::PoolNoAccounts));
        }
        self.start_queue_worker();
        let run = self.admit_queued(request, injected).await?;
        if let Some(ids) = &self.command_run_ids {
            ids.lock().map_err(|_| persistence())?.insert(run.run_id);
        }
        self.queue_notify.notify_one();
        #[cfg(feature = "test-support")]
        if let Some(gate) = &self.submit_after_admission {
            gate.reached.notify_one();
            gate.release.notified().await;
        }
        Ok(run)
    }

    pub async fn submit_external(&self, request: AgentRunRequest) -> Result<AgentRun> {
        if request.kind == RunKind::Conflict {
            return Err(Error::ConflictAgentRefused {
                reason: ConflictAgentRefusal::InvalidBundle,
            });
        }
        Box::pin(self.submit(request)).await
    }

    pub async fn submit_external_author(&self, request: AgentRunRequest) -> Result<AgentRun> {
        if request.kind != RunKind::Author {
            return Err(Error::invalid_agent_run(InvalidRequestSite::ExternalAuthorKindMismatch));
        }
        Box::pin(self.submit_with_author_isolation(request, true)).await
    }

    #[cfg(feature = "test-support")]
    pub async fn admit_queued_for_test(&self, request: AgentRunRequest) -> Result<AgentRun> {
        let _dispatch = self.dispatch_lock.lock().await;
        self.admit_queued(request, false).await
    }

    #[cfg(feature = "test-support")]
    pub async fn dispatch_backoff_delay_for_test(
        &self,
        run_id: AgentRunId,
    ) -> Option<std::time::Duration> {
        self.dispatch_backoff.lock().await.delay(run_id)
    }

    #[cfg(feature = "test-support")]
    pub async fn drain_queued_for_test(&self) -> Result<()> {
        let _dispatch = self.dispatch_lock.lock().await;
        Box::pin(self.drain_queue_locked(None)).await.map(|_| ())
    }

    #[cfg(feature = "test-support")]
    pub async fn admit_source_for_test(&self, run_id: AgentRunId) -> Result<()> {
        let record = self.store.get_agent_run(run_id).await?;
        self.admit_source(&record).map(|_| ())
    }

    #[cfg(feature = "test-support")]
    pub async fn lose_handle_for_test(&self, run_id: AgentRunId) {
        self.live.lock().await.remove(&run_id);
    }

    pub(super) async fn admit_queued(
        &self,
        request: AgentRunRequest,
        injected: bool,
    ) -> Result<AgentRun> {
        if !self.reconciled.load(Ordering::Acquire) {
            return Err(persistence());
        }
        let request = AgentRunRequest::new(
            request.run_id,
            request.repository_path,
            request.kind,
            request.task_ref,
            request.required_isolation,
            request.input,
        )?
        .with_origin(request.display_name, request.provider, request.ticket_ref)?;
        if request.kind == RunKind::Author {
            let _ = parse_author_task(&request.task_ref)?;
        }
        let request = self.authorize_request(request)?;
        let required = request.required_isolation;
        let path = PathBuf::from(&request.repository_path);
        let admission = self.scope.admit(&path)?;
        let request = AgentRunRequest::new(
            request.run_id,
            admission.canonical().to_str().ok_or_else(persistence)?.to_owned(),
            request.kind,
            request.task_ref,
            required,
            request.input,
        )?
        .with_origin(request.display_name, request.provider, request.ticket_ref)?;
        let path = admission.canonical().to_path_buf();
        let common = admission.common().to_path_buf();
        let repository_id = repository_id(admission.common())?;
        let scope = Arc::clone(&self.scope);
        let store = Arc::clone(&self.store);
        let serial = Arc::clone(&self.admission);
        let runtime = tokio::runtime::Handle::try_current().map_err(|_| persistence())?;
        self.scheduler
            .run_mutation(
                MutationInterruption::Unsupported,
                Some(common.clone()),
                Some(crate::jobs::named_job_for_scope(
                    &format!("agent-run-start-{}", request.run_id),
                    &common,
                )?),
                move |job| {
                    let _serial = serial.lock().map_err(|_| persistence())?;
                    if let Some(existing) =
                        existing_run(&runtime, store.as_ref(), &request, &repository_id)?
                    {
                        if injected {
                            return Err(Error::invalid_agent_run(
                                InvalidRequestSite::RunRequestMismatch,
                            ));
                        }
                        job.checkpoint()?;
                        scope.admit(&path)?;
                        return Ok(existing);
                    }
                    scope.admit(&path)?;
                    job.checkpoint()?;
                    let run_id = request.run_id;
                    let now = now_ms()?;
                    let record = AgentRunRecord {
                        run: AgentRun {
                            run_id,
                            run_group_id: RunGroupId::new(run_id.to_hex())?,
                            repository_id: repository_id.clone(),
                            display_name: request.display_name.clone(),
                            provider: request.provider.clone(),
                            ticket_ref: request.ticket_ref.clone(),
                            worktree_id: None,
                            worktree_path: None,
                            kind: request.kind,
                            state: RunState::Queued,
                            required_isolation: required,
                            actual_isolation: None,
                            attempt: RunAttempt::new(FIRST_ATTEMPT),
                            revision: FIRST_REVISION,
                            disposition: WorktreeDisposition::None,
                            failure: None,
                            waiting_reset_at_ms: None,
                            created_at_ms: now,
                            updated_at_ms: now,
                        },
                        resume_session_id: None,
                        source_worktree_path: Some(request.repository_path.clone()),
                        task_ref: request.task_ref.clone(),
                        input: Some(request.input.clone()),
                        worktree_admin_identity: None,
                        lease_id: None,
                        lease_fence: None,
                        owner_instance_id: None,
                        ended_at_ms: None,
                    };
                    record.run.validate()?;
                    let inserted = if injected {
                        runtime.block_on(store.insert_injected_agent_run(record.clone()))
                    } else {
                        runtime.block_on(store.insert_agent_run(record.clone()))
                    };
                    match inserted {
                        Ok(()) => Ok(record.run),
                        Err(error) => {
                            match existing_run(&runtime, store.as_ref(), &request, &repository_id)?
                            {
                                Some(_) if injected => Err(Error::invalid_agent_run(
                                    InvalidRequestSite::RunRequestMismatch,
                                )),
                                Some(existing) => Ok(existing),
                                None => Err(error),
                            }
                        }
                    }
                },
            )
            .await
    }

    pub(super) fn authorize_request(&self, request: AgentRunRequest) -> Result<AgentRunRequest> {
        let provenance = if self.current_launch()?.proves_local_task_ref(&request.task_ref) {
            RunProvenance::Local
        } else {
            RunProvenance::ThirdParty
        };
        let required = require_isolation(request.kind, provenance)?;
        if request.required_isolation == IsolationClass::DirectProcess
            && required == IsolationClass::MicroVm
        {
            return Err(isolation_unavailable());
        }
        let required = if self.select_runner(IsolationClass::OsSandbox).is_ok()
            && request.required_isolation == IsolationClass::OsSandbox
        {
            let admission = self.scope.admit(Path::new(&request.repository_path))?;
            self.require_os_sandbox_opt_in(admission.common())?;
            IsolationClass::OsSandbox
        } else if request.required_isolation == IsolationClass::OsSandbox {
            return Err(isolation_unavailable());
        } else {
            required
        };
        #[cfg(feature = "test-support")]
        let required = if request.required_isolation == IsolationClass::DirectProcess
            && self.runner_configured()
            && self.runner().supports_isolation(IsolationClass::DirectProcess)
        {
            IsolationClass::DirectProcess
        } else if request.required_isolation == IsolationClass::MicroVm
            && self.runner_configured()
            && self.runner().supports_isolation(IsolationClass::MicroVm)
        {
            IsolationClass::MicroVm
        } else {
            required
        };
        AgentRunRequest::new(
            request.run_id,
            request.repository_path,
            request.kind,
            request.task_ref,
            required,
            request.input,
        )?
        .with_origin(request.display_name, request.provider, request.ticket_ref)
    }

    pub(super) fn require_os_sandbox_opt_in(&self, common_directory: &Path) -> Result<()> {
        self.scope.require_granted_common_directory(common_directory)?;
        if !crate::repository_settings::read(self.store.as_ref(), common_directory)?
            .os_sandbox_agents()
        {
            return Err(isolation_unavailable());
        }
        Ok(())
    }

    pub(super) async fn try_dispatch_locked(
        &self,
        run: AgentRun,
        launch: agents::RunLaunch,
        in_flight_admissions: &HashSet<AgentRunId>,
    ) -> Result<AgentRun> {
        let mut record = self.store.get_agent_run(run.run_id).await?;
        if record.run.state != RunState::Queued || record.run.revision != run.revision {
            return Ok(record.run);
        }
        if record.owner_instance_id.is_some() {
            transition_record_async(self.store.as_ref(), &record, RunTransition::Requeued).await?;
            record = self.store.get_agent_run(run.run_id).await?;
        }
        if self.admit_source(&record).is_err() {
            self.fail_queued(run.run_id, RunFailure::SourceUnavailable).await?;
            return Ok(self.store.get_agent_run(run.run_id).await?.run);
        }
        if self.worktree_changed(&record) {
            self.fail_queued(run.run_id, RunFailure::WorktreeChanged).await?;
            return Ok(self.store.get_agent_run(run.run_id).await?.run);
        }
        if record.run.required_isolation == IsolationClass::MicroVm {
            let input = record.input.as_ref().ok_or_else(|| {
                run_error(AgentRunError::InputUnavailable { run_id: run.run_id.to_hex() })
            })?;
            match validate_guest_run_input(input) {
                Ok(()) => {}
                Err(
                    error @ Error::MicroVmRefused {
                        reason: MicroVmRefusal::GuestTaskInputTooLarge { .. },
                        ..
                    },
                ) => {
                    self.fail_queued(
                        run.run_id,
                        RunFailure::InvalidRequestAt(InvalidRequestSite::GuestTaskInputTooLarge),
                    )
                    .await?;
                    return Err(error);
                }
                Err(error @ Error::AgentTooling { reason }) => {
                    self.fail_queued(run.run_id, tooling_run_failure(reason)).await?;
                    return Err(error);
                }
                Err(error) => return Err(error),
            }
        }
        let run = record.run.clone();
        let awaiting_approval = match self.awaiting_tool_approval(&run).await {
            Ok(awaiting_approval) => awaiting_approval,
            Err(error @ Error::AgentTooling { reason }) => {
                self.fail_queued(run.run_id, tooling_run_failure(reason)).await?;
                return Err(error);
            }
            Err(error) => {
                if self.admit_source(&record).is_err() {
                    self.fail_queued(run.run_id, RunFailure::SourceUnavailable).await?;
                    return Ok(self.store.get_agent_run(run.run_id).await?.run);
                }
                return Err(error);
            }
        };
        if awaiting_approval {
            return Ok(run);
        }
        let capacity = match self.dispatch_capacity(&record) {
            Ok(capacity) => capacity,
            Err(error @ Error::AgentRun { reason: AgentRunError::ModelRequired }) => {
                self.fail_queued(run.run_id, RunFailure::ModelRequired).await?;
                return Err(error);
            }
            Err(error @ Error::AgentRun { reason: AgentRunError::InvalidRequest { site } }) => {
                self.fail_queued(run.run_id, RunFailure::InvalidRequestAt(site)).await?;
                return Err(error);
            }
            Err(
                error @ Error::AgentRun {
                    reason:
                        AgentRunError::PoolNoAccounts | AgentRunError::PoolBindingCapExceeded { .. },
                },
            ) => {
                self.fail_queued(run.run_id, RunFailure::Admission).await?;
                return Err(error);
            }
            Err(
                error @ Error::MicroVmRefused {
                    reason: MicroVmRefusal::GuestTaskInputTooLarge { .. },
                    ..
                },
            ) => {
                self.fail_queued(
                    run.run_id,
                    RunFailure::InvalidRequestAt(InvalidRequestSite::GuestTaskInputTooLarge),
                )
                .await?;
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        let (occupied, repository_conflict) =
            active_run_counts(self.store.as_ref(), &run, in_flight_admissions).await?;
        if occupied
            >= self.capacity.min(self.leases.capacity()).min(
                crate::operational_settings::app_settings(self.store.as_ref())?
                    .agents
                    .max_concurrent_agents as usize,
            )
            || (capacity > 0 && occupied >= capacity)
            || repository_conflict.is_some()
        {
            return Ok(run);
        }
        if self.live.lock().await.values().any(|entry| {
            entry.repository_id == run.repository_id
                && !(run.kind == RunKind::Author
                    && run.required_isolation == IsolationClass::MicroVm
                    && entry.kind == RunKind::Author
                    && entry.required_isolation == IsolationClass::MicroVm)
        }) {
            return Ok(run);
        }
        if self.store.agent_run_has_unread_output(run.run_id).await? {
            return Err(run_error(AgentRunError::OutputUnread { run_id: run.run_id.to_hex() }));
        }
        let grant = match self.claim_run_grant(&run).await? {
            RunClaim::Granted(grant) => grant,
            RunClaim::Settled(settled) => return Ok(*settled),
        };
        let session = record.resume_session_id.clone();
        let account = self.acquire_account(&record);
        let account = match account {
            Ok(account) => account,
            Err(error @ Error::AgentTooling { reason }) => {
                self.fail_queued(run.run_id, tooling_run_failure(reason)).await?;
                return Err(error);
            }
            Err(error @ Error::AgentRun { reason: AgentRunError::InvalidRequest { site } }) => {
                self.fail_queued(run.run_id, RunFailure::InvalidRequestAt(site)).await?;
                return Err(error);
            }
            Err(error @ Error::AgentRun { reason: AgentRunError::ModelRequired }) => {
                self.fail_queued(run.run_id, RunFailure::ModelRequired).await?;
                return Err(error);
            }
            Err(
                error @ Error::AgentRun {
                    reason:
                        AgentRunError::PoolNoAccounts | AgentRunError::PoolBindingCapExceeded { .. },
                },
            ) => {
                self.fail_queued(run.run_id, RunFailure::Admission).await?;
                return Err(error);
            }
            Err(
                error @ Error::MicroVmRefused {
                    reason: MicroVmRefusal::GuestTaskInputTooLarge { .. },
                    ..
                },
            ) => {
                self.fail_queued(
                    run.run_id,
                    RunFailure::InvalidRequestAt(InvalidRequestSite::GuestTaskInputTooLarge),
                )
                .await?;
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        let Some((account_lease, mut lane_launch)) = account else {
            return Ok(run);
        };
        if let Some(session) = session {
            let resumed = async {
                let Some(LaneLaunch::Subscription(command)) = lane_launch.as_ref() else {
                    return Err(run_error(AgentRunError::SessionUnavailable {
                        run_id: run.run_id.to_hex(),
                    }));
                };
                let model = command.input.provider_model().cloned().ok_or_else(|| {
                    run_error(AgentRunError::SessionUnavailable { run_id: run.run_id.to_hex() })
                })?;
                let input = if self.store.agent_run_has_active_inbox_wake(run.run_id).await? {
                    inbox_wake_input(model.clone())?
                } else {
                    command.input.clone()
                };
                let request = AgentLaunchRequest::new(
                    input,
                    vec![model.clone()],
                    command
                        .environment
                        .iter()
                        .filter(|(key, _)| key != ANTHROPIC_BASE_URL_KEY)
                        .cloned()
                        .collect(),
                )?;
                let tool = self.subscription_tool(run.run_id, account_lease.as_ref())?;
                let driver: Box<dyn AgentCliDriver> = match tool {
                    AccountToolKind::ClaudeCode => Box::new(ClaudeCodeDriver::new(model)),
                    AccountToolKind::Codex => Box::new(CodexDriver::new(model, None)),
                };
                driver.resume_session(&session, &AgentResumeRequest::new(request)).await.map_err(
                    |error| match error {
                        error @ Error::MicroVmRefused {
                            reason: MicroVmRefusal::GuestTaskInputTooLarge { .. },
                            ..
                        } => error,
                        _ => run_error(AgentRunError::SessionUnavailable {
                            run_id: run.run_id.to_hex(),
                        }),
                    },
                )
            }
            .await;
            match resumed {
                Ok(command) => lane_launch = Some(LaneLaunch::Subscription(command)),
                Err(Error::AgentRun { reason: AgentRunError::SessionUnavailable { .. } }) => {
                    self.fail_queued(run.run_id, RunFailure::SessionUnavailable).await?;
                    return Ok(self.store.get_agent_run(run.run_id).await?.run);
                }
                Err(
                    error @ Error::MicroVmRefused {
                        reason: MicroVmRefusal::GuestTaskInputTooLarge { .. },
                        ..
                    },
                ) => {
                    self.fail_queued(
                        run.run_id,
                        RunFailure::InvalidRequestAt(InvalidRequestSite::GuestTaskInputTooLarge),
                    )
                    .await?;
                    return Err(error);
                }
                Err(error) => return Err(error),
            }
        }
        match Box::pin(self.dispatch(run.clone(), launch, grant, account_lease, lane_launch)).await
        {
            Err(
                error @ Error::AgentRun {
                    reason:
                        AgentRunError::PoolNoAccounts | AgentRunError::PoolBindingCapExceeded { .. },
                },
            ) => {
                self.fail_queued(run.run_id, RunFailure::Admission).await?;
                Err(error)
            }
            other => other,
        }
    }

    pub(super) async fn awaiting_tool_approval(&self, run: &AgentRun) -> Result<bool> {
        let repository_identity =
            repository_identity_from_directory(Path::new(&run.repository_id))?;
        let activations =
            list_server_activations(self.store.as_ref(), repository_identity.as_str()).await?;
        if !activations.iter().any(|activation| activation.active()) {
            return Ok(false);
        }
        let record = self.store.get_agent_run(run.run_id).await?;
        let path = PathBuf::from(record.source_worktree_path.ok_or_else(persistence)?);
        let admission = self.scope.admit(&path).map_err(|_| {
            run_error(AgentRunError::WorktreeChanged { run_id: run.run_id.to_hex() })
        })?;
        if admission.common() != Path::new(&run.repository_id) || admission.canonical() != path {
            return Err(run_error(AgentRunError::WorktreeChanged { run_id: run.run_id.to_hex() }));
        }
        let path_text = path.to_str().ok_or_else(persistence)?;
        let branch_name = match current_worktree_branch(path_text).map_err(|_| {
            run_error(AgentRunError::WorktreeChanged { run_id: run.run_id.to_hex() })
        })? {
            WorktreeBranch::Named(name) => Some(name),
            WorktreeBranch::Detached => None,
        };
        let layers =
            self.store.list_repository_configurations(repository_identity.as_str()).await?;
        let worktree_identity = repository_identity_from_directory(&path)?;
        let effective = resolve_configuration(
            &layers,
            &ResolutionContext {
                branch_name,
                worktree_identity: Some(worktree_identity.as_str().to_owned()),
            },
        )
        .map_err(|_| Error::AgentTooling {
            reason: AgentToolingRejection::ServerActivationRejected,
        })?;
        validate_active_server_definitions(&effective, &activations, &path)?;
        let configuration_digest = effective_configuration_digest(&effective)?;
        let approvals = matching_tool_approvals(
            self.store.as_ref(),
            run.run_id,
            repository_identity.as_str(),
            &configuration_digest,
        )
        .await?;
        let template = RoleToolTemplate::new(match run.kind {
            RunKind::Author => AgentRole::Author,
            RunKind::Reviewer => AgentRole::Reviewer,
            RunKind::Conflict => AgentRole::Conflict,
            RunKind::LocalTask | RunKind::UserLayerBuild => return Ok(false),
        });
        Ok(!approvals.iter().any(|tool| template.tools().contains(tool)))
    }

    #[cfg(feature = "test-support")]
    pub async fn awaiting_tool_approval_for_test(&self, run: &AgentRun) -> Result<bool> {
        self.awaiting_tool_approval(run).await
    }

    pub(super) async fn claim_run_grant(&self, run: &AgentRun) -> Result<RunClaim> {
        let run_id = run.run_id;
        let record = self.store.get_agent_run(run_id).await?;
        if record.run.revision != run.revision || record.run.state != RunState::Queued {
            return Ok(RunClaim::Settled(Box::new(record.run)));
        }
        let admission = match self.admit_source(&record) {
            Ok(admission) => Arc::new(admission),
            Err(_) => {
                self.fail_queued(run_id, RunFailure::SourceUnavailable).await?;
                return Ok(RunClaim::Settled(Box::new(
                    self.store.get_agent_run(run_id).await?.run,
                )));
            }
        };
        let path = admission.canonical().to_path_buf();
        let repository_path = path.to_str().ok_or_else(persistence)?.to_owned();
        let owner = format!("{RUN_OWNER_PREFIX}{run_id}");
        let worktree_path = agent_worktree_path(&repository_path, run_id)?;
        let gate = LeaseMutationAdmission::new(Arc::clone(&self.scope), Arc::clone(&self.leases));
        let permit = Arc::new(
            gate.acquire_run_lease(
                Arc::clone(&admission),
                &owner,
                &record.task_ref,
                &worktree_path,
            )
            .map_err(map_lease_conflict)?,
        );
        Ok(RunClaim::Granted(RunGrant { permit, admission, repository_path, owner }))
    }
}
