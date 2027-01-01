import Foundation
import Observation
import SwiftUI

enum Reachability: Equatable {
    case phoneOffline
    case connecting
    case connected
    case silent
    case unreachable
    case busy
    case hostFailed
    case revoked

    init(_ state: ConnectionState) {
        self = switch state {
        case .connecting: .connecting
        case .connected: .connected
        case .silent: .silent
        case .unreachable: .unreachable
        case .busy: .busy
        case .hostFailed: .hostFailed
        case .notPaired: .revoked
        }
    }
}

struct RewriteRequest: Identifiable, Equatable {
    let id = UUID()
    let repository: String
    let rewrite: CompanionRewrite?
}

struct BlockedSwitch: Equatable {
    let repository: String
    let target: String
    let canCarry: Bool
}

struct Notice: Equatable, Identifiable {
    let id = UUID()
    let text: String
    let isProblem: Bool
}

private struct FoldedComment: Hashable {
    let review: ReviewReference
    let comment: CompanionReviewComment

    init(_ comment: CompanionReviewComment, in review: ReviewReference) {
        var comment = comment
        comment.line = nil
        self.comment = comment
        self.review = review
    }
}

@MainActor @Observable
final class HostModel {
    var computer: Computer
    private(set) var snapshot: HostSnapshot
    private(set) var summaries: [ReviewReference: CompanionReviewSummary] = [:]
    private(set) var pulls: [ReviewReference: CompanionPullRequest] = [:]
    private(set) var worktrees: [String: CompanionWorktreeList] = [:]
    private(set) var issues: [IssueReference: CompanionIssue] = [:]
    private(set) var workspaces: [String: CompanionWorkspace] = [:]
    private(set) var agents: [String: CompanionAgentOptions] = [:]
    private(set) var executions: [String: [CompanionFlowExecution]] = [:]
    private(set) var executionCounts: [String: UInt64] = [:]
    private(set) var startedRun: String?
    var starting: AgentStartRequest?
    var blockedSwitch: BlockedSwitch?
    var rewriting: RewriteRequest?
    private(set) var rewrites = 0
    private(set) var rejectedPush: String?
    private(set) var actions: [CompanionActionRecord] = []
    private(set) var actionCount: UInt64 = 0
    private(set) var toolCalls: [CompanionToolCall] = []
    private var toolCallRight: Right?
    private var lacksToolCalls = false
    private(set) var isActing = false
    private(set) var isAskingOwner = false
    var notice: Notice?
    private var folds: [FoldedComment: Bool] = [:]
    private(set) var unsent: [UnsentKey: Unsent] = [:]
    private var settled: [UnsentKey: CompanionAction] = [:]

    @ObservationIgnored let connection: any CompanionConnection
    @ObservationIgnored var onAnswer: (_ accepts: Bool) -> Void = { _ in }
    @ObservationIgnored var onAddress: (CompanionDeviceInfo) -> Void = { _ in }
    @ObservationIgnored private let owner: any OwnerCheck
    @ObservationIgnored private let sequences: SequenceBook
    @ObservationIgnored private let files: SnapshotFiles
    @ObservationIgnored private let network: any NetworkWatch
    @ObservationIgnored private var refreshing: Task<Void, Never>?
    @ObservationIgnored private var hasStopped = false
    private var link: Reachability
    private var phoneHasNetwork = true
    private var isSettling = false
    @ObservationIgnored private let lossGrace: Duration
    @ObservationIgnored private var grace: Task<Void, Never>?
    @ObservationIgnored private var lostSince: ContinuousClock.Instant?
    @ObservationIgnored private var offlineSince: ContinuousClock.Instant?
    @ObservationIgnored private var networkShape: NetworkShape?

    static let lossGrace = Duration.seconds(10)
    private static let longestGrace = 2
    private static let parallelReads = 4
    private static let outcomeReads = 40
    private static let outcomePause = Duration.milliseconds(500)

