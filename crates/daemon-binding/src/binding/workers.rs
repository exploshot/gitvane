use super::*;
use text_sources::copy;

impl DaemonReadBinding {
    pub(super) fn lease_control(
        &self,
        bound: &BoundRepository,
        operation: LeaseControlOperation,
        stop: &RequestStop,
    ) -> Result<LeaseControlResult> {
        bound.checkpoint()?;
        let admission = bound.admission();
        self.scope.validate_repository_admission(&admission)?;
        match operation {
            LeaseControlOperation::List {} => Ok(LeaseControlResult::Listed {
                leases: RemoteLeaseList::try_from(self.list_worker_leases(admission)?)?,
            }),
            LeaseControlOperation::ListRepository {} => Ok(LeaseControlResult::Listed {
                leases: RemoteLeaseList::try_from(self.list_repository_leases(&admission)?)?,
            }),
            LeaseControlOperation::Break { lease_id } => {
                stop.checkpoint()?;
                let local = list_admitted_leases(&admission, &self.leases)?
                    .iter()
                    .any(|lease| lease.lease_id == lease_id.as_str());
                if local {
                    break_admitted_lease(&admission, lease_id.as_str(), &self.leases)?;
                } else {
                    let shared =
                        inspect_repository_lease(Arc::clone(&self.scope), Arc::clone(&admission))?;
                    let worker = match shared.as_ref() {
                        Some(view) if worker_repository_lease(view) => {
                            if view.worktree_path.as_path() == admission.canonical()
                                || worker_owner_present(&admission)?
                            {
                                listed_worker(&admission)?
                            } else {
                                None
                            }
                        }
                        _ => None,
                    };
                    if !worker.as_ref().is_some_and(|entry| {
                        entry.lease_id == lease_id.as_str()
                            && entry
                                .owner
                                .starts_with(&format!("{WORKER_OWNER_PREFIX}{OWNER_SEPARATOR}"))
                    }) {
                        return Err(Error::AgentLeaseNotFound {
                            lease_id: lease_id.as_str().to_owned(),
                        });
                    }
                    request_worker_stop(&admission, lease_id.as_str())?;
                }
                Ok(LeaseControlResult::BreakRequested { lease_id })
            }
        }
    }

    fn list_repository_leases(
        &self,
        admission: &Arc<RepositoryAdmission>,
    ) -> Result<Vec<AgentWorktreeLease>> {
        let mut listed = list_common_leases(admission, &self.leases)?;
        for worker in self.list_worker_leases(Arc::clone(admission))? {
            if !listed.iter().any(|lease| lease.lease_id == worker.lease_id) {
                listed.push(worker);
            }
        }
        Ok(listed)
    }

    fn list_worker_leases(
        &self,
        admission: Arc<RepositoryAdmission>,
    ) -> Result<Vec<AgentWorktreeLease>> {
        let mut listed = list_admitted_leases(&admission, &self.leases)?;
        let shared = inspect_repository_lease(Arc::clone(&self.scope), Arc::clone(&admission))?;
        if let Some(view) = shared
            && listed.is_empty()
            && worker_repository_lease(&view)
            && (view.worktree_path.as_path() == admission.canonical()
                || worker_owner_present(&admission)?)
            && let Some(worker) = listed_worker(&admission)?
            && worker.owner.starts_with(&format!("{WORKER_OWNER_PREFIX}{OWNER_SEPARATOR}"))
        {
            listed.push(worker);
        }
        Ok(listed)
    }

    pub(super) fn worker_control(
        &self,
        authority: LaunchAuthority,
        operation: WorkerControlOperation,
    ) -> Result<WorkerControlResult> {
        match operation {
            WorkerControlOperation::ListProfiles {} => {
                authority.bound.checkpoint()?;
                let profiles = match &self.workers {
                    Some(host) => host.configured_profiles()?,
                    None => WorkerProfileList::try_from(Vec::new())?,
                };
                Ok(WorkerControlResult::ProfilesListed { profiles })
            }
            WorkerControlOperation::Launch { profile_id, task_id, input } => {
                let lease_id = self.launch(authority, &profile_id, &task_id, input)?;
                Ok(WorkerControlResult::Launched { profile_id, task_id, lease_id })
            }
        }
    }

