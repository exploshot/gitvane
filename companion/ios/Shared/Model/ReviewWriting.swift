import Foundation

struct UnsentKey: Hashable, Codable {
    enum Target: Hashable, Codable {
        case lines(CompanionAnchor)
        case reply(thread: String)
        case edit(comment: String)
        case draft(comment: String)
        case summary
        case change(CompanionChange)
        case issueComment(tracker: String?, key: String)
        case issueMove(tracker: String?, key: String, id: String)
        case commit
        case work(CompanionRepositoryWork)
        case agentTitle
        case agentTask
        case newPull

        var keepsText: Bool {
            switch self {
            case .change, .issueMove, .work, .newPull: false
            case .lines, .reply, .edit, .draft, .summary, .issueComment, .commit, .agentTitle,
                .agentTask:
                true
            }
        }

        var startsEmpty: Bool { self == .summary || !keepsText }
    }

    let repository: String
    let number: UInt64
    let target: Target

    init(_ review: ReviewReference, _ target: Target) {
        repository = review.repository
        number = review.number
        self.target = target
    }

    init(repository: String, _ work: CompanionRepositoryWork) {
        self.repository = repository
        number = 0
        target = if case .commit = work { .commit } else { .work(work) }
    }

    init(agentTitleIn repository: String) {
        self.repository = repository
        number = 0
        target = .agentTitle
    }

    init(agentTaskIn repository: String) {
        self.repository = repository
        number = 0
        target = .agentTask
    }

    init(newPullIn repository: String) {
        self.repository = repository
        number = 0
        target = .newPull
    }

    init(commitIn repository: String) {
        self.repository = repository
        number = 0
        target = .commit
    }

    init(_ issue: IssueReference, _ change: CompanionIssueChange) {
        repository = issue.repository
        number = 0
        target = switch change {
        case .comment: .issueComment(tracker: issue.tracker, key: issue.key)
        case .move(let id): .issueMove(tracker: issue.tracker, key: issue.key, id: id)
        }
    }
}

struct Unsent: Codable, Equatable {
    struct Attempt: Codable, Equatable {
        let sequence: UInt64
        let action: CompanionAction
        let text: String
        var isUnknown = false
    }

    var text: String
    var attempt: Attempt?
}

struct SavedText: Codable {
    let key: UnsentKey
    let value: Unsent
}

struct LineSelection: Equatable {
    let anchor: CompanionAnchor
    let rows: ClosedRange<Int>

    init?(path: String, lines: [CompanionDiffLine], from first: Int, to other: Int) {
        guard lines.indices.contains(first), lines.indices.contains(other), lines[first].kind != .hunk
        else { return nil }
        var end = first
        let step = other < first ? -1 : 1
        while end != other, lines[end + step].kind != .hunk { end += step }
        let selected = min(first, end)...max(first, end)
        let oldSide = lines[selected.upperBound].kind == .deletion
        let number = { (row: Int) in oldSide ? lines[row].oldLine : lines[row].newLine }
        guard let top = selected.first(where: { number($0) != nil }), let start = number(top),
            let line = number(selected.upperBound)
        else { return nil }
        rows = top...selected.upperBound
        anchor = CompanionAnchor(path: path, oldSide: oldSide, line: line, start: start < line ? start : nil)
    }
}

extension CompanionAnchor {
    func row(in lines: [CompanionDiffLine]) -> Int? {
        lines.firstIndex { $0.kind != .hunk && (oldSide ? $0.oldLine : $0.newLine) == line }
    }

    var spot: String {
        let numbers = start.map { "\($0)–\(line)" } ?? "\(line)"
        return "\(path):\(numbers)"
    }
}

extension CompanionReviewSummary {
    var pending: [CompanionDraftComment] { writing?.draft?.comments ?? [] }
    var pendingCount: Int { Int(clamping: writing?.draft?.commentCount ?? 0) }
    var isDraftOutdated: Bool {
        pendingCount > 0 && (writing?.draft?.head != head || pending.contains { $0.outdated })
    }
    var isDraftUnshown: Bool { pending.count < pendingCount || pending.contains { $0.cut } }
}

extension [CompanionReviewComment] {
    var threadEnds: Set<Int> {
        var last: [String: Int] = [:]
        for (index, comment) in enumerated() {
            if let thread = comment.thread { last[thread] = index }
        }
        return Set(last.values)
    }
}

extension CompanionChange {
    var isMerge: Bool {
        if case .merge = self { return true }
        return false
    }

    var ownerReason: LocalizedStringResource? {
        switch self {
        case .merge: .ownerMerge
        case .setText: .ownerEditPull
        case .rerunFailed, .setDraft, .addReviewer, .removeReviewer, .addLabel, .removeLabel: nil
        }
    }
}

extension CompanionIssue {
    func allows(_ change: CompanionIssueChange) -> Bool {
        switch change {
        case .comment: canComment
        case .move(let id): moves.contains { $0.id == id }
        }
    }
}

extension CompanionPullRequest {
    func allows(_ change: CompanionChange) -> Bool {
        if case .merge(let method, let target) = change {
            return mayMerge && checksGreen && mergeBlocker == nil && mergeMethods.contains(method)
                && target == targetBranch
        }
        return mayManage && state == .open && (!autoMerge || change == .setDraft(draft: true))
    }
}

extension CompanionWorkspace {
    var staged: [CompanionWorkFile] { files.filter(\.staged) }

    func allows(_ work: CompanionRepositoryWork) -> Bool {
        switch work {
        case .stage(_, let seen), .unstage(_, let seen), .stash(_, _, let seen):
            mayChange && seen == filesSeen
        case .commit(_, let seen): mayChange && seen == stagedSeen && branch != nil
        case .applyStash, .popStash, .switchBranch: mayChange
        case .rewrite(let rewrite, _): rewrite == .leasePush ? mayOverwrite : mayRewrite
        case .fetch: maySync
        case .pull: maySync && branch != nil && upstream != nil
        case .push(let publish, let seen):
            maySync && branch != nil && publish == (upstream == nil) && seen == pushTarget?.seen
        }
    }
}

extension CompanionAction {
    var isRepositoryWork: Bool {
        if case .repository = self { return true }
        return false
    }

    var isAgentWork: Bool {
        if case .agent = self { return true }
        return false
    }

    var isMerge: Bool {
        if case .pullRequest(_, _, _, let change) = self { return change.isMerge }
        return false
    }

    func isSameRequest(as other: CompanionAction) -> Bool {
        guard
            case .review(let repository, let number, let head, .submit(let verdict, let body, _, _)) = self,
            case .review(let asked, let askedNumber, let askedHead, .submit(let askedVerdict, let askedBody, _, _)) =
                other
        else { return self == other }
        return repository == asked && number == askedNumber && head == askedHead
            && verdict == askedVerdict && body == askedBody
    }
}
