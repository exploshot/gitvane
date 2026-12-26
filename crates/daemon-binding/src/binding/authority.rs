use super::lfs_uploads::LfsUploads;
use super::*;

impl DaemonReadBinding {
    pub(super) fn track_job(
        &self,
        job: &JobId,
        admission: &RepositoryAdmission,
    ) -> Result<JobOwnerLease> {
        let mut owners = lock(&self.job_owners)?;
        owners.retain(|id, owner| {
            owner.active || !matches!(self.scheduler.poll(id), Err(Error::JobNotFound { .. }))
        });
        owners.insert(job.clone(), JobOwner { admission: admission.clone(), active: true });
        Ok(JobOwnerLease {
            owners: Arc::clone(&self.job_owners),
            lifecycle: Arc::clone(&self.lifecycle),
            job: job.clone(),
        })
    }

    pub(super) fn job_worktree(&self, job: &JobId, admission: &RepositoryAdmission) -> Result<()> {
        let owners = lock(&self.job_owners)?;
        if owners.get(job).is_some_and(|owner| owner.admission.same_grant(admission)) {
            Ok(())
        } else {
            Err(Error::JobNotFound { query_key: job.query_key.clone(), sequence: job.sequence })
        }
    }

    pub fn new(
        scope: Arc<RepositoryScope>,
        scheduler: GitScheduler,
        services: ReadServices,
        leases: Arc<LeaseService>,
        data_dir: impl Into<workspace_runtime::app_data::DataDirectory>,
    ) -> Self {
        let data_dir = data_dir.into();
        Self {
            live_jobs: Arc::new(LiveJobController::with_data_dir(
                Arc::clone(&scope),
                data_dir.clone(),
            )),
            engine_commits: None,
            scope,
            scheduler,
            job_owners: Arc::new(Mutex::new(HashMap::new())),
            services,
            leases,
            worker_repository_leases: Arc::new(WorkerRepositoryLeases::default()),
            sessions: Arc::new(Mutex::new(BTreeMap::new())),
            lifecycle: Arc::new(Lifecycle::default()),
            watches: None,
            repositories: Arc::new(RepositoryRegistry::empty()),
            workers: None,
            transport_credentials: None,
            agent_run_host: None,
            preview_mapping_store: None,
            data_dir,
            open_reviews: Arc::default(),
            lfs_uploads: LfsUploads::default(),
        }
    }

    pub fn with_transport_credentials(
        mut self,
        credentials: Arc<dyn git_engine::CredentialSource>,
    ) -> Self {
        self.transport_credentials = Some(credentials);
        self
    }

    pub fn with_worker_host(mut self, host: WorkerHost) -> Self {
        self.workers = Some(Arc::new(host));
        self
    }

    pub fn with_engine_commits(mut self, published: watch::Receiver<RecordVersion>) -> Self {
        self.engine_commits = Some(published);
        self
    }

    pub fn with_agent_run_host(mut self, host: Arc<AgentRunHost>) -> Self {
        self.agent_run_host = Some(host);
        self
    }

    pub(super) async fn settings_store(&self) -> Result<Arc<SqlStore>> {
        match self.preview_mapping_store.as_ref() {
            Some(store) => store.get().await,
            None => Err(Error::Validation { reason: SETTINGS_STORE_UNAVAILABLE.to_owned() }),
        }
    }

    async fn flow_store(&self) -> Result<Arc<SqlStore>> {
        match self.preview_mapping_store.as_ref() {
            Some(store) => store.get().await,
            None => Err(Error::Flow { reason: shared_errors::FlowRejection::ExecutionUnavailable }),
        }
    }

    pub fn with_preview_mapping_opener(
        mut self,
        open: impl Fn() -> Result<Arc<SqlStore>> + Send + Sync + 'static,
    ) -> Self {
        self.preview_mapping_store = Some(Arc::new(OnDemandSqlStore::new(Arc::new(open))));
        self
    }

    pub fn with_repositories(
        scope: Arc<RepositoryScope>,
        scheduler: GitScheduler,
        services: ReadServices,
        leases: Arc<LeaseService>,
        data_dir: impl Into<workspace_runtime::app_data::DataDirectory>,
        repositories: Vec<(ProtocolText, Arc<RepositoryAdmission>)>,
    ) -> Result<Self> {
        if repositories.len() > MAX_GRANTED_REPOSITORIES {
            return Err(refusal(CAPACITY));
        }
        for (_, admission) in &repositories {
            scope.validate_repository_admission(admission)?;
        }
        let mut binding = Self::new(scope, scheduler, services, leases, data_dir);
        binding.repositories = Arc::new(RepositoryRegistry::new(repositories)?);
        Ok(binding)
    }

