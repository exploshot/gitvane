import Foundation
import Observation

@MainActor @Observable
final class Reading<Value: Sendable> {
    private(set) var value: Value?
    private(set) var problem: String?
    private(set) var isLoading = false
    private var question = 0

    func load(_ read: @MainActor () async throws -> Value) async {
        question += 1
        await answer(read)
    }

    func extend(_ read: @MainActor (Value) async throws -> Value) async {
        guard !isLoading, let value else { return }
        await answer { try await read(value) }
    }

    private func answer(_ read: @MainActor () async throws -> Value) async {
        let asked = question
        isLoading = true
        do {
            let answered = try await read()
            guard asked == question else { return }
            value = answered
            problem = nil
        } catch is CancellationError {
        } catch {
            guard asked == question else { return }
            problem = Refusal.readingText(of: error)
        }
        if asked == question { isLoading = false }
    }
}
