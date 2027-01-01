use std::path::Path;

use shared_errors::Error;

const REMOVE_OPERATION: &str = "remove";

pub(crate) const MODULES_DIRECTORY: &str = "modules";
pub(crate) const NESTED_REPOSITORY_BLOCKER: &str = "the worktree contains a nested repository";

pub(crate) fn admin_modules_present(admin: &Path) -> Result<bool, Error> {
    match std::fs::symlink_metadata(admin.join(MODULES_DIRECTORY)) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => {
            Err(Error::Worktree { operation: REMOVE_OPERATION, detail: error.to_string() })
        }
    }
}

pub(crate) fn refuse_staged_admin_modules(admin: &Path, staged_admin: &Path) -> Result<(), Error> {
    let refusal = match admin_modules_present(staged_admin) {
        Ok(false) => return Ok(()),
        Ok(true) => Error::Worktree {
            operation: REMOVE_OPERATION,
            detail: NESTED_REPOSITORY_BLOCKER.to_owned(),
        },
        Err(error) => error,
    };
    restore_staged_admin(admin, staged_admin, refusal)
}

pub(crate) fn restore_staged_admin(
    admin: &Path,
    staged_admin: &Path,
    refusal: Error,
) -> Result<(), Error> {
    if let Err(error) = std::fs::rename(staged_admin, admin) {
        return Err(Error::WorktreeRollbackFailed {
            original: Box::new(refusal),
            rollback_detail: error.to_string(),
        });
    }
    Err(refusal)
}