    init(
        _ computer: Computer, connection: any CompanionConnection, owner: any OwnerCheck,
        sequences: SequenceBook, files: SnapshotFiles, lossGrace: Duration = HostModel.lossGrace,
        network: any NetworkWatch = PathWatch()
    ) {
        self.network = network
        self.lossGrace = lossGrace
        self.computer = computer
        self.connection = connection
        self.owner = owner
        self.sequences = sequences
        self.files = files
        snapshot = files.read(computer)
        link = .connecting
        do { unsent = try files.readUnsent(computer) } catch { report(error) }
    }

    var reachability: Reachability {
        switch link {
        case .connecting, .silent, .unreachable: phoneHasNetwork ? lostLink : .phoneOffline
        default: link
        }
    }

    private var lostLink: Reachability {
        if isSettling { return .connecting }
        return link == .connecting && grace != nil ? .unreachable : link
    }

    var isConnected: Bool { link == .connected }

    var rights: [Right] {
        CompanionCapability.allCases.filter { !lacksToolCalls || $0 != .decideToolCalls }.map {
            if let toolCallRight, toolCallRight.capability == $0 { return toolCallRight }
            return Right($0, of: computer, after: actions)
        }
    }

    var updateAdvice: LocalizedStringResource? {
        let own = companionProtocol()
        if let theirs = computer.version, theirs != own {
            return theirs > own ? .updatePhoneApp : .updateComputer
        }
        return lacksToolCalls ? .updateComputer : nil
    }

    var mayStartAgents: Bool { rights.contains { $0.capability == .startAgents && $0.allowed } }

    var needsAnswer: Int { toolCalls.count + snapshot.needsAnswer }

    func start() {
        let connection = connection
        network.start { [weak self] shape in self?.observe(shape) }
        startGrace()
        connection.start()
        Task { [weak self] in
            while let state = await connection.nextState() {
                await self?.receive(state)
            }
        }
        Task { [weak self] in
            while let device = await connection.nextAddress() {
                self?.onAddress(device)
            }
        }
    }

    private func observe(_ shape: NetworkShape) {
        guard shape != networkShape else { return }
        let changed = networkShape != nil
        networkShape = shape
        phoneHasNetwork = shape.isUsable
        noteOffline(!shape.isUsable)
        guard changed else { return }
        if !isConnected, shape.isUsable, grace != nil { startGrace() }
        connection.networkChanged()
    }

    private func noteOffline(_ isOffline: Bool) {
        let now = ContinuousClock.now
        if isOffline {
            offlineSince = offlineSince ?? now
            return
        }
        if let offlineSince, now - offlineSince > lossGrace { lostSince = nil }
        offlineSince = nil
    }

    func resume() {
        lostSince = nil
        if !isConnected { startGrace() }
        connection.resume()
    }

    private func startGrace() {
        grace?.cancel()
        let now = ContinuousClock.now
        let since = lostSince ?? now
        lostSince = since
        let end = min(now + lossGrace, since + lossGrace * Self.longestGrace)
        isSettling = end > now
        grace = Task { [weak self] in
            do { try await Task.sleep(until: end, clock: .continuous) } catch { return }
            self?.isSettling = false
        }
    }

    private func endGrace() {
        grace?.cancel()
        grace = nil
        lostSince = nil
        isSettling = false
    }

    func stop() {
        hasStopped = true
        endGrace()
        network.cancel()
        connection.close()
    }

    private func receive(_ state: ConnectionState) async {
        link = Reachability(state)
        switch state {
        case .connected:
            endGrace()
            onAnswer(true)
            Task { await refresh() }
        case .notPaired:
            endGrace()
            onAnswer(false)
        case .busy, .hostFailed: endGrace()
        case .connecting, .silent, .unreachable:
            if grace == nil { startGrace() }
        }
    }

    func say(_ text: LocalizedStringResource) {
        notice = Notice(text: String(localized: text), isProblem: false)
    }

    func report(_ error: any Error) {
        if error is CancellationError { return }
        notice = Notice(text: Refusal.text(of: error), isProblem: true)
    }

    func refresh() async {
        if let refreshing { return await refreshing.value }
        guard isConnected else { return }
        let task = Task {
            await readOverview(connection)
            refreshing = nil
        }
        refreshing = task
        await task.value
    }

