use agents::{LeaseService, SystemLeaseClock};
use shared_errors::Error;
use shared_types::JobId;
use std::path::PathBuf;
use std::sync::Arc;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::mutations::{
    execute_admitted_guarded_mutation, MutationAdmission, MutationOperation, MutationResult,
};
use workspace_runtime::repository_scope::RepositoryScope;
use workspace_runtime::transport::{
    execute_admitted_guarded_transport, TransportAuthority, TransportOperation, TransportResult,
};

const LEASE_CAPACITY: usize = 2;

fn gate(scope: Arc<RepositoryScope>) -> Result<Arc<dyn MutationAdmission>, Error> {
    let leases =
        Arc::new(LeaseService::new(LEASE_CAPACITY, Arc::new(SystemLeaseClock::default()))?);
    Ok(Arc::new(LeaseMutationAdmission::new(scope, leases)))
}

pub async fn execute_mutation(
    scope: Arc<RepositoryScope>,
    scheduler: &GitScheduler,
    path: PathBuf,
    operation: MutationOperation,
    job: Option<JobId>,
) -> Result<MutationResult, Error> {
    let admission = Arc::new(scope.admit(&path)?);
    let gate = gate(scope.clone())?;
    execute_admitted_guarded_mutation(scope, scheduler, admission, operation, job, gate, || Ok(()))
        .await
}

pub async fn execute_transport(
    scope: Arc<RepositoryScope>,
    scheduler: &GitScheduler,
    path: PathBuf,
    operation: TransportOperation,
    credentials: Arc<dyn git_engine::CredentialSource>,
    job: Option<JobId>,
) -> Result<TransportResult, Error> {
    let admission = Arc::new(scope.admit(&path)?);
    let gate = gate(scope.clone())?;
    let authority = TransportAuthority::new(scope, admission, credentials);
    execute_admitted_guarded_transport(authority, scheduler, operation, job, gate, |_| Ok(())).await
}
