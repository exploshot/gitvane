use crate::lease_gate::{map_lease_error, repository_lease_request};
use crate::repository_leases::{
    RepositoryLeaseHandoff, RepositoryLeaseRepair, RepositoryLocalLeaseBackend,
    RepositoryLocalLeasePermit,
};
use crate::repository_scope::{RepositoryAdmission, RepositoryScope};
use agents::{
    PublicationPermit, RepositoryLeaseBackend, RepositoryLeaseControlRecord, RepositoryLeaseGrant,
    RepositoryLeasePermit, RepositoryLeaseStatus,
};
use serde::Serialize;
use shared_errors::Error;
use shared_types::agent_runtime::AgentRunId;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RepositoryLeaseState {
    Active,
    Broken,
    Released,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryLeaseView {
    pub lease_id: String,
    pub owner: String,
    pub task_id: String,
    pub worktree_path: PathBuf,
    pub fence: u64,
    pub state: RepositoryLeaseState,
}

pub struct RepositoryLeaseHold {
    admission: Arc<RepositoryAdmission>,
    permit: RepositoryLocalLeasePermit,
    view: RepositoryLeaseView,
}

impl RepositoryLeaseHold {
    pub fn view(&self) -> &RepositoryLeaseView {
        &self.view
    }

    pub fn checkpoint(&self) -> Result<(), Error> {
        let publication = self
            .permit
            .enter_publication()
            .map_err(|error| map_lease_error(&self.admission, error))?;
        publication.checkpoint().map_err(|error| map_lease_error(&self.admission, error))
    }

    pub fn handoff(&self) -> Result<RepositoryLeaseHandoff, Error> {
        self.permit.handoff().map_err(|error| map_lease_error(&self.admission, error))
    }

    pub fn in_process_handoff(&self) -> Result<RepositoryLeaseHandoff, Error> {
        self.permit.in_process_handoff().map_err(|error| map_lease_error(&self.admission, error))
    }

    pub fn release(self) -> Result<(), Error> {
        let Self { admission, permit, .. } = self;
        permit.release().map_err(|error| map_lease_error(&admission, error))
    }
}

pub fn inspect_repository_lease(
    scope: Arc<RepositoryScope>,
    admission: Arc<RepositoryAdmission>,
) -> Result<Option<RepositoryLeaseView>, Error> {
    let backend = RepositoryLocalLeaseBackend::new(scope, Arc::clone(&admission))?;
    let record = backend.current_record().map_err(|error| map_lease_error(&admission, error))?;
    Ok(record.as_ref().map(view))
}

pub fn repair_repository_lease(
    scope: Arc<RepositoryScope>,
    admission: Arc<RepositoryAdmission>,
    dry_run: bool,
) -> Result<RepositoryLeaseRepair, Error> {
    let backend = RepositoryLocalLeaseBackend::new(scope, Arc::clone(&admission))?;
    backend.repair(dry_run).map_err(|error| map_lease_error(&admission, error))
}

pub fn inspect_live_repository_lease(
    scope: Arc<RepositoryScope>,
    admission: Arc<RepositoryAdmission>,
) -> Result<Option<RepositoryLeaseView>, Error> {
    let backend = RepositoryLocalLeaseBackend::new(scope, Arc::clone(&admission))?;
    let record = backend.live_record().map_err(|error| map_lease_error(&admission, error))?;
    Ok(record.as_ref().map(view))
}

pub fn inspect_live_worktree_leases(
    scope: Arc<RepositoryScope>,
    admission: Arc<RepositoryAdmission>,
) -> Result<Vec<RepositoryLeaseView>, Error> {
    let repository = admission.canonical().to_str().ok_or_else(|| {
        Error::RepositoryPathUnavailable { path: admission.canonical().to_path_buf() }
    })?;
    let mut views = Vec::new();
    for worktree in git_engine::list_worktrees(repository)?.iter().filter(|w| !w.prunable) {
        let canonical = std::fs::canonicalize(&worktree.path)
            .map_err(|_| Error::RepositoryLeaseStateUnavailable)?;
        let backend = RepositoryLocalLeaseBackend::for_local_worktree(
            Arc::clone(&scope),
            Arc::clone(&admission),
            &canonical,
        )?;
        let record = backend.live_record().map_err(|error| map_lease_error(&admission, error))?;
        views.extend(record.as_ref().map(view));
    }
    Ok(views)
}

pub fn inspect_live_run_repository_lease(
    scope: Arc<RepositoryScope>,
    admission: Arc<RepositoryAdmission>,
    run_id: AgentRunId,
) -> Result<Option<RepositoryLeaseView>, Error> {
    let worktree_path =
        admission.common().join(git_engine::AGENT_WORKTREE_DIRECTORY).join(run_id.to_hex());
    let backend = RepositoryLocalLeaseBackend::for_run_worktree(
        scope,
        Arc::clone(&admission),
        &worktree_path,
    )?;
    let record = backend.live_record().map_err(|error| map_lease_error(&admission, error))?;
    Ok(record.as_ref().map(view))
}

pub fn hold_repository_lease(
    scope: Arc<RepositoryScope>,
    admission: Arc<RepositoryAdmission>,
    owner: &str,
    task: &str,
) -> Result<RepositoryLeaseHold, Error> {
    let backend = RepositoryLocalLeaseBackend::new(scope, Arc::clone(&admission))?;
    let request = repository_lease_request(&admission, owner, task)?;
    let permit =
        backend.try_acquire(request).map_err(|error| map_lease_error(&admission, error))?;
    let view = view(permit.grant().record());
    Ok(RepositoryLeaseHold { admission, permit, view })
}

pub fn break_repository_lease(
    scope: Arc<RepositoryScope>,
    admission: Arc<RepositoryAdmission>,
    lease_id: &str,
) -> Result<RepositoryLeaseView, Error> {
    let backend = RepositoryLocalLeaseBackend::new(scope, Arc::clone(&admission))?;
    break_lease_after(&backend, &admission, lease_id, || ()).map(|(view, ())| view)
}

pub fn break_run_repository_lease(
    scope: Arc<RepositoryScope>,
    admission: Arc<RepositoryAdmission>,
    run_id: AgentRunId,
    lease_id: &str,
) -> Result<RepositoryLeaseView, Error> {
    let worktree_path =
        admission.common().join(git_engine::AGENT_WORKTREE_DIRECTORY).join(run_id.to_hex());
    let backend = RepositoryLocalLeaseBackend::for_run_worktree(
        scope,
        Arc::clone(&admission),
        &worktree_path,
    )?;
    break_lease_after(&backend, &admission, lease_id, || ()).map(|(view, ())| view)
}

#[cfg(feature = "lease-test-support")]
pub fn break_repository_lease_after<T>(
    backend: &RepositoryLocalLeaseBackend,
    admission: &Arc<RepositoryAdmission>,
    lease_id: &str,
    after_break: impl FnOnce() -> T,
) -> Result<(RepositoryLeaseView, T), Error> {
    break_lease_after(backend, admission, lease_id, after_break)
}

fn break_lease_after<T>(
    backend: &RepositoryLocalLeaseBackend,
    admission: &Arc<RepositoryAdmission>,
    lease_id: &str,
    after_break: impl FnOnce() -> T,
) -> Result<(RepositoryLeaseView, T), Error> {
    let record = backend
        .current_record()
        .map_err(|error| map_lease_error(admission, error))?
        .filter(|record| record.holder().lease_id().to_hex() == lease_id)
        .ok_or_else(|| Error::AgentLeaseNotFound { lease_id: lease_id.to_owned() })?;
    let grant = RepositoryLeaseGrant::new(admission.common().to_path_buf(), record)
        .map_err(|error| map_lease_error(admission, error))?;
    backend.break_lease(&grant).map_err(|error| map_lease_error(admission, error))?;
    let after = after_break();
    let mut broken = view(grant.record());
    broken.state = RepositoryLeaseState::Broken;
    Ok((broken, after))
}

pub fn retire_broken_repository_lease(
    scope: Arc<RepositoryScope>,
    admission: Arc<RepositoryAdmission>,
    lease_id: &str,
) -> Result<(), Error> {
    let backend = RepositoryLocalLeaseBackend::new(scope, Arc::clone(&admission))?;
    backend.retire_broken(lease_id).map_err(|error| map_lease_error(&admission, error))
}

fn view(record: &RepositoryLeaseControlRecord) -> RepositoryLeaseView {
    RepositoryLeaseView {
        lease_id: record.holder().lease_id().to_hex(),
        owner: record.holder().owner().to_owned(),
        task_id: record.holder().task_id().to_owned(),
        worktree_path: record.worktree_path().to_path_buf(),
        fence: record.fence().get(),
        state: state(record.status()),
    }
}

fn state(status: RepositoryLeaseStatus) -> RepositoryLeaseState {
    match status {
        RepositoryLeaseStatus::Active => RepositoryLeaseState::Active,
        RepositoryLeaseStatus::Broken => RepositoryLeaseState::Broken,
        RepositoryLeaseStatus::Released => RepositoryLeaseState::Released,
    }
}
