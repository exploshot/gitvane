use agents::{LeaseService, SystemLeaseClock};
use shared_errors::Error;
use shared_types::JobId;
use std::path::PathBuf;
use std::sync::Arc;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::mutations::MutationAdmission;
use workspace_runtime::repository_scope::RepositoryScope;
use workspace_runtime::transport::{
    TransportAuthority, TransportOperation, TransportResult, execute_admitted_guarded_transport,
};

const LEASE_CAPACITY: usize = 2;

fn gate(scope: Arc<RepositoryScope>) -> Result<Arc<dyn MutationAdmission>, Error> {
    let leases = Arc::new(
        LeaseService::new(LEASE_CAPACITY, Arc::new(SystemLeaseClock))
            .map_err(|reason| Error::Validation { reason: reason.to_string() })?,
    );
    Ok(Arc::new(LeaseMutationAdmission::new(scope, leases)))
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
    let authority = TransportAuthority::new(
        scope,
        admission,
        credentials,
        crate::memory_key_vault::memory_vault(),
        workspace_runtime::app_data::app_data_dir().unwrap(),
    );
    execute_admitted_guarded_transport(
        authority,
        scheduler,
        operation,
        job,
        gate,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        |_| Ok(()),
    )
    .await
}
