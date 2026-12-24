import Foundation
import Observation

struct CommitReference: Hashable {
    let repository: String
    let commit: String
    let stash: Bool
}

struct FileHistoryReference: Hashable {
    let repository: String
    let revision: String?
    let file: String
    let path: String
}

enum DiffSource: Hashable {
    case review(ReviewReference, head: String)
    case changes(CommitReference)
}

struct ReviewFileReference: Hashable {
    let source: DiffSource
    let files: [CompanionReviewFile]
    let index: Int

    init(review: ReviewReference, head: String, files: [CompanionReviewFile], index: Int) {
        source = .review(review, head: head)
        self.files = files
        self.index = index
    }

    init(commit: CommitReference, files: [CompanionReviewFile], index: Int) {
        source = .changes(commit)
        self.files = files
        self.index = index
    }

    var review: ReviewReference? {
        if case .review(let review, _) = source { review } else { nil }
    }

    var head: String {
        switch source {
        case .review(_, let head): head
        case .changes(let commit): commit.commit
        }
    }
}

struct DiffComments: Equatable {
    var ofFile: [CompanionFileComment] = []
    var atRow: [Int: [CompanionFileComment]] = [:]
    var elsewhere: [CompanionFileComment] = []

    init(_ file: CompanionFileDiff) {
        for shown in file.comments {
            guard let line = shown.comment.line else {
                ofFile.append(shown)
                continue
            }
            let row = file.lines.firstIndex {
                $0.kind != .hunk && (shown.oldSide ? $0.oldLine : $0.newLine).map { UInt64($0) } == line
            }
            if let row {
                atRow[row, default: []].append(shown)
            } else if file.next == nil {
                elsewhere.append(shown)
            }
        }
    }
}

struct DiffLayout: Equatable {
    static let tab = "    "
    static let markerColumns = 2

    let comments: DiffComments
    let digits: Int
    let columns: Int

    init(_ file: CompanionFileDiff) {
        let highest = file.lines.reduce(0) { max($0, $1.oldLine ?? 0, $1.newLine ?? 0) }
        let longest = file.lines.map { Self.shown($0.text).unicodeScalars.count }.max() ?? 0
        comments = DiffComments(file)
        digits = String(highest).count
        columns = longest + 2 * (digits + 1) + Self.markerColumns
    }

    static func shown(_ text: String) -> String {
        HostText.revealed(text.replacingOccurrences(of: "\t", with: tab))
    }
}

@MainActor @Observable
final class FileDiffModel {
    let reference: ReviewFileReference
    private(set) var index: Int
    private(set) var file: CompanionFileDiff? {
        didSet { layout = file.map(DiffLayout.init) }
    }
    private(set) var layout: DiffLayout?
    private(set) var problem: String?
    private(set) var isOutdated = false
    private(set) var isLoading = false

    init(_ reference: ReviewFileReference) {
        self.reference = reference
        index = reference.index
    }

    var path: String { reference.files.indices.contains(index) ? reference.files[index].path : "" }

    var history: FileHistoryReference? {
        guard reference.files.indices.contains(index) else { return nil }
        let file = reference.files[index]
        let key = file.key.isEmpty ? file.path : file.key
        return switch reference.source {
        case .review(let review, let head):
            FileHistoryReference(
                repository: review.repository, revision: head, file: key, path: file.path)
        case .changes(let commit):
            FileHistoryReference(
                repository: commit.repository, revision: commit.commit, file: key, path: file.path)
        }
    }
    var hasPrevious: Bool { index > 0 }
    var hasNext: Bool { index + 1 < reference.files.count }

    func step(_ offset: Int) {
        let target = index + offset
        guard reference.files.indices.contains(target) else { return }
        index = target
        file = nil
        problem = nil
        isOutdated = false
        isLoading = false
    }

    func load(over connection: any CompanionConnection) async {
        guard file == nil else { return }
        await read(over: connection, from: 0)
    }

    func loadMore(over connection: any CompanionConnection) async {
        guard let next = file?.next else { return }
        await read(over: connection, from: next)
    }

    func refreshComments(over connection: any CompanionConnection) async throws {
        guard file != nil, reference.files.indices.contains(index) else { return }
        let asked = index
        let part = try await slice(over: connection, of: asked, from: 0)
        if asked == index { file?.comments = part.comments }
    }

    private func slice(over connection: any CompanionConnection, of file: Int, from: UInt64) async throws
        -> CompanionFileDiff
    {
        let key = reference.files[file].key
        switch reference.source {
        case .review(let review, let head):
            return try await connection.reviewFile(
                repository: review.repository, number: review.number, head: head, file: key, from: from)
        case .changes(let commit):
            return try await connection.changeFile(
                repository: commit.repository, commit: commit.commit, stash: commit.stash, file: key,
                from: from)
        }
    }

    private func read(over connection: any CompanionConnection, from: UInt64) async {
        guard !isLoading, reference.files.indices.contains(index) else { return }
        let asked = index
        isLoading = true
        problem = nil
        isOutdated = false
        do {
            let part = try await slice(over: connection, of: asked, from: from)
            guard asked == index else { return }
            if from == 0 {
                file = part
            } else if var whole = file, whole.next == from {
                whole.lines += part.lines
                whole.next = part.next
                file = whole
            }
        } catch is CancellationError {
        } catch {
            guard asked == index else { return }
            if case CompanionError.Refused(code: Refusal.stateChanged) = error { isOutdated = true }
            problem = text(of: error)
        }
        isLoading = false
    }

    private func text(of error: any Error) -> String {
        if case CompanionError.Refused(code: Refusal.malformedRequest) = error {
            return String(localized: .diffUpdateComputer)
        }
        if case .changes = reference.source { return Refusal.readingText(of: error) }
        return Refusal.text(of: error)
    }
}