    private func readOverview(_ connection: any CompanionConnection) async {
        do {
            async let approvals = connection.approvals()
            async let recorded = connection.actions()
            try await readToolCalls(connection)
            snapshot.repositories = try await connection.repositories()
            snapshot.keep(try await approvals)
            keep(try await recorded)
            await readDashboard(connection, asking: false)
            snapshot.keepOnlyKnownRepositories()
            try await readEach { try await connection.runs(repository: $0) } into: {
                $0.keep($2, of: $1)
            }
            snapshot.takenAt = .now
            if !hasStopped { try files.write(snapshot, of: computer) }
        } catch {
            report(error)
        }
    }

    private func keep(_ listed: CompanionActionList) {
        actions = listed.actions
        actionCount = listed.count
    }

    private func readToolCalls(_ connection: any CompanionConnection) async throws {
        do {
            toolCalls = try await connection.pendingToolCalls()
            toolCallRight = Right(.decideToolCalls, allowed: true)
            lacksToolCalls = false
        } catch CompanionError.Refused(code: Refusal.capabilityMissing) {
            toolCalls = []
            toolCallRight = Right(.decideToolCalls, allowed: false)
            lacksToolCalls = false
        } catch CompanionError.Refused(code: Refusal.malformedRequest) {
            toolCalls = []
            toolCallRight = nil
            lacksToolCalls = true
        }
    }

    private func readDashboard(_ connection: any CompanionConnection, asking: Bool) async {
        do {
            let read = try await connection.dashboard(refresh: asking)
            snapshot.dashboard = read.repositories
            snapshot.dashboardMore = read.more
        } catch CompanionError.Refused(code: Refusal.malformedRequest) {
            snapshot.dashboard = nil
            snapshot.dashboardMore = nil
        } catch {
            report(error)
        }
    }

    func refreshDashboard() async {
        guard isConnected else { return }
        await readDashboard(connection, asking: true)
    }

    func refreshInbox(asking: Bool) async {
        guard isConnected else { return }
        await reading {
            snapshot.repositories = try await connection.repositories()
            snapshot.inbox = try await connection.inbox(from: 0, refresh: asking)
            if !hasStopped { try files.write(snapshot, of: computer) }
        }
    }

    func moreInbox() async {
        guard isConnected, let held = snapshot.inbox, let next = held.next else { return }
        await reading {
            var page = try await connection.inbox(from: next, refresh: false)
            guard snapshot.inbox?.next == next else { return }
            page.items = held.items + page.items
            snapshot.inbox = page
        }
    }

    func issueList(_ query: CompanionIssueQuery) async -> CompanionIssueList? {
        guard isConnected else { return nil }
        var list: CompanionIssueList?
        await reading { list = try await connection.issues(query: query) }
        return list
    }

    func refreshIssue(_ issue: IssueReference) async {
        guard isConnected else { return }
        await reading {
            issues[issue] = try await connection.issue(
                repository: issue.repository, tracker: issue.tracker, key: issue.key)
        }
    }

    func changeIssue(_ change: CompanionIssueChange, on issue: IssueReference) async -> Bool {
        let action = CompanionAction.issue(
            repository: issue.repository, tracker: issue.tracker, key: issue.key, change: change)
        let reason: LocalizedStringResource? =
            if case .comment = change { .ownerComment } else { nil }
        return await send(action, keeping: UnsentKey(issue, change), reason: reason)
    }

    func refreshToolCalls() async {
        guard isConnected else { return }
        await reading { try await readToolCalls(connection) }
    }

    func refreshStatuses() async {
        guard isConnected else { return }
        await reading {
            try await readEach { [connection] in try await connection.status(repository: $0) } into: {
                $0.statuses[$1] = $2
            }
        }
    }

    func refreshReviews() async {
        guard isConnected else { return }
        await reading {
            try await readEach { [connection] in try await connection.reviews(repository: $0) } into: {
                $0.keep($2, of: $1)
            }
        }
    }

    func refreshRepository(_ id: String) async {
        guard isConnected else { return }
        await reading {
            async let status = connection.status(repository: id)
            async let trees = connection.worktrees(repository: id)
            async let runs = connection.runs(repository: id)
            snapshot.statuses[id] = try await status
            worktrees[id] = try await trees
            snapshot.keep(try await runs, of: id)
        }
    }