    fn launch(
        &self,
        authority: LaunchAuthority,
        profile_id: &WorkerProfileId,
        task_id: &WorkerTaskId,
        input: WorkerTaskInput,
    ) -> Result<RemoteLeaseId> {
        let LaunchAuthority { bound, session_id, grant_id, key, stop, abort } = authority;
        launch_checkpoint(&bound, &abort, &stop)?;
        let host = self.workers.as_ref().ok_or_else(guest_profile_unavailable)?;
        let profile =
            host.processes.get(profile_id).cloned().ok_or_else(guest_profile_unavailable)?;
        let backend = host.backend.as_ref().cloned();
        if backend.is_none() {
            return Err(missing_worker_vm());
        }
        let task = if let Some(backend) = &backend {
            let task = GuestTask::new(WorkerProcessLaunch {
                profile: Arc::clone(&profile),
                input: Some(input.clone()),
                limits: host.limits,
            })
            .map_err(worker_error)?;
            backend.preflight(&task).map_err(worker_error)?;
            Some(task)
        } else {
            None
        };
        let gate = LeaseMutationAdmission::new(Arc::clone(&self.scope), Arc::clone(&self.leases));
        let worktree = gate.admit_worktree(bound.admission())?;
        let runtime =
            tokio::runtime::Handle::try_current().map_err(|_| refusal(copy::SESSION_REFUSED))?;
        let owner = worker_owner(&bound.session, &grant_id);
        let mut workers = lock(&bound.session.workers)?;
        launch_checkpoint(&bound, &abort, &stop)?;
        if self.lifecycle.closed.load(Ordering::Acquire) {
            return Err(stop.cancelled());
        }
        if workers.active.len() + workers.pending.len() >= MAX_ACTIVE_WORKER_OUTPUTS_PER_SESSION {
            return Err(refusal(copy::WORKER_CAPACITY_DAEMON_BINDING));
        }
        if workers.active.contains_key(&key) || workers.pending.contains_key(&key) {
            return Err(refusal(copy::DUPLICATE_JOB));
        }
        workers
            .pending
            .insert(key, PendingWorkerEntry { grant: grant_id.clone(), abort: Arc::clone(&abort) });
        drop(workers);
        let _reservation = WorkerReservation { session: Arc::clone(&bound.session), key };
        let repository_lease = self.worker_repository_lease(bound.admission(), &owner, task_id)?;
        let timing = WorkerTiming { ttl: host.ttl, heartbeat_interval: host.heartbeat };
        let admission = (|| {
            launch_checkpoint(&bound, &abort, &stop)?;
            if self.lifecycle.closed.load(Ordering::Acquire) {
                return Err(stop.cancelled());
            }
            Ok(())
        })();
        if let Err(error) = admission {
            remove_worker_repository_lease(
                &self.worker_repository_leases,
                bound.grant.admission.common(),
                &repository_lease,
            )?;
            return Err(error);
        }
        let started =
            abort.start(&stop, &bound, |before_spawn, worker_start| match (backend, task) {
                (Some(backend), Some(task)) => start_owned_contained_worker_with_start_check(
                    WorkerAdmission {
                        service: Arc::clone(&self.leases),
                        worktree,
                        owner: owner.to_owned(),
                        task: task_id.as_str().to_owned(),
                        timing,
                    },
                    task,
                    backend,
                    WorkerStartChecks { before_spawn, worker_start },
                ),
                _ => Err(WorkerError::Operation(missing_worker_vm())),
            });
        let (process, output) = match started {
            Ok(started) => started,
            Err(error) => {
                remove_worker_repository_lease(
                    &self.worker_repository_leases,
                    bound.grant.admission.common(),
                    &repository_lease,
                )?;
                return Err(error);
            }
        };
        let lease = RemoteLeaseId::try_from(process.id().to_hex());
        let teardown =
            Arc::new(WorkerTeardown { result: Mutex::new(None), notified: Notify::new() });
        let (activate, activation) = oneshot::channel();
        let stream = match &lease {
            Ok(lease) => Some(FrameStream {
                session_id,
                incarnation: bound.session.incarnation.clone(),
                grant_id: grant_id.clone(),
                lease: lease.clone(),
                sequence: 0,
            }),
            Err(_) => {
                process.cancel();
                None
            }
        };
        if let Err(error) = abort.register_activation(stream.as_ref().map(|_| activate)) {
            process.cancel();
            return Err(error);
        }
        let mut workers = match lock(&bound.session.workers) {
            Ok(workers) => workers,
            Err(error) => {
                abort.cancel()?;
                return Err(error);
            }
        };
        workers.pending.remove(&key);
        workers.active.insert(
            key,
            WorkerEntry {
                grant: grant_id.clone(),
                abort: Arc::clone(&abort),
                teardown: Arc::clone(&teardown),
            },
        );
        let readiness = Arc::clone(&process);
        let forwarder = Forwarder {
            bound: bound.clone(),
            grant_id,
            key,
            stream,
            process,
            leases: Arc::clone(&self.leases),
            scope: Arc::clone(&self.scope),
            repository_lease,
            output,
            activation,
            cancelled: abort.cancelled.clone(),
            _registration: WorkerRegistration::new(Arc::clone(&self.lifecycle)),
            repository_leases: Arc::clone(&self.worker_repository_leases),
            teardown,
        };
        let lifecycle = Arc::clone(&self.lifecycle);
        runtime.spawn(forward(forwarder, lifecycle));
        drop(workers);
        let lease = lease?;
        if let Err(error) = launch_checkpoint(&bound, &abort, &stop) {
            abort.cancel()?;
            return Err(error);
        }
        if let Err(error) = readiness.wait_started(CONTAINED_LAUNCH_ACK_WAIT) {
            let checkpoint = launch_checkpoint(&bound, &abort, &stop);
            abort.cancel()?;
            checkpoint?;
            return Err(worker_start_error(error, &bound));
        }
        if let Err(error) = launch_checkpoint(&bound, &abort, &stop) {
            abort.cancel()?;
            return Err(error);
        }
        Ok(lease)
    }

