use serde::Serialize;
use specta::Type;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum IpcRefusal {
    Stash { reason: IpcStashRefusal },
    SubmoduleUrl { reason: IpcSubmoduleUrlRefusal },
    SubmoduleRemoval { reason: IpcSubmoduleRemovalRefusal },
    SubtreeMutation { reason: IpcSubtreeMutationRefusal },
    SubtreeTrailer { reason: IpcSubtreeTrailerRefusal },
    Worktree { reason: IpcWorktreeRefusal },
    SavedPrView { reason: IpcSavedPrViewRefusal },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum IpcSavedPrViewRefusal {
    NotOwnedByAccount,
    DuplicateInOrder,
    OrderIncomplete,
    OrderTooLarge,
    AccountLimitReached,
}

impl From<&shared_errors::SavedPrViewRejection> for IpcSavedPrViewRefusal {
    fn from(reason: &shared_errors::SavedPrViewRejection) -> Self {
        match reason {
            shared_errors::SavedPrViewRejection::NotOwnedByAccount { .. } => {
                Self::NotOwnedByAccount
            }
            shared_errors::SavedPrViewRejection::DuplicateInOrder { .. } => Self::DuplicateInOrder,
            shared_errors::SavedPrViewRejection::OrderIncomplete { .. } => Self::OrderIncomplete,
            shared_errors::SavedPrViewRejection::OrderTooLarge { .. } => Self::OrderTooLarge,
            shared_errors::SavedPrViewRejection::AccountLimitReached { .. } => {
                Self::AccountLimitReached
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum IpcStashRefusal {
    NoLocalChanges,
    IndexOutOfRange,
    ConflictsOnApply,
    MissingIdentity,
    EntryMoved,
}

impl From<&shared_errors::StashMutationRefusal> for IpcStashRefusal {
    fn from(reason: &shared_errors::StashMutationRefusal) -> Self {
        match reason {
            shared_errors::StashMutationRefusal::NoLocalChanges => Self::NoLocalChanges,
            shared_errors::StashMutationRefusal::IndexOutOfRange { .. } => Self::IndexOutOfRange,
            shared_errors::StashMutationRefusal::ConflictsOnApply { .. } => Self::ConflictsOnApply,
            shared_errors::StashMutationRefusal::MissingIdentity => Self::MissingIdentity,
            shared_errors::StashMutationRefusal::EntryMoved { .. } => Self::EntryMoved,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum IpcSubmoduleUrlRefusal {
    Missing,
    Rejected,
    UnsupportedForm,
}

impl From<&shared_errors::SubmoduleUrlRefusal> for IpcSubmoduleUrlRefusal {
    fn from(reason: &shared_errors::SubmoduleUrlRefusal) -> Self {
        match reason {
            shared_errors::SubmoduleUrlRefusal::Missing => Self::Missing,
            shared_errors::SubmoduleUrlRefusal::Rejected => Self::Rejected,
            shared_errors::SubmoduleUrlRefusal::UnsupportedForm => Self::UnsupportedForm,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum IpcSubmoduleRemovalRefusal {
    GitmodulesSectionMissing,
}

impl From<&shared_errors::SubmoduleRemovalRefusal> for IpcSubmoduleRemovalRefusal {
    fn from(reason: &shared_errors::SubmoduleRemovalRefusal) -> Self {
        match reason {
            shared_errors::SubmoduleRemovalRefusal::GitmodulesSectionMissing => {
                Self::GitmodulesSectionMissing
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum IpcSubtreeMutationRefusal {
    PrefixAbsolute,
    PrefixEscapesRoot,
    PrefixAlreadyExists,
    PrefixIsSubmodule,
    PrefixTrailingSlash,
    PrefixContainsBackslash,
    PrefixNegatesPathspec,
    PrefixComponentIsSymlink,
    WorkingTreeUnavailable,
    UrlRejected,
    UrlUnsupportedForm,
    RefInvalid,
    UnbornHead,
    OperationInProgress,
    DirtyWorktree,
    NoPriorSubtree,
    MissingIdentity,
    SplitCommitMissing,
    GitmodulesUnreadable,
}

impl From<&shared_errors::SubtreeMutationRefusal> for IpcSubtreeMutationRefusal {
    fn from(reason: &shared_errors::SubtreeMutationRefusal) -> Self {
        match reason {
            shared_errors::SubtreeMutationRefusal::PrefixAbsolute => Self::PrefixAbsolute,
            shared_errors::SubtreeMutationRefusal::PrefixEscapesRoot => Self::PrefixEscapesRoot,
            shared_errors::SubtreeMutationRefusal::PrefixAlreadyExists => Self::PrefixAlreadyExists,
            shared_errors::SubtreeMutationRefusal::PrefixIsSubmodule => Self::PrefixIsSubmodule,
            shared_errors::SubtreeMutationRefusal::PrefixTrailingSlash => Self::PrefixTrailingSlash,
            shared_errors::SubtreeMutationRefusal::PrefixContainsBackslash => {
                Self::PrefixContainsBackslash
            }
            shared_errors::SubtreeMutationRefusal::PrefixNegatesPathspec => {
                Self::PrefixNegatesPathspec
            }
            shared_errors::SubtreeMutationRefusal::PrefixComponentIsSymlink => {
                Self::PrefixComponentIsSymlink
            }
            shared_errors::SubtreeMutationRefusal::WorkingTreeUnavailable => {
                Self::WorkingTreeUnavailable
            }
            shared_errors::SubtreeMutationRefusal::UrlRejected => Self::UrlRejected,
            shared_errors::SubtreeMutationRefusal::UrlUnsupportedForm => Self::UrlUnsupportedForm,
            shared_errors::SubtreeMutationRefusal::RefInvalid => Self::RefInvalid,
            shared_errors::SubtreeMutationRefusal::UnbornHead => Self::UnbornHead,
            shared_errors::SubtreeMutationRefusal::OperationInProgress => Self::OperationInProgress,
            shared_errors::SubtreeMutationRefusal::DirtyWorktree => Self::DirtyWorktree,
            shared_errors::SubtreeMutationRefusal::NoPriorSubtree => Self::NoPriorSubtree,
            shared_errors::SubtreeMutationRefusal::MissingIdentity => Self::MissingIdentity,
            shared_errors::SubtreeMutationRefusal::SplitCommitMissing => Self::SplitCommitMissing,
            shared_errors::SubtreeMutationRefusal::GitmodulesUnreadable => {
                Self::GitmodulesUnreadable
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum IpcSubtreeTrailerRefusal {
    PrefixEmpty,
    PrefixAbsolute,
    PrefixEscapesRoot,
    SplitCommitInvalid,
    MainlineCommitInvalid,
    DirNotUtf8,
    RemoteInvalid,
}

impl From<&shared_errors::SubtreeTrailerRejection> for IpcSubtreeTrailerRefusal {
    fn from(reason: &shared_errors::SubtreeTrailerRejection) -> Self {
        match reason {
            shared_errors::SubtreeTrailerRejection::PrefixEmpty => Self::PrefixEmpty,
            shared_errors::SubtreeTrailerRejection::PrefixAbsolute => Self::PrefixAbsolute,
            shared_errors::SubtreeTrailerRejection::PrefixEscapesRoot => Self::PrefixEscapesRoot,
            shared_errors::SubtreeTrailerRejection::SplitCommitInvalid => Self::SplitCommitInvalid,
            shared_errors::SubtreeTrailerRejection::MainlineCommitInvalid => {
                Self::MainlineCommitInvalid
            }
            shared_errors::SubtreeTrailerRejection::DirNotUtf8 => Self::DirNotUtf8,
            shared_errors::SubtreeTrailerRejection::RemoteInvalid => Self::RemoteInvalid,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum IpcWorktreeRefusal {
    LockRefused,
    LockedByAgent,
    OccupiedByAgent,
}

pub(super) fn refusal(error: &shared_errors::Error) -> Option<IpcRefusal> {
    match error {
        shared_errors::Error::SavedPrView { reason } => {
            Some(IpcRefusal::SavedPrView { reason: reason.into() })
        }
        shared_errors::Error::StashMutationRefused { reason, .. } => {
            Some(IpcRefusal::Stash { reason: reason.into() })
        }
        shared_errors::Error::SubmoduleUrlUnusable { reason, .. } => {
            Some(IpcRefusal::SubmoduleUrl { reason: reason.into() })
        }
        shared_errors::Error::SubmoduleRemovalRefused { reason, .. } => {
            Some(IpcRefusal::SubmoduleRemoval { reason: reason.into() })
        }
        shared_errors::Error::SubtreeMutationRefused { reason, .. } => {
            Some(IpcRefusal::SubtreeMutation { reason: reason.into() })
        }
        shared_errors::Error::SubtreeTrailerMalformed { reason, .. } => {
            Some(IpcRefusal::SubtreeTrailer { reason: reason.into() })
        }
        shared_errors::Error::WorktreeLockRefused { .. } => {
            Some(IpcRefusal::Worktree { reason: IpcWorktreeRefusal::LockRefused })
        }
        shared_errors::Error::WorktreeLockedByAgent { .. } => {
            Some(IpcRefusal::Worktree { reason: IpcWorktreeRefusal::LockedByAgent })
        }
        shared_errors::Error::WorktreeOccupiedByAgent { .. } => {
            Some(IpcRefusal::Worktree { reason: IpcWorktreeRefusal::OccupiedByAgent })
        }
        _ => None,
    }
}
