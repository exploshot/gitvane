#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SubtreeTrailerRejection {
    #[error("git-subtree-dir trailer has an empty prefix")]
    PrefixEmpty,
    #[error("git-subtree-dir trailer is an absolute path")]
    PrefixAbsolute,
    #[error("git-subtree-dir trailer escapes the repository root")]
    PrefixEscapesRoot,
    #[error("git-subtree-split trailer is not a valid commit id")]
    SplitCommitInvalid,
    #[error("git-subtree-mainline trailer is not a valid commit id")]
    MainlineCommitInvalid,
    #[error("git-subtree-dir trailer is not valid UTF-8")]
    DirNotUtf8,
    #[error("git-subtree-remote trailer is not a usable remote")]
    RemoteInvalid,
}

// Refusals for the add/pull mutation chokepoint, distinct
// from the read-side trailer parsing rejections above.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SubtreeMutationRefusal {
    #[error("prefix must be relative to the repository root")]
    PrefixAbsolute,
    #[error("prefix must not contain a '..' component")]
    PrefixEscapesRoot,
    #[error("prefix already exists in HEAD")]
    PrefixAlreadyExists,
    #[error("prefix names a configured submodule path")]
    PrefixIsSubmodule,
    #[error("prefix must not end with a path separator")]
    PrefixTrailingSlash,
    #[error("prefix must not contain a backslash")]
    PrefixContainsBackslash,
    #[error("prefix must not begin with a pathspec negation")]
    PrefixNegatesPathspec,
    #[error("prefix resolves through a symlinked path component")]
    PrefixComponentIsSymlink,
    #[error("repository has no working tree")]
    WorkingTreeUnavailable,
    #[error("remote url was rejected")]
    UrlRejected,
    #[error(
        "the address holds a password, a token or a web user name; remove it from the address \
         and sign in through a credential helper, or use an SSH address with only the user name"
    )]
    UrlCredentials,
    #[error(
        "this address comes from the repository itself; check it and enter it yourself before \
         signing in there"
    )]
    UrlUnconfirmed,
    #[error("remote url uses an unsupported form")]
    UrlUnsupportedForm,
    #[error("git ref must not be empty or contain whitespace or control characters")]
    RefInvalid,
    #[error("repository has no HEAD commit")]
    UnbornHead,
    #[error("repository has an operation in progress")]
    OperationInProgress,
    #[error("working tree at the prefix is not clean")]
    DirtyWorktree,
    #[error("prefix has never been added as a subtree")]
    NoPriorSubtree,
    #[error("subtree history scan is incomplete")]
    HistoryIncomplete,
    #[error("commit identity is not configured")]
    MissingIdentity,
    // The prior split commit was resolvable in the trailer
    // but is now missing from the object database (e.g. gc'd after a squash).
    #[error("previous split commit for this prefix is missing from the repository")]
    SplitCommitMissing,
    // .gitmodules in HEAD is not a plain UTF-8 blob (symlink,
    // submodule commit entry, or invalid UTF-8), so it cannot be scanned.
    #[error(".gitmodules could not be read as a regular UTF-8 blob")]
    GitmodulesUnreadable,
}
