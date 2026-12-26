#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, serde::Serialize, serde::Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ReleaseRejection {
    #[error("the release list changed since it was approved")]
    PlanChanged {},
    #[error("the next step was not in the approved list")]
    ApprovalNeeded {},
    #[error("{ref_name} moved since the list was approved")]
    Moved { ref_name: String },
    #[error("the push address, hook or LFS server of {remote} changed since the list was approved")]
    AddressChanged { remote: String },
    #[error("{branch} is checked out at {path}")]
    TargetCheckedOut { branch: String, path: String },
    #[error("{branch} exists neither here nor on the remote")]
    BranchMissing { branch: String },
    #[error("{branch} has own commits here ({local}) and on the remote ({remote})")]
    Diverged { branch: String, local: String, remote: String },
    #[error("{to} cannot be fast-forwarded to {from}")]
    NotFastForward { from: String, to: String },
    #[error("merging into {branch} gives another result than approved")]
    MergeChanged { branch: String },
    #[error("{branch} has open merge conflicts in {worktree_path}")]
    ConflictOpen { branch: String, worktree_path: String },
    #[error("tag {tag} already exists at {object}")]
    TagExists { tag: String, object: String },
    #[error("the fetch settings of {remote} change local branches or tags")]
    UnsafeFetch { remote: String },
    #[error("the server refused {ref_name}: {detail}")]
    PushRefused { ref_name: String, detail: String },
    #[error("the pre-push hook refused {ref_name}: {detail}")]
    HookRefused { ref_name: String, detail: String },
    #[error("the command of step {node_id} is not approved in its current wording")]
    CommandNotApproved { node_id: String, digest: String },
    #[error("the command did not succeed")]
    CommandFailed {},
    #[error(
        "{branch} on the server holds the release in another commit, {found}; your local {branch} \
         stays on {released}, move it to the server commit before the next release"
    )]
    TargetReplaced { branch: String, released: String, found: String },
    #[error(
        "{branch} on the server moved to {found}, which does not contain the released commit \
         {released}; merge the release there first"
    )]
    TargetNotMerged { branch: String, released: String, found: String },
    #[error("{total} commits would leave this computer with {ref_name}; fetch or push first")]
    TooManyCommits { ref_name: String, total: u32 },
}
