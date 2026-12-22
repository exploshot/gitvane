import Foundation
import Observation

@MainActor @Observable
final class AppLock {
    private(set) var isLocked: Bool
    var isNeeded: Bool
    @ObservationIgnored private var isAsking = false
    @ObservationIgnored private var coveredAt: Date?
    @ObservationIgnored private let owner: any OwnerCheck

    private static let grace: TimeInterval = 60

    init(_ owner: any OwnerCheck, isNeeded: Bool) {
        self.owner = owner
        self.isNeeded = isNeeded
        isLocked = isNeeded
    }

    func cover() {
        guard isNeeded, !isLocked else { return }
        coveredAt = .now
        isLocked = true
    }

    func uncover() async {
        guard isLocked, !isAsking else { return }
        if let coveredAt, Date.now.timeIntervalSince(coveredAt) < Self.grace {
            open()
            return
        }
        isAsking = true
        defer { isAsking = false }
        switch await owner.confirm(String(localized: .ownerOpen)) {
        case .confirmed, .impossible: open()
        case .declined: break
        }
    }

    private func open() {
        coveredAt = nil
        isLocked = false
    }
}
