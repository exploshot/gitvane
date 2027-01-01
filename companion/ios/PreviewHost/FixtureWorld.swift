import Foundation

struct FixtureWorld: Sendable {
    static let usedSecret = String(repeating: "e", count: 64)
    static let node = String(repeating: "3f9a02bc71d45e68", count: 4)
    static let link =
        "gitvane://pair?v=1&node=\(node)&secret=\(String(repeating: "c", count: 64))"
        + "&name=GitVane+studio&addr=192.168.1.20%3A49152"

    var repositories: [CompanionRepository] = []
    var runs: [String: [CompanionRun]] = [:]
    var approvals: [CompanionApproval] = []
    var toolCalls: [CompanionToolCall] = []
    var reviews: [String: [CompanionReview]] = [:]
    var actions: [CompanionActionRecord] = []
    var draft: [CompanionDraftComment] = []
    var resolved: Set<String> = ["t1"]
    var replies: [CompanionReviewComment] = []
    var pull = FixtureWorld.openPull
    var agentPlace = CompanionAgentPlace.computer

    var agentOptions: CompanionAgentOptions {
        CompanionAgentOptions(
            place: agentPlace, ready: agentPlace == .computer,
            accounts: [CompanionAgentAccount(key: "one", name: "Work plan", paidByKey: false)],
            automaticPaidByKey: true,
            branches: [CompanionAgentBranch(name: "main", head: "8c41f0be2277", current: true)], branchCount: 1,
            flows: [
                CompanionAgentFlow(id: "review", name: "Implement and review", version: 1, onComputer: false, paidByKey: false),
                CompanionAgentFlow(id: "release", name: "Release train", version: 2, onComputer: true, paidByKey: false),
            ], flowCount: 2,
            executions: [], executionCount: 0, stamp: "shown")
    }

    var isBusy: Bool { repositories.count > 1 }

    static let inbox = [
        CompanionInboxItem(
            repository: "a", repositoryName: "gitvane", number: 412,
            title: "Share graph pages instead of copying them", author: "ada", reason: .reviewRequested,
            draft: false, failingChecks: nil, updatedAtSeconds: ago(35) / 1_000, stored: true),
        CompanionInboxItem(
            repository: nil, repositoryName: "example/orbit", number: 77,
            title: "Retry uploads after a dropped connection", author: "lin", reason: .reviewRequested,
            draft: false, failingChecks: nil, updatedAtSeconds: ago(200) / 1_000, stored: false),
        CompanionInboxItem(
            repository: "b", repositoryName: "weather-station", number: 18,
            title: "Read the rain gauge every minute", author: "you", reason: .authored, draft: true,
            failingChecks: 2, updatedAtSeconds: ago(1_500) / 1_000, stored: false),
    ]

    static let dashboard = [
        CompanionDashboardRow(
            repository: "a", name: "gitvane", state: .ready, branch: "feat/graph-pages", changed: 3,
            conflicted: 0, ahead: 2, behind: 1, failingChecks: 0, waitingReviews: 1),
        CompanionDashboardRow(
            repository: "b", name: "weather-station", state: .ready, branch: "main", changed: 0,
            conflicted: 0, ahead: 0, behind: 0, failingChecks: 1, waitingReviews: 0),
    ]

    private static func commit(
        _ digit: String, _ subject: String, _ author: String, minutes: Double, names: [String] = []
    ) -> CompanionCommit {
        CompanionCommit(
            id: String(repeating: digit, count: 40), subject: subject, author: author,
            atSeconds: ago(minutes) / 1_000, names: names, nameCount: UInt64(names.count))
    }

    static let commits = [
        commit("8", "Share graph pages instead of copying them", "ada", minutes: 40, names: ["feat/graph-pages"]),
        commit("7", "Keep the cursor valid after a refresh", "ada", minutes: 180),
        commit("6", "Count lanes once per page", "lin", minutes: 1_600, names: ["main", "origin/main", "v0.4.0"]),
    ]

    static let earlierCommits = [commit("5", "Start the graph pages", "you", minutes: 4_000)]

