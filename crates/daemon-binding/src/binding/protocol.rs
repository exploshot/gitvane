use super::*;

impl ReadHandler for DaemonReadBinding {
    type Operation = RepositoryOperation;
    type Output = RepositoryResult;

    fn session_opened(&self, welcome: &ServerWelcome) -> Result<()> {
        if welcome.protocol_version != REMOTE_PROTOCOL_VERSION {
            return Err(refusal(SESSION_REFUSED));
        }
        let mut sessions = lock(&self.sessions)?;
        if self.lifecycle.closed.load(Ordering::Acquire) {
            return Err(refusal(SESSION_REFUSED));
        }
        if sessions.len() >= MAX_SESSIONS {
            return Err(refusal(CAPACITY));
        }
        if sessions.contains_key(&welcome.session_id) {
            return Err(refusal(SESSION_REFUSED));
        }
        let mut grants = BTreeMap::new();
        for (label, admission) in self.repositories.snapshot()? {
            let id = RemoteGrantId::try_from(random_id()?)?;
            if grants
                .insert(
                    id,
                    Arc::new(Grant {
                        admission: Arc::clone(&admission),
                        repository_path: admission
                            .local()
                            .to_str()
                            .ok_or_else(|| refusal(REPOSITORY_IDENTITY_ENCODING))?
                            .to_owned(),
                        active: AtomicBool::new(true),
                        operations: AtomicUsize::new(0),
                        operations_drained: Notify::new(),
                        revoked: Cancellation::default(),
                        withdrawn: Cancellation::default(),
                        label: Some(label),
                    }),
                )
                .is_some()
            {
                return Err(refusal(RANDOM_FAILED));
            }
        }
        let host_grant = RemoteGrantId::try_from(random_id()?)?;
        if grants.contains_key(&host_grant) {
            return Err(refusal(RANDOM_FAILED));
        }
        let (invalidations, invalidation_receiver) = invalidation_channel();
        let (worker_output, worker_output_receiver) = worker_frame_channel();
        let (clone_progress, clone_progress_receiver) =
            clone_progress_channel(welcome.session_id.clone(), welcome.incarnation.clone());
        let session = Arc::new(Session {
            id: welcome.session_id.clone(),
            incarnation: welcome.incarnation.clone(),
            host_grant,
            namespace: random_id()?,
            active: AtomicBool::new(true),
            closed: Cancellation::default(),
            invalidations,
            invalidation_receiver: Mutex::new(Some(invalidation_receiver)),
            grants: Mutex::new(grants),
            jobs: Mutex::new(BTreeMap::new()),
            clone_jobs: Arc::new(CloneJobRegistry::new(clone_credentials(peer_store_opener(
                self.data_dir.clone(),
            )))),
            clone_progress,
            clone_progress_receiver: Mutex::new(Some(clone_progress_receiver)),
            worker_output,
            worker_output_receiver: Mutex::new(Some(worker_output_receiver)),
            workers: Mutex::new(WorkerSlots::default()),
            cleanup_failed: Arc::clone(&self.lifecycle.cleanup_failed),
        });
        if let Err(error) = self.start_watches(&welcome.session_id, &session) {
            session.active.store(false, Ordering::Release);
            session.closed.request();
            return Err(error);
        }
        sessions.insert(welcome.session_id.clone(), session);
        Ok(())
    }

    fn session_closed(&self, id: &RemoteSessionId) {
        if self.close_session(id).is_err() {
            self.lifecycle.cleanup_failed.store(true, Ordering::Release);
        }
    }

    fn repository_grants(&self, welcome: &ServerWelcome) -> Result<Option<RepositoryGrants>> {
        let session = self.session(&welcome.session_id)?;
        if welcome.protocol_version != REMOTE_PROTOCOL_VERSION
            || session.incarnation != welcome.incarnation
        {
            return Err(refusal(SESSION_REFUSED));
        }
        let grants = lock(&session.grants)?;
        ensure_active(&session)?;
        let repositories = grants
            .iter()
            .filter_map(|(grant_id, grant)| {
                grant.label.as_ref().map(|label| GrantedRepository {
                    grant_id: grant_id.clone(),
                    label: label.clone(),
                    repository_path: grant.repository_path.clone(),
                })
            })
            .collect();
        let catalog = RepositoryGrants {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            method: CatalogMethod::RepositoryGrants,
            session_id: welcome.session_id.clone(),
            incarnation: welcome.incarnation.clone(),
            host_grant_id: session.host_grant.clone(),
            repositories,
        };
        catalog.validate()?;
        Ok(Some(catalog))
    }