    func refreshWorkspace(_ repository: String) async {
        guard isConnected else { return }
        await reading { workspaces[repository] = try await connection.workspace(repository: repository) }
    }

    func work(_ work: CompanionRepositoryWork, in repository: String) async -> Bool {
        guard let workspace = workspaces[repository] else { return false }
        let action = CompanionAction.repository(
            repository: repository, head: workspace.head, branch: workspace.branch, work: work)
        return await send(action, keeping: UnsentKey(repository: repository, work), reason: nil)
    }

    func ask(_ rewrite: CompanionRewrite?, in repository: String) {
        rewriting = RewriteRequest(repository: repository, rewrite: rewrite)
    }

    func preview(_ rewrite: CompanionRewrite, in repository: String) async throws
        -> CompanionRewritePreview
    {
        guard isConnected else { throw CompanionError.NotConnected }
        await refreshWorkspace(repository)
        return try await connection.rewritePreview(repository: repository, rewrite: rewrite)
    }

    func rewrite(
        _ rewrite: CompanionRewrite, shown: CompanionRewritePreview, in repository: String
    ) async -> Bool {
        let work = CompanionRepositoryWork.rewrite(rewrite: rewrite, stamp: shown.stamp)
        let action = CompanionAction.repository(
            repository: repository, head: shown.head, branch: shown.branch, work: work)
        let done = await send(
            action, keeping: UnsentKey(repository: repository, work), reason: .ownerRewrite)
        if done {
            rewrites += 1
            rejectedPush = nil
        }
        return done
    }

    func readAgents(_ repository: String) async throws -> CompanionAgentOptions {
        let read = try await connection.agentOptions(repository: repository, executionsOnly: false)
        agents[repository] = read
        return read
    }

    func refreshExecutions(_ repository: String) async {
        guard isConnected, mayStartAgents else { return }
        await reading(reports: false) {
            let read = try await connection.agentOptions(repository: repository, executionsOnly: true)
            executions[repository] = read.executions
            executionCounts[repository] = read.executionCount
        }
    }

    func startAgent(_ work: CompanionAgentWork, in repository: String) async -> Bool {
        startedRun = nil
        return await send(
            .agent(repository: repository, work: work),
            keeping: UnsentKey(agentTaskIn: repository), reason: .ownerStartAgent)
    }

    func controlAgent(_ work: CompanionAgentWork, in repository: String) async -> Bool {
        await send(
            .agent(repository: repository, work: work), keeping: nil, reason: .ownerControlAgent)
    }

    func refreshSummary(_ review: ReviewReference, reports: Bool = true) async {
        guard isConnected else { return }
        await reading(reports: reports) {
            summaries[review] = try await connection.reviewSummary(
                repository: review.repository, number: review.number)
        }
    }

    @discardableResult
    func refreshPull(_ review: ReviewReference, reports: Bool = true) async -> CompanionPullRequest? {
        guard isConnected else { return nil }
        var read: CompanionPullRequest?
        await reading(reports: reports) {
            read = try await connection.pullRequest(
                repository: review.repository, number: review.number)
        }
        if let read { pulls[review] = read }
        return read
    }

    private func needsFace(_ action: CompanionAction) -> Bool {
        if case .repository(_, _, _, .rewrite) = action { return true }
        if case .agent(_, let work) = action { return work.runsCode }
        return merges(action)
    }

    private func merges(_ action: CompanionAction) -> Bool {
        if action.isMerge { return true }
        guard case .review(_, _, _, .submit(.approve, _, _, let mergeShown)) = action else {
            return false
        }
        return mergeShown
    }

    func jobLog(_ check: String, in repository: String) async -> CompanionJobLog? {
        var log: CompanionJobLog?
        await reading { log = try await connection.jobLog(repository: repository, check: check) }
        return log
    }

    func reviewerCandidates(_ query: String, in repository: String) async -> [ReviewerCandidate]? {
        var found: [ReviewerCandidate]?
        await reading {
            found = try await connection.reviewerCandidates(repository: repository, query: query)
        }
        return found
    }