    pub fn with_repositories_and_watches(
        scope: Arc<RepositoryScope>,
        scheduler: GitScheduler,
        services: ReadServices,
        leases: Arc<LeaseService>,
        data_dir: impl Into<workspace_runtime::app_data::DataDirectory>,
        repositories: Vec<(ProtocolText, Arc<RepositoryAdmission>)>,
    ) -> Result<Self> {
        if repositories.len() > MAX_SUBSCRIPTIONS {
            return Err(refusal(CAPACITY));
        }
        let hub = DaemonWatchHub::new(Arc::clone(&scope), scheduler.clone());
        let mut binding =
            Self::with_repositories(scope, scheduler, services, leases, data_dir, repositories)?;
        binding.watches = Some(hub);
        Ok(binding)
    }

    pub(super) fn restart_watch(
        &self,
        request: &RpcRequest<RepositoryOperation>,
    ) -> Result<RepositoryResult> {
        let (session, grant) = self.grant(request)?;
        let Some(reason) = cleanup_lock(&self.lifecycle.watch_exhausted)?.remove(&request.grant_id)
        else {
            return Err(refusal(WATCH_NOT_STOPPED));
        };
        if let Err(error) =
            self.start_watch(&request.session_id, &session, &request.grant_id, &grant)
        {
            record_watch_exhaustion(&self.lifecycle, &session, &request.grant_id, reason)?;
            return Err(error);
        }
        session.invalidations.publish_resync_after_restart(
            &session.id,
            &session.incarnation,
            &request.grant_id,
        )?;
        Ok(RepositoryResult::WatchRestarted)
    }

    pub(super) async fn index_progress(
        &self,
        request: &RpcRequest<RepositoryOperation>,
        seen: Option<u64>,
        cancellation: &Cancellation,
    ) -> Result<RepositoryResult> {
        let (session, grant) = self.grant(request)?;
        let _operation = GrantOperation::begin(Arc::clone(&grant))?;
        let index =
            self.services.history_index.as_ref().ok_or(Error::HistoryIndexServiceStopped)?;
        let mut progress = index.subscribe_progress();
        let changed = async {
            progress
                .wait_for(|generations| index_generation(generations) != seen)
                .await
                .map(|generations| index_generation(&generations))
        };
        let generation = tokio::select! {
            generation = changed => generation.map_err(|_| Error::HistoryIndexServiceStopped)?,
            _ = tokio::time::sleep(INDEX_PROGRESS_WAIT) => seen,
            _ = cancellation.cancelled() => {
                return Err(job_cancelled(&job_id(&session, &request.id.value().to_string())));
            }
            _ = session.closed.cancelled() => return Err(session_unavailable()),
            _ = grant.revoked.cancelled() => return Err(grant_unavailable()),
        };
        Ok(RepositoryResult::IndexProgress { generation })
    }

    pub(super) fn start_watches(
        &self,
        session_id: &RemoteSessionId,
        session: &Arc<Session>,
    ) -> Result<()> {
        let grants = lock(&session.grants)?;
        for (grant_id, grant) in grants.iter() {
            self.start_watch(session_id, session, grant_id, grant)?;
        }
        Ok(())
    }

