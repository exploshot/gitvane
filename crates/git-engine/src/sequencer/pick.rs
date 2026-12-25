use git2::{Oid, Repository};
use shared_errors::Error;

use crate::GitEnvironmentPolicy;
use crate::sequencer::{StepOptions, StepResult};

const OPERATION: &str = "run_step";
const NOT_AVAILABLE: &str = "the sequencer step engine is not built yet (NGG-4248 package B)";

pub(crate) fn run_step(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    oid: Oid,
    options: StepOptions<'_>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<StepResult, Error> {
    let _ = (repo, policy, oid, options, checkpoint);
    Err(Error::Git { operation: OPERATION, detail: NOT_AVAILABLE.to_owned() })
}