    static let commitMessage =
        "Share graph pages instead of copying them\n\nThe reader keeps the page while it scrolls."

    static let workspace = CompanionWorkspace(
        head: "8c41f0be2277", branch: "feat/graph-pages", upstream: "origin/feat/graph-pages",
        pushTarget: CompanionPushTarget(remote: "origin", branch: "feat/graph-pages", seen: "target"),
        ahead: 2, behind: 1,
        files: [
            CompanionWorkFile(
                key: "k1", path: "crates/git-engine/src/graph_pages.rs", staged: true, unstaged: false,
                untracked: false, conflicted: false),
            CompanionWorkFile(
                key: "k2", path: "crates/git-engine/src/lib.rs", staged: false, unstaged: true,
                untracked: false, conflicted: false),
            CompanionWorkFile(
                key: "k3", path: "docs/graph-pages.md", staged: false, unstaged: true,
                untracked: true, conflicted: false),
        ],
        count: 3, filesSeen: "files", stagedSeen: "staged", blocker: nil, mayChange: true,
        maySync: true, mayRewrite: true,
        mayOverwrite: true)

    static func preview(of rewrite: CompanionRewrite) -> CompanionRewritePreview {
        var preview = CompanionRewritePreview(
            stamp: "shown", head: workspace.head, branch: workspace.branch, name: "feat/graph-lanes",
            target: nil, merged: nil, defaultBranch: false,
            protectionUnknown: false, count: 0, more: false, files: [], commits: [])
        let subjects = ["Count lanes once per page", "Keep the cursor valid after a refresh"]
        let commits = { (author: String?) in
            subjects.map { CompanionRewriteCommit(subject: $0, author: author) }
        }
        switch rewrite {
        case .deleteBranch:
            preview.merged = false
            preview.count = 2
            preview.commits = commits(nil)
        case .discard:
            preview.name = ""
            preview.count = 1
            preview.files = ["crates/git-engine/src/lib.rs"]
        case .rebase:
            preview.name = "main"
            preview.target = workspace.branch
            preview.count = 2
            preview.commits = commits(nil)
        case .leasePush:
            preview.name = "origin/feat/graph-pages"
            preview.count = 2
            preview.commits = commits("lin")
        case .deleteTag, .deleteStash, .deleteWorktree, .restack:
            break
        }
        return preview
    }

    static let stashed = [
        commit("4", "On feat/graph-pages: half a benchmark", "", minutes: 300, names: ["feat/graph-pages"]),
    ]

    static let branches = [
        CompanionBranch(
            reference: "refs/heads/feat/graph-pages", name: "feat/graph-pages", remote: false,
            current: true, ahead: 2, behind: 1, upstream: "origin/feat/graph-pages", worktree: "gitvane"),
        CompanionBranch(
            reference: "refs/heads/main", name: "main", remote: false, current: false, ahead: 0, behind: 0,
            upstream: "origin/main", worktree: nil),
        CompanionBranch(
            reference: "refs/remotes/origin/main", name: "origin/main", remote: true, current: false,
            ahead: 0, behind: 0, upstream: nil, worktree: nil),
    ]

    static let tags = ["v0.4.0", "v0.3.0"]

    static let issueRows = [
        CompanionIssueRow(
            tracker: nil, key: "#31", title: "The graph flickers while scrolling", open: true, state: nil,
            assignees: ["you"], updatedAtSeconds: ago(90) / 1_000),
        CompanionIssueRow(
            tracker: "work", key: "GV-204", title: "Show the branch of each worktree", open: true,
            state: "In Progress", assignees: ["ada"], updatedAtSeconds: ago(800) / 1_000),
        CompanionIssueRow(
            tracker: nil, key: "#12", title: "Wrong date in the history search", open: false, state: nil,
            assignees: [], updatedAtSeconds: ago(9_000) / 1_000),
    ]

