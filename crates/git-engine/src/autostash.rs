use git2::{Oid, Repository};
use shared_errors::Error;

use crate::GitEnvironmentPolicy;

const CREATE_OPERATION: &str = "create_autostash";
const APPLY_OPERATION: &str = "apply_autostash";
const NOT_AVAILABLE: &str = "the autostash engine is not built yet (NGG-4248 package C)";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AutostashFile {
    Merge,
    Rebase,
}

pub(crate) enum AutostashEnd {
    None,
    Applied,
    KeptInStash(Oid),
}

pub(crate) fn create_autostash(
    repo: &mut Repository,
    policy: GitEnvironmentPolicy,
    to: AutostashFile,
) -> Result<Option<Oid>, Error> {
    let _ = (repo, policy, to);
    Err(Error::Git { operation: CREATE_OPERATION, detail: NOT_AVAILABLE.to_owned() })
}

pub(crate) fn apply_autostash(
    repo: &mut Repository,
    policy: GitEnvironmentPolicy,
    from: AutostashFile,
) -> Result<AutostashEnd, Error> {
    let _ = (repo, policy, from);
    Err(Error::Git { operation: APPLY_OPERATION, detail: NOT_AVAILABLE.to_owned() })
}
