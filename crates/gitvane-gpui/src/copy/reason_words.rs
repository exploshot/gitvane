use shared_errors::{
    AccountRegistryRejection, AgentRunError, BisectRejection, BranchHygieneRejection,
    ConflictAgentRefusal, DependencyInsightsRejection, DiscardRejection, ExplainRefusal,
    FlowRejection, LeaseError, LocalReviewRefusal, MergeRecoveryRejection, MultiplanRejection,
    ReviewAnchorRejection, ReviewCaptureRejection, SavedPrViewRejection, SettingsEditRejection,
    UndoRejection,
};

const OVERWRITES_CHANGES: &str = "This would overwrite local changes. Commit or stash them first.";
const AGENT_RUN_MOVED: &str = "The agent run changed meanwhile. Reload and try again.";
const PLAN_ENTRY_GONE: &str = "The plan no longer holds this entry. Reload it.";
const AGENT_FAILED: &str = "The agent run failed. The technical details say why.";
const UNREADABLE_DEPENDENCIES: &str =
    "Dependency data could not be read. The technical details say why.";
const CONFLICT_TOO_LARGE: &str =
    "The conflict is too large for the conflict agent. Resolve it by hand.";
const REPOSITORY_TAKEN: &str = "Another operation took over this repository. Try again.";

pub fn undo_words(reason: &UndoRejection) -> Option<&'static str> {
    Some(match reason {
        UndoRejection::RefMoved { .. } => {
            "A branch moved since this step was recorded, so it cannot be undone."
        }
        UndoRejection::LocalChanges { .. } => OVERWRITES_CHANGES,
        UndoRejection::NeedsConfirmation { .. } => {
            "These commits are also on a remote. Undo does not push; confirm to go on."
        }
        UndoRejection::DeletionNotRecordable { .. } => {
            "The branch was kept, because undo could not record the deletion."
        }
        UndoRejection::UnsupportedFormat { .. } => {
            "This undo step was written by another GitVane version."
        }
        _ => return None,
    })
}

pub fn discard_words(reason: &DiscardRejection) -> Option<&'static str> {
    Some(match reason {
        DiscardRejection::SaveRequired { .. } => {
            "Nothing was changed, because no backup of the changes can be saved."
        }
        DiscardRejection::ForeignClone { .. } => {
            "This backup was made in another clone and cannot be restored here."
        }
        DiscardRejection::EntryNotFound { .. }
        | DiscardRejection::InvalidEntryId { .. }
        | DiscardRejection::CorruptEntry { .. } => "This discard backup cannot be read.",
        _ => return None,
    })
}

pub fn bisect_words(reason: &BisectRejection) -> Option<&'static str> {
    Some(match reason {
        BisectRejection::LocalChanges { .. } => OVERWRITES_CHANGES,
        BisectRejection::Git { .. } => "Bisect did not work. The technical details say why.",
        BisectRejection::RunRequiresOwnWorktree => {
            "Automatic runs need a bisect that GitVane started in its own worktree."
        }
        BisectRejection::WithoutCheckout => {
            "This bisect was started without a checkout and is read-only."
        }
        _ => return None,
    })
}

pub fn merge_recovery_words(reason: &MergeRecoveryRejection) -> Option<&'static str> {
    Some(match reason {
        MergeRecoveryRejection::AlternateIndex { .. } => {
            "Git is set to use another index (GIT_INDEX_FILE). Unset it and check again."
        }
        MergeRecoveryRejection::UnrelatedStagedChanges { .. } => {
            "Unrelated changes are staged. Unstage them before you continue or abort."
        }
        MergeRecoveryRejection::ResolutionPathNotStaged { .. } => "Stage the resolved file first.",
        MergeRecoveryRejection::UnresolvedConflicts { .. } => "Some conflicts are still open.",
        _ => return None,
    })
}

pub fn settings_words(reason: &SettingsEditRejection) -> Option<&'static str> {
    Some(match reason {
        SettingsEditRejection::MissingSlot
        | SettingsEditRejection::StoredValueMismatch
        | SettingsEditRejection::StoredNumberInvalid
        | SettingsEditRejection::StoredValueMissing => {
            "The saved value of this setting cannot be read. Set it again."
        }
        SettingsEditRejection::UnknownKey
        | SettingsEditRejection::WrongScope
        | SettingsEditRejection::ValueKindMismatch => "This setting cannot be changed here.",
        _ => return None,
    })
}

pub fn flow_words(reason: &FlowRejection) -> Option<&'static str> {
    matches!(reason, FlowRejection::AgentRunFailed { .. }).then_some(AGENT_FAILED)
}

pub fn agent_run_words(reason: &AgentRunError) -> Option<&'static str> {
    Some(match reason {
        AgentRunError::InvalidRequest { .. } | AgentRunError::InvalidRequestField { .. } => {
            "The agent run request is not valid. Check the choices and try again."
        }
        AgentRunError::InvalidTransition { .. }
        | AgentRunError::RevisionConflict { .. }
        | AgentRunError::StepConflict { .. }
        | AgentRunError::LeaseFenced { .. } => AGENT_RUN_MOVED,
        AgentRunError::RunFailed { .. } => AGENT_FAILED,
        AgentRunError::Persistence => "GitVane could not save the agent run.",
        _ => return None,
    })
}