    static func issue(_ row: CompanionIssueRow) -> CompanionIssue {
        let moves =
            row.tracker != nil
            ? [CompanionIssueMove(id: "31", name: "Done")]
            : row.open
                ? [
                    CompanionIssueMove(id: "close", name: "close"),
                    CompanionIssueMove(id: "close-not-planned", name: "close-not-planned"),
                ]
                : [CompanionIssueMove(id: "reopen", name: "reopen")]
        return CompanionIssue(
            row: row, author: "lin",
            description: "Scrolling fast makes the **lanes** jump.\n\n- Happens with more than 8 lanes.\n"
                + "- See `lane_canvas.rs`.",
            comments: [
                CompanionIssueComment(author: "ada", body: "I can see it too.", atSeconds: ago(60) / 1_000)
            ],
            missingComments: false, canComment: true, moves: moves, moveCount: UInt64(moves.count))
    }

    static let quiet = FixtureWorld(repositories: [CompanionRepository(id: "a", name: "gitvane")])

    static let busy = FixtureWorld(
        repositories: [
            CompanionRepository(id: "a", name: "gitvane"),
            CompanionRepository(id: "b", name: "weather-station"),
            CompanionRepository(id: "c", name: "field-notes"),
        ],
        runs: [
            "a": [
                run("a1", "Port the commit graph to indexed lanes", .author, .running, minutes: 1),
                run("a2", "Review the storage engine change", .reviewer, .idle, minutes: 6),
                run("a3", "Resolve conflicts in crates/store/src/engine/mod.rs", .conflict, .failed, minutes: 48),
                run("a4", "Update the changelog", .localTask, .completed, minutes: 300),
            ],
            "b": [run("b1", nil, .userLayerBuild, .queued, minutes: 2)],
        ],
        approvals: [
            CompanionApproval(
                execution: "e1", revision: 5, state: .waitingReview, repository: "a",
                flow: "Implement, review, deliver", title: "Show who reviewed a stack in the graph",
                targetBranch: "main", updatedAtMs: ago(3)),
            CompanionApproval(
                execution: "e2", revision: 2, state: .waitingDelivery, repository: "b",
                flow: "Nightly dependency update", title: "Bump axum to 0.9",
                targetBranch: "release/2027.1", updatedAtMs: ago(40)),
        ],
        toolCalls: [
            CompanionToolCall(
                callId: "t1", repository: "a", runId: "a1", runTitle: "Port the commit graph to indexed lanes",
                fence: 1, sequence: 12, tool: "commit_proposal", argumentSha256: String(repeating: "5a", count: 32),
                arguments: #"{"message":"refactor(git-engine): one lane table","files":["#
                    + #"{"path":"crates/git-engine/src/lanes.rs","content":"pub struct Lanes {\n    rows: Vec<Lane>,\n}"}]}"#,
                hiddenCharacters: 214, askedAtMs: ago(2), deadlineMs: ago(-8))
        ],
        reviews: [
            "a": [
                review(412, "Stream commit graph pages without copying", "grace", .open, .reviewRequired, minutes: 25),
                review(409, "Keep worktree locks across restarts", "mira", .open, .changesRequested, minutes: 190),
                review(398, "Remove the last webview", "ada", .merged, .approved, minutes: 2_900),
            ],
            "b": [review(57, "Team documents: history of a page", "mira", .open, .approved, minutes: 600)],
        ],
        actions: [
            CompanionActionRecord(
                sequence: 3, capability: .decideApprovals, approve: true,
                target: "9f2c71d0", atMs: ago(65), outcome: .done),
            CompanionActionRecord(
                sequence: 2, capability: .submitReviews, approve: true,
                target: "gitvane #398 5be1c09a7f", atMs: ago(2_950),
                outcome: .failed(code: "companion_capability_missing")),
        ])

    static func ago(_ minutes: Double) -> Int64 {
        Int64((Date.now.timeIntervalSince1970 - minutes * 60) * 1_000)
    }

    private static func run(
        _ id: String, _ title: String?, _ kind: RunKind, _ state: RunState, minutes: Double
    ) -> CompanionRun {
        CompanionRun(
            id: id, title: title, kind: kind, state: state, revision: 4,
            createdAtMs: ago(minutes + 20), updatedAtMs: ago(minutes))
    }

