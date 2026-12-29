#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, thiserror::Error,
)]
pub enum CompanionRejection {
    #[error("this device is not paired with GitVane")]
    NotPaired,
    #[error("no connection to the computer is open now")]
    NotConnected,
    #[error("the pairing code is wrong, expired or already used")]
    PairingRefused,
    #[error("too many companion devices are paired; revoke one first")]
    DeviceLimit,
    #[error("this device is not allowed to do that; allow it in GitVane first")]
    CapabilityMissing,
    #[error("the companion request is malformed")]
    MalformedRequest,
    #[error("the repository is not open in GitVane")]
    RepositoryUnknown,
    #[error("the review is not stored on this computer; open it in GitVane first")]
    ReviewUnknown,
    #[error("this issue is not linked to the repository in GitVane")]
    IssueUnknown,
    #[error("the issue tracker did not answer; check it on the computer")]
    IssueTrackerUnavailable,
    #[error("the issue tracker does not offer this here")]
    IssueActionUnavailable,
    #[error("the comment is too long for the issue tracker")]
    IssueCommentTooLong,
    #[error("the issue tracker takes no more requests for the moment")]
    IssueTrackerBusy,
    #[error("the issue tracker refused the change; check it on the computer")]
    IssueChangeRefused,
    #[error("the computer is still loading the files of this commit")]
    FilesNotLoaded,
    #[error("the approval is no longer waiting for a decision")]
    ApprovalSettled,
    #[error("this changed since the companion showed it; look again and decide anew")]
    StateChanged,
    #[error("this action was already sent once")]
    ActionReplayed,
    #[error("too many actions from this companion; wait a minute")]
    ActionLimit,
    #[error("no agent of this run takes messages now")]
    RunNotListening,
    #[error("the provider does not offer this on the review")]
    ReviewActionUnavailable,
    #[error("the provider holds an unsent review; submit or discard the open review first")]
    ReviewStarted,
    #[error("the provider did not confirm it; check the review on the computer")]
    ReviewUnconfirmed,
    #[error("only your own comments can be edited or deleted")]
    CommentNotYours,
    #[error("the computer could not get this commit; open the review on it once")]
    CommitsMissing,
    #[error("an earlier submission locks the pending comments; resolve it on the computer")]
    DraftLocked,
    #[error("the pending comments belong to an older commit")]
    DraftOutdated,
    #[error("a pending comment cannot be shown whole on the companion; submit on the computer")]
    DraftUnshown,
    #[error("a merge is scheduled for this pull request, change it on the computer")]
    AutoMergeOn,
    #[error("the checks of this commit are not all green")]
    ChecksNotGreen,
    #[error("an agent or another operation is working in this repository")]
    RepositoryBusy,
    #[error("a merge, rebase or similar is in progress; finish it on the computer")]
    OperationInProgress,
    #[error("no branch is checked out; switch to a branch first")]
    DetachedHead,
    #[error("this branch has no upstream yet")]
    NoUpstream,
    #[error("the computer cannot tell which remote to use")]
    NoRemote,
    #[error("nothing is staged")]
    NothingStaged,
    #[error("there is nothing to stash")]
    NothingToStash,
    #[error("the message is empty or too long")]
    MessageInvalid,
    #[error("a conflicted file is resolved on the computer")]
    ConflictedFile,
    #[error("no author name and email are configured on the computer")]
    IdentityMissing,
    #[error("a hook refused it; see the computer")]
    HookRefused,
    #[error("signing failed on the computer")]
    SigningFailed,
    #[error("sign in to the provider on the computer")]
    SignInNeeded,
    #[error("the push was rejected; do it on the computer")]
    PushRefused,
    #[error("older commits are not on the computer; fetch the full history there")]
    HistoryCut,
    #[error("the default or a protected branch is not overwritten from the companion")]
    BranchProtected,
    #[error("the branch has diverged; pull on the computer")]
    PullDiverged,
    #[error("local changes are in the way")]
    LocalChangesInTheWay,
    #[error("the pull has conflicts and was undone; do it on the computer")]
    PullConflicts,
    #[error("the stash does not apply cleanly; do it on the computer")]
    StashConflicts,
    #[error("local changes block the switch; stash them or cancel")]
    SwitchBlocked,
    #[error("local changes block the switch; take them along, stash them or cancel")]
    SwitchBlockedCanCarry,
    #[error("the branch is checked out in another worktree")]
    BranchElsewhere,
    #[error("a submodule has changes; handle it on the computer")]
    SubmoduleChanged,
    #[error("the computer does not know whether this was carried out")]
    OutcomeUnknown,
    #[error("the computer does not know whether the repository was changed")]
    RepositoryOutcomeUnknown,
    #[error("the computer cannot reach the remote")]
    RemoteUnreachable,
    #[error("a hook or a signature took too long and was ended")]
    CommandTimedOut,
    #[error("ended midway; files may be partly updated; look at the computer")]
    EndedMidway,
    #[error("the computer does not fetch this remote for a companion; do it on the computer")]
    RemoteNeedsComputer,
    #[error("git does not say where this branch would be pushed to")]
    NoPushTarget,
    #[error("git cannot stash these files")]
    StashRefused,
    #[error("the stash was saved, but files changed meanwhile and stayed; look at the computer")]
    StashSavedFilesKept,
    #[error("this computer has no network address a companion can reach")]
    NoAddress,
    #[error("the pairing code could not be drawn")]
    CodeUnavailable,
    #[error("this is not a GitVane pairing code")]
    LinkInvalid,
    #[error("this pairing code needs a newer version of the app")]
    LinkUnsupported,
    #[error("too many companions are connected to this computer; try again later")]
    Busy,
    #[error("the computer took too long to read the repository; try again")]
    ReadTimedOut,
    #[error("the computer has an internal error; try again later")]
    HostUnavailable,
    #[error("the connection was lost before the computer confirmed the action; look again first")]
    ActionUnconfirmed,
    #[error("the computer refused the request for a reason this app does not know")]
    HostRefused,
    #[error("GitVane on the computer is still starting; try again in a moment")]
    HostStarting,
    #[error("GitVane on the computer is busy; try again")]
    HostBusy,
    #[error("this worktree is kept; remove it on the computer")]
    WorktreeProtected,
    #[error("a copy of the changes cannot be saved; discard on the computer")]
    DiscardNotSaved,
    #[error("conflicts; nothing was changed, do it on the computer")]
    RebaseConflicts,
    #[error("there is nothing to do here")]
    NothingToDo,
    #[error("this worktree has files that are only here; delete it on the computer")]
    WorktreeHoldsFiles,
    #[error("the range contains merges; rebase on the computer")]
    RebaseOverMerge,
    #[error("choose on the computer first whether agents may start in this repository")]
    AgentChoiceNeeded,
    #[error("agents are not set up on the computer; set them up there")]
    AgentSetupNeeded,
    #[error("too many agent starts from this companion; wait ten minutes")]
    AgentStartLimit,
    #[error("this commit comes from outside the repository; start it on the computer")]
    AgentConfirmationNeeded,
    #[error("GitLab would run a line starting with a slash as a command; change the text")]
    QuickAction,
    #[error("the provider takes no more requests for the moment; nothing was sent")]
    ProviderBusy,
    #[error("the history of this file can only be read on the computer")]
    FileHistoryUnavailable,
}
