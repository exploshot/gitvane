import Security
import SwiftUI

#if !DEBUG
    #error("CompanionPreviewHost shows made-up data and is built only for debugging")
#endif

@main
struct PreviewHostApp: App {
    @State private var app = PreviewHost.model()

    var body: some Scene {
        WindowGroup { RootView(app: app) }
    }
}

final class FixtureSecrets: SecretStore, @unchecked Sendable {
    private var items: [SecretItem: Data] = [:]
    private var refusesReads = false
    private let lock = NSLock()

    func refuseReads(_ refuses: Bool) { lock.withLock { refusesReads = refuses } }

    func read(_ item: SecretItem) throws -> Data? {
        try lock.withLock {
            if refusesReads { throw SecretStoreFailure(status: errSecInteractionNotAllowed) }
            return items[item]
        }
    }

    func write(_ data: Data, to item: SecretItem) throws { lock.withLock { items[item] = data } }
}

struct FixtureOwner: OwnerCheck {
    var answer = OwnerAnswer.confirmed

    func confirm(_ reason: String) async -> OwnerAnswer { answer }
    func confirmByBiometry(_ reason: String) async -> OwnerAnswer { answer }
}

@MainActor
enum PreviewHost {
    static let computer = {
        Computer(
            address: ComputerAddress(node: FixtureWorld.node, relay: nil, addresses: ["192.168.1.20:49152"]),
            paired: PairedComputer(
                host: "Studio Mac",
                capabilities: [
                    .decideApprovals, .steerRuns, .decideToolCalls, .writeIssues, .changeRepository,
                    .syncRepository, .managePullRequests,
                    .rewriteRepository, .overwriteRemote, .startAgents,
                ]))
    }()

    static func model() -> AppModel {
        let settings = UserDefaults.standard
        let screen = settings.string(forKey: "screen") ?? "overview"
        let secrets = FixtureSecrets()
        let link = settings.string(forKey: "link") ?? "connected"
        let files = SnapshotFiles(folder: .temporaryDirectory.appending(path: "preview-\(link)"))
        do {
            if screen != "welcome" { try secrets.store([computer], in: .computers) }
            if link != "connected" { try files.write(lastKnown, of: computer) }
        } catch { fatalError("\(error)") }
        secrets.refuseReads(screen == "unread")
        guard let state = states[link] else { fatalError("unknown link \(link)") }
        let isQuiet = settings.string(forKey: "world") == "quiet"
        let refused = settings.string(forKey: "refusal") ?? refusals[screen]
        let answers = refused.map { [FixtureConnection.Answer.refused($0)] }
            ?? settings.string(forKey: "answers").flatMap { Self.scripted[$0] }
        var world = isQuiet ? FixtureWorld.quiet : .busy
        world.draft = drafts[settings.string(forKey: "draft") ?? ""] ?? []
        if screen == "failing" { world.pull = FixtureWorld.failingPull }
        if screen == "agentStartNotAllowed" { world.agentPlace = .notAllowed }
        if let pull = pulls[settings.string(forKey: "pull") ?? ""] { world.pull = pull }
        let made = world
        let fileRefusal = settings.string(forKey: "fileRefusal")
        let open: OpenConnection = { _, _ in
            FixtureConnection(
                state: state, world: made, answers: answers ?? [],
                fileRefusal: fileRefusal)
        }
        let app = AppModel(
            secrets: secrets, files: files,
            owner: FixtureOwner(answer: screen == "lock" ? .declined : .confirmed), open: open,
            lossGrace: settings.bool(forKey: "settled") ? .zero : HostModel.lossGrace)
        show(screen, in: app)
        if settings.bool(forKey: "decide") { decide(in: app) }
        if let work = attempted[screen] { attempt(work, in: app) }
        if let rewrite = previewed[screen] { Self.open(rewrite, in: app) }
        if screen == "commitMessage" {
            app.host?.keep(
                "Page the commit graph in fixed blocks", for: UnsentKey(commitIn: FixtureWorld.busy.repositories[0].id))
        }
        return app
    }

    private static let refusals: [String: String] = [
        "switchBlocked": Refusal.switchBlockedCanCarry, "pushRejected": "companion_push_refused",
    ]

