import Foundation

struct ComputerAddress: Hashable, Codable, Sendable {
    var node: String
    var relay: String?
    var addresses: [String]
}

struct PairedComputer: Hashable, Codable, Sendable {
    var host: String
    var capabilities: [CompanionCapability]
}

struct CompanionDeviceInfo: Hashable, Codable, Sendable {
    var host: String
    var capabilities: [CompanionCapability]
    var relay: String?
    var addresses: [String]
}

enum ConnectionState: Hashable, Codable, Sendable {
    case connecting
    case connected
    case silent
    case unreachable
    case busy
    case hostFailed
    case notPaired
}

enum CompanionError: Error, Hashable, Sendable {
    case Refused(code: String)
    case NotPaired
    case NotConnected
    case Unanswered
    case RequestTooLarge
    case MalformedReply
    case InvalidKey
    case InvalidAddress
    case WrongComputer
}

enum RunEvent: Hashable, Codable, Sendable {
    case run(CompanionRun)
    case step(CompanionRunStep)
    case liveOutput(text: String)
    case output(text: String)
}

enum CompanionCapability: Hashable, Codable, Sendable, CaseIterable {
    case decideApprovals
    case cancelRuns
    case steerRuns
    case submitReviews
    case readToolOutput
    case decideToolCalls
}

enum CompanionAction: Hashable, Codable, Sendable {
    case decide(execution: String, revision: UInt64, approve: Bool)
    case cancelRun(runId: String, revision: UInt64)
    case triggerAgentStep(runId: String, revision: UInt64, text: String)
    case submitReviewDecision(CompanionReviewDecision)
    case decideToolCall(callId: String, argumentSha256: String, approve: Bool)
}

struct CompanionReviewDecision: Hashable, Codable, Sendable {
    var repository: String
    var number: UInt64
    var head: String
    var approve: Bool
    var body: String
}

struct CompanionActionRecord: Hashable, Codable, Sendable {
    var sequence: UInt64
    var capability: CompanionCapability
    var approve: Bool?
    var target: String
    var atMs: Int64
    var outcome: CompanionOutcome
}

enum CompanionOutcome: Hashable, Codable, Sendable {
    case started
    case done
    case failed(code: String)
}

struct CompanionRepository: Hashable, Codable, Sendable {
    var id: String
    var name: String
}

struct CompanionStatus: Hashable, Codable, Sendable {
    var branch: String?
    var head: String?
    var ahead: UInt32?
    var behind: UInt32?
    var changed: UInt64
    var conflicted: UInt64
    var staged: UInt64
    var unstaged: UInt64
    var files: [CompanionFile]
}

struct CompanionFile: Hashable, Codable, Sendable {
    var path: String
    var conflicted: Bool
    var staged: Bool
    var unstaged: Bool
}

struct CompanionWorktree: Hashable, Codable, Sendable {
    var name: String
    var branch: String?
    var locked: Bool
    var current: Bool
}

struct CompanionRun: Hashable, Codable, Sendable {
    var id: String
    var title: String?
    var kind: RunKind
    var state: RunState
    var revision: UInt64
    var createdAtMs: Int64
    var updatedAtMs: Int64
}

enum RunKind: Hashable, Codable, Sendable {
    case localTask
    case author
    case reviewer
    case conflict
    case userLayerBuild
}

enum RunState: Hashable, Codable, Sendable, CaseIterable {
    case queued
    case waitingForAccount
    case preparing
    case running
    case idle
    case pausing
    case paused
    case cancelling
    case completed
    case failed
    case cancelled
    case recoveryBlocked
}

struct CompanionRunStep: Hashable, Codable, Sendable {
    var sequence: UInt64
    var kind: RunStepKind
    var state: RunStepState
    var startedAtMs: Int64
    var finishedAtMs: Int64?
}

enum RunStepKind: Hashable, Codable, Sendable {
    case admission
    case worktreeCreate
    case runnerStart
    case execution
    case egressDenied
    case guestExit
    case outputArtifact
    case pause
    case stop
    case reconcile
    case worktreeCleanup
}

enum RunStepState: Hashable, Codable, Sendable {
    case started
    case succeeded
    case failed
}

struct CompanionApproval: Hashable, Codable, Sendable {
    var execution: String
    var revision: UInt64
    var state: ApprovalState
    var repository: String
    var flow: String
    var title: String
    var targetBranch: String
    var updatedAtMs: Int64
}

enum ApprovalState: Hashable, Codable, Sendable {
    case waitingReview
    case waitingDelivery
    case waitingGateRetry
}

struct CompanionToolCall: Hashable, Codable, Sendable {
    var callId: String
    var repository: String
    var runId: String
    var runTitle: String?
    var fence: UInt64
    var sequence: UInt64
    var tool: String
    var argumentSha256: String
    var arguments: String
    var hiddenCharacters: UInt64
    var askedAtMs: Int64
    var deadlineMs: Int64
}

struct CompanionReview: Hashable, Codable, Sendable {
    var number: UInt64
    var title: String
    var author: String?
    var state: ReviewState
    var decision: ReviewDecision?
    var updatedAtSeconds: Int64?
}

enum ReviewState: Hashable, Codable, Sendable {
    case open
    case merged
    case closed
    case locked
}

enum ReviewDecision: Hashable, Codable, Sendable {
    case approved
    case changesRequested
    case reviewRequired
}

struct CompanionReviewSummary: Hashable, Codable, Sendable {
    var review: CompanionReview
    var head: String
    var fileCount: UInt64
    var files: [CompanionReviewFile]
    var commentCount: UInt64
    var comments: [CompanionReviewComment]
}

struct CompanionReviewFile: Hashable, Codable, Sendable {
    var path: String
    var kind: FileChange
    var additions: UInt64?
    var deletions: UInt64?
}

enum FileChange: Hashable, Codable, Sendable {
    case added
    case modified
    case deleted
    case renamed
    case copied
    case typeChanged
}

struct CompanionReviewComment: Hashable, Codable, Sendable {
    var author: String
    var body: String
    var path: String?
    var line: UInt64?
    var thread: String?
    var resolved: Bool?
    var createdAt: String
}