    private static func review(
        _ number: UInt64, _ title: String, _ author: String, _ state: ReviewState,
        _ decision: ReviewDecision, minutes: Double
    ) -> CompanionReview {
        CompanionReview(
            number: number, title: title, author: author, state: state, decision: decision,
            updatedAtSeconds: ago(minutes) / 1_000)
    }

    func status(_ repository: String) -> CompanionStatus {
        switch repository {
        case "a":
            CompanionStatus(
                branch: "feat/graph-lanes", head: "21a3fc239b0d4be1", ahead: 3, behind: 1, changed: 4,
                conflicted: 1, staged: 1, unstaged: 2,
                files: [
                    CompanionFile(path: "crates/store/src/engine/mod.rs", conflicted: true, staged: false, unstaged: false),
                    CompanionFile(path: "crates/git-engine/src/graph_layout.rs", conflicted: false, staged: true, unstaged: true),
                    CompanionFile(path: "crates/git-engine/tests/lanes.rs", conflicted: false, staged: false, unstaged: true),
                ])
        case "b":
            CompanionStatus(
                branch: "main", head: "5be1c09a7f00", ahead: 0, behind: 0, changed: 0,
                conflicted: 0, staged: 0, unstaged: 0, files: [])
        default:
            CompanionStatus(
                branch: nil, head: "77aa01", ahead: nil, behind: nil, changed: 2,
                conflicted: 0, staged: 0, unstaged: 2, files: [])
        }
    }

    func worktrees(_ repository: String) -> [CompanionWorktree] {
        [
            CompanionWorktree(key: "w1", name: "gitvane", branch: "feat/graph-lanes", locked: false, current: true),
            CompanionWorktree(key: "w2", name: "review-412", branch: "review/412", locked: true, current: false),
        ]
    }

    func summary(_ review: CompanionReview) -> CompanionReviewSummary {
        CompanionReviewSummary(
            review: review, head: "8c41f0be2277", fileCount: 41,
            files: Self.listedFiles,
            commentCount: UInt64(6 + replies.count),
            comments: ([
                CompanionReviewComment(
                    author: "mira", body: "Does this keep the page alive while the reader still scrolls?",
                    path: "crates/git-engine/src/graph_pages.rs", line: 88, thread: "t1",
                    resolved: true, createdAt: "2026-12-22T09:12:00Z", id: "c1", canReply: true,
                    canResolve: true, canEdit: false, canDelete: false),
                CompanionReviewComment(
                    author: "grace", body: "Benchmarks are in the ticket. The first page is 4 ms faster.",
                    path: nil, line: nil, thread: nil, resolved: nil, createdAt: "2026-12-22T10:02:00Z",
                    id: nil, canReply: false, canResolve: false, canEdit: false, canDelete: false),
                CompanionReviewComment(
                    author: "ada", body: "I will rename this before the merge.",
                    path: "crates/git-engine/src/graph_pages.rs", line: 89, thread: "t2",
                    resolved: false, createdAt: "2026-12-22T10:30:00Z", id: "c2", canReply: true,
                    canResolve: true, canEdit: true, canDelete: true),
            ] + Self.comments + replies).map(applied),
            description: "Pages of the commit graph are now **shared** instead of copied.\n\n"
                + "- Readers keep a page alive while they scroll.\n"
                + "- `graph_pages.rs` hands out `Arc` slices.\n\n"
                + "> [!NOTE]\n> See the [design notes](https://example.org/design).",
            filesLoading: false,
            writing: CompanionWriting(
                commentNow: true,
                draft: draft.isEmpty
                    ? nil
                    : CompanionDraft(
                        revision: "r\(draft.count)", head: "8c41f0be2277", locked: false,
                        commentCount: UInt64(draft.count), comments: draft)))
    }

    private func applied(_ comment: CompanionReviewComment) -> CompanionReviewComment {
        var comment = comment
        if let thread = comment.thread, comment.resolved != nil {
            comment.resolved = resolved.contains(thread)
        }
        return comment
    }

