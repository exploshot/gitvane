import SwiftUI

extension RunState {
    var label: LocalizedStringResource {
        switch self {
        case .queued: .runQueued
        case .waitingForAccount: .runWaitingForAccount
        case .preparing: .runPreparing
        case .running: .runRunning
        case .idle: .runIdle
        case .pausing: .runPausing
        case .paused: .runPaused
        case .cancelling: .runCancelling
        case .completed: .runCompleted
        case .failed: .runFailed
        case .cancelled: .runCancelled
        case .recoveryBlocked: .runRecoveryBlocked
        }
    }

    var tone: Color {
        switch self {
        case .queued, .cancelled: Palette.muted
        case .preparing: Palette.info
        case .running: Palette.accent
        case .completed: Palette.success
        case .waitingForAccount, .idle, .pausing, .paused, .cancelling: Palette.warning
        case .failed, .recoveryBlocked: Palette.danger
        }
    }
}

extension RunKind {
    var label: LocalizedStringResource {
        switch self {
        case .localTask: .kindLocalTask
        case .author: .kindAuthor
        case .reviewer: .kindReviewer
        case .conflict: .kindConflict
        case .userLayerBuild: .kindLayerBuild
        }
    }
}

extension CompanionRun {
    var name: String {
        guard let title else { return String(localized: kind.label) }
        return HostText.line(title)
    }
}

extension RunStepKind {
    var label: LocalizedStringResource {
        switch self {
        case .admission: .stepAdmission
        case .worktreeCreate: .stepWorktreeCreate
        case .runnerStart: .stepRunnerStart
        case .execution: .stepExecution
        case .egressDenied: .stepEgressDenied
        case .guestExit: .stepGuestExit
        case .outputArtifact: .stepOutputArtifact
        case .pause: .stepPause
        case .stop: .stepStop
        case .reconcile: .stepReconcile
        case .worktreeCleanup: .stepWorktreeCleanup
        }
    }
}

extension RunStepState {
    var label: LocalizedStringResource {
        switch self {
        case .started: .stepStarted
        case .succeeded: .stepSucceeded
        case .failed: .stepFailed
        }
    }

    var symbol: String {
        switch self {
        case .started: "circle.dotted"
        case .succeeded: "checkmark.circle.fill"
        case .failed: "xmark.circle.fill"
        }
    }

    var tone: Color {
        switch self {
        case .started: Palette.accent
        case .succeeded: Palette.success
        case .failed: Palette.danger
        }
    }
}

extension ApprovalState {
    var label: LocalizedStringResource {
        switch self {
        case .waitingReview: .approvalWaitingReview
        case .waitingDelivery: .approvalWaitingDelivery
        case .waitingGateRetry: .approvalWaitingGateRetry
        }
    }

    var approveMeaning: LocalizedStringResource {
        switch self {
        case .waitingReview: .approvalReviewApprove
        case .waitingDelivery: .approvalDeliveryApprove
        case .waitingGateRetry: .approvalGateApprove
        }
    }

    var rejectMeaning: LocalizedStringResource {
        switch self {
        case .waitingReview: .approvalReviewReject
        case .waitingDelivery, .waitingGateRetry: .approvalDeliveryReject
        }
    }
}

extension ReviewState {
    var label: LocalizedStringResource {
        switch self {
        case .open: .reviewOpen
        case .merged: .reviewMerged
        case .closed: .reviewClosed
        case .locked: .reviewLocked
        }
    }

    var tone: Color {
        switch self {
        case .open: Palette.success
        case .merged: Palette.accent
        case .closed: Palette.danger
        case .locked: Palette.muted
        }
    }
}

extension ReviewDecision {
    var label: LocalizedStringResource {
        switch self {
        case .approved: .reviewApproved
        case .changesRequested: .reviewChangesRequested
        case .reviewRequired: .reviewRequired
        }
    }

    var tone: Color {
        switch self {
        case .approved: Palette.success
        case .changesRequested: Palette.danger
        case .reviewRequired: Palette.warning
        }
    }
}

extension CheckState {
    var label: LocalizedStringResource {
        switch self {
        case .passed: .checkPassed
        case .failed: .checkFailed
        case .cancelled: .checkCancelled
        case .neutral: .checkSkipped
        case .running: .checkRunning
        case .pending: .checkPending
        case .unknown: .checkUnknown
        }
    }

    var tone: Color {
        switch self {
        case .passed: Palette.success
        case .failed: Palette.danger
        case .cancelled, .neutral: Palette.muted
        case .running: Palette.accent
        case .pending, .unknown: Palette.warning
        }
    }
}

extension MergeMethod {
    var label: LocalizedStringResource {
        switch self {
        case .merge: .mergeCommit
        case .squash: .mergeSquash
        case .rebase: .mergeRebase
        }
    }

    func meaning(of commit: String, from source: String, into target: String)
        -> LocalizedStringResource
    {
        switch self {
        case .merge: .mergeCommitMeaning(commit, source, target)
        case .squash: .mergeSquashMeaning(commit, source, target)
        case .rebase: .mergeRebaseMeaning(commit, source, target)
        }
    }
}

