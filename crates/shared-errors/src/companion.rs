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
    #[error("this changed since the phone showed it; look again and decide anew")]
    StateChanged,
    #[error("this action was already sent once")]
    ActionReplayed,
    #[error("too many actions from this phone; wait a minute")]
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
    #[error("a pending comment cannot be shown whole on the phone; submit on the computer")]
    DraftUnshown,
    #[error("a merge is scheduled for this pull request, change it on the computer")]
    AutoMergeOn,
    #[error("the checks of this commit are not all green")]
    ChecksNotGreen,
    #[error("the computer does not know whether this was carried out")]
    OutcomeUnknown,
    #[error("this computer has no network address a phone can reach")]
    NoAddress,
    #[error("the pairing code could not be drawn")]
    CodeUnavailable,
    #[error("this is not a GitVane pairing code")]
    LinkInvalid,
    #[error("this pairing code needs a newer version of the app")]
    LinkUnsupported,
    #[error("too many phones are connected to this computer; try again later")]
    Busy,
    #[error("the computer took too long to read the repository; try again")]
    ReadTimedOut,
    #[error("the computer has an internal error; try again later")]
    HostUnavailable,
    #[error("the connection was lost before the computer confirmed the action; look again first")]
    ActionUnconfirmed,
    #[error("the computer refused the request for a reason this app does not know")]
    HostRefused,
}
