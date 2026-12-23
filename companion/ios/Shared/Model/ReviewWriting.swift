import Foundation

struct UnsentKey: Hashable, Codable {
    enum Target: Hashable, Codable {
        case lines(CompanionAnchor)
        case reply(thread: String)
        case edit(comment: String)
        case draft(comment: String)
        case summary
    }

    let repository: String
    let number: UInt64
    let target: Target

    init(_ review: ReviewReference, _ target: Target) {
        repository = review.repository
        number = review.number
        self.target = target
    }
}

struct Unsent: Codable, Equatable {
    struct Attempt: Codable, Equatable {
        let sequence: UInt64
        let action: CompanionAction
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
        let rows = min(first, end)...max(first, end)
        let oldSide = lines[rows.upperBound].kind == .deletion
        let numbers = lines[rows].compactMap { oldSide ? $0.oldLine : $0.newLine }
        guard let start = numbers.first, let line = numbers.last else { return nil }
        self.rows = rows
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
    var isDraftOutdated: Bool { pendingCount > 0 && writing?.draft?.head != head }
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