    fn take_invalidations(&self, welcome: &ServerWelcome) -> Result<Option<InvalidationReceiver>> {
        self.take_receiver(welcome, |session| &session.invalidation_receiver)
    }

    fn take_clone_progress(
        &self,
        welcome: &ServerWelcome,
    ) -> Result<Option<CloneProgressReceiver>> {
        self.take_receiver(welcome, |session| &session.clone_progress_receiver)
    }

    fn take_worker_output(&self, welcome: &ServerWelcome) -> Result<Option<WorkerFrameReceiver>> {
        self.take_receiver(welcome, |session| &session.worker_output_receiver)
    }

    fn response_delivered(
        &self,
        session_id: &RemoteSessionId,
        id: RequestId,
        delivered: bool,
    ) -> Result<()> {
        let session = lock(&self.sessions)?
            .get(session_id)
            .cloned()
            .ok_or_else(|| refusal(SESSION_REFUSED))?;
        let abort = {
            let workers = lock(&session.workers)?;
            workers.active.get(&id).map(|entry| Arc::clone(&entry.abort))
        };
        let Some(abort) = abort else { return Ok(()) };
        abort.activate(delivered)
    }

    fn resolve_grant(&self, request: &RpcRequest<Self::Operation>) -> Result<RemoteGrantId> {
        if matches!(
            request.params,
            RepositoryOperation::HostClone(_) | RepositoryOperation::LiveControl(_)
        ) {
            self.host_session(request)?;
        } else {
            self.grant(request)?;
        }
        Ok(request.grant_id.clone())
    }

    fn matches_result(&self, operation: &Self::Operation, result: &Self::Output) -> bool {
        result.matches(operation)
    }