    fn worker_repository_lease(
        &self,
        admission: Arc<RepositoryAdmission>,
        owner: &str,
        task_id: &WorkerTaskId,
    ) -> Result<Arc<RepositoryLeaseHold>> {
        self.worker_repository_leases.with_claim(admission.common(), || {
            let existing = {
                let mut state = lock(&self.worker_repository_leases.state)?;
                state.held.retain(|_, lease| lease.strong_count() > 0);
                state.held.get(admission.common()).and_then(Weak::upgrade)
            };
            if let Some(existing) = existing {
                let current =
                    inspect_repository_lease(Arc::clone(&self.scope), Arc::clone(&admission))?;
                if current.as_ref().is_some_and(|view| {
                    view.lease_id == existing.view().lease_id
                        && view.state == RepositoryLeaseState::Active
                }) {
                    return Ok(existing);
                }
                return Err(Error::RepositoryLeaseStateUnavailable);
            }
            let permit = Arc::new(hold_repository_lease(
                Arc::clone(&self.scope),
                Arc::clone(&admission),
                owner,
                task_id.as_str(),
            )?);
            lock(&self.worker_repository_leases.state)?
                .held
                .insert(admission.common().to_path_buf(), Arc::downgrade(&permit));
            Ok(permit)
        })
    }
}
