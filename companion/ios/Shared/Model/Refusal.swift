import Foundation

enum Refusal {
    static let actionLimit = "companion_action_limit"
    static let actionReplayed = "companion_action_replayed"
    static let outcomeUnknown = "companion_outcome_unknown"
    static let repositoryOutcomeUnknown = "companion_repository_outcome_unknown"
    static let capabilityMissing = "companion_capability_missing"
    static let malformedRequest = "companion_malformed_request"
    static let stateChanged = "companion_state_changed"
    static let readTimedOut = "companion_read_timed_out"
    static let repositoryBusy = "companion_repository_busy"
    static let switchBlocked = "companion_switch_blocked"
    static let pushRefused = "companion_push_refused"
    static let switchBlockedCanCarry = "companion_switch_blocked_can_carry"

    static let texts: [String: LocalizedStringResource] = [
        "companion_not_paired": .refusedNotPaired,
        "companion_pairing_refused": .refusedPairing,
        "companion_device_limit": .refusedDeviceLimit,
        capabilityMissing: .refusedCapabilityMissing,
        malformedRequest: .refusedMalformedRequest,
        "companion_repository_unknown": .refusedRepositoryUnknown,
        "companion_review_unknown": .refusedReviewUnknown,
        "companion_issue_unknown": .refusedIssueUnknown,
        "companion_issue_tracker_unavailable": .refusedIssueTrackerUnavailable,
        "companion_issue_action_unavailable": .refusedIssueActionUnavailable,
        "companion_issue_comment_too_long": .refusedIssueCommentTooLong,
        "companion_issue_tracker_busy": .refusedIssueTrackerBusy,
        "companion_quick_action": .refusedQuickAction,
        "companion_provider_busy": .refusedProviderBusy,
        "companion_file_history_unavailable": .refusedFileHistory,
        "companion_issue_change_refused": .refusedIssueChangeRefused,
        "companion_approval_settled": .refusedApprovalSettled,
        stateChanged: .refusedStateChanged,
        readTimedOut: .readingSlow,
        "companion_files_loading": .filesLoading,
        "companion_checks_not_green": .refusedChecksNotGreen,
        "companion_auto_merge_on": .refusedAutoMergeOn,
        actionReplayed: .refusedActionReplayed,
        actionLimit: .refusedActionLimit,
        "companion_run_not_listening": .refusedRunNotListening,
        "companion_review_action_unavailable": .refusedReviewActionUnavailable,
        "companion_review_started": .refusedReviewStarted,
        "companion_review_unconfirmed": .refusedReviewUnconfirmed,
        "companion_comment_not_yours": .refusedCommentNotYours,
        "companion_commits_missing": .refusedCommitsMissing,
        "companion_draft_locked": .refusedDraftLocked,
        "companion_draft_outdated": .refusedDraftOutdated,
        "companion_draft_unshown": .refusedDraftUnshown,
        outcomeUnknown: .refusedOutcomeUnknown,
        repositoryOutcomeUnknown: .refusedRepositoryOutcomeUnknown,
        "companion_remote_unreachable": .refusedRemoteUnreachable,
        "companion_command_timed_out": .refusedCommandTimedOut,
        "companion_ended_midway": .refusedEndedMidway,
        "companion_remote_needs_computer": .refusedRemoteNeedsComputer,
        "companion_no_push_target": .refusedNoPushTarget,
        "companion_history_cut": .refusedHistoryCut,
        "companion_stash_refused": .refusedStashRefused,
        "companion_stash_saved_files_kept": .refusedStashSavedFilesKept,
        "companion_no_address": .refusedNoAddress,
        "companion_code_unavailable": .refusedCodeUnavailable,
        "companion_not_connected": .failureNotConnected,
        "companion_action_unconfirmed": .failureUnanswered,
        "companion_link_invalid": .pairingNotACode,
        "companion_link_unsupported": .pairingOtherVersion,
        "companion_busy": .linkBusy,
        "companion_host_unavailable": .refusedHostUnavailable,
        "companion_host_refused": .refusedHostRefused,
        "companion_host_starting": .refusedHostStarting,
        "companion_host_busy": .refusedHostBusy,
        "agent_tooling_call_not_waiting": .refusedCallNotWaiting,
        repositoryBusy: .refusedRepositoryBusy,
        "companion_operation_in_progress": .refusedOperationInProgress,
        "companion_detached_head": .refusedDetachedHead,
        "companion_no_upstream": .refusedNoUpstream,
        "companion_no_remote": .refusedNoRemote,
        "companion_nothing_staged": .refusedNothingStaged,
        "companion_nothing_to_stash": .refusedNothingToStash,
        "companion_message_invalid": .refusedMessageInvalid,
        "companion_conflicted_file": .refusedConflictedFile,
        "companion_identity_missing": .refusedIdentityMissing,
        "companion_hook_refused": .refusedHookRefused,
        "companion_signing_failed": .refusedSigningFailed,
        "companion_sign_in_needed": .refusedSignInNeeded,
        pushRefused: .refusedPushRejected,
        "companion_pull_diverged": .refusedPullDiverged,
        "companion_local_changes_in_the_way": .refusedLocalChanges,
        "companion_pull_conflicts": .refusedPullConflicts,
        "companion_stash_conflicts": .refusedStashConflicts,
        switchBlocked: .refusedSwitchBlocked,
        switchBlockedCanCarry: .refusedSwitchBlockedCanCarry,
        "companion_branch_elsewhere": .refusedBranchElsewhere,
        "companion_branch_protected": .refusedBranchProtected,
        "companion_submodule_changed": .refusedSubmoduleChanged,
        "companion_worktree_protected": .refusedWorktreeProtected,
        "companion_discard_not_saved": .refusedDiscardNotSaved,
        "companion_rebase_conflicts": .refusedRebaseConflicts,
        "companion_nothing_to_do": .refusedNothingToDo,
        "companion_worktree_holds_files": .refusedWorktreeHoldsFiles,
        "companion_rebase_over_merge": .refusedRebaseOverMerge,
        "companion_agent_choice_needed": .refusedAgentChoiceNeeded,
        "companion_agent_setup_needed": .refusedAgentSetupNeeded,
        "companion_agent_start_limit": .refusedAgentStartLimit,
        "companion_agent_confirmation_needed": .refusedAgentConfirmationNeeded,
    ]

