pub const REMOTE: &str = "* remote";
pub const FETCH: &str = "  Fetch URL";
pub const PUSH: &str = "  Push  URL";
pub const HEAD: &str = "  HEAD branch";
pub const UNKNOWN_HEAD: &str = "  HEAD branch: (unknown)\n";
pub const AMBIGUOUS_HEAD: &str =
    "  HEAD branch (remote HEAD is ambiguous, may be one of the following):\n";
pub const TRACKED: &str = "tracked";
pub const NEW: &str = "new (next fetch will store in remotes/";
pub const STALE: &str = "stale (use 'git remote prune' to remove)";
pub const REMOTE_BRANCH: &str = "  Remote branch:\n";
pub const REMOTE_BRANCHES: &str = "  Remote branches:\n";
pub const PULL_BRANCH: &str = "  Local branch configured for 'git pull':\n";
pub const PULL_BRANCHES: &str = "  Local branches configured for 'git pull':\n";
pub const PUSH_REF: &str = "  Local ref configured for 'git push':\n";
pub const PUSH_REFS: &str = "  Local refs configured for 'git push':\n";
pub const MERGE: &str = "merges with remote";
pub const CREATE: &str = "create";
pub const UP_TO_DATE: &str = "up to date";
pub const FAST_FORWARD: &str = "fast-forwardable";
pub const OUT_OF_DATE: &str = "local out of date";
pub const FORCE: &str = "forces";
pub const PUSHES: &str = "pushes";
pub fn duplicate(name: &str) -> String {
    format!("error: remote {name} already exists.\n")
}
pub fn missing(name: &str) -> String {
    format!(
        "fatal: '{name}' does not appear to be a git repository\nfatal: Could not read from remote repository.\n\nPlease make sure you have the correct access rights\nand the repository exists.\n"
    )
}
pub const TO: &str = "to";
pub const REBASE: &str = "rebases onto remote";
pub const REBASE_WITH_MERGES: &str = "rebases interactively (with merges) onto remote";
pub const REBASE_INTERACTIVELY: &str = "rebases interactively onto remote";
pub const MIRROR: &str = "  Local refs will be mirrored by 'git push'\n";
pub const CREDENTIALS_REQUIRED: &str = "remote show credential service is unavailable";
pub fn unhandled_rebase(branch: &str, value: &str) -> String {
    let mut warning = String::new();
    if matches!(value, super::REBASE_PRESERVE | super::REBASE_PRESERVE_SHORT) {
        warning.push_str(&format!("error: {value}: 'preserve' superseded by 'merges'\n"));
    }
    warning
        .push_str(&format!("warning: unhandled branch.{branch}.rebase={value}; assuming 'true'\n"));
    warning
}