    private static let attempted: [String: CompanionRepositoryWork] = [
        "switchBlocked": .switchBranch(target: "refs/heads/main", choice: nil),
        "pushRejected": .push(publish: false, seen: "target"),
    ]

    private static let previewed: [String: CompanionRewrite] = [
        "deletePreview": .deleteBranch(reference: "refs/heads/feat/graph-lanes"),
        "discardPreview": .discard(file: nil),
        "rebasePreview": .rebase(onto: "refs/heads/main"),
        "leasePushPreview": .leasePush,
    ]

    private static func open(_ rewrite: CompanionRewrite, in app: AppModel) {
        Task {
            try await Task.sleep(for: .seconds(1))
            app.host?.ask(rewrite, in: FixtureWorld.busy.repositories[0].id)
        }
    }

    private static func attempt(_ work: CompanionRepositoryWork, in app: AppModel) {
        Task {
            try await Task.sleep(for: .seconds(1))
            let repository = FixtureWorld.busy.repositories[0].id
            await app.host?.refreshWorkspace(repository)
            _ = await app.host?.work(work, in: repository)
        }
    }

    private static let scripted: [String: [FixtureConnection.Answer]] = [
        "lost": [.answerAndReadLost], "open": [.staysOpen],
    ]

    private static let drafts: [String: [CompanionDraftComment]] = [
        "pending": [pending("Please name this constant.", outdated: false, cut: false)],
        "outdated": [pending("Does this still hold after the push?", outdated: true, cut: false)],
        "cut": [pending(String(repeating: "A very long finding. ", count: 12), outdated: false, cut: true)],
    ]

    private static func pending(_ body: String, outdated: Bool, cut: Bool) -> CompanionDraftComment {
        CompanionDraftComment(
            id: "d1",
            anchor: CompanionAnchor(
                path: FixtureWorld.filePaths[0], oldSide: false, line: 88, start: nil),
            body: body, editable: !cut, outdated: outdated, cut: cut)
    }

    private static let pulls: [String: CompanionPullRequest] = [
        "scheduled": FixtureWorld.scheduledPull, "unallowed": FixtureWorld.unallowedPull,
    ]

    private static let states: [String: ConnectionState] = [
        "connected": .connected, "connecting": .connecting, "silent": .silent,
        "unreachable": .unreachable, "busy": .busy, "failed": .hostFailed,
        "revoked": .notPaired,
    ]

    private static var lastKnown: HostSnapshot {
        let world = FixtureWorld.busy
        return HostSnapshot(
            takenAt: .now.addingTimeInterval(-2_400), repositories: world.repositories,
            approvals: world.approvals, runs: world.runs, reviews: world.reviews)
    }

    private static func decide(in app: AppModel) {
        Task {
            try await Task.sleep(for: .seconds(1))
            let approval = FixtureWorld.busy.approvals[0]
            let action = CompanionAction.decide(
                execution: approval.execution, revision: approval.revision, approve: true)
            _ = await app.host?.perform(action, reason: .ownerApprove)
        }
    }

    private static func browsing(_ screen: String, in repository: CompanionRepository) -> [Destination] {
        let commit = CommitReference(
            repository: repository.id, commit: FixtureWorld.commits[0].id, stash: false)
        switch screen {
        case "history": return [.history(repository, reference: nil)]
        case "branches": return [.branches(repository)]
        case "stash": return [.stashes(repository)]
        case "commit": return [.history(repository, reference: nil), .commit(commit)]
        default:
            let file = ReviewFileReference(commit: commit, files: FixtureWorld.listedFiles, index: 0)
            return [.history(repository, reference: nil), .commit(commit), .file(file)]
        }
    }