    static func text(for code: String) -> String {
        guard let known = texts[code] else {
            return String(localized: .failureOther(HostText.line(code, limit: 64)))
        }
        return String(localized: known)
    }

    static func readingText(of error: any Error) -> String {
        switch error {
        case CompanionError.Refused(code: actionLimit): String(localized: .readingLimit)
        case CompanionError.Refused(code: stateChanged): String(localized: .readingOutdated)
        default: text(of: error)
        }
    }

    static func text(of error: any Error) -> String {
        switch error {
        case CompanionError.Refused(let code): text(for: code)
        case CompanionError.NotPaired: String(localized: .linkRevoked)
        case CompanionError.NotConnected: String(localized: .failureNotConnected)
        case CompanionError.Unanswered: String(localized: .failureUnanswered)
        case CompanionError.RequestTooLarge: String(localized: .failureTooLarge)
        case CompanionError.MalformedReply: String(localized: .failureMalformedReply)
        case CompanionError.InvalidKey, is SecretStoreFailure, is DecodingError:
            String(localized: .failureKeychain)
        case CompanionError.InvalidAddress: String(localized: .pairingDamaged)
        case CompanionError.OtherVersion: String(localized: .pairingOtherVersion)
        case CompanionError.WrongComputer: String(localized: .failureWrongComputer)
        case PairingRejection.notAPairingCode: String(localized: .pairingNotACode)
        case PairingRejection.otherVersion: String(localized: .pairingOtherVersion)
        case PairingRejection.damaged: String(localized: .pairingDamaged)
        case PairingRejection.relayNotSecure: String(localized: .relayNotSecure)
        default: String(localized: .failureUnknown)
        }
    }
}
