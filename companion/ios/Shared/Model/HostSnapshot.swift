import Foundation

struct RunReference: Hashable, Identifiable {
    let repository: String
    let run: CompanionRun

    var id: String { run.id }
}

struct ReviewReference: Hashable {
    let repository: String
    let number: UInt64
}

struct IssueReference: Hashable {
    let repository: String
    let tracker: String?
    let key: String
}

struct HostSnapshot: Codable {
    var takenAt: Date?
    var repositories: [CompanionRepository] = []
    var approvals: [CompanionApproval] = []
    var approvalCount: UInt64?
    var runs: [String: [CompanionRun]] = [:]
    var unknownRuns: [String: UInt32]?
    var statuses: [String: CompanionStatus] = [:]
    var reviews: [String: [CompanionReview]] = [:]
    var reviewCounts: [String: UInt64]?
    var inbox: CompanionInbox?
    var dashboard: [CompanionDashboardRow]?
    var dashboardMore: Bool?

    private static let failuresShownFor: TimeInterval = 24 * 60 * 60

    var allRuns: [RunReference] {
        runs.flatMap { repository, runs in runs.map { RunReference(repository: repository, run: $0) } }
            .sorted { $0.run.updatedAtMs > $1.run.updatedAtMs }
    }

    var waitingRuns: [RunReference] { allRuns.filter { $0.run.state.group == .waiting } }
    var activeRuns: [RunReference] { allRuns.filter { $0.run.state.group == .active } }

    var failedRuns: [RunReference] {
        let since = Date.now.addingTimeInterval(-Self.failuresShownFor)
        return allRuns.filter {
            $0.run.state.group == .failed && Date(milliseconds: $0.run.updatedAtMs) > since
        }
    }

    var repositoriesNeedingAttention: [CompanionDashboardRow] {
        (dashboard ?? []).filter(\.needsAttention)
    }

    var needsAnswer: Int { approvals.count + waitingRuns.count + failedRuns.count }

    mutating func keep(_ listed: CompanionRunList, of repository: String) {
        runs[repository] = listed.runs
        if unknownRuns == nil { unknownRuns = [:] }
        unknownRuns?[repository] = listed.unknown
    }

    mutating func keep(_ listed: CompanionApprovalList) {
        approvals = listed.approvals
        approvalCount = listed.count
    }

    mutating func keep(_ listed: CompanionReviewList, of repository: String) {
        reviews[repository] = listed.reviews
        if reviewCounts == nil { reviewCounts = [:] }
        reviewCounts?[repository] = listed.count
    }

    func repositoryName(_ id: String) -> String {
        HostText.line(repositories.first { $0.id == id }?.name ?? String(localized: .repositoryUnnamed))
    }

    func run(_ id: String) -> CompanionRun? {
        runs.values.lazy.joined().first { $0.id == id }
    }

    mutating func replace(_ run: CompanionRun) {
        for (repository, held) in runs {
            if let index = held.firstIndex(where: { $0.id == run.id }) {
                runs[repository]?[index] = run
            }
        }
    }

    mutating func keepOnlyKnownRepositories() {
        let known = Set(repositories.map(\.id))
        runs = runs.filter { known.contains($0.key) }
        statuses = statuses.filter { known.contains($0.key) }
        reviews = reviews.filter { known.contains($0.key) }
        dashboard = dashboard?.filter { known.contains($0.repository) }
        if var held = inbox {
            for index in held.items.indices where !known.contains(held.items[index].repository ?? "") {
                held.items[index].repository = nil
            }
            inbox = held
        }
    }
}

extension CompanionDashboardRow {
    var needsAttention: Bool {
        state == .unavailable || conflicted > 0 || changed > 0 || (ahead ?? 0) > 0 || (behind ?? 0) > 0
            || failingChecks > 0 || waitingReviews > 0
    }
}

enum RunGroup {
    case waiting
    case active
    case failed
    case finished
}

extension RunState {
    var group: RunGroup {
        switch self {
        case .waitingForAccount, .paused: .waiting
        case .queued, .preparing, .running, .pausing, .cancelling: .active
        case .failed, .recoveryBlocked: .failed
        case .idle, .completed, .cancelled: .finished
        }
    }

    var hasEnded: Bool { self != .idle && (group == .failed || group == .finished) }
}

struct SnapshotFiles {
    let folder: URL

    static var standard: Self {
        Self(folder: .applicationSupportDirectory.appending(path: "last-known"))
    }

    private func file(_ computer: Computer) -> URL {
        folder.appending(path: computer.id).appendingPathExtension("json")
    }

    func read(_ computer: Computer) -> HostSnapshot {
        do {
            return try JSONDecoder().decode(HostSnapshot.self, from: Data(contentsOf: file(computer)))
        } catch {
            return HostSnapshot()
        }
    }

    func write(_ snapshot: HostSnapshot, of computer: Computer) throws {
        try save(snapshot, to: file(computer))
    }

    private func unsentFile(_ computer: Computer) -> URL {
        folder.appending(path: computer.id).appendingPathExtension("unsent.json")
    }

    private func save(_ value: some Encodable, to file: URL) throws {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        var excluded = folder
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try excluded.setResourceValues(values)
        try JSONEncoder().encode(value).write(to: file, options: [.atomic, .completeFileProtection])
    }

    func readUnsent(_ computer: Computer) throws -> [UnsentKey: Unsent] {
        let file = unsentFile(computer)
        guard FileManager.default.fileExists(atPath: file.path()) else { return [:] }
        let stored = try JSONSerialization.jsonObject(with: Data(contentsOf: file))
        let current = try JSONSerialization.data(withJSONObject: Self.withMergeShown(stored))
        let saved = try JSONDecoder().decode([SavedText].self, from: current)
        return Dictionary(saved.map { ($0.key, $0.value) }) { $1 }
    }

    private static func withMergeShown(_ value: Any) -> Any {
        if let list = value as? [Any] { return list.map(withMergeShown) }
        guard var object = (value as? [String: Any])?.mapValues(withMergeShown) else { return value }
        if var submit = object["submit"] as? [String: Any], submit["mergeShown"] == nil {
            submit["mergeShown"] = false
            object["submit"] = submit
        }
        return object
    }

    func writeUnsent(_ unsent: [UnsentKey: Unsent], of computer: Computer) throws {
        try save(unsent.map { SavedText(key: $0.key, value: $0.value) }, to: unsentFile(computer))
    }

    func remove(_ computer: Computer) throws {
        for file in [file(computer), unsentFile(computer)]
        where FileManager.default.fileExists(atPath: file.path()) {
            try FileManager.default.removeItem(at: file)
        }
    }
}