    pub(super) fn start_watch(
        &self,
        session_id: &RemoteSessionId,
        session: &Arc<Session>,
        grant_id: &RemoteGrantId,
        grant: &Arc<Grant>,
    ) -> Result<()> {
        let Some(hub) = &self.watches else { return Ok(()) };
        let runtime =
            tokio::runtime::Handle::try_current().map_err(|_| refusal(SESSION_REFUSED))?;
        self.lifecycle
            .watches
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                (count < MAX_SUBSCRIPTIONS).then_some(count + 1)
            })
            .map_err(|_| refusal(CAPACITY))?;
        let repository = BoundRepository { session: Arc::clone(session), grant: Arc::clone(grant) };
        let owner = RemoteWatchOwner {
            session: session_id.clone(),
            incarnation: session.incarnation.clone(),
            grant: grant_id.clone(),
        };
        let hub = hub.clone();
        let lifecycle = Arc::clone(&self.lifecycle);
        let registration =
            WatchRegistration { lifecycle: Arc::clone(&lifecycle), completed: false };
        runtime.spawn(async move {
            let mut registration = registration;
            let result = run_watch_with_retry(&repository, || {
                let repository = repository.clone();
                let hub = hub.clone();
                let owner = owner.clone();
                async move {
                    let Some(lease) = hub.start(repository.clone(), owner).await? else {
                        return Ok(WatchOutcome::Revoked);
                    };
                    lease.wait_until_revoked(&repository).await?;
                    if repository.checkpoint().is_err() {
                        return Ok(WatchOutcome::Revoked);
                    }
                    Ok(WatchOutcome::Restart)
                }
            })
            .await;
            let notified = match &result {
                Err(Error::RemoteWatchRetriesExhausted { reason, .. }) => {
                    if record_watch_exhaustion(
                        &lifecycle,
                        &repository.session,
                        &owner.grant,
                        reason.clone(),
                    )
                    .is_err()
                    {
                        lifecycle.cleanup_failed.store(true, Ordering::Release);
                    }
                    repository.session.invalidations.publish_discontinuity(
                        &owner.session,
                        &owner.incarnation,
                        &owner.grant,
                        InvalidationKind::WatchStopped,
                    )
                }
                _ => Ok(()),
            };
            if result.is_err() && !matches!(result, Err(Error::RemoteWatchRetriesExhausted { .. }))
            {
                lifecycle.watch_failed.store(true, Ordering::Release);
            }
            if notified.is_err() {
                lifecycle.cleanup_failed.store(true, Ordering::Release);
            }
            registration.completed = true;
        });
        Ok(())
    }

    pub(super) fn fence_history_owners(&self, scope: &str) {
        if let Some(history) = &self.services.history_index {
            history.cancel_owner_scope(scope);
        }
    }

    async fn join_history_owners(&self, scope: String) -> Result<()> {
        let Some(history) = self.services.history_index.clone() else { return Ok(()) };
        match tokio::task::spawn_blocking(move || history.stop_owner_scope(&scope)).await {
            Ok(result) => result,
            Err(_) => Err(refusal(INDEX_JOIN_FAILED)),
        }
    }

    pub async fn shutdown_and_drain(&self) -> Result<()> {
        self.lifecycle.closed.store(true, Ordering::Release);
        let exhausted_watch =
            cleanup_lock(&self.lifecycle.watch_exhausted)?.values().next().cloned();
        let sessions: Vec<_> = cleanup_lock(&self.sessions)?
            .iter()
            .map(|(id, session)| (id.clone(), session_owner_scope(id, &session.incarnation)))
            .collect();
        let mut index_stopped = Ok(());
        for (id, _) in &sessions {
            if let Err(error) = self.close_session(id)
                && index_stopped.is_ok()
            {
                index_stopped = Err(error);
            }
        }
        for (_, scope) in sessions {
            let outcome = self.join_history_owners(scope).await;
            if index_stopped.is_ok() {
                index_stopped = outcome;
            }
        }
        drain_counter(&self.lifecycle.watches_drained, &self.lifecycle.watches).await;
        drain_counter(&self.lifecycle.workers_drained, &self.lifecycle.workers).await;
        self.scheduler.shutdown()?;
        drain_counter(&self.lifecycle.drained, &self.lifecycle.jobs).await;
        if self.lifecycle.cleanup_failed.load(Ordering::Acquire) {
            return Err(Error::RemoteCleanupLockPoisoned);
        }
        if let Some(reason) = exhausted_watch {
            return Err(Error::RemoteWatchRetriesExhausted {
                attempts: WATCH_RETRY_MAX_ATTEMPTS,
                reason,
            });
        }
        if self.lifecycle.watch_failed.load(Ordering::Acquire) {
            return Err(refusal(WATCH_FAILED));
        }
        if self.lifecycle.worker_failed.load(Ordering::Acquire) {
            if let Some(error) = cleanup_lock(&self.lifecycle.worker_failure_reason)?.take() {
                return Err(error);
            }
            return Err(refusal(WORKER_FAILED));
        }
        index_stopped
    }

    pub(super) async fn grant_labelled(
        &self,
        session_id: &RemoteSessionId,
        path: &Path,
        label: Option<ProtocolText>,
    ) -> Result<RemoteGrantId> {
        let session = self.session(session_id)?;
        let key = format!("grant:{}", random_id()?);
        let cancellation = Cancellation::default();
        let _lease = job_lease(
            Arc::clone(&self.lifecycle),
            Arc::clone(&session),
            key.clone(),
            cancellation.clone(),
        )?;
        let job = job_id(&session, &key);
        let path = path.to_path_buf();
        let scope = Arc::clone(&self.scope);
        let admission =
            self.scheduler.run(GitOperationKind::Read, None, Some(job.clone()), move |_| {
                let admission = scope.admit(&path)?;
                Ok(Admitted {
                    canonical: admission.canonical().to_path_buf(),
                    admission: Arc::new(admission),
                })
            });
        let admitted = cancellable(
            &self.scheduler,
            &job,
            RpcMethod::RepositoryRead,
            false,
            cancellation,
            admission,
        )
        .await?;
        let repository_path = admitted
            .admission
            .canonical()
            .to_str()
            .ok_or_else(|| refusal(REPOSITORY_IDENTITY_ENCODING))?
            .to_owned();
        let id = RemoteGrantId::try_from(random_id()?)?;
        let mut grants = lock(&session.grants)?;
        ensure_active(&session)?;
        if grants.len() >= MAX_GRANTS_PER_SESSION {
            return Err(refusal(CAPACITY));
        }
        if grants.contains_key(&id) {
            return Err(refusal(RANDOM_FAILED));
        }
        let grant = Arc::new(Grant {
            admission: admitted.admission,
            repository_path,
            active: AtomicBool::new(true),
            operations: AtomicUsize::new(0),
            operations_drained: Notify::new(),
            revoked: Cancellation::default(),
            withdrawn: Cancellation::default(),
            label,
        });
        grants.insert(id.clone(), Arc::clone(&grant));
        if let Err(error) = self.start_watch(session_id, &session, &id, &grant) {
            grants.remove(&id);
            grant.active.store(false, Ordering::Release);
            grant.revoked.request();
            return Err(error);
        }
        Ok(id)
    }

    pub async fn revoke_grant(
        &self,
        session_id: &RemoteSessionId,
        grant_id: &RemoteGrantId,
    ) -> Result<bool> {
        let session = self.session(session_id)?;
        let owner = history_owner(session_id, &session.incarnation, grant_id)?;
        let (grant, mut workers, forget_result) = {
            let mut grants = lock(&session.grants)?;
            ensure_active(&session)?;
            let Some(grant) = grants.get(grant_id).cloned() else { return Ok(false) };
            grant.withdrawn.request();
            let forget_result = session.invalidations.forget_grant(grant_id);
            let workers = cancel_workers(&session, Some(grant_id), Some(&grant));
            grants.remove(grant_id);
            cleanup_lock(&self.lifecycle.watch_exhausted)?.remove(grant_id);
            (grant, workers?, forget_result)
        };
        self.fence_history_owners(owner.key());
        grant.drain().await;
        workers.extend(cancel_workers(&session, Some(grant_id), None)?);
        let mut teardown_error = None;
        for worker in workers {
            if let Err(error) = worker.wait().await
                && teardown_error.is_none()
            {
                teardown_error = Some(error);
            }
        }
        forget_result?;
        if let Some(error) = teardown_error {
            return Err(error);
        }
        Ok(true)
    }

    fn run_host(&self) -> Result<&Arc<AgentRunHost>> {
        self.agent_run_host.as_ref().ok_or_else(|| Error::AgentRun {
            reason: AgentRunError::IsolationUnavailable {
                required: PERSISTENT_AGENT_RUN_HOST.to_owned(),
                micro_vm_refusal: None,
            },
        })
    }

    fn check_guest(&self, grant: &Grant) -> Result<Option<Arc<dyn LocalCheckGuest>>> {
        let (_, store) = self.run_host()?.current()?;
        local_checks::repository_check_guest(&store, grant.admission.common(), || {
            Ok(self.workers.as_ref().and_then(|host| host.backend.clone()))
        })
    }

    fn flow_runner(
        &self,
        grant: Arc<Grant>,
        guest: Option<Arc<dyn LocalCheckGuest>>,
    ) -> Result<(Arc<DaemonFlowRunner>, Arc<SqlStore>)> {
        let (runs, store) = self.run_host()?.current()?;
        let runner = Arc::new(DaemonFlowRunner {
            inner: Arc::new(
                LiveFlowRunner::new(runs, Arc::clone(&store), guest).with_repository_admission(
                    Arc::clone(&self.scope),
                    Arc::clone(&grant.admission),
                ),
            ),
            lifecycle: Arc::clone(&self.lifecycle),
            operation: GrantOperation::begin(grant)?,
            _running: Arc::clone(&self.lifecycle.flow_runners),
        });
        Ok((runner, store))
    }

    pub async fn has_running_work(&self, finishing: bool) -> Result<bool> {
        if self.lifecycle.jobs.load(Ordering::Acquire) > 0
            || Arc::strong_count(&self.lifecycle.flow_runners) > 1
        {
            return Ok(true);
        }
        match self.run_host()?.current() {
            Ok((runs, _)) => runs.has_running_work(finishing).await,
            Err(Error::AgentRunHostUnavailable { reason }) => {
                Ok(reason == RunHostUnavailableReason::Starting)
            }
            Err(Error::PeerDatabaseNewer { .. }) => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub async fn run_due_builds(
        &self,
        clock: &(dyn Fn() -> jiff::Timestamp + Sync),
    ) -> Result<DueBuildReport> {
        let _registration = WorkerRegistration::new(Arc::clone(&self.lifecycle));
        if self.lifecycle.closed.load(Ordering::Acquire) {
            return Err(session_unavailable());
        }
        let (_, store) = self.run_host()?.current()?;
        let runner_for = |path: &str| -> Result<Arc<dyn FlowNodeRunner>> {
            let admission = Arc::new(self.scope.admit(Path::new(path))?);
            let repository_path = admission
                .canonical()
                .to_str()
                .ok_or_else(|| refusal(REPOSITORY_IDENTITY_ENCODING))?
                .to_owned();
            let grant = Arc::new(Grant {
                admission,
                repository_path,
                active: AtomicBool::new(true),
                operations: AtomicUsize::new(0),
                operations_drained: Notify::new(),
                revoked: Cancellation::default(),
                withdrawn: Cancellation::default(),
                label: None,
            });
            let guest = self.check_guest(&grant)?;
            let (runner, _) = self.flow_runner(grant, guest)?;
            Ok(runner)
        };
        run_all_due_builds(store, &runner_for, &self.scope, clock).await
    }

    pub fn host_grant(&self, session_id: &RemoteSessionId) -> Result<RemoteGrantId> {
        let session = self.session(session_id)?;
        ensure_active(&session)?;
        Ok(session.host_grant.clone())
    }

    pub(super) fn session(&self, id: &RemoteSessionId) -> Result<Arc<Session>> {
        if self.lifecycle.closed.load(Ordering::Acquire) {
            return Err(session_unavailable());
        }
        let session = lock(&self.sessions)?.get(id).cloned().ok_or_else(session_unavailable)?;
        ensure_active(&session)?;
        Ok(session)
    }

    pub fn capture_grant(
        &self,
        session_id: &RemoteSessionId,
        incarnation: &RemoteIncarnationId,
        grant_id: &RemoteGrantId,
    ) -> Result<BoundRepository> {
        let session = self.session(session_id)?;
        if &session.incarnation != incarnation {
            return Err(session_unavailable());
        }
        let grant = lock(&session.grants)?.get(grant_id).cloned().ok_or_else(grant_unavailable)?;
        let bound = BoundRepository { session, grant };
        bound.checkpoint()?;
        Ok(bound)
    }

    pub(super) fn grant(
        &self,
        request: &RpcRequest<RepositoryOperation>,
    ) -> Result<(Arc<Session>, Arc<Grant>)> {
        if request.protocol_version != REMOTE_PROTOCOL_VERSION
            || request.method != request.params.method()
        {
            return Err(refusal(SESSION_REFUSED));
        }
        let bound =
            self.capture_grant(&request.session_id, &request.incarnation, &request.grant_id)?;
        Ok((bound.session, bound.grant))
    }

    pub(super) fn mutation_source_grant(
        &self,
        session: &Session,
        destination: &Grant,
        operation: &mut RepositoryOperation,
    ) -> Result<Option<(GrantOperation, String)>> {
        let url = match operation {
            RepositoryOperation::Transport(TransportOperation::AddSubmodule { request }) => {
                let resolved = submodule_address(destination, &request.url)?;
                Some(request.resolved_url.get_or_insert(resolved).clone())
            }
            RepositoryOperation::Transport(TransportOperation::UpdateSubmodule {
                submodule_path,
            }) => {
                let repository = submodule_repository(destination, submodule_path)?;
                Some(git_engine::submodule_fetch_source(repository, submodule_path)?)
            }
            RepositoryOperation::Mutation(MutationOperation::SetSubmoduleUrl {
                url,
                resolved_url,
                ..
            }) => {
                let resolved = submodule_address(destination, url)?;
                Some(resolved_url.get_or_insert(resolved).clone())
            }
            RepositoryOperation::Transport(TransportOperation::AddSubtree { request }) => {
                Some(subtree_source_url(
                    destination,
                    &mut request.remote_url,
                    &mut request.configured_remote,
                )?)
            }
            RepositoryOperation::Transport(TransportOperation::PullSubtree { request }) => {
                Some(subtree_source_url(
                    destination,
                    &mut request.remote_url,
                    &mut request.configured_remote,
                )?)
            }
            RepositoryOperation::Transport(TransportOperation::PushSubtree { request }) => {
                Some(subtree_source_url(
                    destination,
                    &mut request.remote_url,
                    &mut request.configured_remote,
                )?)
            }
            RepositoryOperation::Mutation(MutationOperation::UpdateSubmoduleToRecordedCommit {
                submodule_path,
            }) => {
                let repository = submodule_repository(destination, submodule_path)?;
                Some(
                    git_engine::submodule_update_source(repository, submodule_path)?
                        .ok_or_else(|| refusal(LOCAL_SOURCE_REFUSED))?,
                )
            }
            _ => return Ok(None),
        };
        let Some(url) = url else { return Ok(None) };
        let source = self.local_source_grant(session, &url)?;
        if matches!(
            operation,
            RepositoryOperation::Mutation(
                MutationOperation::UpdateSubmoduleToRecordedCommit { .. }
            )
        ) && source.is_none()
        {
            return Err(refusal(LOCAL_SOURCE_REFUSED));
        }
        Ok(source)
    }

    fn local_source_grant(
        &self,
        session: &Session,
        url: &str,
    ) -> Result<Option<(GrantOperation, String)>> {
        let path = if Path::new(url).is_absolute() {
            PathBuf::from(url)
        } else if url
            .split_once(SOURCE_SCHEME_SEPARATOR)
            .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case(FILE_SCHEME))
        {
            parse_repository_endpoint(url)?
                .local_path()
                .ok_or_else(|| refusal(LOCAL_SOURCE_REFUSED))?
                .to_path_buf()
        } else if git_engine::remote_credential_identity(url)?.is_some() {
            return Ok(None);
        } else {
            return Err(refusal(LOCAL_SOURCE_REFUSED));
        };
        let canonical = path
            .canonicalize()
            .map_err(|_| Error::RepositoryPathUnavailable { path: path.clone() })?;
        let grants = lock(&session.grants)?;
        let source = grants
            .values()
            .find(|grant| {
                grant.admission.canonical() == canonical.as_path()
                    && grant.active.load(Ordering::SeqCst)
            })
            .cloned()
            .ok_or(Error::RepositoryNotInSession { path: Some(path) })?;
        drop(grants);
        self.scope.validate_repository_admission(&source.admission)?;
        let canonical =
            canonical.to_str().ok_or_else(|| refusal(REPOSITORY_IDENTITY_ENCODING))?.to_owned();
        GrantOperation::begin(source).map(|guard| Some((guard, canonical)))
    }

    pub(super) fn host_session(
        &self,
        request: &RpcRequest<RepositoryOperation>,
    ) -> Result<Arc<Session>> {
        if request.protocol_version != REMOTE_PROTOCOL_VERSION
            || request.method != request.params.method()
        {
            return Err(refusal(SESSION_REFUSED));
        }
        let session = self.session(&request.session_id)?;
        if session.incarnation != request.incarnation || session.host_grant != request.grant_id {
            return Err(refusal(GRANT_REFUSED));
        }
        Ok(session)
    }

    pub(super) async fn execute_host_clone(
        &self,
        request: RpcRequest<RepositoryOperation>,
        cancellation: Cancellation,
    ) -> Result<RepositoryResult> {
        let session = self.host_session(&request)?;
        let key = request.id.value().to_string();
        let _lease =
            job_lease(Arc::clone(&self.lifecycle), Arc::clone(&session), key, cancellation)?;
        let RepositoryOperation::HostClone(operation) = request.params else {
            return Err(refusal(SESSION_REFUSED));
        };
        let result = match operation {
            CloneOperation::Start(clone_request) => {
                ensure_active(&session)?;
                clone_request.ensure_network_transport()?;
                ensure_clone_destination_outside_grants(&self.scope, clone_request.destination())?;
                let job_id = RemoteCloneJobId::try_from(random_id()?)?;
                let publisher: Arc<dyn CloneProgressPublisher> =
                    Arc::new(DaemonCloneProgress(session.clone_progress.clone()));
                let scope = Arc::clone(&self.scope);
                CloneResult::Start(session.clone_jobs.start_with_run(
                    job_id,
                    clone_request,
                    publisher,
                    move |process, progress| {
                        process.run_with_parent_guard(progress, |destination, parent| {
                            scope.guard_clone_destination(Path::new(destination.as_str()), parent)
                        })
                    },
                )?)
            }
            CloneOperation::Cancel(job_id) => {
                ensure_active(&session)?;
                CloneResult::Cancel(session.clone_jobs.cancel(&job_id)?)
            }
        };
        Ok(RepositoryResult::HostClone(result))
    }

    async fn labelled_grant(
        &self,
        session_id: &RemoteSessionId,
        registered: &RegisteredRepository,
    ) -> Result<RemoteGrantId> {
        let existing = lock(&self.session(session_id)?.grants)?
            .iter()
            .find(|(_, grant)| {
                grant.label.as_ref() == Some(&registered.label)
                    && grant.repository_path == registered.repository_path
            })
            .map(|(grant_id, _)| grant_id.clone());
        if let Some(grant_id) = existing {
            return Ok(grant_id);
        }
        self.grant_labelled(
            session_id,
            Path::new(&registered.repository_path),
            Some(registered.label.clone()),
        )
        .await
    }

    pub(super) async fn execute_live_control(
        &self,
        request: RpcRequest<RepositoryOperation>,
        cancellation: Cancellation,
    ) -> Result<RepositoryResult> {
        self.host_session(&request)?;
        let RepositoryOperation::LiveControl(operation) = request.params else {
            return Err(refusal(SESSION_REFUSED));
        };
        if let LiveOperation::Flow { grant_id, repository_path, operation } = operation {
            let bound = self.capture_grant(&request.session_id, &request.incarnation, &grant_id)?;
            if bound.grant.repository_path != repository_path {
                return Err(Error::RepositoryNotInSession { path: None });
            }
            let method = operation.method();
            let repository_request = RpcRequest {
                jsonrpc: request.jsonrpc,
                protocol_version: request.protocol_version,
                session_id: request.session_id,
                incarnation: request.incarnation,
                id: request.id,
                grant_id,
                method,
                params: RepositoryOperation::Flow(operation),
            };
            let result =
                Box::pin(self.execute_repository_service(repository_request, cancellation)).await?;
            let RepositoryResult::Flow(result) = result else {
                return Err(refusal(SESSION_REFUSED));
            };
            return Ok(RepositoryResult::LiveControl(LiveResult::Flow(Box::new(result))));
        }
        if let LiveOperation::RegisterRepository { label, label_policy, repository_path } =
            operation
        {
            let registry = Arc::clone(&self.repositories);
            let scope = Arc::clone(&self.scope);
            let registered = tokio::task::spawn_blocking(move || {
                registry.register(&scope, label, label_policy, &repository_path)
            })
            .await
            .map_err(|_| refusal(CONTROL_JOIN_FAILED))??;
            let grant_id = self.labelled_grant(&request.session_id, &registered).await?;
            return Ok(RepositoryResult::LiveControl(LiveResult::RepositoryRegistered(
                RegisteredRepository { grant_id: Some(grant_id), ..registered },
            )));
        }
        if let LiveOperation::ReleaseRepository { grant_id } = operation {
            if grant_id == self.host_grant(&request.session_id)? {
                return Err(refusal(GRANT_REFUSED));
            }
            if !self.revoke_grant(&request.session_id, &grant_id).await? {
                return Err(Error::RepositoryNotInSession { path: None });
            }
            return Ok(RepositoryResult::LiveControl(LiveResult::RepositoryReleased));
        }
        if let LiveOperation::EngineCommit { after } = operation {
            let Some(mut published) = self.engine_commits.clone() else {
                return Err(refusal(ENGINE_COMMITS_ABSENT));
            };
            let counter = tokio::select! {
                counter = wait_engine_commit(&mut published, after) => counter?,
                () = cancellation.cancelled() => return Err(refusal(CANCELLED)),
            };
            return Ok(RepositoryResult::LiveControl(LiveResult::EngineCommit { counter }));
        }
        self.live_jobs.execute(operation).await.map(RepositoryResult::LiveControl)
    }

    pub(super) async fn execute_repository_service(
        &self,
        request: RpcRequest<RepositoryOperation>,
        cancellation: Cancellation,
    ) -> Result<RepositoryResult> {
        let (session, grant) = self.grant(&request)?;
        let operation_guard = GrantOperation::begin(Arc::clone(&grant))?;
        self.scope.validate_repository_admission(&grant.admission)?;
        let stop =
            RequestStop { job: job_id(&session, &request.id.value().to_string()), cancellation };
        match request.params {
            RepositoryOperation::LocalCheck(operation) => {
                stop.checkpoint()?;
                let store = self.flow_store().await?;
                stop.checkpoint()?;
                self.scope.validate_repository_admission(&grant.admission)?;
                operation_guard.checkpoint()?;
                let repository_path = grant.repository_path.clone();
                let result = match operation {
                    LocalCheckOperation::Set { definition } => {
                        local_checks::put_local_check_definition(
                            &store,
                            shared_types::PutLocalCheckDefinitionRequest {
                                repository_path,
                                definition,
                            },
                        )
                        .await?;
                        LocalCheckResult::Set
                    }
                    LocalCheckOperation::List => LocalCheckResult::List(
                        local_checks::list_local_check_definitions(
                            &store,
                            shared_types::ListLocalCheckDefinitionsRequest { repository_path },
                        )
                        .await?,
                    ),
                    LocalCheckOperation::Remove { name } => LocalCheckResult::Remove(
                        local_checks::remove_local_check_definition(
                            &store,
                            shared_types::RemoveLocalCheckDefinitionRequest {
                                repository_path,
                                name,
                            },
                        )
                        .await?,
                    ),
                };
                Ok(RepositoryResult::LocalCheck(result))
            }
            RepositoryOperation::PullRequestSnapshot(operation) => {
                stop.checkpoint()?;
                let store = self.flow_store().await?;
                stop.checkpoint()?;
                self.scope.validate_repository_admission(&grant.admission)?;
                operation_guard.checkpoint()?;
                let discovery =
                    discover_remotes(grant.admission.canonical(), grant.admission.common()).await?;
                let linked = resolve_linked_account(&store, discovery).await?;
                let target = SnapshotServiceTarget {
                    scheduler: self.scheduler.clone(),
                    app_data_dir: self.data_dir.path()?.to_path_buf(),
                    store,
                    open_reviews: Arc::clone(&self.open_reviews),
                };
                execute_snapshot_operation(target, &linked, None, SpendCaller::Daemon, operation)
                    .await
                    .map(RepositoryResult::PullRequestSnapshot)
            }
            RepositoryOperation::Flow(operation) => {
                stop.checkpoint()?;
                let result = match operation {
                    FlowOperation::Get { id } => {
                        let store = self.flow_store().await?;
                        require_flow_grant(&store.get_flow_execution(id.clone()).await?, &grant)?;
                        FlowResult::Execution(reconcile_execution(&store, id).await?)
                    }
                    FlowOperation::List { flow_id, offset } => {
                        let store = self.flow_store().await?;
                        let listed = store.list_flow_executions_page(flow_id, offset).await?;
                        let listed_len = listed.len();
                        let mut executions = Vec::new();
                        for execution in listed {
                            if execution.package.repository_path == grant.repository_path {
                                executions.push(reconcile_execution(&store, execution.id).await?);
                            }
                        }
                        let next_offset = if listed_len == store::FLOW_EXECUTION_PAGE_SIZE {
                            let listed_len = u64::try_from(listed_len).map_err(|_| {
                                Error::Flow { reason: shared_errors::FlowRejection::Size }
                            })?;
                            Some(offset.checked_add(listed_len).ok_or(Error::Flow {
                                reason: shared_errors::FlowRejection::Size,
                            })?)
                        } else {
                            None
                        };
                        FlowResult::List { executions, next_offset }
                    }
                    FlowOperation::ForRun { run_id } => {
                        shared_types::agent_runtime::AgentRunId::try_from(run_id.clone())?;
                        let store = self.flow_store().await?;
                        let execution = store.get_flow_execution_for_run(run_id).await?;
                        let execution = match execution {
                            Some(execution) => {
                                require_flow_grant(&execution, &grant)?;
                                Some(reconcile_execution(&store, execution.id).await?)
                            }
                            None => None,
                        };
                        FlowResult::ForRun(execution)
                    }
                    operation => {
                        let guest = match &operation {
                            FlowOperation::Reject { .. } | FlowOperation::Stop { .. } => None,
                            _ => self.check_guest(&grant)?,
                        };
                        let (runner, store) = self.flow_runner(Arc::clone(&grant), guest)?;
                        let service = FlowService::new(Arc::clone(&store), runner);
                        match &operation {
                            FlowOperation::Approve { id, .. }
                            | FlowOperation::Reject { id, .. }
                            | FlowOperation::Resume { id, .. }
                            | FlowOperation::Stop { id, .. } => {
                                let execution = store.get_flow_execution(id.clone()).await?;
                                require_flow_grant(&execution, &grant)?;
                                if execution.release.is_some() {
                                    let reason =
                                        shared_errors::FlowRejection::ReleaseNotAvailableHere;
                                    return Err(Error::Flow { reason });
                                }
                            }
                            _ => {}
                        }
                        FlowResult::Execution(match operation {
                            FlowOperation::Start { flow_id, version, mut package, definition } => {
                                package.repository_path.clone_from(&grant.repository_path);
                                let definition = definition.ok_or(Error::Flow {
                                    reason: shared_errors::FlowRejection::Identity,
                                })?;
                                service
                                    .start_remote(flow_id, version, package, Some(definition))
                                    .await?
                            }
                            FlowOperation::Approve { id, expected_revision } => {
                                service.approve_remote(id, expected_revision).await?
                            }
                            FlowOperation::Reject { id, expected_revision } => {
                                service.reject_remote(id, expected_revision).await?
                            }
                            FlowOperation::Resume { id, expected_revision } => {
                                service.resume_remote(id, expected_revision).await?
                            }
                            FlowOperation::Stop { id, expected_revision } => {
                                service.stop_remote(id, expected_revision).await?
                            }
                            FlowOperation::Get { .. }
                            | FlowOperation::List { .. }
                            | FlowOperation::ForRun { .. } => {
                                return Err(Error::Flow {
                                    reason: shared_errors::FlowRejection::Checkpoint,
                                });
                            }
                        })
                    }
                };
                Ok(RepositoryResult::Flow(result))
            }
            _ => Err(refusal(SESSION_REFUSED)),
        }
    }
}

async fn drain_counter(drained: &Notify, counter: &AtomicUsize) {
    loop {
        let notified = drained.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if counter.load(Ordering::Acquire) == 0 {
            return;
        }
        notified.await;
    }
}

fn repository_text(destination: &Grant) -> Result<&str> {
    destination.admission.canonical().to_str().ok_or_else(|| refusal(REPOSITORY_IDENTITY_ENCODING))
}

fn submodule_repository<'a>(destination: &'a Grant, submodule_path: &str) -> Result<&'a str> {
    workspace_runtime::subproject_path::validate_subproject_path(
        destination.admission.canonical(),
        Path::new(submodule_path),
    )?;
    repository_text(destination)
}

fn submodule_address(destination: &Grant, address: &str) -> Result<String> {
    let resolved = git_engine::submodule_address(repository_text(destination)?, address)?;
    Ok(resolved.as_str().to_owned())
}
