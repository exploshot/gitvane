import Foundation
import Observation

@MainActor @Observable
final class AppLock {
    private(set) var isLocked = false
    var isNeeded = false
    @ObservationIgnored private var isAsking = false
    @ObservationIgnored private var coveredAt: ContinuousClock.Instant?
    @ObservationIgnored private let owner: any OwnerCheck

    private static let grace = Duration.seconds(60)

    init(_ owner: any OwnerCheck) {
        self.owner = owner
    }

    func close() {
        isNeeded = true
        isLocked = true
    }

    func cover() {
        guard isNeeded, !isLocked else { return }
        coveredAt = .now
        isLocked = true
    }

    func uncover() async {
        guard isLocked, !isAsking else { return }
        if let coveredAt, coveredAt.duration(to: .now) < Self.grace {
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