pub fn conflict_agent_words(reason: &ConflictAgentRefusal) -> Option<&'static str> {
    Some(match reason {
        ConflictAgentRefusal::BlobTooLarge { .. }
        | ConflictAgentRefusal::MetadataTooLarge { .. } => CONFLICT_TOO_LARGE,
        ConflictAgentRefusal::InvalidBundle
        | ConflictAgentRefusal::NodeMismatch
        | ConflictAgentRefusal::StagedBundleMismatch { .. } => {
            "The proposal no longer fits this conflict. Start the agent again."
        }
        _ => return None,
    })
}

pub fn multiplan_words(reason: &MultiplanRejection) -> Option<&'static str> {
    Some(match reason {
        MultiplanRejection::DuplicatePr => "This pull request is already in the plan.",
        MultiplanRejection::DuplicateGroup => "A group with this name already exists.",
        MultiplanRejection::UnknownGroup
        | MultiplanRejection::UnknownEndpoint
        | MultiplanRejection::UnknownWorkContext => PLAN_ENTRY_GONE,
        MultiplanRejection::SelfEdge => "A pull request cannot depend on itself.",
        MultiplanRejection::DuplicateDependencyId => "This dependency already exists.",
        MultiplanRejection::InvalidStackRelation | MultiplanRejection::MergeFirstWithinStack => {
            "This order does not fit the stack."
        }
        MultiplanRejection::InvalidEstimatedMinutes => "Enter the estimate as whole minutes.",
        MultiplanRejection::CriticalPathOverflow => "The estimates are too large to add up.",
        _ => return None,
    })
}

pub fn dependency_words(reason: &DependencyInsightsRejection) -> Option<&'static str> {
    matches!(
        reason,
        DependencyInsightsRejection::AdvisoryRecordInvalid { .. }
            | DependencyInsightsRejection::ManifestParseFailed { .. }
            | DependencyInsightsRejection::LockfileParseFailed { .. }
            | DependencyInsightsRejection::CorpusSyncFailed { .. }
            | DependencyInsightsRejection::ReleasePayloadInvalid { .. }
            | DependencyInsightsRejection::ReleaseRequestFailed { .. }
            | DependencyInsightsRejection::UsageQueryInvalid { .. }
            | DependencyInsightsRejection::BumpPlanInvalid { .. }
    )
    .then_some(UNREADABLE_DEPENDENCIES)
}

pub fn branch_hygiene_words(reason: &BranchHygieneRejection) -> Option<&'static str> {
    matches!(reason, BranchHygieneRejection::BranchDetectionRefused { .. })
        .then_some("A branch could not be compared. The technical details say why.")
}

pub fn lease_words(reason: &LeaseError) -> Option<&'static str> {
    Some(match reason {
        LeaseError::Fenced
        | LeaseError::RepositoryLeaseClosed { .. }
        | LeaseError::RepositoryLeasePending { .. }
        | LeaseError::RepositoryLeaseFenced { .. } => REPOSITORY_TAKEN,
        LeaseError::Storage { .. } => "GitVane could not save who works in this repository.",
        _ => return None,
    })
}

pub fn review_anchor_words(reason: &ReviewAnchorRejection) -> Option<&'static str> {
    Some(match reason {
        ReviewAnchorRejection::LineRangeTooLarge => "The selection is too long for one comment.",
        _ => "The comment could not be placed on these lines. Reload the review and try again.",
    })
}

pub fn review_capture_words(reason: &ReviewCaptureRejection) -> Option<&'static str> {
    match reason {
        ReviewCaptureRejection::HeadMoved
        | ReviewCaptureRejection::CandidateBaseUnavailable
        | ReviewCaptureRejection::GitlabDiffBaseUnavailable
        | ReviewCaptureRejection::LocalRepositoryRequired
        | ReviewCaptureRejection::LocalComparisonUnavailable
        | ReviewCaptureRejection::InventoryProviderTruncated => None,
        _ => Some("The pull request could not be read consistently. Reload it and try again."),
    }
}

pub fn local_review_words(reason: &LocalReviewRefusal) -> Option<&'static str> {
    Some(match reason {
        LocalReviewRefusal::Changed { .. } | LocalReviewRefusal::Removed { .. } => {
            "The local pull request changed meanwhile. Reload it."
        }
        _ => return None,
    })
}

pub fn saved_view_words(reason: &SavedPrViewRejection) -> Option<&'static str> {
    Some(match reason {
        SavedPrViewRejection::NotOwnedByAccount { .. } => {
            "This saved view belongs to another account."
        }
        SavedPrViewRejection::DuplicateInOrder { .. }
        | SavedPrViewRejection::OrderIncomplete { .. }
        | SavedPrViewRejection::OrderTooLarge { .. } => {
            "The saved views changed meanwhile. Reload them and try again."
        }
        _ => return None,
    })
}

pub fn account_words(reason: &AccountRegistryRejection) -> Option<&'static str> {
    match reason {
        AccountRegistryRejection::RevisionConflict => {
            Some("The accounts changed meanwhile. Try again.")
        }
        AccountRegistryRejection::AccountInUse { .. }
        | AccountRegistryRejection::InvalidRunLimit { .. }
        | AccountRegistryRejection::RemoteUrlUnsupportedScheme
        | AccountRegistryRejection::RemoteUrlMissingHost
        | AccountRegistryRejection::RemoteUrlMissingRepository => None,
        _ => Some("The account settings are not valid. The technical details say why."),
    }
}

pub fn explain_words(reason: &ExplainRefusal) -> Option<&'static str> {
    matches!(reason, ExplainRefusal::RemoteWorkspaceUnsupported)
        .then_some("Commit explanations work only with a repository on this computer.")
}
