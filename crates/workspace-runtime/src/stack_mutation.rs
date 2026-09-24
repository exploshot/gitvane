use crate::jobs::{GitScheduler, JobContext, MutationInterruption};
use crate::mutations::MutationAdmission;
use crate::repository_scope::{RepositoryAdmission, RepositoryScope};
use serde::Serialize;
use shared_errors::Error;
use shared_types::JobId;
use std::path::PathBuf;
use std::sync::Arc;

// see NGG-374, NGG-475: store-journalled stack mutations run under the same
// scheduler admission and lease gate for the GUI and gv.
pub async fn execute_guarded_stack_mutation<T, F>(
    scheduler: &GitScheduler,
    scope: Arc<RepositoryScope>,
    admission: Arc<RepositoryAdmission>,
    gate: Arc<dyn MutationAdmission>,
    interruption: MutationInterruption,
    job: Option<JobId>,
    operation: F,
) -> Result<T, Error>
where
    T: Serialize + Send + 'static,
    F: FnOnce(PathBuf, JobContext) -> Result<T, Error> + Send + 'static,
{
    let common = admission.common().to_path_buf();
    scheduler
        .run_mutation(interruption, Some(common), job, move |context| {
            scope.validate_repository_admission(&admission)?;
            context.checkpoint()?;
            let guard = gate.acquire(Arc::clone(&admission))?;
            guard.checkpoint()?;
            let outcome = operation(admission.canonical().to_path_buf(), context);
            drop(guard);
            outcome
        })
        .await
}
