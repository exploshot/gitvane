pub(crate) const LOCAL_BRANCH_REF_PREFIX: &str = "refs/heads/";
pub(crate) const REMOTE_BRANCH_REF_PREFIX: &str = "refs/remotes/";
pub(crate) const PRIVATE_REF_PREFIX: &str = "refs/gitvane/";
const REVIEW_BRANCH_REF_PREFIX: &str = "refs/gitvane/review-branches/";

pub fn review_branch_ref(remote_name: &str, branch: &str) -> String {
    format!("{REVIEW_BRANCH_REF_PREFIX}{remote_name}/{branch}")
}

pub(crate) fn review_branches_glob() -> String {
    format!("{REVIEW_BRANCH_REF_PREFIX}*")
}

pub(crate) fn remote_of_review_branch(ref_name: &str) -> Option<&str> {
    ref_name
        .strip_prefix(REVIEW_BRANCH_REF_PREFIX)
        .and_then(|name| name.rsplit_once('/'))
        .map(|(remote, _)| remote)
}
