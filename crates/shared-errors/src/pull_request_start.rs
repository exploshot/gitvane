#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PullRequestStartRejection {
    #[error("connect a GitHub, GitLab or Codeberg account")]
    DisconnectedAccount,
    #[error("the selected remote is not linked to this repository")]
    RemoteNotLinked,
    #[error("several remotes point at this repository and none is origin; name the remote")]
    RemoteAmbiguous,
    #[error("this provider host is not supported for starting a pull request")]
    UnsupportedHost,
    #[error("the provider repository has no default branch")]
    MissingDefaultBranch,
    #[error("the source branch is the provider repository default branch")]
    DefaultBranch,
    #[error("the selected remote branch changed")]
    StaleRemoteBranch,
}