    private func reading(reports: Bool = true, _ read: () async throws -> Void) async {
        do { try await read() } catch { if reports { report(error) } }
    }

    private func readEach<Value: Sendable>(
        _ read: @escaping @Sendable (String) async throws -> Value,
        into keep: (inout HostSnapshot, String, Value) -> Void
    ) async throws {
        var waiting = snapshot.repositories.map(\.id).makeIterator()
        var failure: (any Error)?
        await withTaskGroup(of: (String, Result<Value, any Error>).self) { group in
            func readNext() {
                guard let id = waiting.next() else { return }
                group.addTask {
                    do { return (id, .success(try await read(id))) } catch { return (id, .failure(error)) }
                }
            }
            for _ in 0..<Self.parallelReads { readNext() }
            while let (id, result) = await group.next() {
                switch result {
                case .success(let value): keep(&snapshot, id, value)
                case .failure(let error): failure = error
                }
                readNext()
            }
        }
        if let failure { throw failure }
    }

    func isFolded(_ comment: CompanionReviewComment, in review: ReviewReference) -> Bool {
        folds[FoldedComment(comment, in: review)] ?? (comment.resolved == true)
    }

    func fold(_ comments: [CompanionReviewComment], in review: ReviewReference, _ isFolded: Bool) {
        for comment in comments { folds[FoldedComment(comment, in: review)] = isFolded }
    }

    func note(_ run: CompanionRun) {
        snapshot.replace(run)
    }

    func shows(_ action: CompanionAction) -> Bool {
        switch action {
        case .decide(let execution, let revision, _):
            snapshot.approvals.contains { $0.execution == execution && $0.revision == revision }
        case .cancelRun(let run, let revision), .triggerAgentStep(let run, let revision, _):
            snapshot.run(run)?.revision == revision
        case .review(let repository, let number, let head, let write):
            summaries[ReviewReference(repository: repository, number: number)]
                .map { $0.head == head && !(write.approves && $0.filesLoading) } ?? false
        case .pullRequest(let repository, let number, let head, let change):
            pulls[ReviewReference(repository: repository, number: number)]
                .map { $0.head == head && $0.allows(change) } ?? false
        case .issue(let repository, let tracker, let key, let change):
            issues[IssueReference(repository: repository, tracker: tracker, key: key)]
                .map { $0.allows(change) } ?? false
        case .decideToolCall(let call, let arguments, _):
            toolCalls.contains { $0.callId == call && $0.argumentSha256 == arguments }
        case .repository(let repository, let head, let branch, let work):
            workspaces[repository]
                .map { $0.head == head && $0.branch == branch && $0.allows(work) } ?? false
        case .agent(let repository, let work):
            shows(work, in: repository)
        case .newPullRequest(let repository, _, _, _, _, _):
            snapshot.repositories.contains { $0.id == repository }
        }
    }

    private func shows(_ work: CompanionAgentWork, in repository: String) -> Bool {
        switch work {
        case .pauseRun(let run, let revision), .resumeRun(let run, let revision):
            snapshot.run(run)?.revision == revision
        case .startRun, .startFlow:
            agents[repository].map { $0.shows(work) } ?? false
        case .stopFlow(let execution, let revision), .resumeFlow(let execution, let revision):
            executions[repository].map {
                $0.contains { $0.execution == execution && $0.revision == revision }
            } ?? false
        }
    }

    func perform(_ action: CompanionAction, reason: LocalizedStringResource) async -> Bool {
        guard !isActing else { return false }
        isActing = true
        defer { isActing = false }
        do {
            try require(action)
            guard await confirmed(reason) else { return false }
            try require(action)
            let sequence = try sequences.take()
            do {
                try await connection.act(sequence: sequence, action: action)
            } catch CompanionError.Refused(code: Refusal.actionLimit) {
                try sequences.giveBack(sequence)
                throw CompanionError.Refused(code: Refusal.actionLimit)
            } catch CompanionError.Unanswered {
                await readAgain(action)
                try settle(sequence)
                return true
            }
            say(.actionAccepted)
            await readAgain(action)
            return true
        } catch {
            report(error)
            if case CompanionError.Refused(let code) = error, code != Refusal.actionLimit {
                await readAgain(action)
            }
            return false
        }
    }

