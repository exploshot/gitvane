import Foundation

protocol CompanionConnection: AnyObject, Sendable {
    func pair(secret: String, phoneName: String) async throws
    func pairingAnswer() async throws -> PairedComputer

    func start()
    func nextState() async -> ConnectionState?
    func nextAddress() async -> CompanionDeviceInfo?
    func networkChanged()
    func suspend()
    func resume()
    func close()

    func repositories() async throws -> [CompanionRepository]
    func status(repository: String) async throws -> CompanionStatus
    func worktrees(repository: String) async throws -> CompanionWorktreeList
    func runs(repository: String) async throws -> CompanionRunList
    func approvals() async throws -> CompanionApprovalList
    func pendingToolCalls() async throws -> [CompanionToolCall]
    func reviews(repository: String) async throws -> CompanionReviewList
    func reviewSummary(repository: String, number: UInt64) async throws -> CompanionReviewSummary
    func reviewFile(repository: String, number: UInt64, head: String, file: String, from: UInt64)
        async throws -> CompanionFileDiff
    func history(repository: String, reference: String?, after: CompanionHistoryCursor?) async throws
        -> CompanionHistory
    func changes(repository: String, commit: String, stash: Bool) async throws -> CompanionChanges
    func changeFile(repository: String, commit: String, stash: Bool, file: String, from: UInt64)
        async throws -> CompanionFileDiff
    func fileHistory(repository: String, revision: String?, file: String) async throws
        -> CompanionHistory
    func refs(repository: String) async throws -> CompanionRefs
    func stashes(repository: String) async throws -> CompanionStashes
    func rewritePreview(repository: String, rewrite: CompanionRewrite) async throws
        -> CompanionRewritePreview
    func workspace(repository: String) async throws -> CompanionWorkspace
    func agentOptions(repository: String, executionsOnly: Bool) async throws -> CompanionAgentOptions
    func pullRequest(repository: String, number: UInt64) async throws -> CompanionPullRequest
    func pullRequestBranches(repository: String) async throws -> CompanionPullBranches
    func jobLog(repository: String, check: String) async throws -> CompanionJobLog
    func reviewerCandidates(repository: String, query: String) async throws -> [ReviewerCandidate]
    func inbox(from: UInt32, refresh: Bool) async throws -> CompanionInbox
    func dashboard(refresh: Bool) async throws -> CompanionDashboard
    func issues(query: CompanionIssueQuery) async throws -> CompanionIssueList
    func issue(repository: String, tracker: String?, key: String) async throws -> CompanionIssue
    func actions() async throws -> [CompanionActionRecord]
    func act(sequence: UInt64, action: CompanionAction) async throws

    func watchRun(runId: String) async throws -> UInt64
    func nextRunEvent(watch: UInt64) async throws -> RunEvent?
    func endWatch(watch: UInt64)
}

typealias OpenConnection = @MainActor (Data, ComputerAddress) throws -> any CompanionConnection

extension CompanionClient: CompanionConnection {}
