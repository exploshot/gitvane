import Foundation

struct SequenceLedger: Codable, Equatable {
    private var last: UInt64 = 0
    private var unused: UInt64?

    mutating func next(at now: Date) -> UInt64 {
        if let kept = unused {
            unused = nil
            return kept
        }
        last = max(UInt64(max(0, now.timeIntervalSince1970 * 1_000)), last + 1)
        return last
    }

    mutating func giveBack(_ sequence: UInt64) {
        if sequence == last { unused = sequence }
    }
}

@MainActor
final class SequenceBook {
    private let secrets: any SecretStore

    init(_ secrets: any SecretStore) {
        self.secrets = secrets
    }

    func take() throws -> UInt64 {
        try change { $0.next(at: .now) }
    }

    func giveBack(_ sequence: UInt64) throws {
        try change { $0.giveBack(sequence) }
    }

    private func change<Value>(_ edit: (inout SequenceLedger) -> Value) throws -> Value {
        var ledger = try secrets.value(SequenceLedger.self, in: .sequence) ?? SequenceLedger()
        let value = edit(&ledger)
        try secrets.store(ledger, in: .sequence)
        return value
    }
}