    private static func show(_ screen: String, in app: AppModel) {
        let world = FixtureWorld.busy
        let run = { RunReference(repository: "a", run: world.runs["a"]![$0]) }
        switch screen {
        case "repositories": app.tab = .repositories
        case "repository":
            app.tab = .repositories
            app.paths[.repositories] = [.repository(world.repositories[0])]
        case "agentStart", "agentStartFlow", "agentStartNotAllowed":
            app.tab = .repositories
            app.paths[.repositories] = [.repository(world.repositories[0])]
            Task {
                try await Task.sleep(for: .seconds(1))
                app.host?.starting = AgentStartRequest(
                    repository: world.repositories[0], startsFlow: screen == "agentStartFlow")
            }
        case "changes", "commitMessage":
            app.tab = .repositories
            app.paths[.repositories] = [.repository(world.repositories[0]), .changes(world.repositories[0])]
        case "switchBlocked":
            app.tab = .repositories
            app.paths[.repositories] = [.repository(world.repositories[0]), .branches(world.repositories[0])]
        case "pushRejected":
            app.tab = .repositories
            app.paths[.repositories] = [.repository(world.repositories[0])]
        case "history", "commit", "commitDiff", "branches", "stash":
            app.tab = .repositories
            app.paths[.repositories] =
                [.repository(world.repositories[0])] + browsing(screen, in: world.repositories[0])
        case "fileHistory":
            app.tab = .repositories
            app.paths[.repositories] = [
                .repository(world.repositories[0]),
                .fileHistory(
                    FileHistoryReference(
                        repository: "a", revision: nil, file: "k", path: "src/graph/pages.rs")),
            ]
        case "newPull":
            app.tab = .repositories
            app.paths[.repositories] = [
                .repository(world.repositories[0]), .newPullRequest(world.repositories[0]),
            ]
        case "inbox": app.tab = .inbox
        case "issues":
            app.tab = .repositories
            app.paths[.repositories] = [.repository(world.repositories[0]), .issues(world.repositories[0])]
        case "issue", "trackerIssue":
            app.tab = .repositories
            let row = FixtureWorld.issueRows[screen == "issue" ? 0 : 1]
            app.paths[.repositories] = [
                .repository(world.repositories[0]), .issues(world.repositories[0]),
                .issue(IssueReference(repository: "a", tracker: row.tracker, key: row.key)),
            ]
        case "reviews": app.tab = .reviews
        case "review":
            app.tab = .reviews
            app.paths[.reviews] = [.review(ReviewReference(repository: "a", number: 412))]
        case "checks", "failing":
            app.tab = .reviews
            let review = ReviewReference(repository: "a", number: 412)
            app.paths[.reviews] = [.review(review), .pullRequest(review)]
        case "pullText":
            app.tab = .reviews
            let review = ReviewReference(repository: "a", number: 412)
            app.paths[.reviews] = [.review(review), .pullRequest(review), .pullText(review)]
        case "log":
            app.tab = .reviews
            let review = ReviewReference(repository: "a", number: 412)
            app.paths[.reviews] = [
                .review(review), .pullRequest(review),
                .jobLog(repository: "a", check: FixtureWorld.openPull.checks[1]),
            ]
        case "diff":
            app.tab = .reviews
            let review = ReviewReference(repository: "a", number: 412)
            let file = ReviewFileReference(
                review: review, head: "8c41f0be2277", files: FixtureWorld.listedFiles, index: 0)
            app.paths[.reviews] = [.review(review), .file(file)]
        case "approval": app.paths[.overview] = [.approval(world.approvals[1])]
        case "stale":
            var older = world.approvals[0]
            older.revision -= 1
            app.paths[.overview] = [.approval(older)]
        case "toolcall": app.paths[.overview] = [.toolCall(world.toolCalls[0])]
        case "run": app.paths[.overview] = [.run(run(0))]
        case "computers": app.tab = .computers
        case "computer":
            app.tab = .computers
            app.paths[.computers] = [.computer(computer.id)]
        case "scan": app.startPairing()
        case "confirm", "compare", "refused":
            app.startPairing()
            let used = String(repeating: "c", count: 64)
            let link = screen == "refused"
                ? FixtureWorld.link.replacing(used, with: FixtureWorld.usedSecret) : FixtureWorld.link
            app.pairing?.read(link)
            if screen != "confirm", let pairing = app.pairing, case .confirm(let code) = pairing.stage {
                Task { _ = await pairing.pair(code) }
            }
        default: break
        }
    }
}
