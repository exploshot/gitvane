pub(crate) const LOCAL_BRANCH_REF_PREFIX: &str = "refs/heads/";
pub(crate) const REMOTE_BRANCH_REF_PREFIX: &str = "refs/remotes/";
pub(crate) const REF_PREFIX: &str = "refs/";

pub(crate) fn short_branch_name(value: &str) -> Option<&str> {
    value
        .strip_prefix(LOCAL_BRANCH_REF_PREFIX)
        .or_else(|| (!value.starts_with(REF_PREFIX)).then_some(value))
}
