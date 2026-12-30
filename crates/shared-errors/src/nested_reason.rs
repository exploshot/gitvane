use crate::Error;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
pub enum NestedReason {
    #[error("untracked nested repository")]
    UntrackedRepository,
    #[error("unignored nested repository")]
    UnignoredRepository,
    #[error("submodule path is not a directory")]
    NotDirectory,
    #[error("submodule checkout has no gitfile")]
    MissingGitlinkFile,
    #[error("submodule gitdir points elsewhere")]
    WorkdirMismatch,
    #[error("submodule HEAD differs from the recorded commit")]
    HeadNotRecorded,
    #[error("submodule has uncommitted changes")]
    Modified,
    #[error("submodule has a stash")]
    Stash,
    #[error("submodule has nested submodule data")]
    AdminModules,
    #[error("submodule contains a nested repository")]
    NestedRepository,
    #[error("submodule has unpushed commits")]
    UnpushedCommits,
    #[error(
        "submodule has tags holding commits that no remote branch reaches ({count}): {}",
        .names.join(", ")
    )]
    TagsOnly { count: usize, names: Vec<String> },
    #[error("submodules share one gitdir")]
    DuplicateGitdir,
    #[error("module data not belonging to a clean submodule")]
    UnaccountedModules,
    #[error("submodule could not be verified: {0}")]
    Unreadable(String),
}

impl From<Error> for NestedReason {
    fn from(error: Error) -> Self {
        Self::Unreadable(error.to_string())
    }
}
