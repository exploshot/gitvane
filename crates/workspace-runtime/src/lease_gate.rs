use crate::mutations::{MutationAdmission, MutationGuard};
use crate::repository_scope::{RepositoryAdmission, RepositoryScope};
use agents::{
    LeaseError, LeaseService, RepositoryMutationPermit, WorktreeAuthority, WorktreeHandle,
};
use shared_errors::Error;
use std::path::Path;
use std::sync::Arc;

pub struct LeaseMutationAdmission {
    scope: Arc<RepositoryScope>,
    leases: Arc<LeaseService>,
}
impl LeaseMutationAdmission {
    pub fn new(scope: Arc<RepositoryScope>, leases: Arc<LeaseService>) -> Self {
        Self { scope, leases }
    }
    pub fn register(&self, admission: Arc<RepositoryAdmission>) -> Result<WorktreeHandle, Error> {
        self.scope.validate_repository_admission(&admission)?;
        self.leases
            .register_worktree(Arc::new(PinnedAuthority {
                scope: Arc::clone(&self.scope),
                admission,
            }))
            .map_err(map_lease_error)
    }
}
struct PinnedAuthority {
    scope: Arc<RepositoryScope>,
    admission: Arc<RepositoryAdmission>,
}
impl WorktreeAuthority for PinnedAuthority {
    fn canonical_path(&self) -> &Path {
        self.admission.canonical()
    }
    fn common_repository_path(&self) -> &Path {
        self.admission.common()
    }
    fn validate(&self) -> Result<(), LeaseError> {
        self.scope
            .validate_repository_admission(&self.admission)
            .map_err(|_| LeaseError::AuthorityRefused)
    }
}
struct Guard(RepositoryMutationPermit);
impl MutationGuard for Guard {
    fn checkpoint(&self) -> Result<(), Error> {
        self.0.checkpoint().map_err(map_lease_error)
    }
}
impl MutationAdmission for LeaseMutationAdmission {
    fn acquire(
        &self,
        admission: Arc<RepositoryAdmission>,
    ) -> Result<Box<dyn MutationGuard>, Error> {
        let worktree = self.register(admission)?;
        let permit = self.leases.reserve_repository(&worktree).map_err(map_lease_error)?;
        Ok(Box::new(Guard(permit)))
    }
}
fn map_lease_error(error: LeaseError) -> Error {
    match error {
        LeaseError::OccupiedByAgent { worktree, owner, task_id } => {
            Error::WorktreeOccupiedByAgent {
                worktree_path: worktree.display().to_string(),
                owner,
                task_id,
            }
        }
        LeaseError::AuthorityRefused => Error::RepositoryNotInSession { path: None },
        other => Error::Validation { reason: other.to_string() },
    }
}
