use crate::jobs::{GitScheduler, JobContext, MutationInterruption};
use crate::mutations::MutationAdmission;
use crate::repository_scope::{RepositoryAdmission, RepositoryScope};
use serde::Serialize;
use shared_errors::Error;
use shared_types::JobId;
use std::path::PathBuf;
use std::sync::Arc;

const PUBLICATION_REENTERED: &str = "stack mutation publication entered twice";
const PUBLICATION_WITHOUT_RESULT: &str = "stack mutation publication returned no result";

// store-journalled stack mutations run under the same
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
    T: Serialize + Clone + Send + 'static,
    F: FnOnce(PathBuf, JobContext) -> Result<T, Error> + Send + 'static,
{
    let common = admission.common().to_path_buf();
    let job = match job {
        Some(job) => job,
        None => crate::jobs::named_job_for_scope("stack-mutation", &common)?,
    };
    scheduler
        .run_mutation(interruption, Some(common), Some(job), move |context| {
            scope.validate_repository_admission(&admission)?;
            context.checkpoint()?;
            engine_git::require_without_jujutsu(admission.canonical(), admission.common())?;
            let guard = gate.acquire(Arc::clone(&admission))?;
            guard.checkpoint()?;
            let canonical = admission.canonical().to_path_buf();
            let mut pending = Some((operation, context));
            let mut outcome = None;
            guard.execute_with_publication(&mut |publication| {
                publication()?;
                let (operation, context) = pending.take().ok_or_else(|| Error::Validation {
                    reason: PUBLICATION_REENTERED.to_owned(),
                })?;
                outcome = Some(admission.with_binding(|| operation(canonical.clone(), context))?);
                Ok(())
            })?;
            outcome
                .ok_or_else(|| Error::Validation { reason: PUBLICATION_WITHOUT_RESULT.to_owned() })
        })
        .await
}