    async fn execute(
        &self,
        request: RpcRequest<Self::Operation>,
        cancellation: Cancellation,
    ) -> Result<Self::Output> {
        if matches!(request.params, RepositoryOperation::HostClone(_)) {
            return self.execute_host_clone(request, cancellation).await;
        }
        if matches!(request.params, RepositoryOperation::LiveControl(_)) {
            return Box::pin(self.execute_live_control(request, cancellation)).await;
        }
        if matches!(request.params, RepositoryOperation::RestartWatch) {
            return self.restart_watch(&request);
        }
        if let RepositoryOperation::IndexProgress { seen } = request.params {
            return self.index_progress(&request, seen, &cancellation).await;
        }
        if matches!(
            request.params,
            RepositoryOperation::LocalCheck(_)
                | RepositoryOperation::PullRequestSnapshot(_)
                | RepositoryOperation::Flow(_)
        ) {
            return Box::pin(self.execute_repository_service(request, cancellation)).await;
        }
        let (session, grant) = self.grant(&request)?;
        let operation_guard = GrantOperation::begin(Arc::clone(&grant))?;
        let mut request = request;
        let source_guard = self.mutation_source_grant(&session, &grant, &mut request.params)?;
        if let Some((_, canonical)) = &source_guard {
            match &mut request.params {
                RepositoryOperation::Transport(TransportOperation::AddSubmodule { request }) => {
                    if !is_relative_address(&request.url) {
                        request.url = canonical.clone();
                    }
                    request.resolved_url = Some(canonical.clone());
                }
                RepositoryOperation::Mutation(MutationOperation::SetSubmoduleUrl {
                    url,
                    resolved_url,
                    ..
                }) => {
                    if !is_relative_address(url) {
                        *url = canonical.clone();
                    }
                    *resolved_url = Some(canonical.clone());
                }
                RepositoryOperation::Transport(TransportOperation::UpdateSubmodule { .. }) => {}
                RepositoryOperation::Transport(TransportOperation::AddSubtree { request }) => {
                    pin_subtree_source(
                        canonical,
                        &mut request.remote_url,
                        &mut request.configured_remote,
                    )
                }
                RepositoryOperation::Transport(TransportOperation::PullSubtree { request }) => {
                    pin_subtree_source(
                        canonical,
                        &mut request.remote_url,
                        &mut request.configured_remote,
                    )
                }
                RepositoryOperation::Transport(TransportOperation::PushSubtree { request }) => {
                    pin_subtree_source(
                        canonical,
                        &mut request.remote_url,
                        &mut request.configured_remote,
                    )
                }
                RepositoryOperation::Mutation(
                    MutationOperation::UpdateSubmoduleToRecordedCommit { .. },
                ) => {}
                _ => return Err(refusal(LOCAL_SOURCE_REFUSED)),
            }
        }
        let submodule_source = match &request.params {
            RepositoryOperation::Mutation(MutationOperation::UpdateSubmoduleToRecordedCommit {
                ..
            }) => source_guard.as_ref().map(|(_, source)| source.clone()),
            _ => None,
        };
        let transport_source = match &request.params {
            RepositoryOperation::Transport(TransportOperation::UpdateSubmodule { .. }) => {
                Some(match &source_guard {
                    Some((_, source)) => SubmoduleSource::Granted(source.clone()),
                    None => SubmoduleSource::NetworkOnly,
                })
            }
            _ => None,
        };
        let stop = RequestStop {
            job: job_id(&session, &request.id.value().to_string()),
            cancellation: cancellation.clone(),
        };
        let request = match request.params {
            RepositoryOperation::PreviewMapping => {
                let store = match self.preview_mapping_store.as_ref() {
                    Some(store) => Some(store.get().await?),
                    None => None,
                };
                return self.scope.with_valid_admission(&grant.admission, || {
                    operation_guard.checkpoint()?;
                    stop.checkpoint()?;
                    let outcome = match store.as_ref() {
                        Some(store) => workspace_runtime::preview_mapping::read_repository(
                            store,
                            grant.admission.local(),
                        ),
                        None => shared_types::preview::PreviewMappingOutcome::Unavailable(
                            shared_types::preview::PreviewMappingUnavailable::Storage,
                        ),
                    };
                    Ok(RepositoryResult::PreviewMapping(outcome))
                });
            }
            RepositoryOperation::Settings(RepositorySettingsOperation::Show) => {
                let store = self.settings_store().await?;
                return self.scope.with_valid_admission(&grant.admission, || {
                    operation_guard.checkpoint()?;
                    stop.checkpoint()?;
                    let settings = workspace_runtime::repository_settings::execute(
                        &store,
                        grant.admission.common(),
                        RepositorySettingsOperation::Show,
                    )?;
                    Ok(RepositoryResult::Settings(settings))
                });
            }
            RepositoryOperation::JobProgress(job) => {
                return self.scope.with_valid_admission(&grant.admission, || {
                    operation_guard.checkpoint()?;
                    stop.checkpoint()?;
                    self.job_worktree(&job, &grant.admission)?;
                    self.scheduler
                        .poll_for_repository(&job, grant.admission.common())
                        .map(RepositoryResult::JobProgress)
                });
            }
            RepositoryOperation::JobCancel(request) => {
                return self.scope.with_valid_admission(&grant.admission, || {
                    operation_guard.checkpoint()?;
                    stop.checkpoint()?;
                    self.job_worktree(&request.job, &grant.admission)?;
                    self.scheduler
                        .cancel_for_repository(&request, grant.admission.common())
                        .map(RepositoryResult::JobCancel)
                });
            }
            RepositoryOperation::LeaseControl(operation) => {
                stop.checkpoint()?;
                let bound = BoundRepository { session, grant };
                let binding = self.clone();
                return tokio::task::spawn_blocking(move || {
                    let _operation_guard = operation_guard;
                    binding.lease_control(&bound, operation, &stop)
                })
                .await
                .map_err(|_| refusal(CONTROL_JOIN_FAILED))?
                .map(RepositoryResult::LeaseControl);
            }
            RepositoryOperation::WorkerControl(operation) => {
                stop.checkpoint()?;
                let abort = Arc::new(LaunchAbort::default());
                let mut guard = LaunchAbortGuard { abort: Arc::clone(&abort), armed: true };
                let authority = LaunchAuthority {
                    bound: BoundRepository { session, grant },
                    session_id: request.session_id,
                    grant_id: request.grant_id,
                    key: request.id,
                    stop,
                    abort,
                };
                let binding = self.clone();
                let result = tokio::task::spawn_blocking(move || {
                    let _operation_guard = operation_guard;
                    binding.worker_control(authority, operation)
                })
                .await
                .map_err(|_| refusal(CONTROL_JOIN_FAILED))?
                .map(RepositoryResult::WorkerControl);
                guard.armed = false;
                return result;
            }
            RepositoryOperation::AgentRun(operation) => {
                stop.checkpoint()?;
                let services = match &self.agent_run_host {
                    Some(host) => host.current()?.0,
                    None => {
                        return Err(Error::AgentRun {
                            reason: shared_errors::AgentRunError::IsolationUnavailable {
                                required: PERSISTENT_AGENT_RUN_HOST.to_owned(),
                                micro_vm_refusal: None,
                            },
                        });
                    }
                };
                let result: AgentRunResult =
                    Box::pin(agent_run_remote::execute(&services, &grant.admission, operation))
                        .await?;
                return Ok(RepositoryResult::AgentRun(result));
            }
            RepositoryOperation::ConflictDispatch {
                operation_id,
                branch_name,
                account_id,
                model_id,
            } => {
                stop.checkpoint()?;
                let (services, store) = match &self.agent_run_host {
                    Some(host) => host.current()?,
                    None => {
                        return Err(Error::AgentRun {
                            reason: AgentRunError::IsolationUnavailable {
                                required: PERSISTENT_CONFLICT_HOST.to_owned(),
                                micro_vm_refusal: None,
                            },
                        });
                    }
                };
                let admission = self.scope.admit(grant.admission.local())?;
                let repository = ConflictAgentAdmission::new(Arc::clone(&self.scope), admission)?;
                let checkpoint = || conflict_dispatch_checkpoint(&session, &operation_guard, &stop);
                let run = Box::pin(conflict_agent::dispatch(
                    store.as_ref(),
                    &services,
                    PausedNodeTarget {
                        repository: &repository,
                        operation_id,
                        branch_name: &branch_name,
                    },
                    account_id,
                    model_id,
                    checkpoint,
                ))
                .await?;
                return Ok(RepositoryResult::ConflictDispatch(run));
            }
            params => RpcRequest { params, ..request },
        };
        refuse_bundle_operation(&request.params)?;
        let key = request.id.value().to_string();
        let _lease = job_lease(
            Arc::clone(&self.lifecycle),
            Arc::clone(&session),
            key.clone(),
            cancellation.clone(),
        )?;
        let job = job_id(&session, &key);
        let _owner = self.track_job(&job, &grant.admission)?;
        let scope = Arc::clone(&self.scope);
        let admission = Arc::clone(&grant.admission);
        let owner = history_owner(&request.session_id, &request.incarnation, &request.grant_id)?;
        let publication_admission = match (&request.params, &source_guard) {
            (
                RepositoryOperation::Transport(TransportOperation::PushSubtree { .. }),
                Some((destination, _)),
            ) => Arc::clone(&destination.grant.admission),
            _ => Arc::clone(&admission),
        };
        let source_scope = Arc::clone(&scope);
        let uploader = Arc::clone(&session);
        let checkpoint = move || {
            ensure_active(&session)?;
            operation_guard.checkpoint()?;
            if let Some((source, _)) = &source_guard {
                source.checkpoint()?;
                source.grant.admission.with_binding(|| {
                    source_scope.validate_repository_admission(&source.grant.admission)
                })?;
            }
            Ok(())
        };
        let method = request.params.method();
        let pull = matches!(
            &request.params,
            RepositoryOperation::Transport(
                TransportOperation::Pull { .. }
                    | TransportOperation::PullAbortingConflicts { .. }
                    | TransportOperation::PullWithChanges { .. },
            )
        );
        let gate =
            Arc::new(LeaseMutationAdmission::new(Arc::clone(&scope), Arc::clone(&self.leases)));
        let future = async {
            match request.params {
                RepositoryOperation::Read(operation) => execute_admitted_read(
                    ReadAuthority::new(scope, admission, owner),
                    &self.scheduler,
                    self.services.clone(),
                    operation,
                    Some(job.clone()),
                    git_engine::GitEnvironmentPolicy::ScrubInherited,
                    checkpoint,
                )
                .await
                .map(RepositoryResult::Read),
                RepositoryOperation::ReadInLane { operation, lane } => {
                    execute_admitted_read_in_lane(
                        ReadAuthority::new(scope, admission, owner),
                        &self.scheduler,
                        self.services.clone(),
                        workspace_runtime::reads::LaneReadRequest {
                            operation,
                            job: Some(job.clone()),
                            environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
                            lane,
                        },
                        checkpoint,
                    )
                    .await
                    .map(RepositoryResult::Read)
                }
                RepositoryOperation::Mutation(operation) => {
                    let upload = self.lfs_uploads.reserve(&uploader, &admission, &operation)?;
                    let result = execute_admitted_guarded_mutation(
                        scope,
                        &self.scheduler,
                        admission,
                        gate,
                        workspace_runtime::mutations::AdmittedMutationRequest {
                            operation,
                            job: Some(job.clone()),
                            environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
                            submodule_source,
                            data_dir: self.data_dir.path()?.to_path_buf(),
                        },
                        checkpoint,
                    )
                    .await;
                    if let Some(upload) = upload {
                        self.lfs_uploads.settle(upload, &uploader, &result);
                    }
                    result.map(RepositoryResult::Mutation)
                }
                RepositoryOperation::Settings(operation) => {
                    let store = self.settings_store().await?;
                    workspace_runtime::repository_settings::execute_admitted_guarded_set(
                        scope,
                        &self.scheduler,
                        admission,
                        gate,
                        workspace_runtime::repository_settings::AdmittedRepositorySettingsSet {
                            store,
                            operation,
                            job: job.clone(),
                        },
                        checkpoint,
                    )
                    .await
                    .map(RepositoryResult::Settings)
                }
                RepositoryOperation::Transport(operation) => {
                    let credentials = self
                        .transport_credentials
                        .as_ref()
                        .ok_or_else(|| refusal(SESSION_REFUSED))?;
                    execute_admitted_guarded_transport(
                        TransportAuthority::new(
                            scope,
                            admission,
                            Arc::clone(credentials),
                            Arc::new(gitvane_core::team_document_endpoint::local_key_vault()),
                            self.data_dir.path()?.to_path_buf(),
                        )
                        .with_publication_admission(publication_admission)
                        .with_submodule_source(transport_source),
                        &self.scheduler,
                        operation,
                        Some(job.clone()),
                        gate,
                        git_engine::GitEnvironmentPolicy::ScrubInherited,
                        move |_| checkpoint(),
                    )
                    .await
                    .map(RepositoryResult::Transport)
                }
                RepositoryOperation::HostClone(_)
                | RepositoryOperation::LiveControl(_)
                | RepositoryOperation::PreviewMapping
                | RepositoryOperation::RestartWatch
                | RepositoryOperation::IndexProgress { .. }
                | RepositoryOperation::JobProgress(_)
                | RepositoryOperation::JobCancel(_)
                | RepositoryOperation::LeaseControl(_)
                | RepositoryOperation::WorkerControl(_) => Err(refusal(SESSION_REFUSED)),
                RepositoryOperation::AgentRun(_) => Err(refusal(SESSION_REFUSED)),
                RepositoryOperation::Flow(_)
                | RepositoryOperation::LocalCheck(_)
                | RepositoryOperation::PullRequestSnapshot(_) => Err(refusal(SESSION_REFUSED)),
                RepositoryOperation::ConflictDispatch { .. } => Err(refusal(SESSION_REFUSED)),
            }
        };
        cancellable(&self.scheduler, &job, method, pull, cancellation, future).await
    }
}
