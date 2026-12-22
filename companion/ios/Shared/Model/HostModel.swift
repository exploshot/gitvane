import Foundation
import Network
import Observation
import SwiftUI

enum Reachability: Equatable {
    case libraryMissing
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

struct Notice: Equatable, Identifiable {
    let id = UUID()
    let text: String
    let isProblem: Bool
}

@MainActor @Observable
final class HostModel {
    let computer: Computer
    private(set) var snapshot: HostSnapshot
    private(set) var summaries: [ReviewReference: CompanionReviewSummary] = [:]
    private(set) var worktrees: [String: [CompanionWorktree]] = [:]
    private(set) var actions: [CompanionActionRecord] = []
    private(set) var toolCalls: [CompanionToolCall] = []
    private var toolCallRight: Right?
    private(set) var isActing = false
    private(set) var isAskingOwner = false
    var notice: Notice?

    @ObservationIgnored let connection: (any CompanionConnection)?
    @ObservationIgnored var onAnswer: (_ accepts: Bool) -> Void = { _ in }
    @ObservationIgnored var onAddress: (CompanionDeviceInfo) -> Void = { _ in }
    @ObservationIgnored private let owner: any OwnerCheck
    @ObservationIgnored private let sequences: SequenceBook
    @ObservationIgnored private let files: SnapshotFiles
    @ObservationIgnored private let network = NWPathMonitor()
    @ObservationIgnored private var refreshing: Task<Void, Never>?
    @ObservationIgnored private var hasStopped = false
    private var link: Reachability
    private var phoneHasNetwork = true

    private static let parallelReads = 4

    init(
        _ computer: Computer, connection: (any CompanionConnection)?, owner: any OwnerCheck,
        sequences: SequenceBook, files: SnapshotFiles
    ) {
        self.computer = computer
        self.connection = connection
        self.owner = owner
        self.sequences = sequences
        self.files = files
        snapshot = files.read(computer)
        link = connection == nil ? .libraryMissing : .connecting
    }

    var reachability: Reachability {
        switch link {
        case .connecting, .silent, .unreachable: phoneHasNetwork ? link : .phoneOffline
        default: link
        }
    }

    var isConnected: Bool { link == .connected }

    var rights: [Right] {
        CompanionCapability.allCases.map {
            if let toolCallRight, toolCallRight.capability == $0 { return toolCallRight }
            return Right($0, of: computer, after: actions)
        }
    }

    var needsAnswer: Int { toolCalls.count + snapshot.needsAnswer }

    func start() {
        guard let connection else { return }
        network.pathUpdateHandler = { [weak self] path in
            let connected = path.status == .satisfied
            Task { @MainActor in self?.phoneHasNetwork = connected }
        }
        network.start(queue: .main)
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

    func stop() {
        hasStopped = true
        network.cancel()
        connection?.close()
    }

    private func receive(_ state: ConnectionState) async {
        link = Reachability(state)
        switch state {
        case .connected:
            onAnswer(true)
            Task { await refresh() }
        case .notPaired: onAnswer(false)
        default: break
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
        guard let connection, isConnected else { return }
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
            async let actions = connection.actions()
            try await readToolCalls(connection)
            snapshot.repositories = try await connection.repositories()
            snapshot.approvals = try await approvals
            self.actions = try await actions
            snapshot.keepOnlyKnownRepositories()
            try await readEach { try await connection.runs(repository: $0) } into: {
                $0.runs[$1] = $2
            }
            snapshot.takenAt = .now
            if !hasStopped { try files.write(snapshot, of: computer) }
        } catch {
            report(error)
        }
    }

    private func readToolCalls(_ connection: any CompanionConnection) async throws {
        do {
            toolCalls = try await connection.pendingToolCalls()
            toolCallRight = Right(.decideToolCalls, allowed: true)
        } catch CompanionError.Refused(let code)
            where [Refusal.capabilityMissing, Refusal.malformedRequest].contains(code)
        {
            toolCalls = []
            toolCallRight = Right(.decideToolCalls, allowed: false)
        }
    }

    func refreshToolCalls() async {
        guard let connection, isConnected else { return }
        await reading { try await readToolCalls(connection) }
    }

    func refreshStatuses() async {
        guard let connection, isConnected else { return }
        await reading {
            try await readEach { try await connection.status(repository: $0) } into: {
                $0.statuses[$1] = $2
            }
        }
    }

    func refreshReviews() async {
        guard let connection, isConnected else { return }
        await reading {
            try await readEach { try await connection.reviews(repository: $0) } into: {
                $0.reviews[$1] = $2
            }
        }
    }

    func refreshRepository(_ id: String) async {
        guard let connection, isConnected else { return }
        await reading {
            async let status = connection.status(repository: id)
            async let trees = connection.worktrees(repository: id)
            async let runs = connection.runs(repository: id)
            snapshot.statuses[id] = try await status
            worktrees[id] = try await trees
            snapshot.runs[id] = try await runs
        }
    }

    func refreshSummary(_ review: ReviewReference) async {
        guard let connection, isConnected else { return }
        await reading {
            summaries[review] = try await connection.reviewSummary(
                repository: review.repository, number: review.number)
        }
    }

    private func reading(_ read: () async throws -> Void) async {
        do { try await read() } catch { report(error) }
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

    func note(_ run: CompanionRun) {
        snapshot.replace(run)
    }

    func shows(_ action: CompanionAction) -> Bool {
        switch action {
        case .decide(let execution, let revision, _):
            snapshot.approvals.contains { $0.execution == execution && $0.revision == revision }
        case .cancelRun(let run, let revision), .triggerAgentStep(let run, let revision, _):
            snapshot.run(run)?.revision == revision
        case .submitReviewDecision(let decision):
            summaries[ReviewReference(repository: decision.repository, number: decision.number)]?.head
                == decision.head
        case .decideToolCall(let call, let arguments, _):
            toolCalls.contains { $0.callId == call && $0.argumentSha256 == arguments }
        }
    }

    func perform(_ action: CompanionAction, reason: LocalizedStringResource) async -> Bool {
        guard let connection, !isActing else { return false }
        isActing = true
        defer { isActing = false }
        do {
            try require(action)
            isAskingOwner = true
            let answer = await owner.confirm(String(localized: reason))
            isAskingOwner = false
            switch answer {
            case .confirmed: break
            case .declined: return false
            case .impossible:
                notice = Notice(text: String(localized: .ownerImpossible), isProblem: true)
                return false
            }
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

    private func require(_ action: CompanionAction) throws {
        guard isConnected else { throw CompanionError.NotConnected }
        guard shows(action) else { throw CompanionError.Refused(code: "companion_state_changed") }
    }

    private func settle(_ sequence: UInt64) throws {
        guard let recorded = actions.first(where: { $0.sequence == sequence }) else {
            throw CompanionError.Unanswered
        }
        if case .failed(let code) = recorded.outcome { throw CompanionError.Refused(code: code) }
        say(.actionAccepted)
    }

    private func readAgain(_ action: CompanionAction) async {
        await refreshing?.value
        let shown = notice
        await refresh()
        if case .submitReviewDecision(let decision) = action {
            await refreshSummary(
                ReviewReference(repository: decision.repository, number: decision.number))
        }
        if let shown { notice = shown }
    }
}