    mutating func apply(_ write: CompanionWrite) {
        switch write {
        case .addDraft(let anchor, let body):
            draft.append(
                CompanionDraftComment(
                    id: "d\(draft.count + 1)", anchor: anchor, body: body, editable: true, outdated: false,
                    cut: false))
        case .editDraft(let id, let body, _):
            if let index = draft.firstIndex(where: { $0.id == id }) { draft[index].body = body }
        case .removeDraft(let id, _):
            draft.removeAll { $0.id == id }
        case .resolve(let thread, let isResolved):
            if isResolved { resolved.insert(thread) } else { resolved.remove(thread) }
        case .reply(let thread, let body):
            replies.append(
                CompanionReviewComment(
                    author: "you", body: body, path: nil, line: nil, thread: thread, resolved: false,
                    createdAt: "2026-12-23T10:00:00Z", id: "r\(replies.count + 1)", canReply: true,
                    canResolve: true, canEdit: true, canDelete: true))
        case .submit:
            draft = []
        case .edit, .delete, .comment:
            break
        }
    }

    static let listedFiles = [
        listed(filePaths[0], .modified, additions: 182, deletions: 64),
        listed(filePaths[1], .modified, additions: 12, deletions: 90),
        listed(filePaths[2], .added, additions: 77, deletions: 0),
    ]

    private static func listed(
        _ path: String, _ kind: FileChange, additions: UInt64, deletions: UInt64
    ) -> CompanionReviewFile {
        CompanionReviewFile(key: path, path: path, kind: kind, additions: additions, deletions: deletions)
    }

    func file(_ path: String, from: UInt64) -> CompanionFileDiff? {
        guard let listed = Self.filePaths.firstIndex(of: path) else { return nil }
        switch listed {
        case 1:
            return diff(path, .modified, content: .omitted, lines: [], next: nil)
        case 2:
            return diff(path, .added, content: .text, lines: Self.addedLines, next: nil)
        default:
            if from > 0 {
                return diff(path, .modified, content: .text, lines: Self.laterLines, next: nil)
            }
            let comment = CompanionReviewComment(
                author: "mira", body: "Does this keep the page alive while the reader still scrolls?",
                path: path, line: 89, thread: "t1", resolved: resolved.contains("t1"),
                createdAt: "2026-12-22T09:12:00Z", id: "c1", canReply: true, canResolve: true,
                canEdit: false, canDelete: false)
            return diff(
                path, .modified, content: .text, lines: Self.changedLines,
                next: UInt64(Self.changedLines.count),
                comments: [CompanionFileComment(comment: comment, oldSide: false)])
        }
    }

    static let filePaths = [
        "crates/git-engine/src/graph_pages.rs",
        "crates/git-engine/src/commit_graph.rs",
        "crates/git-engine/tests/pages.rs",
    ]

    private func diff(
        _ path: String, _ kind: FileChange, content: DiffContent, lines: [CompanionDiffLine],
        next: UInt64?, comments: [CompanionFileComment] = []
    ) -> CompanionFileDiff {
        CompanionFileDiff(
            path: path, previousPath: nil, kind: kind, additions: UInt64(lines.filter { $0.kind == .addition }.count),
            deletions: UInt64(lines.filter { $0.kind == .deletion }.count), content: content, lines: lines,
            next: next, comments: comments)
    }

    private static func line(
        _ kind: DiffLineKind, _ old: UInt32?, _ new: UInt32?, _ text: String
    ) -> CompanionDiffLine {
        CompanionDiffLine(kind: kind, oldLine: old, newLine: new, text: text, cut: false)
    }

    private static let changedLines = [
        line(.hunk, nil, nil, "@@ -86,5 +86,6 @@ impl GraphPages {"),
        line(.context, 86, 86, "    pub fn page(&self, index: usize) -> Option<Page> {"),
        line(.deletion, 87, nil, "        let rows = self.rows[index].clone();"),
        line(.deletion, 88, nil, "        Some(Page::owned(rows))"),
        line(.addition, nil, 87, "        let rows = Arc::clone(self.rows.get(index)?);"),
        line(.addition, nil, 88, "        let lanes = Arc::clone(&self.lanes);"),
        line(.addition, nil, 89, "        Some(Page::shared(rows, lanes, self.generation.load(Ordering::Acquire)))"),
        line(.context, 89, 90, "    }"),
        line(.context, 90, 91, "}"),
    ]