extension MergeBlocker {
    var label: LocalizedStringResource {
        switch self {
        case .notOpen: .mergeBlockedNotOpen
        case .draft: .mergeBlockedDraft
        case .headChanged: .mergeBlockedHeadChanged
        case .filesNotLoaded: .mergeBlockedFiles
        case .checksNotGreen: .refusedChecksNotGreen
        case .provider: .mergeBlockedProvider
        }
    }
}

extension FileChange {
    var label: LocalizedStringResource {
        switch self {
        case .added: .fileAdded
        case .modified: .fileModified
        case .deleted: .fileDeleted
        case .renamed: .fileRenamed
        case .copied: .fileCopied
        case .typeChanged: .fileTypeChanged
        }
    }
}

extension CompanionToolCall {
    var name: String {
        let words = HostText.line(tool).replacing("_", with: " ")
        return words.prefix(1).uppercased() + words.dropFirst()
    }

    var run: String {
        guard let runTitle else { return String(localized: .runUntitled) }
        return HostText.line(runTitle)
    }
}

extension CompanionCapability {
    var label: LocalizedStringResource {
        switch self {
        case .decideApprovals: .rightDecideApprovals
        case .cancelRuns: .rightCancelRuns
        case .steerRuns: .rightSteerRuns
        case .submitReviews: .rightSubmitReviews
        case .writeReviews: .rightWriteReviews
        case .readToolOutput: .rightReadToolOutput
        case .decideToolCalls: .rightDecideToolCalls
        case .managePullRequests: .rightManagePullRequests
        case .mergePullRequests: .rightMergePullRequests
        case .writeIssues: .rightWriteIssues
        case .changeRepository: .rightChangeRepository
        case .syncRepository: .rightSyncRepository
        case .rewriteRepository: .rightRewriteRepository
        case .overwriteRemote: .rightOverwriteRemote
        case .startAgents: .rightStartAgents
        }
    }
}

extension CompanionActionRecord {
    var label: LocalizedStringResource {
        switch (capability, approve) {
        case (.decideApprovals, false): .didReject
        case (.decideApprovals, _): .didApprove
        case (.cancelRuns, _): .didCancel
        case (.steerRuns, _): .didInstruct
        case (.submitReviews, false): .didRequestChanges
        case (.submitReviews, _): .didApproveReview
        case (.writeReviews, _): .didWriteReview
        case (.readToolOutput, _): .rightReadToolOutput
        case (.decideToolCalls, false): .didDeny
        case (.decideToolCalls, _): .didAllowOnce
        case (.managePullRequests, _): .didChangePullRequest
        case (.mergePullRequests, _): .didMerge
        case (.writeIssues, _): .didChangeIssue
        case (.changeRepository, _): .didChangeRepository
        case (.syncRepository, _): .didSyncRepository
        case (.rewriteRepository, _): .didRewriteRepository
        case (.overwriteRemote, _): .didOverwriteRemote
        case (.startAgents, _): .didControlAgents
        }
    }
}

extension CompanionOutcome {
    var label: LocalizedStringResource {
        switch self {
        case .started: .outcomeStarted
        case .done, .noted, .runStarted, .flowStarted: .outcomeDone
        case .failed: .outcomeFailed
        }
    }

    var tone: Color {
        switch self {
        case .started: Palette.warning
        case .done, .noted, .runStarted, .flowStarted: Palette.success
        case .failed: Palette.danger
        }
    }

    var isCarriedOut: Bool {
        switch self {
        case .done, .noted, .runStarted, .flowStarted: true
        case .started, .failed: false
        }
    }
}

extension CompanionWorkNote {
    var text: LocalizedStringResource {
        switch self {
        case .pushedWithoutUpstream: .notePushedWithoutUpstream
        case .switchedStashKept: .noteSwitchedStashKept
        case .switchedStashEntryKept: .noteSwitchedStashEntryKept
        case .hookReported: .noteHookReported
        }
    }
}

extension Reachability {
    var label: LocalizedStringResource {
        switch self {
        case .phoneOffline: .linkPhoneOfflineTitle
        case .connecting: .linkConnecting
        case .connected: .linkConnected
        case .silent: .linkSilentTitle
        case .unreachable: .linkUnreachableTitle
        case .busy: .linkBusyTitle
        case .hostFailed: .linkHostFailedTitle
        case .revoked: .linkRevokedTitle
        }
    }

    var explanation: LocalizedStringResource? {
        switch self {
        case .phoneOffline: .linkPhoneOffline
        case .connecting, .connected: nil
        case .silent: .linkSilent
        case .unreachable: .linkUnreachable
        case .busy: .linkBusy
        case .hostFailed: .linkHostFailed
        case .revoked: .linkRevoked
        }
    }

    var symbol: String {
        switch self {
        case .phoneOffline: "wifi.slash"
        case .connecting: "arrow.triangle.2.circlepath"
        case .connected: "checkmark.circle.fill"
        case .silent: "moon.zzz.fill"
        case .unreachable: "desktopcomputer.trianglebadge.exclamationmark"
        case .busy: "hourglass"
        case .hostFailed: "exclamationmark.triangle.fill"
        case .revoked: "lock.slash.fill"
        }
    }

    var tone: Color {
        switch self {
        case .connected: Palette.success
        case .connecting: Palette.info
        case .revoked: Palette.danger
        default: Palette.warning
        }
    }
}
