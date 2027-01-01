import Foundation

actor FixtureConnection: CompanionConnection {
    enum Answer {
        case accepted
        case refused(String)
        case unanswered
        case answerLost
        case answerAndReadLost
        case failed(String)
        case staysOpen
    }

    private let state: ConnectionState
    private var world: FixtureWorld
    private var answers: [Answer]
    private let fileRefusal: String?
    private(set) var networkChanges = 0
    private(set) var acted: [(sequence: UInt64, action: CompanionAction)] = []
    private var statesGiven = 0
    private var losesNextRead = false
    private var pushedHead: String?
    private var watches: [UInt64: [RunEvent]] = [:]
    private var closed = false
    private var waiting: [CheckedContinuation<Void, Never>] = []

    init(
        state: ConnectionState = .connected, world: FixtureWorld = .busy, answers: [Answer] = [],
        fileRefusal: String? = nil
    ) {
        self.fileRefusal = fileRefusal
        self.state = state
        self.world = world
        self.answers = answers
    }

    func pair(secret: String, phoneName: String) async throws {
        if secret == FixtureWorld.usedSecret {
            throw CompanionError.Refused(code: "companion_pairing_refused")
        }
    }

    func pairingAnswer() async throws -> PairedComputer {
        await untilClosed()
        throw CompanionError.Refused(code: "companion_pairing_refused")
    }

    nonisolated func start() {}
    nonisolated func networkChanged() {
        Task { await countNetworkChange() }
    }
    nonisolated func suspend() {}
    nonisolated func resume() {}

    nonisolated func close() {
        Task { await end() }
    }

    func nextState() async -> ConnectionState? {
        statesGiven += 1
        if statesGiven == 1 { return state }
        await untilClosed()
        return nil
    }

    func nextAddress() async -> CompanionDeviceInfo? {
        await untilClosed()
        return nil
    }

    private func untilClosed() async {
        guard !closed else { return }
        await withCheckedContinuation { waiting.append($0) }
    }

    private func end() {
        closed = true
        waiting.forEach { $0.resume() }
        waiting = []
    }

    func repositories() async throws -> [CompanionRepository] { world.repositories }
    func status(repository: String) async throws -> CompanionStatus { world.status(repository) }
    func worktrees(repository: String) async throws -> CompanionWorktreeList {
        let listed = world.worktrees(repository)
        return CompanionWorktreeList(worktrees: listed, count: UInt64(listed.count))
    }
    func runs(repository: String) async throws -> CompanionRunList {
        CompanionRunList(runs: world.runs[repository] ?? [], unknown: 0)
    }
    func approvals() async throws -> CompanionApprovalList {
        CompanionApprovalList(approvals: world.approvals, count: UInt64(world.approvals.count))
    }

    func inbox(from: UInt32, refresh: Bool) async throws -> CompanionInbox {
        let items = world.isBusy ? FixtureWorld.inbox : []
        return CompanionInbox(
            items: items, total: UInt64(items.count), next: nil, neverLoaded: false, problem: false)
    }

    func dashboard(refresh: Bool) async throws -> CompanionDashboard {
        CompanionDashboard(repositories: world.isBusy ? FixtureWorld.dashboard : [], more: false)
    }

    func issues(query: CompanionIssueQuery) async throws -> CompanionIssueList {
        let rows = world.isBusy
            ? FixtureWorld.issueRows.filter {
                $0.open != query.closed
                    && (query.search.isEmpty || $0.title.localizedStandardContains(query.search))
                    && (!query.mine || $0.assignees.contains("you"))
            }
            : []
        return CompanionIssueList(
            issues: rows, total: UInt64(rows.count), next: nil, moreAtSource: false, neverLoaded: false,
            offersClosed: true, problem: false)
    }

    func issue(repository: String, tracker: String?, key: String) async throws -> CompanionIssue {
        guard let row = FixtureWorld.issueRows.first(where: { $0.tracker == tracker && $0.key == key }) else {
            throw CompanionError.Refused(code: "companion_issue_unknown")
        }
        return FixtureWorld.issue(row)
    }
    func pendingToolCalls() async throws -> [CompanionToolCall] { world.toolCalls }
    func reviews(repository: String) async throws -> CompanionReviewList {
        let listed = world.reviews[repository] ?? []
        return CompanionReviewList(reviews: listed, count: UInt64(listed.count))
    }
    func actions() async throws -> CompanionActionList {
        if losesNextRead {
            losesNextRead = false
            throw CompanionError.Unanswered
        }
        return CompanionActionList(actions: world.actions, count: UInt64(world.actions.count))
    }

    func reviewSummary(repository: String, number: UInt64) async throws -> CompanionReviewSummary {
        guard let review = world.reviews[repository]?.first(where: { $0.number == number }) else {
            throw CompanionError.Refused(code: "companion_review_unknown")
        }
        var summary = world.summary(review)
        if let pushedHead { summary.head = pushedHead }
        return summary
    }

    func reviewFile(repository: String, number: UInt64, head: String, file: String, from: UInt64)
        async throws -> CompanionFileDiff
    {
        if let fileRefusal { throw CompanionError.Refused(code: fileRefusal) }
        guard let diff = world.file(file, from: from) else {
            throw CompanionError.Refused(code: "companion_review_unknown")
        }
        return diff
    }

    func history(repository: String, reference: String?, after: CompanionHistoryCursor?) async throws
        -> CompanionHistory
    {
        let next = CompanionHistoryCursor(tip: FixtureWorld.commits[0].id, snapshot: "s", position: "1")
        return CompanionHistory(
            branch: "feat/graph-pages",
            commits: after == nil ? FixtureWorld.commits : FixtureWorld.earlierCommits,
            next: after == nil ? next : nil, cut: false)
    }

    func changes(repository: String, commit: String, stash: Bool) async throws -> CompanionChanges {
        let listed = stash ? FixtureWorld.stashed : FixtureWorld.commits
        guard let held = listed.first(where: { $0.id == commit }) else {
            throw CompanionError.Refused(code: Refusal.stateChanged)
        }
        return CompanionChanges(
            commit: held, message: FixtureWorld.commitMessage, files: FixtureWorld.listedFiles,
            fileCount: UInt64(FixtureWorld.listedFiles.count))
    }

    func changeFile(repository: String, commit: String, stash: Bool, file: String, from: UInt64)
        async throws -> CompanionFileDiff
    {
        guard var diff = world.file(file, from: from) else {
            throw CompanionError.Refused(code: Refusal.stateChanged)
        }
        diff.comments = []
        return diff
    }

    func fileHistory(repository: String, revision: String?, file: String) async throws
        -> CompanionHistory
    {
        CompanionHistory(branch: nil, commits: FixtureWorld.commits, next: nil, cut: false)
    }

    func refs(repository: String) async throws -> CompanionRefs {
        CompanionRefs(
            branches: FixtureWorld.branches, branchCount: UInt64(FixtureWorld.branches.count),
            tags: FixtureWorld.tags, tagCount: UInt64(FixtureWorld.tags.count), tagsMore: false)
    }

    func stashes(repository: String) async throws -> CompanionStashes {
        CompanionStashes(stashes: FixtureWorld.stashed, count: UInt64(FixtureWorld.stashed.count))
    }

    func agentOptions(repository: String, executionsOnly: Bool) async throws -> CompanionAgentOptions {
        world.agentOptions
    }

    func rewritePreview(repository: String, rewrite: CompanionRewrite) async throws
        -> CompanionRewritePreview
    {
        FixtureWorld.preview(of: rewrite)
    }

    func pullRequest(repository: String, number: UInt64) async throws -> CompanionPullRequest {
        var pull = world.pull
        if let pushedHead { pull.head = pushedHead }
        return pull
    }

    func jobLog(repository: String, check: String) async throws -> CompanionJobLog {
        FixtureWorld.log
    }

    func pullRequestBranches(repository: String) async throws -> CompanionPullBranches {
        CompanionPullBranches(
            names: ["feature/offline-sync", "fix/pairing", "main"], defaultTarget: "main",
            mayCreate: true, cut: false)
    }

    func reviewerCandidates(repository: String, query: String) async throws -> [ReviewerCandidate] {
        guard !query.isEmpty else {
            throw CompanionError.Refused(code: Refusal.malformedRequest)
        }
        return FixtureWorld.candidates.filter { $0.login.hasPrefix(query) }
    }

    func push(head: String) {
        pushedHead = head
    }

    func replaceActionsWithNewerOnes() {
        world.actions = [
            CompanionActionRecord(
                sequence: .max, capability: .writeReviews, approve: nil, target: "",
                atMs: FixtureWorld.ago(0), outcome: .done)
        ]
    }

    private func countNetworkChange() {
        networkChanges += 1
    }

    func workspace(repository: String) async throws -> CompanionWorkspace {
        FixtureWorld.workspace
    }

    func act(sequence: UInt64, action: CompanionAction) async throws {
        acted.append((sequence, action))
        switch answers.isEmpty ? .accepted : answers.removeFirst() {
        case .accepted: record(sequence, action, .done)
        case .failed(let code): record(sequence, action, .failed(code: code))
        case .refused(let code): throw CompanionError.Refused(code: code)
        case .unanswered: throw CompanionError.Unanswered
        case .staysOpen: record(sequence, action, .started)
        case .answerLost:
            record(sequence, action, .done)
            throw CompanionError.Unanswered
        case .answerAndReadLost:
            record(sequence, action, .done)
            losesNextRead = true
            throw CompanionError.Unanswered
        }
    }

    private func record(_ sequence: UInt64, _ action: CompanionAction, _ outcome: CompanionOutcome) {
        let number: UInt64
        let capability: CompanionCapability
        switch action {
        case .review(_, let written, _, let write):
            number = written
            capability = .writeReviews
            if outcome == .done { world.apply(write) }
        case .pullRequest(_, let changed, _, let change):
            number = changed
            capability = change.isMerge ? .mergePullRequests : .managePullRequests
            if outcome == .done { world.apply(change) }
        case .issue:
            number = 0
            capability = .writeIssues
        case .newPullRequest:
            number = 0
            capability = .managePullRequests
        case .agent:
            number = 0
            capability = .startAgents
        case .repository(_, _, _, let work):
            number = 0
            capability = work.capability
        default: return
        }
        world.actions.insert(
            CompanionActionRecord(
                sequence: sequence, capability: capability, approve: nil, target: "#\(number)",
                atMs: FixtureWorld.ago(0), outcome: outcome),
            at: 0)
    }

    func watchRun(runId: String) async throws -> UInt64 {
        let watch = UInt64(watches.count + 1)
        watches[watch] = world.events(runId)
        return watch
    }

    func nextRunEvent(watch: UInt64) async throws -> RunEvent? {
        guard let next = watches[watch]?.first else {
            if watches[watch] == nil { return nil }
            await untilClosed()
            return nil
        }
        watches[watch]?.removeFirst()
        return next
    }

    nonisolated func endWatch(watch: UInt64) {
        Task { await forget(watch) }
    }

    private func forget(_ watch: UInt64) {
        watches[watch] = nil
    }
}

private extension CompanionRepositoryWork {
    var capability: CompanionCapability {
        switch self {
        case .fetch, .pull, .push: .syncRepository
        case .stage, .unstage, .commit, .stash, .applyStash, .popStash, .switchBranch: .changeRepository
        case .rewrite(let rewrite, _):
            rewrite == .leasePush ? .overwriteRemote : .rewriteRepository
        }
    }
}
