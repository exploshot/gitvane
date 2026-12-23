import Foundation
import Observation

struct ReviewFileReference: Hashable {
    let review: ReviewReference
    let head: String
    let paths: [String]
    let path: String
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

@MainActor @Observable
final class FileDiffModel {
    let reference: ReviewFileReference
    private(set) var path: String
    private(set) var file: CompanionFileDiff?
    private(set) var problem: String?
    private(set) var isLoading = false

    init(_ reference: ReviewFileReference) {
        self.reference = reference
        path = reference.path
    }

    var position: Int { reference.paths.firstIndex(of: path) ?? 0 }
    var hasPrevious: Bool { position > 0 }
    var hasNext: Bool { position + 1 < reference.paths.count }

    func step(_ offset: Int) {
        let target = position + offset
        guard reference.paths.indices.contains(target) else { return }
        path = reference.paths[target]
        file = nil
        problem = nil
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

    private func read(over connection: any CompanionConnection, from: UInt64) async {
        guard !isLoading else { return }
        let asked = path
        isLoading = true
        problem = nil
        do {
            let part = try await connection.reviewFile(
                repository: reference.review.repository, number: reference.review.number,
                head: reference.head, path: asked, from: from)
            guard asked == path else { return }
            if from == 0 {
                file = part
            } else if file?.next == from {
                file?.lines += part.lines
                file?.next = part.next
            }
        } catch is CancellationError {
        } catch {
            guard asked == path else { return }
            problem = Self.text(of: error)
        }
        isLoading = false
    }

    private static func text(of error: any Error) -> String {
        if case CompanionError.Refused(code: Refusal.malformedRequest) = error {
            return String(localized: .diffUpdateComputer)
        }
        return Refusal.text(of: error)
    }
}