    private static let laterLines = [
        line(.hunk, nil, nil, "@@ -140,2 +141,2 @@ mod limits {"),
        line(.deletion, 140, nil, "\tconst PAGE_ROWS: usize = 500;"),
        line(.addition, nil, 141, "\tconst PAGE_ROWS: usize = 1_000;"),
        line(.context, 141, 142, "}"),
    ]

    private static let addedLines = [
        line(.hunk, nil, nil, "@@ -0,0 +1,3 @@"),
        line(.addition, nil, 1, "#[test]"),
        line(.addition, nil, 2, "fn a_page_outlives_the_next_read() {"),
        line(.addition, nil, 3, "}"),
    ]

    func events(_ id: String) -> [RunEvent] {
        guard let run = runs.values.joined().first(where: { $0.id == id }) else { return [] }
        let steps: [RunStepKind] = [.admission, .worktreeCreate, .runnerStart, .execution]
        let output = """
            I read graph_layout.rs and incremental_graph_layout.rs.
            Both keep their own lane table. I will move the shared part into lanes.rs.

            Editing <repository>/crates/git-engine/src/lanes.rs
            Editing <repository>/crates/git-engine/src/graph_layout.rs
            The lane of a merge parent was looked up twice per row. Now once.
            Next: the test for octopus merges.
            """
        return steps.enumerated().map { index, kind in
            .step(
                CompanionRunStep(
                    sequence: UInt64(index), kind: kind, state: index == steps.count - 1 ? .started : .succeeded,
                    startedAtMs: run.createdAtMs, finishedAtMs: nil))
        } + [.run(run), .liveOutput(text: output)]
    }
}

extension FixtureWorld {
    static let openPull = CompanionPullRequest(
        head: "8c41f0be2277", state: .open, draft: false, sourceBranch: "graph-pages",
        targetBranch: "main", autoMerge: false, mayManage: true, mayMerge: true,
        canRerun: false, checksGreen: true, checkCount: 3,
        checks: [
            CompanionCheck(name: "build", state: .passed, seconds: 214, log: "11"),
            CompanionCheck(name: "test", state: .passed, seconds: 512, log: "12"),
            CompanionCheck(name: "docs", state: .neutral, seconds: nil, log: nil),
        ],
        reviewers: ["mira"], reviewerCount: 1, labels: ["performance"], labelCount: 1, mergeMethods: [.merge, .squash],
        mergeBlocker: nil,
        text: .whole(
            title: "Page the commit graph", body: "Loads the graph in pages of 500 commits.",
            stamp: "stamp"))

    static let failingPull: CompanionPullRequest = {
        var pull = openPull
        pull.checks[1].state = .failed
        pull.canRerun = true
        pull.checksGreen = false
        pull.mergeMethods = []
        pull.mergeBlocker = .checksNotGreen
        return pull
    }()

    static let scheduledPull: CompanionPullRequest = {
        var pull = openPull
        pull.autoMerge = true
        return pull
    }()

    static let unallowedPull: CompanionPullRequest = {
        var pull = openPull
        pull.mayManage = false
        pull.mayMerge = false
        return pull
    }()

    static let log = CompanionJobLog(
        lines: ["running 3 tests", "test graph::pages ... ok", "test graph::lanes ... FAILED"],
        missingBefore: true, missingAfter: false)

    static let candidates = [
        ReviewerCandidate(login: "ada", name: "Ada"), ReviewerCandidate(login: "grace", name: nil),
    ]

    mutating func apply(_ change: CompanionChange) {
        switch change {
        case .rerunFailed: pull = Self.openPull
        case .setText(let title, let body, let stamp):
            pull.text = .whole(title: title, body: body, stamp: stamp)
        case .setDraft(let draft): pull.draft = draft
        case .addReviewer(let login): pull.reviewers.append(login)
        case .removeReviewer(let login): pull.reviewers.removeAll { $0 == login }
        case .addLabel(let label): pull.labels.append(label)
        case .removeLabel(let label): pull.labels.removeAll { $0 == label }
        case .merge: pull.state = .merged
        }
    }
}