    func keep(_ text: String, initial: String = "", for key: UnsentKey) {
        var next = unsent[key] ?? Unsent(text: initial)
        if next.text != text { settled[key] = nil }
        next.text = text
        note(next.text == initial && next.attempt == nil ? nil : next, for: key)
    }

    private func note(_ value: Unsent?, for key: UnsentKey) {
        guard unsent[key] != value else { return }
        unsent[key] = value
        do { try files.writeUnsent(unsent, of: computer) } catch { report(error) }
    }

    func settleEarlier(_ key: UnsentKey) async -> Bool {
        settled[key] = nil
        guard isConnected, let attempt = unsent[key]?.attempt else { return false }
        var isSent = false
        await reading(reports: false) {
            keep(try await connection.actions())
            guard let recorded = actions.first(where: { $0.sequence == attempt.sequence }),
                recorded.outcome.isCarriedOut
            else { return }
            isSent = true
            delivered(attempt, for: key)
            say(.earlierSent)
        }
        return isSent
    }

    private func delivered(_ attempt: Unsent.Attempt, for key: UnsentKey) {
        guard var kept = unsent[key] else { return }
        kept.attempt = nil
        note(kept.text == attempt.text ? nil : kept, for: key)
    }

    private func forget(attemptFor key: UnsentKey?) {
        guard let key, var kept = unsent[key] else { return }
        kept.attempt = nil
        note(kept.text.isEmpty ? nil : kept, for: key)
    }

    private func remember(_ attempt: Unsent.Attempt, for key: UnsentKey?) {
        guard let key else { return }
        let empty = key.target.startsEmpty ? Unsent(text: "") : nil
        guard var kept = unsent[key] ?? empty else { return }
        kept.attempt = attempt
        note(kept, for: key)
    }

    private enum Earlier {
        case none
        case neverArrived(sequence: UInt64)
        case sent(isSameRequest: Bool)
    }

    private enum Recorded {
        case done
        case noted(CompanionWorkNote)
        case runStarted(String)
        case flowStarted
        case failed(code: String)
        case unknown
        case running
        case missing
    }

    private func earlier(_ key: UnsentKey?, before action: CompanionAction) async throws -> Earlier {
        guard let key else { return .none }
        if settled[key]?.isSameRequest(as: action) == true { return .sent(isSameRequest: true) }
        guard let attempt = unsent[key]?.attempt else { return .none }
        guard isConnected else { throw CompanionError.NotConnected }
        keep(try await connection.actions())
        let recorded = actions.first { $0.sequence == attempt.sequence }
        if attempt.isUnknown, recorded?.outcome.isCarriedOut != true, recorded?.outcome != .started {
            forget(attemptFor: key)
            return .none
        }
        guard recorded != nil else {
            if !actions.isEmpty, actions.allSatisfy({ $0.sequence > attempt.sequence }) {
                throw unknownOutcome(of: attempt, for: key)
            }
            return attempt.action.isSameRequest(as: action)
                ? .neverArrived(sequence: attempt.sequence) : .none
        }
        switch try await outcome(of: attempt.sequence) {
        case .done, .noted, .runStarted, .flowStarted:
            delivered(attempt, for: key)
            let isSameRequest = attempt.action.isSameRequest(as: action)
            if isSameRequest, key.target.keepsText { settled[key] = action }
            return .sent(isSameRequest: isSameRequest)
        case .failed:
            forget(attemptFor: key)
            return .none
        case .running where attempt.action.isRepositoryWork || attempt.action.isAgentWork:
            throw CompanionError.Refused(code: Refusal.repositoryBusy)
        case .unknown, .missing, .running:
            throw unknownOutcome(of: attempt, for: key)
        }
    }

    private func unknownOutcome(of attempt: Unsent.Attempt, for key: UnsentKey?) -> CompanionError {
        var unknown = attempt
        unknown.isUnknown = true
        remember(unknown, for: key)
        return .Refused(
            code: attempt.action.isRepositoryWork
                ? Refusal.repositoryOutcomeUnknown : Refusal.outcomeUnknown)
    }

