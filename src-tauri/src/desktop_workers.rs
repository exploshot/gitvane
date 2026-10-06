use agents::{DEFAULT_MODEL_ACCOUNT_CONCURRENCY_CAP, LeaseService, SystemLeaseClock};
use shared_errors::Error;
use shared_types::account_registry::MAX_ACCOUNTS;
use std::sync::{Arc, OnceLock};
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::repository_scope::RepositoryScope;

const MAX_AGENT_WORKERS: usize = MAX_ACCOUNTS * DEFAULT_MODEL_ACCOUNT_CONCURRENCY_CAP;
const NOT_INITIALIZED: &str = "desktop worker authority is not initialized";
const ALREADY_INITIALIZED: &str = "desktop worker authority is already initialized";
static OWNER: OnceLock<Arc<DesktopWorkers>> = OnceLock::new();

pub struct DesktopWorkers {
    leases: Arc<LeaseService>,
    gate: Arc<LeaseMutationAdmission>,
}
impl DesktopWorkers {
    pub fn leases(&self) -> Arc<LeaseService> {
        Arc::clone(&self.leases)
    }
    pub fn gate(&self) -> Arc<LeaseMutationAdmission> {
        Arc::clone(&self.gate)
    }
}
pub fn initialize() -> Result<Arc<DesktopWorkers>, Error> {
    initialize_slot(&OWNER, crate::ipc::dispatch::repository_scope_handle())
}
pub(crate) fn current() -> Result<Arc<DesktopWorkers>, Error> {
    current_slot(&OWNER)
}
fn current_slot(slot: &OnceLock<Arc<DesktopWorkers>>) -> Result<Arc<DesktopWorkers>, Error> {
    slot.get().cloned().ok_or_else(|| invalid(NOT_INITIALIZED))
}
fn initialize_slot(
    slot: &OnceLock<Arc<DesktopWorkers>>,
    scope: Arc<RepositoryScope>,
) -> Result<Arc<DesktopWorkers>, Error> {
    if slot.get().is_some() {
        return Err(invalid(ALREADY_INITIALIZED));
    }
    let leases = Arc::new(
        LeaseService::new(MAX_AGENT_WORKERS, Arc::new(SystemLeaseClock::default()))
            .map_err(|error| Error::Validation { reason: error.to_string() })?,
    );
    let owner = Arc::new(DesktopWorkers {
        gate: Arc::new(LeaseMutationAdmission::new(scope, leases.clone())),
        leases,
    });
    slot.set(owner.clone()).map_err(|_| invalid(ALREADY_INITIALIZED))?;
    Ok(owner)
}
fn invalid(reason: &'static str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

#[cfg(test)]
#[path = "../tests/unit/desktop_workers.rs"]
mod tests;
