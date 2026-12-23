import Foundation
import Observation

struct RunLog: Equatable {
    struct Line: Identifiable, Equatable {
        let id: Int
        let text: String
    }

    private(set) var lines: [Line] = []
    private(set) var droppedLines = false
    private var nextID = 0
    private var replacesOnNext = false

    static let lineLimit = 20_000
    private static let dropAtOnce = 2_000

    mutating func append(_ text: String) {
        if replacesOnNext {
            replacesOnNext = false
            lines = []
            droppedLines = false
        }
        for line in text.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline).dropFinalEmpty {
            lines.append(Line(id: nextID, text: HostText.output(line)))
            nextID += 1
        }
        if lines.count > Self.lineLimit {
            lines.removeFirst(lines.count - Self.lineLimit + Self.dropAtOnce)
            droppedLines = true
        }
    }

    mutating func replace(with text: String) {
        startOver()
        append(text)
    }

    mutating func startOver() {
        replacesOnNext = true
    }
}

extension Array where Element == Substring {
    fileprivate var dropFinalEmpty: ArraySlice<Substring> {
        last?.isEmpty == true ? dropLast() : self[...]
    }
}

@MainActor @Observable
final class RunWatch {
    private(set) var run: CompanionRun
    private(set) var steps: [CompanionRunStep] = []
    private(set) var log = RunLog()
    private(set) var hasEnded = false

    init(_ run: CompanionRun) {
        self.run = run
    }

    func follow(_ host: HostModel) async {
        guard host.isConnected, !hasEnded else { return }
        let connection = host.connection
        steps = []
        log.startOver()
        do {
            let watch = try await connection.watchRun(runId: run.id)
            defer { connection.endWatch(watch: watch) }
            try await withTaskCancellationHandler {
                while let event = try await connection.nextRunEvent(watch: watch) {
                    receive(event, for: host)
                }
            } onCancel: {
                connection.endWatch(watch: watch)
            }
            hasEnded = run.state.hasEnded
        } catch CompanionError.NotConnected {
            return
        } catch CompanionError.Unanswered {
            return
        } catch {
            host.report(error)
        }
    }

    private func receive(_ event: RunEvent, for host: HostModel) {
        switch event {
        case .run(let changed):
            run = changed
            host.note(changed)
        case .step(let step):
            steps.removeAll { $0.sequence == step.sequence }
            steps.append(step)
        case .liveOutput(let text): log.append(text)
        case .output(let text): log.replace(with: text)
        }
    }
}