    func write(
        _ write: CompanionWrite, on review: ReviewReference, head: String,
        keeping key: UnsentKey? = nil, reason: LocalizedStringResource? = nil
    ) async -> Bool {
        let action = CompanionAction.review(
            repository: review.repository, number: review.number, head: head, write: write)
        return await send(action, keeping: key, reason: reason)
    }

    func change(_ change: CompanionChange, on review: ReviewReference, head: String) async -> Bool {
        let action = CompanionAction.pullRequest(
            repository: review.repository, number: review.number, head: head, change: change)
        return await send(
            action, keeping: UnsentKey(review, .change(change)),
            reason: change.ownerReason)
    }

    func saveText(
        title: String, body: String, over version: PullTextDraft.Version, on review: ReviewReference
    ) async -> Delivery {
        let change = CompanionChange.setText(title: title, body: body, stamp: version.stamp)
        let action = CompanionAction.pullRequest(
            repository: review.repository, number: review.number, head: version.head, change: change)
        return await deliver(
            action, keeping: UnsentKey(review, .change(change)), reason: change.ownerReason)
    }

    func openPullRequest(
        _ source: String, into target: String, title: String, body: String, draft: Bool,
        in repository: String
    ) async -> Bool {
        let action = CompanionAction.newPullRequest(
            repository: repository, source: source, target: target, title: title, body: body,
            draft: draft)
        return await send(
            action, keeping: UnsentKey(newPullIn: repository), reason: .ownerNewPull)
    }

    private func send(
        _ action: CompanionAction, keeping key: UnsentKey?, reason: LocalizedStringResource?
    ) async -> Bool {
        await deliver(action, keeping: key, reason: reason) == .delivered
    }

    private func deliver(
        _ action: CompanionAction, keeping key: UnsentKey?, reason: LocalizedStringResource?
    ) async -> Delivery {
        guard !isActing else { return .notSent }
        isActing = true
        defer { isActing = false }
        var delivery = Delivery.notSent
        do {
            var earlierSequence: UInt64?
            switch try await earlier(key, before: action) {
            case .none: break
            case .neverArrived(let sequence): earlierSequence = sequence
            case .sent(let isSameRequest):
                say(.earlierSent)
                await readAgain(action)
                return isSameRequest ? .delivered : .unsettled
            }
            try require(action)
            if let reason {
                guard await confirmed(reason, byBiometry: needsFace(action)) else { return .notSent }
                try require(action)
            }
            let sequence = try earlierSequence ?? sequences.take()
            let attempt = Unsent.Attempt(
                sequence: sequence, action: action, text: key.flatMap { unsent[$0]?.text } ?? "")
            remember(attempt, for: key)
            delivery = .unsettled
            do {
                try await connection.act(sequence: sequence, action: action)
            } catch CompanionError.Refused(code: Refusal.actionReplayed) {
                var unknown = attempt
                unknown.isUnknown = true
                remember(unknown, for: key)
                report(CompanionError.Refused(code: Refusal.actionReplayed))
                await readAgain(action)
                return .unsettled
            } catch CompanionError.Refused(let code) {
                if code == Refusal.actionLimit { try sequences.giveBack(sequence) }
                forget(attemptFor: key)
                delivery = .refusing(code)
                throw CompanionError.Refused(code: code)
            } catch CompanionError.Unanswered {
            }
            var carried: LocalizedStringResource = .actionAccepted
            switch try await outcome(of: sequence) {
            case .done: break
            case .noted(let note): carried = note.text
            case .runStarted(let run):
                startedRun = run
                carried = .agentStarted
            case .flowStarted: carried = .agentFlowStarted
            case .failed(let code):
                forget(attemptFor: key)
                delivery = .refusing(code)
                throw CompanionError.Refused(code: code)
            case .running where action.isRepositoryWork || action.isAgentWork:
                say(.stillWorking)
                await readAgain(action)
                return .unsettled
            case .unknown, .running: throw unknownOutcome(of: attempt, for: key)
            case .missing: throw CompanionError.Unanswered
            }
            if let key { delivered(attempt, for: key) }
            say(carried)
            await readAgain(action)
            return .delivered
        } catch {
            if case .repository(let repository, _, _, .push) = action,
                case CompanionError.Refused(code: Refusal.pushRefused) = error
            {
                rejectedPush = repository
            }
            if let blocked = BlockedSwitch(action, refusedBy: error) {
                blockedSwitch = blocked
            } else {
                report(error)
            }
            if case CompanionError.Refused(let code) = error, code != Refusal.actionLimit {
                await readAgain(action)
                if delivery == .notSent { return .refusing(code) }
            }
            return delivery
        }
    }

