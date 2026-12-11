use git2::{Oid, Repository};
use shared_errors::Error;

pub(crate) const STALE_BRANCH: &str = "the branch moved since its tip was observed";
const TIP_UNREADABLE: &str = "the branch tip cannot be confirmed";

pub(crate) fn confirm_up_to_date(
    repo: &Repository,
    branch_ref: &str,
    branch_name: &str,
    observed: Oid,
) -> Result<(), Error> {
    let current =
        repo.find_reference(branch_ref).map_err(|error| Error::BranchFastForwardRefused {
            branch_name: branch_name.to_owned(),
            detail: format!("{TIP_UNREADABLE}: {error}"),
        })?;
    if current.target() != Some(observed) {
        return Err(Error::BranchFastForwardRefused {
            branch_name: branch_name.to_owned(),
            detail: STALE_BRANCH.to_owned(),
        });
    }
    Ok(())
}