    private func outcome(of sequence: UInt64) async throws -> Recorded {
        for read in 1...Self.outcomeReads {
            keep(try await connection.actions())
            guard let recorded = actions.first(where: { $0.sequence == sequence }) else {
                return .missing
            }
            switch recorded.outcome {
            case .done: return .done
            case .noted(let note): return .noted(note)
            case .runStarted(let run): return .runStarted(run)
            case .flowStarted: return .flowStarted
            case .failed(Refusal.outcomeUnknown), .failed(Refusal.repositoryOutcomeUnknown):
                return .unknown
            case .failed(let code): return .failed(code: code)
            case .started:
                if read < Self.outcomeReads { try await Task.sleep(for: Self.outcomePause) }
            }
        }
        return .running
    }

    private func confirmed(_ reason: LocalizedStringResource, byBiometry: Bool = false) async -> Bool {
        isAskingOwner = true
        let text = String(localized: reason)
        let answer = byBiometry
            ? await owner.confirmByBiometry(text) : await owner.confirm(text)
        isAskingOwner = false
        switch answer {
        case .confirmed: return true
        case .declined: return false
        case .impossible:
            let missing: LocalizedStringResource = byBiometry ? .ownerNeedsFaceID : .ownerImpossible
            notice = Notice(text: String(localized: missing), isProblem: true)
            return false
        }
    }

    private func require(_ action: CompanionAction) throws {
        guard isConnected else { throw CompanionError.NotConnected }
        guard shows(action) else { throw CompanionError.Refused(code: "companion_state_changed") }
    }

    private func settle(_ sequence: UInt64) throws {
        guard let recorded = actions.first(where: { $0.sequence == sequence }) else {
            throw CompanionError.Unanswered
        }
        if case .failed(let code) = recorded.outcome { throw CompanionError.Refused(code: code) }
        if case .noted(let note) = recorded.outcome {
            say(note.text)
        } else {
            say(.actionAccepted)
        }
    }

    private func readAgain(_ action: CompanionAction) async {
        await refreshing?.value
        let shown = notice
        await refresh()
        if case .review(let repository, let number, _, _) = action {
            await refreshSummary(ReviewReference(repository: repository, number: number))
        }
        if case .pullRequest(let repository, let number, _, _) = action {
            await refreshPull(ReviewReference(repository: repository, number: number))
        }
        if case .issue(let repository, let tracker, let key, _) = action {
            await refreshIssue(IssueReference(repository: repository, tracker: tracker, key: key))
        }
        if case .repository(let repository, _, _, _) = action {
            await refreshRepository(repository)
            await refreshWorkspace(repository)
        }
        if case .agent(let repository, _) = action {
            await refreshRepository(repository)
            await refreshExecutions(repository)
        }
        if let shown { notice = shown }
    }
}

private extension BlockedSwitch {
    init?(_ action: CompanionAction, refusedBy error: any Error) {
        guard case .repository(let repository, _, _, .switchBranch(let target, nil)) = action,
            case CompanionError.Refused(let code) = error,
            [Refusal.switchBlocked, Refusal.switchBlockedCanCarry].contains(code)
        else { return nil }
        self.init(repository: repository, target: target, canCarry: code == Refusal.switchBlockedCanCarry)
    }
}

private extension CompanionWrite {
    var approves: Bool {
        if case .submit(.approve, _, _, _) = self { return true }
        return false
    }
}
